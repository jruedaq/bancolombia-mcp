//! HTTP client for the private API behind the bank's web app.

use std::time::Duration;

use jiff::{ZonedDateTime, civil, tz};
use reqwest::{
    Method, RequestBuilder, Response, StatusCode, Url,
    header::{self, HeaderMap, HeaderName, HeaderValue},
    redirect,
};
use secrecy::ExposeSecret as _;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    error::{Error, Result},
    session::Session,
};

/// Identifies this program honestly, so the bank can tell its requests apart.
const USER_AGENT: &str = concat!("bcol/", env!("CARGO_PKG_VERSION"));

/// The bank's login page.
pub const LOGIN_URL: &str = "https://svpersonas.apps.bancolombia.com/autenticacion";

const API_URL: &str =
    "https://canalpersonas-ext.apps.bancolombia.com/super-svp/api/v1/security-filters";

/// The address of the bank's API.
///
/// Debug builds can point elsewhere to run against a fake bank. Release builds
/// ignore that variable, so nothing in the environment can redirect a real
/// session to another host.
pub fn api_url() -> Url {
    #[cfg(debug_assertions)]
    if let Some(url) = std::env::var("BCOL_TEST_API_URL")
        .ok()
        .and_then(|url| Url::parse(&url).ok())
    {
        return url;
    }
    Url::parse(API_URL).expect("the built-in address is valid")
}

/// Colombia has used UTC-5 all year round since 1993, so a fixed offset avoids
/// depending on the system's time zone database.
pub fn now_in_colombia() -> ZonedDateTime {
    jiff::Timestamp::now().to_zoned_datetime(tz::offset(-5).to_time_zone())
}

pub fn today_in_colombia() -> civil::Date {
    now_in_colombia().date()
}

/// Talks to the bank on behalf of a captured [`Session`].
#[derive(Debug)]
pub struct BankClient {
    http: reqwest::Client,
    api: Url,
    session: Session,
}

impl BankClient {
    pub fn new(session: Session, api: Url) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            // Following a redirect could hand the session headers to another host.
            .redirect(redirect::Policy::none())
            .https_only(api.scheme() == "https")
            .build()
            .map_err(Error::Network)?;
        Ok(Self { http, api, session })
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let request = self.request(Method::GET, path)?;
        send(request).await
    }

    pub async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        let request = self.request(Method::POST, path)?.json(body);
        send(request).await
    }

    fn request(&self, method: Method, path: &str) -> Result<RequestBuilder> {
        let url = format!("{}{path}", self.api.as_str().trim_end_matches('/'));
        Ok(self
            .http
            .request(method, url)
            .headers(self.session_headers()?))
    }

    fn session_headers(&self) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        for (name, value) in self.session.headers() {
            headers.insert(header_name(name)?, secret(name, value.expose_secret())?);
        }
        let cookies = self.session.cookies().expose_secret();
        if !cookies.is_empty() {
            headers.insert(header::COOKIE, secret("cookie", cookies)?);
        }
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("application/json, text/plain, */*"),
        );
        // The web app generates these two for every request.
        headers.insert(
            HeaderName::from_static("message-id"),
            secret("message-id", &Uuid::new_v4().to_string())?,
        );
        headers.insert(
            HeaderName::from_static("request-timestamp"),
            secret("request-timestamp", &request_timestamp(&now_in_colombia()))?,
        );
        Ok(headers)
    }
}

async fn send<T: DeserializeOwned>(request: RequestBuilder) -> Result<T> {
    let response = request.send().await.map_err(Error::Network)?;
    read(response).await
}

fn header_name(name: &str) -> Result<HeaderName> {
    HeaderName::try_from(name).map_err(|_| invalid_header(name))
}

/// Builds a header value that `Debug` output and HTTP/2 compression tables
/// treat as sensitive.
fn secret(name: &str, value: &str) -> Result<HeaderValue> {
    let mut value = HeaderValue::from_str(value).map_err(|_| invalid_header(name))?;
    value.set_sensitive(true);
    Ok(value)
}

fn invalid_header(name: &str) -> Error {
    Error::InvalidHeader {
        name: name.to_owned(),
    }
}

/// Formats a moment as the web app does, e.g. `2026-01-31 08:05:09:042`.
fn request_timestamp(now: &ZonedDateTime) -> String {
    format!(
        "{}:{:03}",
        now.strftime("%Y-%m-%d %H:%M:%S"),
        now.millisecond()
    )
}

async fn read<T: DeserializeOwned>(response: Response) -> Result<T> {
    let status = response.status();
    tracing::debug!(path = response.url().path(), %status, "the bank answered");
    let body = response.text().await.map_err(Error::Network)?;
    if !status.is_success() {
        return Err(rejection(status, &body));
    }
    if serde_json::from_str::<serde::de::IgnoredAny>(&body).is_err() {
        return Err(Error::NotJson {
            status: status.as_u16(),
        });
    }
    let deserializer = &mut serde_json::Deserializer::from_str(&body);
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

fn rejection(status: StatusCode, body: &str) -> Error {
    if status == StatusCode::UNAUTHORIZED {
        return Error::SessionExpired;
    }
    let Ok(body) = serde_json::from_str::<Value>(body) else {
        return Error::NotJson {
            status: status.as_u16(),
        };
    };
    let message = rejection_message(&body);
    let lowercase = message.to_lowercase();
    if EXPIRED_FRAGMENTS
        .iter()
        .any(|fragment| lowercase.contains(fragment))
    {
        return Error::SessionExpired;
    }
    Error::Rejected {
        status: status.as_u16(),
        message,
    }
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
    .unwrap_or("sin explicación")
    .to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_the_timestamp_like_the_web_app() {
        let moment = civil::date(2026, 1, 31)
            .at(8, 5, 9, 42_000_000)
            .to_zoned_datetime(tz::offset(-5).to_time_zone())
            .unwrap();

        assert_eq!(request_timestamp(&moment), "2026-01-31 08:05:09:042");
    }

    #[test]
    fn reads_the_explanation_nested_in_the_error() {
        let nested = json!({"title": "Atención", "description": "Intenta más tarde"});
        let body = json!({"errors": [{"reason": "BP001", "message": nested.to_string()}]});

        let error = rejection(StatusCode::CONFLICT, &body.to_string());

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
            (json!({}), "sin explicación"),
        ];
        for (body, expected) in cases {
            assert_eq!(rejection_message(&body), expected);
        }
    }

    #[test]
    fn recognizes_an_expired_session() {
        assert!(matches!(
            rejection(StatusCode::UNAUTHORIZED, "<html>"),
            Error::SessionExpired
        ));
        let body = json!({"message": "Token inválido"}).to_string();
        assert!(matches!(
            rejection(StatusCode::FORBIDDEN, &body),
            Error::SessionExpired
        ));
    }

    #[test]
    fn a_block_page_is_not_mistaken_for_an_expired_session() {
        assert!(matches!(
            rejection(StatusCode::FORBIDDEN, "<html>Access denied</html>"),
            Error::NotJson { status: 403 }
        ));
    }

    #[test]
    fn debug_output_hides_the_session() {
        let session = Session::new(
            [("authorization".to_owned(), "Bearer fake-token".to_owned())],
            "sid=fake-cookie".to_owned(),
        );
        let client = BankClient::new(session, api_url()).unwrap();

        let output = format!("{client:?} {:?}", client.session_headers().unwrap());

        assert!(!output.contains("fake-"), "{output}");
    }
}
