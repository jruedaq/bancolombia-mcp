//! Crate-wide error type.
//!
//! Messages are written for the person using the CLI, so they are in Spanish.
//! They must never contain tokens, cookies or raw responses from the bank.

use std::{io, path::PathBuf};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("no hay una sesión activa; ejecuta `bcol ingresar`")]
    NoSession,

    #[error("la sesión venció; ejecuta `bcol ingresar` para entrar de nuevo")]
    SessionExpired,

    #[error("la sesión lleva {minutes} min sin uso y ya debió vencer; ejecuta `bcol ingresar`")]
    SessionIdle { minutes: i64 },

    #[error(
        "no llegó ninguna sesión; revisa que la extensión esté activa \
         y que alcances a ver tus productos en la página del banco"
    )]
    LoginTimedOut,

    #[error("ingreso cancelado")]
    LoginCancelled,

    #[error("falta conectar el navegador; ejecuta `bcol extension instalar`")]
    ExtensionNotInstalled,

    #[error("no encontré Chrome, Edge, Brave ni Chromium; elige uno con `--navegador`")]
    NoSupportedBrowser,

    #[error("no se pudo consultar al banco")]
    Network(#[source] reqwest::Error),

    #[error("el banco rechazó la consulta (HTTP {status}): {message}")]
    Rejected { status: u16, message: String },

    #[error(
        "el banco respondió algo que no es JSON (HTTP {status}); \
         puede ser un bloqueo o un cambio en su página"
    )]
    NotJson { status: u16 },

    /// Carries the location of the mismatch only: serde's own message can
    /// quote the offending value, which may be an account number.
    #[error("la respuesta del banco cambió de formato en `{path}`")]
    UnexpectedFormat { path: String },

    #[error("la sesión guardada tiene un dato que no se puede enviar (`{name}`)")]
    InvalidHeader { name: String },

    #[error("no encontré una cuenta terminada en `{query}`; revisa `bcol cuentas`")]
    AccountNotFound { query: String },

    #[error("hay varias cuentas terminadas en `{query}`; escribe más dígitos")]
    AmbiguousAccount { query: String },

    #[error("escribe al menos los últimos 4 dígitos de la cuenta")]
    AccountTooShort,

    #[error("la fecha inicial ({from}) es posterior a la final ({to})")]
    InvalidPeriod {
        from: jiff::civil::Date,
        to: jiff::civil::Date,
    },

    #[error("hay demasiados movimientos en ese periodo; usa un rango de fechas más corto")]
    TooManyTransactions,

    #[error("no se pudo usar `{}`", path.display())]
    File { path: PathBuf, source: io::Error },

    #[cfg(windows)]
    #[error("no se pudo escribir en el registro de Windows: {0}")]
    Registry(String),

    #[error("no se pudo ubicar la carpeta personal del usuario")]
    NoHomeDirectory,

    #[error("no se pudo escribir la salida")]
    Output(#[from] io::Error),

    #[error("falló el servidor MCP: {0}")]
    Mcp(String),
}

impl Error {
    /// Exit code of the process: 2 for wrong usage, as clap does, and 3 when
    /// logging in again solves it, so scripts can tell that case apart.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::NoSession | Self::SessionExpired | Self::SessionIdle { .. } => 3,
            Self::AccountTooShort | Self::InvalidPeriod { .. } => 2,
            _ => 1,
        }
    }
}
