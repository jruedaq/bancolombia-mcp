//! Read-only queries to the bank with the stored session.

use jiff::civil::Date;
use reqwest::Url;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de};
use serde_json::{Value, json};

use crate::{
    client::{BankClient, api_url},
    error::{Error, Result},
    model::{Account, AccountKind, AccountQuery, Period, Transaction, amount},
    session::SessionStore,
};

pub const ACCOUNTS_PATH: &str =
    "/ch-ms-deposits/hybrid/accounts/customization/consolidated-balance";
pub const TRANSACTIONS_PATH: &str = "/ch-ms-deposits/account/transactions";

/// Keeps a misbehaving API from trapping us in an endless loop.
const MAX_PAGES: u32 = 200;

/// Fragments of the error the bank answers with, in lowercase, when a search
/// has no results.
const NO_RESULTS_FRAGMENTS: &[&str] = &["no tienes movimientos", "no encontrados"];

/// The bank as seen by the CLI and the MCP server.
#[derive(Debug, Clone)]
pub struct Bank {
    store: SessionStore,
    api: Url,
}

/// The movements of one account.
#[derive(Debug, Clone)]
pub struct Statement {
    pub account: Account,
    pub period: Period,
    pub transactions: Vec<Transaction>,
}

impl Bank {
    pub fn new(store: SessionStore) -> Self {
        Self {
            store,
            api: api_url(),
        }
    }

    pub async fn accounts(&self) -> Result<Vec<Account>> {
        let client = self.connect()?;
        let result = fetch_accounts(&client).await;
        self.settle(&client, result)
    }

    pub async fn statement(&self, account: &AccountQuery, period: Period) -> Result<Statement> {
        let client = self.connect()?;
        let result = fetch_statement(&client, account, period).await;
        self.settle(&client, result)
    }

    fn connect(&self) -> Result<BankClient> {
        let session = self.store.load()?.ok_or(Error::NoSession)?;
        BankClient::new(session, self.api.clone())
    }

    /// Keeps the stored session in step with what the bank just said about it.
    fn settle<T>(&self, client: &BankClient, result: Result<T>) -> Result<T> {
        let updated = match &result {
            Ok(_) => self.store.touch(client.session()),
            Err(Error::SessionExpired) => self.store.forget(client.session()),
            Err(_) => Ok(()),
        };
        if let Err(error) = updated {
            tracing::warn!(%error, "could not update the stored session");
        }
        result
    }
}

async fn fetch_accounts(client: &BankClient) -> Result<Vec<Account>> {
    let response: AccountsResponse = client.get(ACCOUNTS_PATH).await?;
    Ok(response.data.accounts.into_iter().map(Into::into).collect())
}

async fn fetch_statement(
    client: &BankClient,
    query: &AccountQuery,
    period: Period,
) -> Result<Statement> {
    let accounts = fetch_accounts(client).await?;
    let account = query.find(&accounts)?.clone();
    let transactions = fetch_transactions(client, &account, period).await?;
    Ok(Statement {
        account,
        period,
        transactions,
    })
}

async fn fetch_transactions(
    client: &BankClient,
    account: &Account,
    period: Period,
) -> Result<Vec<Transaction>> {
    let mut transactions = Vec::new();
    let mut previous = Vec::new();
    for page in 1..=MAX_PAGES {
        let request = transactions_request(account, period, page);
        let batch = match client.post(TRANSACTIONS_PATH, &request).await {
            Ok(TransactionsResponse { data }) => data.transactions,
            Err(Error::Rejected { message, .. }) if means_no_results(&message) => Vec::new(),
            Err(error) => return Err(error),
        };
        // Asking for a page past the end could also repeat the last one.
        if batch.is_empty() || batch == previous {
            return Ok(transactions);
        }
        transactions.extend(batch.iter().cloned().map(Transaction::from));
        previous = batch;
    }
    Err(Error::TooManyTransactions)
}

fn transactions_request(account: &Account, period: Period, page: u32) -> Value {
    let format = |date: Date| date.strftime("%Y/%m/%d").to_string();
    json!({
        "account": {"number": account.number, "type": account.bank_type},
        "pagination": {"key": page},
        "filter": {
            "dateFrom": format(period.from),
            "dateTo": format(period.to),
            "description": "",
        },
    })
}

fn means_no_results(message: &str) -> bool {
    let message = message.to_lowercase();
    NO_RESULTS_FRAGMENTS
        .iter()
        .any(|fragment| message.contains(fragment))
}

#[derive(Deserialize)]
struct AccountsResponse {
    data: AccountsData,
}

#[derive(Deserialize)]
struct AccountsData {
    accounts: Vec<RawAccount>,
}

#[derive(Deserialize)]
struct RawAccount {
    #[serde(rename = "type")]
    bank_type: String,
    number: String,
    name: String,
    #[serde(default = "pesos")]
    currency: String,
    balances: RawBalances,
}

#[derive(Deserialize)]
struct RawBalances {
    #[serde(deserialize_with = "amount::deserialize")]
    available: Decimal,
}

fn pesos() -> String {
    "COP".to_owned()
}

impl From<RawAccount> for Account {
    fn from(raw: RawAccount) -> Self {
        Self {
            number: raw.number,
            name: clean(&raw.name),
            kind: AccountKind::from_bank_type(&raw.bank_type),
            currency: raw.currency,
            available: raw.balances.available,
            bank_type: raw.bank_type,
        }
    }
}

#[derive(Deserialize)]
struct TransactionsResponse {
    data: TransactionsData,
}

#[derive(Deserialize)]
struct TransactionsData {
    transactions: Vec<RawTransaction>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct RawTransaction {
    #[serde(rename = "transactionDate", deserialize_with = "bank_date")]
    date: Date,
    description: String,
    #[serde(deserialize_with = "amount::deserialize")]
    amount: Decimal,
    #[serde(rename = "type")]
    direction: String,
    reference1: Option<String>,
}

impl From<RawTransaction> for Transaction {
    fn from(raw: RawTransaction) -> Self {
        Self {
            date: raw.date,
            description: clean(&raw.description),
            amount: signed_amount(raw.amount, &raw.direction),
            reference: raw
                .reference1
                .map(|reference| clean(&reference))
                .filter(|reference| !reference.is_empty()),
        }
    }
}

/// Removes control characters, which could manipulate the terminal: third
/// parties write part of these texts.
fn clean(text: &str) -> String {
    let printable: String = text.chars().filter(|c| !c.is_control()).collect();
    printable.trim().to_owned()
}

/// Makes the amount positive when money came in and negative when it went out.
///
/// The bank labels movements from its own side of the books: `DEBITO` is money
/// that comes into the customer's account. A negative amount always means that
/// money went out, whatever the label says.
fn signed_amount(amount: Decimal, direction: &str) -> Decimal {
    if amount.is_sign_negative() || direction == "DEBITO" {
        amount
    } else {
        -amount
    }
}

/// Reads dates such as `2026/01/31`.
fn bank_date<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Date, D::Error> {
    let text = String::deserialize(deserializer)?.replace('-', "/");
    let day = text.get(..10).unwrap_or(&text);
    Date::strptime("%Y/%m/%d", day).map_err(|_| de::Error::custom("unexpected date format"))
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use rust_decimal::dec;
    use wiremock::{
        Mock, MockServer, Request, ResponseTemplate,
        matchers::{body_partial_json, header, method, path},
    };

    use super::*;
    use crate::session::Session;

    const CHECKING: &str = "20000005678";

    struct FakeBank {
        server: MockServer,
        store: SessionStore,
        _dir: tempfile::TempDir,
    }

    impl FakeBank {
        async fn start() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = SessionStore::at(dir.path());
            let session = Session::new(
                [("authorization".to_owned(), "Bearer fake-token".to_owned())],
                "sid=fake-cookie".to_owned(),
            );
            store.save(&session).unwrap();
            Self {
                server: MockServer::start().await,
                store,
                _dir: dir,
            }
        }

        fn bank(&self) -> Bank {
            Bank {
                store: self.store.clone(),
                api: self.server.uri().parse().unwrap(),
            }
        }

        async fn january_of(&self, account: &str) -> Statement {
            let january = Period {
                from: date(2026, 1, 1),
                to: date(2026, 1, 31),
            };
            let account = account.parse().unwrap();
            self.bank().statement(&account, january).await.unwrap()
        }

        async fn serve_accounts(&self) {
            Mock::given(method("GET"))
                .and(path(ACCOUNTS_PATH))
                .and(header("authorization", "Bearer fake-token"))
                .and(header("cookie", "sid=fake-cookie"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "data": {"accounts": [
                        {
                            "type": "CUENTA_DE_AHORRO",
                            "number": "10000001234",
                            "name": "Cuenta de ahorros ",
                            "currency": "COP",
                            "balances": {"available": 1_234_567.89},
                        },
                        {
                            "type": "CUENTA_CORRIENTE",
                            "number": CHECKING,
                            "name": "Cuenta corriente",
                            "balances": {"available": 0},
                        },
                    ]},
                })))
                .mount(&self.server)
                .await;
        }

        async fn serve_page(&self, page: u32, response: ResponseTemplate) {
            Mock::given(method("POST"))
                .and(path(TRANSACTIONS_PATH))
                .and(body_partial_json(json!({"pagination": {"key": page}})))
                .respond_with(response)
                .mount(&self.server)
                .await;
        }

        async fn requested_pages(&self) -> Vec<Value> {
            let requests = self.server.received_requests().await.unwrap();
            requests
                .iter()
                .filter(|request| request.url.path() == TRANSACTIONS_PATH)
                .map(|request: &Request| request.body_json().unwrap())
                .collect()
        }
    }

    fn page(transactions: Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"data": {"transactions": transactions}}))
    }

    fn movement(day: &str, description: &str, amount: f64, kind: &str) -> Value {
        json!({
            "transactionDate": day,
            "description": description,
            "amount": amount,
            "type": kind,
            "reference1": null,
        })
    }

    fn no_results() -> ResponseTemplate {
        let nested = json!({"description": "En este periodo no tienes movimientos."});
        ResponseTemplate::new(409)
            .set_body_json(json!({"errors": [{"message": nested.to_string()}]}))
    }

    #[tokio::test]
    async fn lists_accounts() {
        let fake = FakeBank::start().await;
        fake.serve_accounts().await;

        let accounts = fake.bank().accounts().await.unwrap();

        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[0].name, "Cuenta de ahorros");
        assert_eq!(accounts[0].available, dec!(1234567.89));
        assert_eq!(accounts[1].kind, AccountKind::Checking);
        assert_eq!(accounts[1].currency, "COP");
    }

    #[tokio::test]
    async fn follows_every_page_until_there_are_no_more_results() {
        let fake = FakeBank::start().await;
        fake.serve_accounts().await;
        let first = json!([
            movement("2026/01/31", "PAGO NOMINA", 3_000_000.0, "DEBITO"),
            movement("2026/01/15", " COMPRA ", -45_900.5, "CREDITO"),
        ]);
        let second = json!([movement("2026/01/01", "RETIRO", -200_000.0, "CREDITO")]);
        fake.serve_page(1, page(first)).await;
        fake.serve_page(2, page(second)).await;
        fake.serve_page(3, no_results()).await;

        let statement = fake.january_of("5678").await;

        let summary: Vec<_> = statement
            .transactions
            .iter()
            .map(|t| (t.date, t.description.as_str(), t.amount))
            .collect();
        assert_eq!(
            summary,
            [
                (date(2026, 1, 31), "PAGO NOMINA", dec!(3000000)),
                (date(2026, 1, 15), "COMPRA", dec!(-45900.5)),
                (date(2026, 1, 1), "RETIRO", dec!(-200000)),
            ]
        );
        let requests = fake.requested_pages().await;
        assert_eq!(requests.len(), 3);
        assert_eq!(
            requests[0],
            json!({
                "account": {"number": CHECKING, "type": "CUENTA_CORRIENTE"},
                "pagination": {"key": 1},
                "filter": {
                    "dateFrom": "2026/01/01",
                    "dateTo": "2026/01/31",
                    "description": "",
                },
            })
        );
    }

    #[tokio::test]
    async fn stops_when_the_bank_repeats_the_last_page() {
        let fake = FakeBank::start().await;
        fake.serve_accounts().await;
        let only = json!([movement("2026/01/15", "COMPRA", -10.0, "CREDITO")]);
        fake.serve_page(1, page(only.clone())).await;
        fake.serve_page(2, page(only)).await;

        let statement = fake.january_of("1234").await;

        assert_eq!(statement.transactions.len(), 1);
        assert_eq!(fake.requested_pages().await.len(), 2);
    }

    #[tokio::test]
    async fn no_movements_is_not_an_error() {
        let fake = FakeBank::start().await;
        fake.serve_accounts().await;
        fake.serve_page(1, no_results()).await;

        let statement = fake.january_of("1234").await;

        assert!(statement.transactions.is_empty());
    }

    #[tokio::test]
    async fn an_expired_session_is_deleted() {
        let fake = FakeBank::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string("{}"))
            .mount(&fake.server)
            .await;

        let error = fake.bank().accounts().await.unwrap_err();

        assert!(matches!(error, Error::SessionExpired), "{error:?}");
        assert_eq!(error.exit_code(), 3);
        assert!(fake.store.load().unwrap().is_none());
        assert!(matches!(
            fake.bank().accounts().await,
            Err(Error::NoSession)
        ));
    }

    #[tokio::test]
    async fn other_failures_keep_the_session() {
        let fake = FakeBank::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(502).set_body_json(json!({"message": "Intenta más tarde"})),
            )
            .mount(&fake.server)
            .await;

        let error = fake.bank().accounts().await.unwrap_err();

        assert!(matches!(error, Error::Rejected { status: 502, .. }));
        assert!(fake.store.load().unwrap().is_some());
    }

    #[tokio::test]
    async fn format_changes_are_reported_without_personal_data() {
        let fake = FakeBank::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": {"accounts": [{
                    "type": "CUENTA_DE_AHORRO",
                    "number": 10_000_001_234_u64,
                    "name": "Cuenta",
                    "balances": {"available": 1},
                }]},
            })))
            .mount(&fake.server)
            .await;

        let error = fake.bank().accounts().await.unwrap_err();

        let text = format!("{error} {error:?}");
        assert!(text.contains("data.accounts[0].number"), "{text}");
        assert!(!text.contains("10000001234"), "{text}");
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let fake = FakeBank::start().await;
        let other = MockServer::start().await;
        let redirect = ResponseTemplate::new(302).insert_header("location", other.uri());
        Mock::given(method("GET"))
            .respond_with(redirect)
            .mount(&fake.server)
            .await;

        assert!(fake.bank().accounts().await.is_err());
        assert!(other.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn amounts_are_signed_from_the_customers_side() {
        let cases = [
            (dec!(100), "DEBITO", dec!(100)),
            (dec!(100), "CREDITO", dec!(-100)),
            (dec!(-100), "CREDITO", dec!(-100)),
            (dec!(-100), "DEBITO", dec!(-100)),
        ];
        for (amount, direction, expected) in cases {
            assert_eq!(signed_amount(amount, direction), expected);
        }
    }

    #[test]
    fn texts_cannot_manipulate_the_terminal() {
        assert_eq!(clean(" Café\u{1b}[2J\r\n y más\t"), "Café[2J y más");
    }

    #[test]
    fn dates_are_the_ones_the_bank_wrote() {
        let read = |text: &str| bank_date(Value::from(text)).ok();

        assert_eq!(read("2026/01/05"), Some(date(2026, 1, 5)));
        assert_eq!(read("2026-01-05"), Some(date(2026, 1, 5)));
        assert_eq!(read("2026/01/05 23:59:59"), Some(date(2026, 1, 5)));
        assert_eq!(read("05/01/2026"), None);
        assert_eq!(read(""), None);
    }
}
