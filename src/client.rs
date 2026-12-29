//! Asks the extension to query the bank, and reads what the bank answers.

use std::{net::Ipv4Addr, time::Duration};

use jiff::{Timestamp, civil::Date, tz};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpStream,
    time::timeout,
};

use crate::{
    error::{Error, Result},
    session::Session,
};

/// The bank's login page.
pub const LOGIN_URL: &str = "https://svpersonas.apps.bancolombia.com/autenticacion";

/// Longer than the 30 seconds that the extension waits for the bank.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(40);

/// The processes run on the same computer.
const GREETING_TIMEOUT: Duration = Duration::from_secs(5);

/// Colombia has used UTC-5 all year round since 1993, so a fixed offset avoids
/// depending on the system's time zone database.
pub fn today_in_colombia() -> Date {
    Timestamp::now()
        .to_zoned_datetime(tz::offset(-5).to_time_zone())
        .date()
}

/// What the extension can request. Only it knows the addresses, so there is no
/// way to ask for anything else.
#[derive(Serialize, Deserialize)]
#[serde(tag = "query", rename_all = "snake_case")]
pub enum Query {
    Accounts,
    Cards,
    Funds,
    Transactions {
        number: String,
        #[serde(rename = "type")]
        bank_type: String,
        from: Date,
        to: Date,
        page: u32,
    },
    /// Which requests the web app made, to find out what the bank changed.
    Activity,
}

/// What a command sends to the process that the extension started.
#[derive(Serialize, Deserialize)]
pub(crate) struct Request {
    pub password: String,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Ask(Query),
    Close,
}

/// What the bank answered, or why the extension could not ask.
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Answer {
    Response { status: u16, body: String },
    Failure { failure: String },
}

/// Talks to the bank through the extension.
#[derive(Debug)]
pub struct BankClient {
    session: Session,
}

impl BankClient {
    pub fn new(session: Session) -> Self {
        Self { session }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub async fn query<T: DeserializeOwned>(&self, query: Query) -> Result<T> {
        let answer = self.send(Action::Ask(query)).await?;
        match serde_json::from_str(&answer).map_err(|_| Error::SessionEnded)? {
            Answer::Response { status, body } => read(status, &body),
            Answer::Failure { failure } => Err(Error::Unreachable(failure)),
        }
    }

    /// Makes the extension forget the customer's session.
    pub async fn close(&self) -> Result<()> {
        self.send(Action::Close).await.map(drop)
    }

    /// Whether the extension is still there. Does not contact the bank.
    pub async fn is_connected(&self) -> bool {
        self.connect().await.is_some()
    }

    async fn send(&self, action: Action) -> Result<String> {
        let password = self.session.password().to_owned();
        let mut request =
            serde_json::to_vec(&Request { password, action }).expect("a request always serializes");
        request.push(b'\n');

        let mut stream = self.connect().await.ok_or(Error::SessionEnded)?;
        let exchange = async {
            stream.write_all(&request).await?;
            let mut answer = String::new();
            stream.read_line(&mut answer).await?;
            Ok::<_, std::io::Error>(answer)
        };
        match timeout(ANSWER_TIMEOUT, exchange).await {
            Ok(Ok(answer)) if !answer.is_empty() => Ok(answer),
            Ok(_) => Err(Error::SessionEnded),
            Err(_) => Err(Error::Unreachable("the page did not answer".to_owned())),
        }
    }

    async fn connect(&self) -> Option<BufReader<TcpStream>> {
        let greet = async {
            let address = (Ipv4Addr::LOCALHOST, self.session.port());
            let mut stream = BufReader::new(TcpStream::connect(address).await.ok()?);
            let expected = format!("{}\n", self.session.greeting());
            let mut greeting = String::new();
            (&mut stream)
                .take(expected.len() as u64)
                .read_line(&mut greeting)
                .await
                .ok()?;
            (greeting == expected).then_some(stream)
        };
        timeout(GREETING_TIMEOUT, greet).await.ok().flatten()
    }
}

fn read<T: DeserializeOwned>(status: u16, body: &str) -> Result<T> {
    tracing::debug!(status, "the bank answered");
    if !(200..300).contains(&status) {
        return Err(rejection(status, body));
    }
    if serde_json::from_str::<serde::de::IgnoredAny>(body).is_err() {
        return Err(Error::NotJson { status });
    }
    let deserializer = &mut serde_json::Deserializer::from_str(body);
    serde_path_to_error::deserialize(deserializer).map_err(|error| Error::UnexpectedFormat {
        path: error.path().to_string(),
    })
}

/// Fragments the bank uses, in lowercase, when a token is no longer valid.
const EXPIRED_FRAGMENTS: &[&str] = &[
    "token inv",
    "sesión",
    "sin actividad",
    "session expired",
    "unauthorized",
];

fn rejection(status: u16, body: &str) -> Error {
    if status == 401 {
        return Error::SessionEnded;
    }
    let Ok(body) = serde_json::from_str::<Value>(body) else {
        return Error::NotJson { status };
    };
    let message = rejection_message(&body);
    let lowercase = message.to_lowercase();
    if EXPIRED_FRAGMENTS
        .iter()
        .any(|fragment| lowercase.contains(fragment))
    {
        return Error::SessionEnded;
    }
    Error::Rejected { status, message }
}

/// Extracts the explanation meant for the customer. The bank nests it as a
/// JSON document inside a string: `{"errors": [{"message": "{\"title\": …}"}]}`.
fn rejection_message(body: &Value) -> String {
    let error = &body["errors"][0];
    let nested = error["message"]
        .as_str()
        .and_then(|message| serde_json::from_str::<Value>(message).ok())
        .unwrap_or_default();
    [
        &nested["description"],
        &nested["title"],
        &error["reason"],
        &error["message"],
        &body["message"],
        &body["error"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .map(str::trim)
    .find(|text| !text.is_empty())
    .unwrap_or("no explanation")
    .to_owned()
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read as _, Write as _},
        net::TcpListener,
        thread,
    };

    use serde_json::json;

    use super::*;

    #[test]
    fn reads_the_explanation_nested_in_the_error() {
        let nested = json!({"title": "Atención", "description": "Intenta más tarde"});
        let body = json!({"errors": [{"reason": "BP001", "message": nested.to_string()}]});

        let error = rejection(409, &body.to_string());

        assert!(
            matches!(&error, Error::Rejected { status: 409, message } if message == "Intenta más tarde"),
            "{error:?}"
        );
    }

    #[test]
    fn falls_back_when_the_error_has_no_nested_explanation() {
        let cases = [
            (json!({"errors": [{"reason": "motivo"}]}), "motivo"),
            (json!({"errors": [{"message": "plano"}]}), "plano"),
            (json!({"message": "raíz"}), "raíz"),
            (json!({}), "no explanation"),
        ];
        for (body, expected) in cases {
            assert_eq!(rejection_message(&body), expected);
        }
    }

    #[test]
    fn recognizes_an_expired_session() {
        assert!(matches!(rejection(401, "<html>"), Error::SessionEnded));
        let body = json!({"message": "Token inválido"}).to_string();
        assert!(matches!(rejection(403, &body), Error::SessionEnded));
    }

    #[test]
    fn a_block_page_is_not_mistaken_for_an_expired_session() {
        assert!(matches!(
            rejection(403, "<html>Access denied</html>"),
            Error::NotJson { status: 403 }
        ));
    }

    #[tokio::test]
    async fn trusts_only_the_process_that_knows_the_greeting() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = BankClient::new(Session::new(listener.local_addr().unwrap().port()));
        let stranger = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(&[b'x'; 200]).unwrap();
            let mut received = Vec::new();
            // Leaving without reading everything resets the connection.
            let _ = stream.read_to_end(&mut received);
            received
        });

        let result = client.query::<Value>(Query::Accounts).await;

        assert!(matches!(result, Err(Error::SessionEnded)));
        assert!(stranger.join().unwrap().is_empty());
        assert!(!client.is_connected().await);
    }
}
