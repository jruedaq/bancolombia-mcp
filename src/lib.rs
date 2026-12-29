//! Unofficial access to Bancolombia's personal online banking.
//!
//! This library backs the `bcol` command. Its API follows the needs of that
//! command and may change in any release.

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod approval;
pub mod bank;
pub mod browser;
pub mod cli;
pub mod client;
pub mod clipboard;
pub mod credentials;
pub mod error;
pub mod extension;
pub mod login;
pub mod mcp;
pub mod model;
pub mod native_host;
pub mod output;
pub mod paths;
pub mod session;
#[cfg(test)]
mod testing;
