//! Waits for the customer to log in on their own browser.
//!
//! Credentials are only ever typed into the bank's page. Once the login is
//! complete, the extension delivers the session through
//! [`native_host`](crate::native_host).

use std::time::Duration;

use jiff::Timestamp;
use tokio::time;

use crate::{
    error::{Error, Result},
    session::{Session, SessionStore},
};

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Accepts a session from the browser during `timeout`.
///
/// `open` runs once `bcol` is ready to receive it, and should take the customer
/// to the login page.
pub async fn receive_session(
    store: &SessionStore,
    timeout: Duration,
    open: impl FnOnce() -> Result<()>,
) -> Result<Session> {
    let started = Timestamp::now();
    let _request = store.expect_login(timeout)?;
    open()?;
    tokio::select! {
        session = poll(store, started) => session,
        () = time::sleep(timeout) => Err(Error::LoginTimedOut),
        _ = tokio::signal::ctrl_c() => Err(Error::LoginCancelled),
    }
}

async fn poll(store: &SessionStore, since: Timestamp) -> Result<Session> {
    loop {
        // A session from a previous login does not count.
        if let Some(session) = store.load()?.filter(|s| s.captured_at() >= since) {
            return Ok(session);
        }
        time::sleep(POLL_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret as _;

    use super::*;

    fn session(cookies: &str) -> Session {
        Session::new([], cookies.to_owned())
    }

    #[tokio::test]
    async fn returns_the_session_that_arrives_after_opening_the_page() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        store.save(&session("previous")).unwrap();

        let received = receive_session(&store, Duration::from_secs(5), || {
            assert!(store.is_expecting_login()?);
            store.save(&session("new"))
        })
        .await
        .unwrap();

        assert_eq!(received.cookies().expose_secret(), "new");
        assert!(!store.is_expecting_login().unwrap());
    }

    #[tokio::test]
    async fn gives_up_and_keeps_the_previous_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        store.save(&session("previous")).unwrap();

        let result = receive_session(&store, Duration::from_millis(300), || Ok(())).await;

        assert!(matches!(result, Err(Error::LoginTimedOut)));
        assert!(!store.is_expecting_login().unwrap());
        let kept = store.load().unwrap().unwrap();
        assert_eq!(kept.cookies().expose_secret(), "previous");
    }
}
