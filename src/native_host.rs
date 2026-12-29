//! Connects the browser extension with the commands of `bcol`.
//!
//! The extension starts this process once the customer is logged in. Both
//! exchange JSON messages through standard input and output, each one preceded
//! by its length as a 32-bit integer in native byte order. Commands reach the
//! process through a local port, one line of JSON each way.

use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, BufRead as _, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    client::{ANSWER_TIMEOUT, Action, Answer, Query, Request},
    error::Result,
    extension,
    session::{Session, SessionStore},
};

/// Changes along with the messages exchanged with the extension.
pub const PROTOCOL: u32 = 3;

/// Far above what a page of transactions needs.
const MAX_MESSAGE_BYTES: u32 = 16 * 1024 * 1024;

const MAX_REQUEST_BYTES: u64 = 64 * 1024;

/// Commands send their request as soon as they connect.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// By then, the command that asked has already given up.
const FORGET_QUESTION_AFTER: Duration = ANSWER_TIMEOUT.saturating_mul(2);

/// The first message from the extension. Those before protocol 2 did not
/// include the number.
#[derive(Deserialize)]
struct Hello {
    protocol: Option<u32>,
}

/// What the extension must know about the session.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Notice {
    Connected,
    /// Nobody ran `bcol login`, so the extension must forget the session.
    Ignored,
    /// Someone ran `bcol logout`, or the bank ended the session.
    Closed,
    Error {
        message: String,
    },
}

impl<E: ToString> From<E> for Notice {
    fn from(error: E) -> Self {
        let message = error.to_string();
        Self::Error { message }
    }
}

#[derive(Serialize)]
struct Question<'a> {
    id: u64,
    #[serde(flatten)]
    query: &'a Query,
}

#[derive(Deserialize)]
struct Reply {
    id: u64,
    #[serde(flatten)]
    answer: Answer,
}

/// Returns the caller's origin if a browser started this process.
pub fn caller(mut args: impl Iterator<Item = OsString>) -> Option<String> {
    let origin = args.nth(1)?.into_string().ok()?;
    origin.starts_with("chrome-extension://").then_some(origin)
}

/// Serves commands until the browser closes `input`, as long as someone is
/// waiting for a login.
pub fn run(
    caller: &str,
    input: &mut impl Read,
    mut output: impl Write + Send + 'static,
    store: Result<SessionStore>,
) -> Result<()> {
    let (store, listener, session) = match admit(caller, input, store) {
        Ok(admitted) => admitted,
        Err(refusal) => return Ok(write_message(&mut output, &refusal)?),
    };
    let bridge = Arc::new(Bridge {
        session: session.clone(),
        store: store.clone(),
        output: Mutex::new(Box::new(output)),
        waiting: Mutex::default(),
        last_id: AtomicU64::new(0),
    });
    bridge.tell(&Notice::Connected)?;

    let commands = Arc::clone(&bridge);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let bridge = Arc::clone(&commands);
            thread::spawn(move || {
                if let Err(error) = bridge.serve(&stream) {
                    tracing::debug!(%error, "could not serve a command");
                }
            });
        }
    });

    while let Ok(Reply { id, answer }) = read_message(input) {
        if let Some(command) = lock(&bridge.waiting).remove(&id) {
            // The command may have given up already.
            let _ = command.send(answer);
        }
    }
    // Without the browser, nobody will answer the commands that still wait.
    lock(&bridge.waiting).clear();
    store.forget(&session)
}

/// Decides whether to serve the extension, and lets the commands know how to
/// find this process.
fn admit(
    caller: &str,
    input: &mut impl Read,
    store: Result<SessionStore>,
) -> Result<(SessionStore, TcpListener, Session), Notice> {
    if caller != extension::origin() {
        return Err("unknown extension".into());
    }
    let hello: Hello = read_message(input).map_err(|_| "invalid message")?;
    let store = store?;
    if !store.is_expecting_login()? {
        return Err(Notice::Ignored);
    }
    if hello.protocol != Some(PROTOCOL) {
        store.report_outdated_extension()?;
        return Err("this extension is out of date; reload it".into());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let session = Session::new(listener.local_addr()?.port());
    store.save(&session)?;
    Ok((store, listener, session))
}

/// Passes the questions of the commands to the extension.
struct Bridge {
    session: Session,
    store: SessionStore,
    output: Mutex<Box<dyn Write + Send>>,
    /// The commands that wait for an answer, by the number of their question.
    waiting: Mutex<HashMap<u64, mpsc::Sender<Answer>>>,
    last_id: AtomicU64,
}

impl Bridge {
    fn serve(&self, mut stream: &TcpStream) -> io::Result<()> {
        stream.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        writeln!(stream, "{}", self.session.greeting())?;
        let mut request = String::new();
        BufReader::new(stream.take(MAX_REQUEST_BYTES)).read_line(&mut request)?;
        if request.is_empty() {
            // It only wanted to know whether the browser is connected.
            return Ok(());
        }
        // The original error could quote personal data.
        let request: Request =
            serde_json::from_str(&request).map_err(|_| io::ErrorKind::InvalidData)?;
        if request.password != self.session.password() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        match request.action {
            Action::Ask(query) => {
                let answer = serde_json::to_string(&self.ask(&query)?)?;
                writeln!(stream, "{answer}")
            }
            Action::Close => {
                self.store.forget(&self.session).map_err(io::Error::other)?;
                // First, because the browser stops this process right away.
                writeln!(stream, "closed")?;
                self.tell(&Notice::Closed)
            }
        }
    }

    fn ask(&self, query: &Query) -> io::Result<Answer> {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (command, answer) = mpsc::channel();
        lock(&self.waiting).insert(id, command);
        self.tell(&Question { id, query })?;
        let answer = answer.recv_timeout(FORGET_QUESTION_AFTER);
        lock(&self.waiting).remove(&id);
        answer.map_err(io::Error::other)
    }

    fn tell(&self, message: &impl Serialize) -> io::Result<()> {
        write_message(&mut *lock(&self.output), message)
    }
}

/// A thread that panicked cannot have left these values in a bad state.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads one message in the format of the browser.
pub fn read_message<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length);
    if length > MAX_MESSAGE_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = Vec::new();
    input.take(length.into()).read_to_end(&mut body)?;
    Ok(serde_json::from_slice(&body)?)
}

/// Writes one message in the format of the browser.
pub fn write_message(output: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let body = serde_json::to_vec(message)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    output.write_all(&length.to_ne_bytes())?;
    output.write_all(&body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{client::BankClient, testing::FakeBrowser};

    fn encode(body: &[u8]) -> Vec<u8> {
        let length = u32::try_from(body.len()).unwrap();
        [&length.to_ne_bytes(), body].concat()
    }

    fn hello(protocol: u32) -> Vec<u8> {
        encode(json!({"protocol": protocol}).to_string().as_bytes())
    }

    /// Returns the first message that the browser gets.
    fn first_answer(caller: &str, input: &[u8], store: &SessionStore) -> Value {
        let (mut answer, output) = io::pipe().unwrap();
        run(caller, &mut &input[..], output, Ok(store.clone())).unwrap();
        read_message(&mut answer).unwrap()
    }

    fn store() -> (tempfile::TempDir, SessionStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        (dir, store)
    }

    #[test]
    fn the_session_lasts_as_long_as_the_browser_is_connected() {
        let (_dir, store) = store();
        let _request = store.expect_login(Duration::from_secs(60)).unwrap();

        let answer = first_answer(&extension::origin(), &hello(PROTOCOL), &store);

        assert_eq!(answer, json!({"status": "connected"}));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn ignores_the_browser_when_nobody_ran_a_login() {
        let (_dir, store) = store();

        for hello in [hello(PROTOCOL), hello(PROTOCOL + 1)] {
            let answer = first_answer(&extension::origin(), &hello, &store);

            assert_eq!(answer, json!({"status": "ignored"}));
            assert!(!store.has_outdated_extension());
        }
    }

    #[test]
    fn rejects_anything_else() {
        let (_dir, store) = store();
        let _request = store.expect_login(Duration::from_secs(60)).unwrap();
        let origin = extension::origin();
        let cases: [(&str, &str, &[u8]); 4] = [
            ("other extension", "chrome-extension://a/", &hello(PROTOCOL)),
            ("not JSON", &origin, &encode(b"hello")),
            ("truncated", &origin, &hello(PROTOCOL)[..8]),
            ("too long", &origin, &u32::MAX.to_ne_bytes()),
        ];
        for (name, caller, input) in cases {
            let answer = first_answer(caller, input, &store);
            assert_eq!(answer["status"], "error", "{name}");
            assert!(!store.has_outdated_extension(), "{name}");
        }
    }

    #[test]
    fn reports_an_extension_from_another_version() {
        for hello in [hello(PROTOCOL + 1), encode(br#"{"headers": []}"#)] {
            let (_dir, store) = store();
            let _request = store.expect_login(Duration::from_secs(60)).unwrap();

            let answer = first_answer(&extension::origin(), &hello, &store);

            assert_eq!(answer["status"], "error");
            assert!(store.has_outdated_extension());
        }
    }

    #[tokio::test]
    async fn serves_only_who_knows_the_password() {
        let browser = FakeBrowser::with_bank(|_| (200, json!({})));
        let session = browser.session();
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, session.port())).unwrap();
        let request = json!({"password": "wrong", "action": {"ask": {"query": "accounts"}}});
        writeln!(stream, "{request}").unwrap();
        let mut received = String::new();
        // Closing without an answer may also look like a reset.
        let _ = stream.read_to_string(&mut received);

        assert_eq!(received.trim_end(), session.greeting());
        assert!(browser.questions().is_empty());

        let client = BankClient::new(session);
        assert_eq!(
            client.query::<Value>(Query::Accounts).await.unwrap(),
            json!({})
        );
        assert_eq!(browser.questions(), [json!({"query": "accounts"})]);
    }

    #[test]
    fn recognizes_when_a_browser_started_the_process() {
        let caller_of = |args: &[&str]| caller(args.iter().map(OsString::from));

        assert_eq!(
            caller_of(&["bcol", "chrome-extension://abc/"]).as_deref(),
            Some("chrome-extension://abc/")
        );
        assert_eq!(caller_of(&["bcol", "accounts"]), None);
        assert_eq!(caller_of(&["bcol"]), None);
    }
}
