//! The commands of `bcol`.

use std::{
    env,
    fmt::Display,
    io::{self, IsTerminal as _, Write},
    path::PathBuf,
    time::Duration,
};

use clap::{Args, Parser, Subcommand};
use jiff::civil::Date;

use crate::{
    bank::Bank,
    browser::{self, Browser},
    client::{LOGIN_URL, today_in_colombia},
    clipboard,
    credentials::{self, Keychain},
    error::{Error, Result},
    extension, login, mcp,
    model::{AccountQuery, Balance, Period},
    output::{self, Format},
    paths::Paths,
    session::SessionStore,
};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Check your Bancolombia accounts. Unofficial, open source project.
#[derive(Debug, Parser)]
#[command(name = "bcol", version, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Log in with your browser
    ///
    /// On macOS, bcol asks for your username and password the first time, and keeps
    /// them in the keychain. From then on, it logs in for you when you approve it.
    Login(OpenArgs),

    /// List your accounts with their full number and balance
    Accounts(FormatArgs),

    /// Show your balances without revealing account numbers
    Balance(FormatArgs),

    /// List the transactions of an account
    Transactions(TransactionsArgs),

    /// Show whether your browser is connected
    Status,

    /// Disconnect from your browser
    Logout {
        /// Delete your saved username and password too
        #[arg(long)]
        forget_password: bool,
    },

    /// Connect your browser to bcol
    #[command(subcommand)]
    Extension(ExtensionCommand),

    /// Start the MCP server for AI assistants
    Mcp,
}

#[derive(Debug, Subcommand)]
enum ExtensionCommand {
    /// Set up the extension and connect it to a browser
    Install {
        /// Browser you use to log in to the bank
        #[arg(long)]
        browser: Option<Browser>,

        #[command(flatten)]
        open: OpenArgs,
    },

    /// Delete the extension from this computer
    Remove,
}

#[derive(Debug, Args)]
struct OpenArgs {
    /// Do not open any window, only say what to do
    #[arg(long)]
    no_open: bool,
}

#[derive(Debug, Args)]
struct FormatArgs {
    /// Output format
    #[arg(long, default_value = "table")]
    format: Format,
}

#[derive(Debug, Args)]
struct TransactionsArgs {
    /// Account number, or at least its last 4 digits
    account: AccountQuery,

    /// First day, such as 2026-01-31 [default: 30 days before the last one]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    from: Option<Date>,

    /// Last day, such as 2026-01-31 [default: today]
    #[arg(long, value_name = "DATE", value_parser = parse_date)]
    to: Option<Date>,

    #[command(flatten)]
    output: FormatArgs,
}

fn parse_date(text: &str) -> Result<Date, &'static str> {
    text.parse().map_err(|_| "write the date as 2026-01-31")
}

impl Cli {
    pub async fn run(self) -> Result<()> {
        let context = Context::new()?;
        let bank = &context.bank;
        // Not locked: the MCP server writes to it from another thread.
        let mut out = io::stdout();
        match self.command {
            Command::Login(open) => context.log_in(open.no_open).await,
            Command::Accounts(args) => {
                let products = context.query(async || bank.products().await).await?;
                output::accounts(&mut out, &products.accounts, args.format)?;
                show_note(products.note());
                Ok(())
            }
            Command::Balance(args) => {
                let products = context.query(async || bank.products().await).await?;
                let balances = Balance::of(&products.accounts);
                output::balances(&mut out, &balances, args.format)?;
                show_note(products.note());
                Ok(())
            }
            Command::Transactions(args) => {
                let period = Period::new(args.from, args.to, today_in_colombia())?;
                let statement = context
                    .query(async || bank.statement(&args.account, period).await)
                    .await?;
                output::statement(&mut out, &statement, args.output.format)?;
                show_note(statement.note);
                Ok(())
            }
            Command::Status => context.show_status().await,
            Command::Logout { forget_password } => context.log_out(forget_password).await,
            Command::Extension(ExtensionCommand::Install { browser, open }) => {
                install_extension(&context.paths, browser, &open)
            }
            Command::Extension(ExtensionCommand::Remove) => context.remove_extension(),
            Command::Mcp => mcp::serve(context.store).await,
        }
    }
}

/// Prints it apart from the results, which another program could be reading.
fn show_note(note: Option<impl Display>) {
    if let Some(note) = note {
        eprintln!("{note}");
    }
}

/// What the commands work with.
struct Context {
    paths: Paths,
    store: SessionStore,
    keychain: Keychain,
    bank: Bank,
}

impl Context {
    fn new() -> Result<Self> {
        let paths = Paths::discover()?;
        let store = SessionStore::open(&paths);
        Ok(Self {
            keychain: Keychain::open(&paths),
            bank: Bank::new(store.clone()),
            paths,
            store,
        })
    }

    /// Runs `ask`. If there is no session and the customer can approve a login
    /// with their saved password, runs it again after that.
    async fn query<T>(&self, ask: impl AsyncFn() -> Result<T>) -> Result<T> {
        let result = ask().await;
        if !matches!(result, Err(Error::NoSession | Error::SessionEnded))
            || !io::stdin().is_terminal()
            || !io::stderr().is_terminal()
            || !self.can_use_password()?
        {
            return result;
        }
        self.open_session(false, &mut io::stderr()).await?;
        ask().await
    }

    fn can_use_password(&self) -> Result<bool> {
        Ok(!self.store.is_password_in_doubt() && self.keychain.has_credentials()?)
    }

    /// Returns the browser of the customer, with the extension ready.
    fn prepare_browser(&self, no_open: bool) -> Result<Browser> {
        let browser =
            extension::connected_browser(&self.paths).ok_or(Error::ExtensionNotInstalled)?;
        // `bcol` may have been updated or moved since the extension was installed.
        extension::connect(&self.paths, browser, &current_program()?)?;
        if extension::write_files(&self.paths)? {
            return Err(ask_to_reload(browser, no_open));
        }
        Ok(browser)
    }

    /// Waits until the customer is logged in on their browser.
    async fn open_session(&self, no_open: bool, out: &mut impl Write) -> Result<()> {
        let browser = self.prepare_browser(no_open)?;
        // The extension only connects again once the previous session is over.
        self.bank.disconnect().await?;
        let use_password = self.can_use_password()?;
        let session =
            login::receive_session(&self.store, browser, LOGIN_TIMEOUT, use_password, || {
                let name = browser.name();
                if !no_open && browser.open(LOGIN_URL).is_ok() {
                    writeln!(out, "Opened the bank's website in {name}.")?;
                } else {
                    writeln!(out, "Open this page in {name}:\n{LOGIN_URL}")?;
                }
                let next = if use_password {
                    "Approve with Touch ID, or with the password of your Mac, \
                     and bcol will log in for you. If it cannot, log in as usual."
                } else {
                    "Log in as usual."
                };
                writeln!(
                    out,
                    "{next}\nWaiting for up to 5 minutes. Press Ctrl+C to cancel."
                )?;
                Ok(())
            })
            .await;
        match session {
            Err(Error::ExtensionOutdated { .. }) => Err(ask_to_reload(browser, no_open)),
            session => session.map(drop),
        }
    }

    async fn log_in(&self, no_open: bool) -> Result<()> {
        // Nobody should type a password that cannot be used yet.
        self.prepare_browser(no_open)?;
        if self.store.is_password_in_doubt() {
            println!(
                "The last login with your saved password did not finish, \
                 so bcol will not use it again.\n"
            );
        }
        if !self.can_use_password()?
            && let Some(credentials) = credentials::prompt()?
        {
            self.keychain.save(&credentials)?;
            self.store.trust_password()?;
            println!("Saved. To delete them, run `bcol logout --forget-password`.\n");
        }
        self.open_session(no_open, &mut io::stdout()).await?;

        let products = self.bank.products().await?;
        println!("\nDone. Accounts found: {}.", products.accounts.len());
        if let Some(note) = products.note() {
            println!("{note}");
        }
        if let Some(first) = Balance::of(&products.accounts).first() {
            println!(
                "Try `bcol balance` or `bcol transactions {}`.",
                first.account
            );
        }
        println!(
            "Leave the bank's tab open: bcol works through it. \
             The bank ends the session after a few minutes, even while you use bcol."
        );
        Ok(())
    }

    async fn show_status(&self) -> Result<()> {
        if !self.bank.is_connected().await? {
            return Err(Error::NoSession);
        }
        println!("Your browser is connected. Leave the bank's tab open to keep it that way.");
        Ok(())
    }

    async fn log_out(&self, forget_password: bool) -> Result<()> {
        if self.bank.disconnect().await? {
            println!("Disconnected from your browser. You are still logged in there: log out too.");
        } else {
            println!("Your browser was not connected.");
        }
        if forget_password {
            self.store.trust_password()?;
            if self.keychain.delete()? {
                println!("Deleted your username and password from the keychain.");
            } else {
                println!("There was no saved password.");
            }
        }
        Ok(())
    }

    fn remove_extension(&self) -> Result<()> {
        let browser = extension::connected_browser(&self.paths);
        if !extension::remove(&self.paths)? {
            println!("The extension was not installed.");
        } else if let Some(browser) = browser {
            println!(
                "Deleted the extension. Remove it from {} too: {}",
                browser.name(),
                browser.extensions_page()
            );
        } else {
            println!("Deleted the extension.");
        }
        if self.keychain.has_credentials()? {
            println!(
                "Your password is still in the keychain. \
                 To delete it, run `bcol logout --forget-password`."
            );
        }
        Ok(())
    }
}

fn install_extension(paths: &Paths, browser: Option<Browser>, args: &OpenArgs) -> Result<()> {
    let installed = Browser::installed();
    let browser = browser
        .or_else(|| installed.first().copied())
        .ok_or(Error::NoSupportedBrowser)?;
    extension::write_files(paths)?;
    extension::connect(paths, browser, &current_program()?)?;

    let dir = paths.extension_dir();
    let copied = !args.no_open && clipboard::copy(&dir.display().to_string());
    println!(
        "The extension is in this folder{copied}:\n\
         {dir}\n\n\
         Load it in {name}. You only need to do this once:\n\
         1. Go to {page}\n\
         2. Turn on developer mode.\n\
         3. Choose \"Load unpacked\" and select the folder.{hint}\n\
         If bcol is already on that page, reload it there instead.\n\n\
         Then run `bcol login`.",
        copied = if copied {
            ", and its path is on your clipboard"
        } else {
            ""
        },
        dir = dir.display(),
        name = browser.name(),
        page = browser.extensions_page(),
        hint = if cfg!(target_os = "macos") {
            "\n   It is hidden: press Cmd+Shift+G there and paste the path."
        } else {
            ""
        },
    );
    if installed.iter().any(|&other| other != browser) {
        println!("\nTo use another browser: `bcol extension install --browser <BROWSER>`.");
    }
    if !args.no_open {
        // Only a convenience: the instructions already say what to open. The
        // browser goes last to stay in front.
        let _ = browser::reveal(&dir);
        let _ = browser.open(browser.extensions_page());
    }
    Ok(())
}

/// Takes the customer to the page where they can reload the extension.
fn ask_to_reload(browser: Browser, no_open: bool) -> Error {
    let page = browser.extensions_page();
    if !no_open {
        // Only a convenience: the error already says where to go.
        let _ = browser.open(page);
    }
    Error::ExtensionOutdated { page }
}

fn current_program() -> Result<PathBuf> {
    env::current_exe().map_err(|source| Error::File {
        path: "bcol".into(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn command_definitions_are_valid() {
        Cli::command().debug_assert();
    }
}
