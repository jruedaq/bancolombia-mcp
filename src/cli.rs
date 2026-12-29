//! The commands of `bcol`.

use std::{env, fmt::Display, io, path::PathBuf, time::Duration};

use clap::{Args, Parser, Subcommand};
use jiff::civil::Date;

use crate::{
    bank::Bank,
    browser::{self, Browser},
    client::{LOGIN_URL, today_in_colombia},
    clipboard,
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
    Logout,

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
        let paths = Paths::discover()?;
        let store = SessionStore::open(&paths);
        // Not locked: the MCP server writes to it from another thread.
        let mut out = io::stdout();
        match self.command {
            Command::Login(args) => log_in(&paths, store, &args).await,
            Command::Accounts(args) => {
                let products = Bank::new(store).products().await?;
                output::accounts(&mut out, &products.accounts, args.format)?;
                show_note(products.note());
                Ok(())
            }
            Command::Balance(args) => {
                let products = Bank::new(store).products().await?;
                let balances = Balance::of(&products.accounts);
                output::balances(&mut out, &balances, args.format)?;
                show_note(products.note());
                Ok(())
            }
            Command::Transactions(args) => {
                let period = Period::new(args.from, args.to, today_in_colombia())?;
                let statement = Bank::new(store).statement(&args.account, period).await?;
                output::statement(&mut out, &statement, args.output.format)?;
                show_note(statement.note);
                Ok(())
            }
            Command::Status => show_status(&Bank::new(store)).await,
            Command::Logout => log_out(&Bank::new(store)).await,
            Command::Extension(ExtensionCommand::Install { browser, open }) => {
                install_extension(&paths, browser, &open)
            }
            Command::Extension(ExtensionCommand::Remove) => remove_extension(&paths),
            Command::Mcp => mcp::serve(store).await,
        }
    }
}

/// Prints it apart from the results, which another program could be reading.
fn show_note(note: Option<impl Display>) {
    if let Some(note) = note {
        eprintln!("{note}");
    }
}

async fn log_in(paths: &Paths, store: SessionStore, args: &OpenArgs) -> Result<()> {
    let browser = extension::connected_browser(paths).ok_or(Error::ExtensionNotInstalled)?;
    let bank = Bank::new(store.clone());
    // `bcol` may have been updated or moved since the extension was installed.
    extension::connect(paths, browser, &current_program()?)?;
    let session = if extension::write_files(paths)? {
        let page = browser.extensions_page();
        Err(Error::ExtensionOutdated { page })
    } else {
        // The extension only connects again once the previous session is over.
        bank.disconnect().await?;
        login::receive_session(&store, browser, LOGIN_TIMEOUT, || {
            let name = browser.name();
            if !args.no_open && browser.open(LOGIN_URL).is_ok() {
                println!("Opened the bank's website in {name}. Log in as usual.");
            } else {
                println!("Open this page in {name} and log in as usual:\n{LOGIN_URL}");
            }
            println!("Waiting for up to 5 minutes. Press Ctrl+C to cancel.");
            Ok(())
        })
        .await
    };
    if let Err(Error::ExtensionOutdated { page }) = &session
        && !args.no_open
    {
        // Only a convenience: the error already says where to go.
        let _ = browser.open(page);
    }
    session?;

    let products = bank.products().await?;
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

async fn show_status(bank: &Bank) -> Result<()> {
    if !bank.is_connected().await? {
        return Err(Error::NoSession);
    }
    println!("Your browser is connected. Leave the bank's tab open to keep it that way.");
    Ok(())
}

async fn log_out(bank: &Bank) -> Result<()> {
    if bank.disconnect().await? {
        println!("Disconnected from your browser. You are still logged in there: log out too.");
    } else {
        println!("Your browser was not connected.");
    }
    Ok(())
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

fn remove_extension(paths: &Paths) -> Result<()> {
    let browser = extension::connected_browser(paths);
    if !extension::remove(paths)? {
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
    Ok(())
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
