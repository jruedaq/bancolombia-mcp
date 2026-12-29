//! Receives the session from the browser extension.
//!
//! The browser starts `bcol` with the extension's origin as its first argument
//! and exchanges JSON messages through standard input and output, each one
//! preceded by its length as a 32-bit integer in native byte order.

use std::{
    ffi::OsString,
    io::{self, Read, Write},
};

use serde::{Deserialize, Serialize};

use crate::{
    error::Result,
    extension,
    session::{Session, SessionStore},
};

/// Far above what a set of headers needs.
const MAX_MESSAGE_BYTES: u32 = 1024 * 1024;

#[derive(Deserialize)]
struct Message {
    headers: Vec<Header>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    /// Absent when the value is not text.
    value: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Reply {
    Saved,
    /// Nobody ran `bcol ingresar`, so the session was not kept.
    Ignored,
    Error {
        message: String,
    },
}

/// Returns the caller's origin if a browser started this process.
pub fn caller(mut args: impl Iterator<Item = OsString>) -> Option<String> {
    let origin = args.nth(1)?.into_string().ok()?;
    origin.starts_with("chrome-extension://").then_some(origin)
}

/// Handles a single message, which is all the extension sends per process.
pub fn run(
    caller: &str,
    input: &mut impl Read,
    output: &mut impl Write,
    store: &Result<SessionStore>,
) -> io::Result<()> {
    let reply = if caller == extension::origin() {
        receive(input, store)
    } else {
        failure("extensión desconocida")
    };
    write_message(output, &reply)
}

fn receive(input: &mut impl Read, store: &Result<SessionStore>) -> Reply {
    let store = match store {
        Ok(store) => store,
        Err(error) => return failure(error),
    };
    let Ok(message) = read_message(input) else {
        return failure("mensaje inválido");
    };
    match store.is_expecting_login() {
        Ok(true) => {}
        Ok(false) => return Reply::Ignored,
        Err(error) => return failure(error),
    }
    let headers = message
        .headers
        .into_iter()
        .filter_map(|header| Some((header.name, header.value?)));
    let Some(session) = Session::from_web_request(headers) else {
        return failure("la petición no traía una sesión");
    };
    match store.save(&session) {
        Ok(()) => Reply::Saved,
        Err(error) => failure(error),
    }
}

fn failure(message: impl ToString) -> Reply {
    Reply::Error {
        message: message.to_string(),
    }
}

fn read_message(input: &mut impl Read) -> io::Result<Message> {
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

fn write_message(output: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let body = serde_json::to_vec(reply)?;
    let length = u32::try_from(body.len()).map_err(io::Error::other)?;
    output.write_all(&length.to_ne_bytes())?;
    output.write_all(&body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;

    fn encode(body: &[u8]) -> Vec<u8> {
        let length = u32::try_from(body.len()).unwrap();
        [&length.to_ne_bytes(), body].concat()
    }

    fn delivery() -> Vec<u8> {
        let message = json!({"headers": [
            {"name": "Authorization", "value": "Bearer fake-token"},
            {"name": "Cookie", "value": "sid=fake-cookie"},
            {"name": "x-binary", "binaryValue": [1, 2]},
        ]});
        encode(message.to_string().as_bytes())
    }

    fn exchange(caller: &str, input: &[u8], store: &SessionStore) -> Value {
        let mut output = Vec::new();
        run(caller, &mut &input[..], &mut output, &Ok(store.clone())).unwrap();
        let (length, body) = output.split_at(4);
        let length = u32::from_ne_bytes(length.try_into().unwrap());
        assert_eq!(usize::try_from(length).unwrap(), body.len());
        serde_json::from_slice(body).unwrap()
    }

    fn store() -> (tempfile::TempDir, SessionStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::at(dir.path());
        (dir, store)
    }

    #[test]
    fn saves_the_session_while_a_login_is_expected() {
        let (_dir, store) = store();
        let _request = store.expect_login(Duration::from_secs(60)).unwrap();

        let reply = exchange(&extension::origin(), &delivery(), &store);

        assert_eq!(reply, json!({"status": "saved"}));
        assert!(store.load().unwrap().is_some());
    }

    #[test]
    fn ignores_the_session_when_nobody_asked_for_it() {
        let (_dir, store) = store();

        let reply = exchange(&extension::origin(), &delivery(), &store);

        assert_eq!(reply, json!({"status": "ignored"}));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn rejects_anything_else() {
        let (_dir, store) = store();
        let _request = store.expect_login(Duration::from_secs(60)).unwrap();
        let origin = extension::origin();
        let no_token = encode(br#"{"headers": [{"name": "cookie", "value": "a=b"}]}"#);
        let cases: [(&str, &str, &[u8]); 5] = [
            ("other extension", "chrome-extension://other/", &delivery()),
            ("no token", &origin, &no_token),
            ("not JSON", &origin, &encode(b"hello")),
            ("truncated", &origin, &delivery()[..20]),
            ("too long", &origin, &u32::MAX.to_ne_bytes()),
        ];
        for (name, caller, input) in cases {
            assert_eq!(exchange(caller, input, &store)["status"], "error", "{name}");
            assert!(store.load().unwrap().is_none(), "{name}");
        }
    }

    #[test]
    fn recognizes_when_a_browser_started_the_process() {
        let caller_of = |args: &[&str]| caller(args.iter().map(OsString::from));

        assert_eq!(
            caller_of(&["bcol", "chrome-extension://abc/"]).as_deref(),
            Some("chrome-extension://abc/")
        );
        assert_eq!(caller_of(&["bcol", "cuentas"]), None);
        assert_eq!(caller_of(&["bcol"]), None);
    }
}
