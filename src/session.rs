//! The banking session and its on-disk storage.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use jiff::{SignedDuration, Timestamp};
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize};

use crate::{
    error::{Error, Result},
    paths::Paths,
};

/// How long the bank keeps an idle session alive.
///
/// This is an estimate used for display only: whether a session still works is
/// always decided by the bank's response.
pub const IDLE_TIMEOUT: SignedDuration = SignedDuration::from_mins(6);

const SESSION_FILE: &str = "session.json";
const LOGIN_REQUEST_FILE: &str = "login-request";
const FORMAT_VERSION: u32 = 1;

/// Headers that describe the browser or one particular request instead of the
/// session. `bcol` sends its own rather than passing itself off as the browser.
const UNRELATED_HEADERS: &[&str] = &[
    "accept",
    "accept-encoding",
    "accept-language",
    "cache-control",
    "connection",
    "content-length",
    "content-type",
    "dnt",
    "host",
    "message-id",
    "origin",
    "pragma",
    "priority",
    "referer",
    "request-timestamp",
    "te",
    "user-agent",
];

/// What the bank needs to recognize the customer who logged in.
///
/// `Debug` shows header names but never their values.
#[derive(Debug, Clone)]
pub struct Session {
    captured_at: Timestamp,
    last_used_at: Timestamp,
    headers: BTreeMap<String, SecretString>,
    cookies: SecretString,
}

impl Session {
    pub fn new(headers: impl IntoIterator<Item = (String, String)>, cookies: String) -> Self {
        let now = Timestamp::now();
        Self {
            captured_at: now,
            last_used_at: now,
            headers: headers
                .into_iter()
                .map(|(name, value)| (name.to_ascii_lowercase(), value.into()))
                .collect(),
            cookies: cookies.into(),
        }
    }

    /// Extracts the session from the headers of a request made by the bank's
    /// web app. Returns `None` if they carry no access token.
    pub fn from_web_request(headers: impl IntoIterator<Item = (String, String)>) -> Option<Self> {
        let mut cookies = String::new();
        let mut kept = BTreeMap::new();
        for (name, value) in headers {
            let name = name.to_ascii_lowercase();
            if name == "cookie" {
                cookies = value;
            } else if !is_unrelated(&name) {
                kept.insert(name, value);
            }
        }
        kept.get("authorization")
            .is_some_and(|value| value.starts_with("Bearer "))
            .then(|| Self::new(kept, cookies))
    }

    pub fn captured_at(&self) -> Timestamp {
        self.captured_at
    }

    pub fn headers(&self) -> impl Iterator<Item = (&str, &SecretString)> {
        self.headers
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }

    pub fn cookies(&self) -> &SecretString {
        &self.cookies
    }

    /// Time since the bank last accepted a request with this session.
    pub fn idle_time(&self, now: Timestamp) -> SignedDuration {
        now.duration_since(self.last_used_at)
    }

    /// Estimated time left before the bank drops the session, or `None` once
    /// that moment has passed.
    pub fn time_left(&self, now: Timestamp) -> Option<SignedDuration> {
        let left = IDLE_TIMEOUT - self.idle_time(now);
        left.is_positive().then_some(left)
    }
}

fn is_unrelated(name: &str) -> bool {
    UNRELATED_HEADERS.contains(&name) || name.starts_with("sec-") || name.starts_with(':')
}

/// Plain-text form of [`Session`]. Kept private so that secrets are only
/// exposed while reading or writing the file.
#[derive(Serialize, Deserialize)]
struct StoredSession {
    version: u32,
    captured_at: Timestamp,
    last_used_at: Timestamp,
    headers: BTreeMap<String, String>,
    cookies: String,
}

impl From<&Session> for StoredSession {
    fn from(session: &Session) -> Self {
        Self {
            version: FORMAT_VERSION,
            captured_at: session.captured_at,
            last_used_at: session.last_used_at,
            headers: session
                .headers
                .iter()
                .map(|(name, value)| (name.clone(), value.expose_secret().to_owned()))
                .collect(),
            cookies: session.cookies.expose_secret().to_owned(),
        }
    }
}

impl From<StoredSession> for Session {
    fn from(stored: StoredSession) -> Self {
        Self {
            captured_at: stored.captured_at,
            last_used_at: stored.last_used_at,
            headers: stored
                .headers
                .into_iter()
                .map(|(name, value)| (name, value.into()))
                .collect(),
            cookies: stored.cookies.into(),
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
                tracing::warn!("discarding an unreadable session file");
                self.clear()?;
                Ok(None)
            }
        }
    }

    pub fn save(&self, session: &Session) -> Result<()> {
        let contents =
            serde_json::to_vec(&StoredSession::from(session)).expect("a session always serializes");
        self.write(&self.session_path(), &contents)
    }

    /// Records that the bank just accepted a request, which restarts its idle
    /// timer.
    pub fn touch(&self, session: &Session) -> Result<()> {
        if let Some(mut stored) = self.load_if_current(session)? {
            stored.last_used_at = Timestamp::now();
            self.save(&stored)?;
        }
        Ok(())
    }

    /// Deletes `session` because the bank no longer accepts it.
    pub fn forget(&self, session: &Session) -> Result<()> {
        if self.load_if_current(session)?.is_some() {
            self.clear()?;
        }
        Ok(())
    }

    /// Loads the stored session unless another one replaced `session` since it
    /// was read, for example because the customer logged in again.
    fn load_if_current(&self, session: &Session) -> Result<Option<Session>> {
        let stored = self.load()?;
        Ok(stored.filter(|stored| stored.captured_at == session.captured_at))
    }

    /// Deletes the stored session and reports whether there was one.
    pub fn clear(&self) -> Result<bool> {
        remove_if_exists(&self.session_path())
    }

    /// Accepts sessions from the browser until the returned guard is dropped or
    /// `timeout` passes, whichever comes first.
    pub fn expect_login(&self, timeout: Duration) -> Result<LoginRequest> {
        let deadline = Timestamp::now()
            .saturating_add(timeout)
            .expect("the timeout is a plain duration");
        let path = self.dir.join(LOGIN_REQUEST_FILE);
        self.write(&path, deadline.to_string().as_bytes())?;
        Ok(LoginRequest { path })
    }

    /// Whether someone is waiting for a session right now. The deadline covers
    /// the case of a process that was killed before it could clean up.
    pub fn is_expecting_login(&self) -> Result<bool> {
        let contents = read_if_exists(&self.dir.join(LOGIN_REQUEST_FILE))?;
        Ok(contents
            .and_then(|contents| String::from_utf8(contents).ok())
            .and_then(|deadline| deadline.parse::<Timestamp>().ok())
            .is_some_and(|deadline| Timestamp::now() < deadline))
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

/// Keeps `bcol` ready to receive a session. See [`SessionStore::expect_login`].
#[derive(Debug)]
#[must_use = "sessions are rejected once this is dropped"]
pub struct LoginRequest {
    path: PathBuf,
}

impl Drop for LoginRequest {
    fn drop(&mut self) {
        if let Err(error) = remove_if_exists(&self.path) {
            tracing::warn!(%error, "could not close the login request");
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

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    fn sample() -> Session {
        Session::from_web_request(headers(&[
            ("Authorization", "Bearer fake-token"),
            ("Device-Id", "fake-device"),
            ("Cookie", "sid=fake-cookie"),
        ]))
        .unwrap()
    }

    fn store() -> (tempfile::TempDir, SessionStore) {
        let root = tempfile::tempdir().unwrap();
        let store = SessionStore::at(root.path().join("nested").join("bcol"));
        (root, store)
    }

    fn exposed(session: &Session) -> Vec<(&str, &str)> {
        session
            .headers()
            .map(|(name, value)| (name, value.expose_secret()))
            .collect()
    }

    #[test]
    fn keeps_the_session_and_leaves_the_browser_identity_out() {
        let session = Session::from_web_request(headers(&[
            ("Authorization", "Bearer fake-token"),
            ("session-tracker", "fake-tracker"),
            ("Cookie", "sid=fake-cookie"),
            ("User-Agent", "Mozilla/5.0"),
            ("sec-ch-ua", "\"Chromium\""),
            ("Sec-Fetch-Mode", "cors"),
            ("Origin", "https://bank.test"),
            ("message-id", "fake-id"),
            (":authority", "bank.test"),
        ]))
        .expect("there is a token");

        assert_eq!(
            exposed(&session),
            [
                ("authorization", "Bearer fake-token"),
                ("session-tracker", "fake-tracker"),
            ]
        );
        assert_eq!(session.cookies().expose_secret(), "sid=fake-cookie");
    }

    #[test]
    fn a_request_without_a_token_is_not_a_session() {
        for pairs in [
            &[("Cookie", "sid=fake-cookie")][..],
            &[("Authorization", "Basic fake")][..],
        ] {
            assert!(Session::from_web_request(headers(pairs)).is_none());
        }
    }

    #[test]
    fn round_trips_through_disk() {
        let (_root, store) = store();
        let session = sample();
        store.save(&session).unwrap();

        let loaded = store.load().unwrap().expect("a session was saved");

        assert_eq!(loaded.captured_at, session.captured_at);
        assert_eq!(loaded.last_used_at, session.last_used_at);
        assert_eq!(exposed(&loaded), exposed(&session));
        assert_eq!(loaded.cookies().expose_secret(), "sid=fake-cookie");
    }

    #[test]
    fn loading_without_a_file_is_not_an_error() {
        let (_root, store) = store();
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn clear_reports_whether_there_was_a_session() {
        let (_root, store) = store();
        store.save(&sample()).unwrap();

        assert!(store.clear().unwrap());
        assert!(!store.clear().unwrap());
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn discards_files_it_cannot_read() {
        for contents in ["not json", r#"{"version": 999}"#] {
            let (_root, store) = store();
            store.save(&sample()).unwrap();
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
        store.save(&sample()).unwrap();
        // Overwriting must not widen the permissions either.
        store.save(&sample()).unwrap();

        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store.session_path()), 0o600);
        assert_eq!(mode(&store.dir), 0o700);
    }

    #[test]
    fn debug_output_hides_secrets() {
        let output = format!("{:?}", sample());

        assert!(output.contains("authorization"));
        assert!(!output.contains("fake-"), "{output}");
    }

    #[test]
    fn touching_restarts_the_idle_timer() {
        let (_root, store) = store();
        let mut session = sample();
        session.last_used_at -= SignedDuration::from_mins(5);
        store.save(&session).unwrap();

        store.touch(&session).unwrap();

        let stored = store.load().unwrap().unwrap();
        assert!(stored.last_used_at > session.last_used_at);
    }

    #[test]
    fn an_old_session_never_affects_a_newer_one() {
        let (_root, store) = store();
        let mut old = sample();
        old.captured_at -= SignedDuration::from_mins(5);
        let newer = sample();
        store.save(&newer).unwrap();

        store.touch(&old).unwrap();
        store.forget(&old).unwrap();

        let stored = store.load().unwrap().unwrap();
        assert_eq!(stored.captured_at, newer.captured_at);
        assert_eq!(stored.last_used_at, newer.last_used_at);

        // Nor does it bring back a session that was closed.
        store.clear().unwrap();
        store.touch(&old).unwrap();
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn time_left_counts_from_the_last_use() {
        let session = sample();
        let start = session.last_used_at;

        assert_eq!(session.time_left(start), Some(IDLE_TIMEOUT));
        assert_eq!(
            session.time_left(start + SignedDuration::from_mins(5)),
            Some(SignedDuration::from_mins(1))
        );
        assert_eq!(session.time_left(start + IDLE_TIMEOUT), None);
    }

    #[test]
    fn a_login_is_expected_only_while_the_request_is_alive() {
        let (_root, store) = store();
        assert!(!store.is_expecting_login().unwrap());

        let request = store.expect_login(Duration::from_secs(60)).unwrap();
        assert!(store.is_expecting_login().unwrap());
        drop(request);
        assert!(!store.is_expecting_login().unwrap());

        let _expired = store.expect_login(Duration::ZERO).unwrap();
        assert!(!store.is_expecting_login().unwrap());
    }
}
