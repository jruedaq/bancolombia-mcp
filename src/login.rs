//! Waits for the customer to log in on their own browser.
//!
//! They type their password in the bank's page, or approve that the extension
//! writes the saved one there. Once the login is complete, the extension connects
//! through [`native_host`](crate::native_host).

use std::time::Duration;

use jiff::Timestamp;
use tokio::time;

use crate::{
    browser::Browser,
    error::{Error, Result},
    session::{Session, SessionStore},
};

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Accepts a session from `browser` during `timeout`, and lets it have the saved
/// password if it goes `with_password`.
///
/// `open` runs once `bcol` is ready to receive it, and should take the customer
/// to the login page.
pub async fn receive_session(
    store: &SessionStore,
    browser: Browser,
    timeout: Duration,
    with_password: bool,
    open: impl FnOnce() -> Result<()>,
) -> Result<Session> {
    let started = Timestamp::now();
    let _request = store.expect_login(timeout, with_password)?;
    open()?;
    tokio::select! {
        session = poll(store, browser, started) => session,
        () = time::sleep(timeout) => Err(Error::LoginTimedOut),
        _ = tokio::signal::ctrl_c() => Err(Error::LoginCancelled),
    }
}

async fn poll(store: &SessionStore, browser: Browser, since: Timestamp) -> Result<Session> {
    loop {
        // A session from a previous login does not count.
        if let Some(session) = store.load()?.filter(|s| s.opened_at() >= since) {
            return Ok(session);
        }
        if store.has_outdated_extension() {
            let page = browser.extensions_page();
            return Err(Error::ExtensionOutdated { page });
        }
        time::sleep(POLL_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREVIOUS: u16 = 1;
    const NEW: u16 = 2;

    fn store() -> (tempfile::TempDir, SessionStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        store.save(&Session::new(PREVIOUS)).unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn returns_the_session_that_arrives_after_opening_the_page() {
        let (_dir, store) = store();

        let received =
            receive_session(&store, Browser::Edge, Duration::from_secs(5), false, || {
                assert!(store.is_expecting_login()?);
                store.save(&Session::new(NEW))
            })
            .await
            .unwrap();

        assert_eq!(received.port(), NEW);
        assert!(!store.is_expecting_login().unwrap());
    }

    #[tokio::test]
    async fn gives_up_and_keeps_the_previous_session() {
        let (_dir, store) = store();

        let timeout = Duration::from_millis(300);
        let result = receive_session(&store, Browser::Edge, timeout, false, || Ok(())).await;

        assert!(matches!(result, Err(Error::LoginTimedOut)));
        assert!(!store.is_expecting_login().unwrap());
        assert_eq!(store.load().unwrap().unwrap().port(), PREVIOUS);
    }

    #[tokio::test]
    async fn does_not_wait_for_an_outdated_extension() {
        let (_dir, store) = store();

        let result = receive_session(&store, Browser::Edge, Duration::from_secs(5), false, || {
            store.report_outdated_extension()
        })
        .await;

        assert!(matches!(result, Err(Error::ExtensionOutdated { .. })));
    }
}
