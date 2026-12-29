//! The `bcol` command.

use std::{
    env,
    error::Error as _,
    io::{self, ErrorKind},
    process::ExitCode,
};

use bancolombia_mcp::{cli::Cli, error::Error, native_host, paths::Paths, session::SessionStore};
use clap::Parser as _;
use tracing_subscriber::{
    filter::{LevelFilter, Targets},
    fmt,
    prelude::*,
};

fn main() -> ExitCode {
    start_logging();
    if let Some(caller) = native_host::caller(env::args_os()) {
        return answer_browser(&caller);
    }
    let cli = Cli::parse();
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

fn report(error: &Error) {
    eprintln!("error: {error}");
    let mut source = error.source();
    while let Some(cause) = source {
        eprintln!("  caused by: {cause}");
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
