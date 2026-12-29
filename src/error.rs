//! Crate-wide error type.
//!
//! Messages are written for the person using the CLI. They must never contain
//! tokens, cookies or raw responses from the bank.

use std::{io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("there is no active session; run `bcol login`")]
    NoSession,

    #[error("the session ended; run `bcol login` to start a new one")]
    SessionEnded,

    #[error(
        "no session arrived; check that the extension is on \
         and that you can see your accounts on the bank's website"
    )]
    LoginTimedOut,

    #[error("login cancelled")]
    LoginCancelled,

    #[error("could not use the keychain: {0}")]
    Keychain(String),

    #[error("no browser is connected yet; run `bcol extension install`")]
    ExtensionNotInstalled,

    #[error("the extension in your browser is out of date; reload it in {page} and try again")]
    ExtensionOutdated { page: &'static str },

    #[error("could not find Chrome, Edge, Brave or Chromium; choose one with `--browser`")]
    NoSupportedBrowser,

    #[error("the browser could not query the bank ({0})")]
    Unreachable(String),

    #[error("the bank rejected the request (HTTP {status}): {message}")]
    Rejected { status: u16, message: String },

    #[error(
        "the bank's response is not JSON (HTTP {status}); \
         it may be blocking the request, or its website may have changed"
    )]
    NotJson { status: u16 },

    /// Carries the location of the mismatch only: serde's own message can
    /// quote the offending value, which may be an account number.
    #[error("the format of the bank's response changed at `{path}`")]
    UnexpectedFormat { path: String },

    #[error(
        "no savings or checking account ends in `{query}`, and bcol cannot list the \
         transactions of cards and funds yet; check `bcol accounts`"
    )]
    AccountNotFound { query: String },

    #[error("several accounts end in `{query}`; type more digits")]
    AmbiguousAccount { query: String },

    #[error("type at least the last 4 digits of the account")]
    AccountTooShort,

    #[error("the first day ({from}) is after the last one ({to})")]
    InvalidPeriod {
        from: jiff::civil::Date,
        to: jiff::civil::Date,
    },

    #[error("there are too many transactions in that period; use a shorter one")]
    TooManyTransactions,

    #[error("could not use `{}`", path.display())]
    File { path: PathBuf, source: io::Error },

    #[cfg(windows)]
    #[error("could not write to the Windows registry: {0}")]
    Registry(String),

    #[error("could not find the user's home folder")]
    NoHomeDirectory,

    #[error("could not write the output")]
    Output(#[from] io::Error),

    #[error("the MCP server failed: {0}")]
    Mcp(String),
}

impl Error {
    /// Exit code of the process: 2 for wrong usage, as clap does, and 3 when
    /// logging in again solves it, so scripts can tell that case apart.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NoSession | Self::SessionEnded => 3,
            Self::AccountTooShort | Self::InvalidPeriod { .. } => 2,
            _ => 1,
        }
    }
}
