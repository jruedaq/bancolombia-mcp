//! The `bcol` command.

use std::{
    env,
    error::Error as _,
    io::{self, ErrorKind},
    process::ExitCode,
};

use bancolombia_mcp::{
    cli::Cli, error::Error, native_host, paths::Paths, session::SessionStore, usage,
};
use clap::Parser as _;
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt,
    prelude::*,
};

const USAGE_ERROR: u8 = 2;

fn main() -> ExitCode {
    start_logging();
    if let Some(caller) = native_host::caller(env::args_os()) {
        return answer_browser(&caller);
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return stop_before_running(&error),
    };
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Error::Output)
        .and_then(|runtime| runtime.block_on(cli.run()));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        // The reader left early, as `head` does.
        Err(Error::Output(error)) if error.kind() == ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            report(&error);
            ExitCode::from(error.exit_code())
        }
    }
}

fn answer_browser(caller: &str) -> ExitCode {
    let store = Paths::discover().map(|paths| SessionStore::open(&paths));
    match native_host::run(caller, &mut io::stdin(), &mut io::stdout(), &store) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::warn!(%error, "could not answer the browser");
            ExitCode::FAILURE
        }
    }
}

fn stop_before_running(error: &clap::Error) -> ExitCode {
    match usage::requested_text(error) {
        Some(text) if error.use_stderr() => {
            eprint!("{text}");
            ExitCode::from(USAGE_ERROR)
        }
        Some(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("Error: {}.", usage::explain(error));
            eprintln!("Agrega `--help` para ver cómo se usa.");
            ExitCode::from(USAGE_ERROR)
        }
    }
}

fn report(error: &Error) {
    eprintln!("Error: {error}.");
    let mut source = error.source();
    while let Some(cause) = source {
        eprintln!("  Causa: {cause}");
        source = cause.source();
    }
}

/// Logs go to stderr, because stdout carries results and the MCP protocol.
///
/// `BCOL_LOG` sets the level for this crate only: others could log requests
/// in full.
fn start_logging() {
    let level = env::var("BCOL_LOG")
        .ok()
        .and_then(|level| level.parse().ok())
        .unwrap_or(LevelFilter::WARN);
    tracing_subscriber::registry()
        .with(Targets::new().with_target("bancolombia_mcp", level))
        .with(fmt::layer().with_writer(io::stderr).without_time())
        .init();
}
