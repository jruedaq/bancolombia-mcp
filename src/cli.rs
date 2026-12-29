//! The commands of `bcol`. People read this output, so it is in Spanish.

use std::{env, io, path::PathBuf, time::Duration};

use clap::{Args, Parser, Subcommand};
use jiff::{Timestamp, civil::Date};

use crate::{
    bank::Bank,
    browser::{self, Browser},
    client::{LOGIN_URL, today_in_colombia},
    error::{Error, Result},
    extension, login, mcp,
    model::{AccountQuery, Balance, Period},
    output::{self, Format},
    paths::Paths,
    session::SessionStore,
};

const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Consulta tus cuentas de Bancolombia. Proyecto no oficial y de solo lectura.
#[derive(Debug, Parser)]
#[command(name = "bcol", version, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

// The hidden aliases are the English names of each command and option.
#[derive(Debug, Subcommand)]
enum Command {
    /// Inicia sesión con tu navegador
    #[command(name = "ingresar", alias = "login")]
    Login(OpenArgs),

    /// Lista tus productos con su número completo y saldo
    #[command(name = "cuentas", alias = "accounts")]
    Accounts(FormatArgs),

    /// Muestra los saldos sin revelar los números de cuenta
    #[command(name = "saldo", alias = "balance")]
    Balance(FormatArgs),

    /// Lista los movimientos de una cuenta
    #[command(name = "movimientos", alias = "transactions")]
    Transactions(TransactionsArgs),

    /// Muestra si hay una sesión guardada
    #[command(name = "sesion", aliases = ["sesión", "status"])]
    Status,

    /// Borra la sesión guardada en este equipo
    #[command(name = "salir", alias = "logout")]
    Logout,

    /// Conecta tu navegador con bcol
    #[command(name = "extension", alias = "extensión", subcommand)]
    Extension(ExtensionCommand),

    /// Inicia el servidor MCP para asistentes de IA
    Mcp,
}

#[derive(Debug, Subcommand)]
enum ExtensionCommand {
    /// Prepara la extensión y la conecta con un navegador
    #[command(name = "instalar", alias = "install")]
    Install {
        /// Navegador que usas para entrar al banco
        #[arg(long = "navegador", alias = "browser", value_name = "NAVEGADOR")]
        browser: Option<Browser>,

        #[command(flatten)]
        open: OpenArgs,
    },

    /// Borra la extensión de este equipo
    #[command(name = "quitar", alias = "remove")]
    Remove,
}

#[derive(Debug, Args)]
struct OpenArgs {
    /// No abre ventanas: solo indica qué hacer
    #[arg(long = "sin-abrir", alias = "no-open")]
    no_open: bool,
}

#[derive(Debug, Args)]
struct FormatArgs {
    /// Formato de salida
    #[arg(
        long = "formato",
        alias = "format",
        value_name = "FORMATO",
        default_value = "tabla"
    )]
    format: Format,
}

#[derive(Debug, Args)]
struct TransactionsArgs {
    /// Número de la cuenta, o al menos sus últimos 4 dígitos
    #[arg(value_name = "CUENTA")]
    account: AccountQuery,

    /// Primer día, como 2026-01-31 [por defecto: 30 días antes del último]
    #[arg(long = "desde", alias = "from", value_name = "FECHA", value_parser = parse_date)]
    from: Option<Date>,

    /// Último día, como 2026-01-31 [por defecto: hoy]
    #[arg(long = "hasta", alias = "to", value_name = "FECHA", value_parser = parse_date)]
    to: Option<Date>,

    #[command(flatten)]
    output: FormatArgs,
}

fn parse_date(text: &str) -> Result<Date, &'static str> {
    text.parse().map_err(|_| "escribe la fecha como 2026-01-31")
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
                let accounts = Bank::new(store).accounts().await?;
                output::accounts(&mut out, &accounts, args.format)
            }
            Command::Balance(args) => {
                let accounts = Bank::new(store).accounts().await?;
                output::balances(&mut out, &Balance::of(&accounts), args.format)
            }
            Command::Transactions(args) => {
                let period = Period::new(args.from, args.to, today_in_colombia())?;
                let statement = Bank::new(store).statement(&args.account, period).await?;
                output::statement(&mut out, &statement, args.output.format)
            }
            Command::Status => show_status(&store),
            Command::Logout => log_out(&store),
            Command::Extension(ExtensionCommand::Install { browser, open }) => {
                install_extension(&paths, browser, &open)
            }
            Command::Extension(ExtensionCommand::Remove) => remove_extension(&paths),
            Command::Mcp => mcp::serve(store).await,
        }
    }
}

async fn log_in(paths: &Paths, store: SessionStore, args: &OpenArgs) -> Result<()> {
    let browser = extension::connected_browser(paths).ok_or(Error::ExtensionNotInstalled)?;
    // `bcol` may have been updated or moved since the extension was installed.
    extension::connect(paths, browser, &current_program()?)?;
    if extension::write_files(paths)? {
        println!(
            "Actualicé la extensión. Recárgala en {} antes de entrar.\n",
            browser.extensions_page()
        );
    }

    login::receive_session(&store, LOGIN_TIMEOUT, || {
        let name = browser.name();
        if !args.no_open && browser.open(LOGIN_URL).is_ok() {
            println!("Abrí la página del banco en {name}. Inicia sesión como siempre.");
        } else {
            println!("Abre esta página en {name} e inicia sesión como siempre:\n{LOGIN_URL}");
        }
        println!("Espero hasta 5 minutos. Para cancelar, presiona Ctrl+C.");
        Ok(())
    })
    .await?;

    let accounts = Bank::new(store).accounts().await?;
    println!(
        "\nListo, ya puedes consultar tus productos ({}).",
        accounts.len()
    );
    if let Some(first) = Balance::of(&accounts).first() {
        println!(
            "Prueba con `bcol saldo` o `bcol movimientos {}`.",
            first.account
        );
    }
    println!("El banco cierra la sesión tras unos minutos sin uso.");
    Ok(())
}

fn show_status(store: &SessionStore) -> Result<()> {
    let session = store.load()?.ok_or(Error::NoSession)?;
    let now = Timestamp::now();
    let Some(left) = session.time_left(now) else {
        return Err(Error::SessionIdle {
            minutes: session.idle_time(now).as_mins(),
        });
    };
    println!(
        "Hay una sesión guardada. Vence en menos de {} min si no la usas.",
        left.as_mins() + 1
    );
    Ok(())
}

fn log_out(store: &SessionStore) -> Result<()> {
    if store.clear()? {
        println!("Borré la sesión de este equipo. En el navegador sigue abierta: ciérrala allá.");
    } else {
        println!("No había una sesión guardada.");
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
    println!(
        "La extensión quedó en esta carpeta:\n\
         {dir}\n\n\
         Cárgala en {name}. Solo hace falta la primera vez:\n\
         1. Abre {page}\n\
         2. Activa el modo para desarrolladores.\n\
         3. Elige «Cargar extensión sin empaquetar» y selecciona la carpeta.\n   \
            Puede aparecer como «Cargar descomprimida» o «Load unpacked».{hint}\n\n\
         Después ejecuta `bcol ingresar`.",
        dir = dir.display(),
        name = browser.name(),
        page = browser.extensions_page(),
        hint = if cfg!(target_os = "macos") {
            "\n   Si no ves la carpeta, presiona Cmd+Mayús+G y pega la ruta."
        } else {
            ""
        },
    );
    if installed.iter().any(|&other| other != browser) {
        println!("\nPara usar otro navegador: `bcol extension instalar --navegador <NAVEGADOR>`.");
    }
    if !args.no_open {
        // Only a convenience: the instructions already include the path.
        let _ = browser::reveal(&dir);
    }
    Ok(())
}

fn remove_extension(paths: &Paths) -> Result<()> {
    let browser = extension::connected_browser(paths);
    if !extension::remove(paths)? {
        println!("La extensión no estaba instalada.");
    } else if let Some(browser) = browser {
        println!(
            "Borré la extensión. Quítala también de {}: {}",
            browser.name(),
            browser.extensions_page()
        );
    } else {
        println!("Borré la extensión.");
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
