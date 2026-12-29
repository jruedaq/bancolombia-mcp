//! A browser with the extension, where the bank is made up.

use std::{
    io,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    extension,
    native_host::{self, PROTOCOL, read_message, write_message},
    paths::Paths,
    session::{Session, SessionStore},
};

pub struct FakeBrowser {
    pub store: SessionStore,
    questions: Arc<Mutex<Vec<Value>>>,
    dismissal: mpsc::Receiver<()>,
    _dir: TempDir,
}

impl FakeBrowser {
    /// Logs in to a bank that answers each question with a status and a body.
    pub fn with_bank(mut bank: impl FnMut(&Value) -> (u16, Value) + Send + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::for_tests(dir.path());
        let store = SessionStore::open(&paths);
        let _login = store.expect_login(Duration::from_secs(60), false).unwrap();
        let (mut host_input, mut to_host) = io::pipe().unwrap();
        let (mut from_host, host_output) = io::pipe().unwrap();
        thread::spawn(move || {
            let origin = extension::origin();
            native_host::run(&origin, &mut host_input, host_output, Ok(paths)).unwrap();
        });
        write_message(&mut to_host, &json!({"protocol": PROTOCOL})).unwrap();
        let answer: Value = read_message(&mut from_host).unwrap();
        assert_eq!(answer, json!({"status": "connected"}));

        let questions = Arc::new(Mutex::new(Vec::new()));
        let asked = Arc::clone(&questions);
        let (dismissed, dismissal) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(mut question) = read_message::<Value>(&mut from_host) {
                let Some(id) = question.as_object_mut().unwrap().remove("id") else {
                    assert_eq!(question, json!({"status": "closed"}));
                    let _ = dismissed.send(());
                    return;
                };
                let (status, body) = bank(&question);
                asked.lock().unwrap().push(question);
                let answer = json!({"id": id, "status": status, "body": body.to_string()});
                write_message(&mut to_host, &answer).unwrap();
            }
        });
        Self {
            store,
            questions,
            dismissal,
            _dir: dir,
        }
    }

    pub fn session(&self) -> Session {
        self.store.load().unwrap().expect("the browser is there")
    }

    /// What the bank was asked for.
    pub fn questions(&self) -> Vec<Value> {
        self.questions.lock().unwrap().clone()
    }

    /// Whether `bcol` told the extension to forget the session.
    pub fn was_dismissed(&self) -> bool {
        self.dismissal.recv_timeout(Duration::from_secs(5)).is_ok()
    }
}
