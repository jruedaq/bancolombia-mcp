//! How commands reach the browser where the customer is logged in.
//!
//! The bank's own session never leaves the browser. This module only stores
//! what a command needs to find the process that the extension started, in a
//! file that no other user can read.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use jiff::Timestamp;
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    error::{Error, Result},
    paths::Paths,
};

const SESSION_FILE: &str = "session.json";
const LOGIN_REQUEST_FILE: &str = "login-request";
const OUTDATED_EXTENSION_FILE: &str = "outdated-extension";
const PASSWORD_REQUEST_FILE: &str = "password-request";
const PASSWORD_IN_DOUBT_FILE: &str = "password-in-doubt";
const FORMAT_VERSION: u32 = 2;

/// The way to the extension while the customer is logged in.
///
/// `Debug` never shows its secrets.
#[derive(Debug, Clone)]
pub struct Session {
    opened_at: Timestamp,
    port: u16,
    greeting: SecretString,
    password: SecretString,
}

impl Session {
    /// Describes a process that serves commands on a local `port`.
    pub fn new(port: u16) -> Self {
        let secret = || Uuid::new_v4().to_string().into();
        Self {
            opened_at: Timestamp::now(),
            port,
            greeting: secret(),
            password: secret(),
        }
    }

    pub fn opened_at(&self) -> Timestamp {
        self.opened_at
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// What the process says first. Another program could be using the port by
    /// now, but it would not know this.
    pub fn greeting(&self) -> &str {
        self.greeting.expose_secret()
    }

    /// What a command says to be served, which other users do not know.
    pub fn password(&self) -> &str {
        self.password.expose_secret()
    }
}

/// Plain-text form of [`Session`]. Kept private so that secrets are only
/// exposed while reading or writing the file.
#[derive(Serialize, Deserialize)]
struct StoredSession {
    version: u32,
    opened_at: Timestamp,
    port: u16,
    greeting: String,
    password: String,
}

impl From<&Session> for StoredSession {
    fn from(session: &Session) -> Self {
        Self {
            version: FORMAT_VERSION,
            opened_at: session.opened_at,
            port: session.port,
            greeting: session.greeting().to_owned(),
            password: session.password().to_owned(),
        }
    }
}

impl From<StoredSession> for Session {
    fn from(stored: StoredSession) -> Self {
        Self {
            opened_at: stored.opened_at,
            port: stored.port,
            greeting: stored.greeting.into(),
            password: stored.password.into(),
        }
    }
}

/// Reads and writes the session file, which only its owner can access.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    pub fn open(paths: &Paths) -> Self {
        Self::at(paths.state_dir())
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn session_path(&self) -> PathBuf {
        self.dir.join(SESSION_FILE)
    }

    /// Returns the stored session, if any. A file this version cannot read is
    /// removed: sessions last minutes, so logging in again is the only repair.
    pub fn load(&self) -> Result<Option<Session>> {
        let path = self.session_path();
        let Some(contents) = read_if_exists(&path)? else {
            return Ok(None);
        };
        match serde_json::from_slice::<StoredSession>(&contents) {
            Ok(stored) if stored.version == FORMAT_VERSION => Ok(Some(stored.into())),
            _ => {
                tracing::debug!("discarding a session file from another version");
                remove_if_exists(&path)?;
                Ok(None)
            }
        }
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        let contents =
            serde_json::to_vec(&StoredSession::from(session)).expect("a session always serializes");
        self.write(&self.session_path(), &contents)
    }

    /// Deletes `session` unless another one replaced it, for example because
    /// the customer logged in again.
    pub fn forget(&self, session: &Session) -> Result<()> {
        let stored = self.load()?;
        if stored.is_some_and(|stored| stored.password() == session.password()) {
            remove_if_exists(&self.session_path())?;
        }
        Ok(())
    }

    /// Accepts the browser until the returned guard is dropped or `timeout`
    /// passes, whichever comes first. If it goes `with_password`, the browser can
    /// also have the saved one, once.
    pub fn expect_login(&self, timeout: Duration, with_password: bool) -> Result<LoginRequest> {
        remove_if_exists(&self.dir.join(OUTDATED_EXTENSION_FILE))?;
        let password_path = self.dir.join(PASSWORD_REQUEST_FILE);
        if with_password {
            self.write(&password_path, b"")?;
        } else {
            remove_if_exists(&password_path)?;
        }
        let deadline = Timestamp::now()
            .saturating_add(timeout)
            .expect("the timeout is a plain duration");
        let path = self.dir.join(LOGIN_REQUEST_FILE);
        self.write(&path, deadline.to_string().as_bytes())?;
        Ok(LoginRequest {
            paths: [path, password_path],
        })
    }

    /// Whether the caller can have the saved password. Only one can per login.
    pub fn claim_password(&self) -> Result<bool> {
        remove_if_exists(&self.dir.join(PASSWORD_REQUEST_FILE))
    }

    /// Remembers that the saved password is in use, before knowing whether it
    /// works. The bank locks its customers out after some failures, so nobody
    /// should try it again until a login succeeds.
    pub fn doubt_password(&self) -> Result<()> {
        self.write(&self.dir.join(PASSWORD_IN_DOUBT_FILE), b"")
    }

    pub fn is_password_in_doubt(&self) -> bool {
        self.dir.join(PASSWORD_IN_DOUBT_FILE).exists()
    }

    pub fn trust_password(&self) -> Result<()> {
        remove_if_exists(&self.dir.join(PASSWORD_IN_DOUBT_FILE)).map(drop)
    }

    /// Whether someone is waiting for a login right now. The deadline covers
    /// the case of a process that was killed before it could clean up.
    pub fn is_expecting_login(&self) -> Result<bool> {
        let contents = read_if_exists(&self.dir.join(LOGIN_REQUEST_FILE))?;
        Ok(contents
            .and_then(|contents| String::from_utf8(contents).ok())
            .and_then(|deadline| deadline.parse::<Timestamp>().ok())
            .is_some_and(|deadline| Timestamp::now() < deadline))
    }

    /// Lets whoever waits for a login know that this extension cannot
    /// complete it.
    pub fn report_outdated_extension(&self) -> Result<()> {
        self.write(&self.dir.join(OUTDATED_EXTENSION_FILE), b"")
    }

    pub fn has_outdated_extension(&self) -> bool {
        self.dir.join(OUTDATED_EXTENSION_FILE).exists()
    }

    /// Writes atomically, so a crash never leaves a half-written file and the
    /// contents are never readable by other users.
    fn write(&self, path: &Path, contents: &[u8]) -> Result<()> {
        let result = create_private_dir(&self.dir).and_then(|()| {
            // `NamedTempFile` creates its file with mode 0600 on Unix.
            let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
            file.write_all(contents)?;
            file.as_file().sync_all()?;
            file.persist(path)?;
            Ok(())
        });
        result.map_err(|source| file_error(path, source))
    }
}

/// Keeps `bcol` ready for a login. See [`SessionStore::expect_login`].
#[derive(Debug)]
#[must_use = "the browser is rejected once this is dropped"]
pub struct LoginRequest {
    paths: [PathBuf; 2],
}

impl Drop for LoginRequest {
    fn drop(&mut self) {
        for path in &self.paths {
            if let Err(error) = remove_if_exists(path) {
                tracing::warn!(%error, "could not close the login request");
            }
        }
    }
}

fn read_if_exists(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(file_error(path, source)),
    }
}

/// Reports whether it existed.
fn remove_if_exists(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(file_error(path, source)),
    }
}

fn file_error(path: &Path, source: io::Error) -> Error {
    Error::File {
        path: path.to_owned(),
        source,
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, SessionStore) {
        let root = tempfile::tempdir().unwrap();
        let store = SessionStore::at(root.path().join("nested").join("bcol"));
        (root, store)
    }

    #[test]
    fn round_trips_through_disk() {
        let (_root, store) = store();
        assert!(store.load().unwrap().is_none());
        let session = Session::new(4321);
        store.save(&session).unwrap();

        let loaded = store.load().unwrap().expect("a session was saved");

        assert_eq!(loaded.opened_at(), session.opened_at());
        assert_eq!(loaded.port(), 4321);
        assert_eq!(loaded.greeting(), session.greeting());
        assert_eq!(loaded.password(), session.password());
        assert_ne!(loaded.greeting(), loaded.password());
    }

    #[test]
    fn discards_files_it_cannot_read() {
        // Version 1 stored the bank's own session, which must not stay there.
        for contents in ["not json", r#"{"version": 1, "cookies": "fake"}"#] {
            let (_root, store) = store();
            store.save(&Session::new(1)).unwrap();
            fs::write(store.session_path(), contents).unwrap();

            assert!(store.load().unwrap().is_none(), "{contents}");
            assert!(!store.session_path().exists(), "{contents}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_access_the_session() {
        use std::os::unix::fs::PermissionsExt as _;

        let (_root, store) = store();
        store.save(&Session::new(1)).unwrap();
        // Overwriting must not widen the permissions either.
        store.save(&Session::new(2)).unwrap();

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store.session_path()), 0o600);
        assert_eq!(mode(&store.dir), 0o700);
    }

    #[test]
    fn debug_output_hides_secrets() {
        let session = Session::new(1);

        let output = format!("{session:?}");

        assert!(!output.contains(session.greeting()), "{output}");
        assert!(!output.contains(session.password()), "{output}");
    }

    #[test]
    fn an_old_session_never_deletes_a_newer_one() {
        let (_root, store) = store();
        let (old, newer) = (Session::new(1), Session::new(1));
        store.save(&newer).unwrap();

        store.forget(&old).unwrap();
        assert!(store.load().unwrap().is_some());

        store.forget(&newer).unwrap();
        assert!(store.load().unwrap().is_none());
        store.forget(&newer).unwrap();
    }

    #[test]
    fn a_login_is_expected_only_while_the_request_is_alive() {
        let (_root, store) = store();
        assert!(!store.is_expecting_login().unwrap());

        let request = store.expect_login(Duration::from_secs(60), false).unwrap();
        assert!(store.is_expecting_login().unwrap());
        drop(request);
        assert!(!store.is_expecting_login().unwrap());

        let _expired = store.expect_login(Duration::ZERO, false).unwrap();
        assert!(!store.is_expecting_login().unwrap());
    }

    #[test]
    fn the_password_is_offered_once_and_only_during_a_login() {
        let (_root, store) = store();
        let login = |with_password| store.expect_login(Duration::from_secs(60), with_password);
        assert!(!store.claim_password().unwrap());

        let request = login(true).unwrap();
        assert!(store.claim_password().unwrap());
        assert!(!store.claim_password().unwrap());
        drop(request);

        drop(login(true).unwrap());
        assert!(!store.claim_password().unwrap());

        // As if `bcol` had been killed.
        std::mem::forget(login(true).unwrap());
        let _request = login(false).unwrap();
        assert!(!store.claim_password().unwrap());
    }

    #[test]
    fn each_login_starts_without_old_reports() {
        let (_root, store) = store();
        store.report_outdated_extension().unwrap();
        assert!(store.has_outdated_extension());

        let _request = store.expect_login(Duration::from_secs(60), false).unwrap();

        assert!(!store.has_outdated_extension());
    }
}
