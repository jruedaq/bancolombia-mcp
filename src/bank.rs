//! Read-only queries to the bank through the browser.

use jiff::civil::Date;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de};

use crate::{
    client::{BankClient, Query},
    error::{Error, Result},
    model::{Account, AccountKind, AccountQuery, Period, Transaction, amount},
    session::SessionStore,
};

/// Keeps a misbehaving API from trapping us in an endless loop.
const MAX_PAGES: u32 = 200;

/// Fragments of the error the bank answers with, in lowercase, when a search
/// has no results.
const NO_RESULTS_FRAGMENTS: &[&str] = &["no tienes movimientos", "no encontrados"];

/// The bank as seen by the CLI and the MCP server.
#[derive(Debug, Clone)]
pub struct Bank {
    store: SessionStore,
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
        Self { store }
    }

    pub async fn accounts(&self) -> Result<Vec<Account>> {
        let client = self.connect()?.ok_or(Error::NoSession)?;
        let result = fetch_accounts(&client).await;
        self.settle(&client, result).await
    }

    pub async fn statement(&self, account: &AccountQuery, period: Period) -> Result<Statement> {
        let client = self.connect()?.ok_or(Error::NoSession)?;
        let result = fetch_statement(&client, account, period).await;
        self.settle(&client, result).await
    }

    /// Whether the browser is there to query the bank. Does not contact it.
    pub async fn is_connected(&self) -> Result<bool> {
        let Some(client) = self.connect()? else {
            return Ok(false);
        };
        let connected = client.is_connected().await;
        if !connected {
            self.store.forget(client.session())?;
        }
        Ok(connected)
    }

    /// Makes the browser forget the session. Reports whether there was one.
    pub async fn disconnect(&self) -> Result<bool> {
        let Some(client) = self.connect()? else {
            return Ok(false);
        };
        let closed = client.close().await.is_ok();
        self.store.forget(client.session())?;
        Ok(closed)
    }

    fn connect(&self) -> Result<Option<BankClient>> {
        Ok(self.store.load()?.map(BankClient::new))
    }

    /// Disconnects from the browser if the bank no longer accepts the session,
    /// so that the next login starts over.
    async fn settle<T>(&self, client: &BankClient, result: Result<T>) -> Result<T> {
        if matches!(result, Err(Error::SessionEnded)) {
            // It may be gone already, which is the other way a session ends.
            let _ = client.close().await;
            if let Err(error) = self.store.forget(client.session()) {
                tracing::warn!(%error, "could not delete the stored session");
            }
        }
        result
    }
}

async fn fetch_accounts(client: &BankClient) -> Result<Vec<Account>> {
    let response: AccountsResponse = client.query(Query::Accounts).await?;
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
        let query = Query::Transactions {
            number: account.number.clone(),
            bank_type: account.bank_type.clone(),
            from: period.from,
            to: period.to,
            page,
        };
        let batch = match client.query(query).await {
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
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::FakeBrowser;

    const CHECKING: &str = "20000005678";

    type Response = (u16, Value);

    /// Logs in to a bank with two accounts, where `pages` are the answers to
    /// each search of transactions.
    fn browser_with(pages: impl Into<Vec<Response>>) -> FakeBrowser {
        let mut pages = pages.into().into_iter();
        FakeBrowser::with_bank(move |question| match question["query"].as_str() {
            Some("accounts") => accounts(),
            _ => pages.next().expect("bcol asked for too many pages"),
        })
    }

    fn bank(browser: &FakeBrowser) -> Bank {
        Bank::new(browser.store.clone())
    }

    async fn january_of(account: &str, browser: &FakeBrowser) -> Statement {
        let january = Period {
            from: date(2026, 1, 1),
            to: date(2026, 1, 31),
        };
        let account = account.parse().unwrap();
        bank(browser).statement(&account, january).await.unwrap()
    }

    fn accounts() -> Response {
        let accounts = json!([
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
        ]);
        (200, json!({"data": {"accounts": accounts}}))
    }

    fn page(transactions: impl Into<Vec<Value>>) -> Response {
        (200, json!({"data": {"transactions": transactions.into()}}))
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

    fn no_results() -> Response {
        let nested = json!({"description": "En este periodo no tienes movimientos."});
        (409, json!({"errors": [{"message": nested.to_string()}]}))
    }

    #[tokio::test]
    async fn lists_accounts() {
        let accounts = bank(&browser_with([])).accounts().await.unwrap();

        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[0].name, "Cuenta de ahorros");
        assert_eq!(accounts[0].available, dec!(1234567.89));
        assert_eq!(accounts[1].kind, AccountKind::Checking);
        assert_eq!(accounts[1].currency, "COP");
    }

    #[tokio::test]
    async fn follows_every_page_until_there_are_no_more_results() {
        let browser = browser_with([
            page([
                movement("2026/01/31", "PAGO NOMINA", 3_000_000.0, "DEBITO"),
                movement("2026/01/15", " COMPRA ", -45_900.5, "CREDITO"),
            ]),
            page([movement("2026/01/01", "RETIRO", -200_000.0, "CREDITO")]),
            no_results(),
        ]);

        let statement = january_of("5678", &browser).await;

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
        let search = |page: u32| {
            json!({
                "query": "transactions",
                "number": CHECKING,
                "type": "CUENTA_CORRIENTE",
                "from": "2026-01-01",
                "to": "2026-01-31",
                "page": page,
            })
        };
        let accounts = json!({"query": "accounts"});
        assert_eq!(
            browser.questions(),
            [accounts, search(1), search(2), search(3)]
        );
    }

    #[tokio::test]
    async fn stops_when_the_bank_repeats_the_last_page() {
        let only = page([movement("2026/01/15", "COMPRA", -10.0, "CREDITO")]);
        let browser = browser_with([only.clone(), only]);

        let statement = january_of("1234", &browser).await;

        assert_eq!(statement.transactions.len(), 1);
    }

    #[tokio::test]
    async fn no_movements_is_not_an_error() {
        let browser = browser_with([no_results()]);

        let statement = january_of("1234", &browser).await;

        assert!(statement.transactions.is_empty());
    }

    #[tokio::test]
    async fn an_expired_session_is_forgotten() {
        let browser = FakeBrowser::with_bank(|_| (401, json!({})));

        let error = bank(&browser).accounts().await.unwrap_err();

        assert!(matches!(error, Error::SessionEnded), "{error:?}");
        assert_eq!(error.exit_code(), 3);
        assert!(browser.was_dismissed());
        assert!(browser.store.load().unwrap().is_none());
        assert!(matches!(
            bank(&browser).accounts().await,
            Err(Error::NoSession)
        ));
    }

    #[tokio::test]
    async fn other_failures_keep_the_session() {
        let failure = json!({"message": "Intenta más tarde"});
        let browser = FakeBrowser::with_bank(move |_| (502, failure.clone()));

        let error = bank(&browser).accounts().await.unwrap_err();

        assert!(matches!(error, Error::Rejected { status: 502, .. }));
        assert!(bank(&browser).is_connected().await.unwrap());
    }

    #[tokio::test]
    async fn format_changes_are_reported_without_personal_data() {
        let browser = FakeBrowser::with_bank(|_| {
            let account = json!({
                "type": "CUENTA_DE_AHORRO",
                "number": 10_000_001_234_u64,
                "name": "Cuenta",
                "balances": {"available": 1},
            });
            (200, json!({"data": {"accounts": [account]}}))
        });

        let error = bank(&browser).accounts().await.unwrap_err();

        let text = format!("{error} {error:?}");
        assert!(text.contains("data.accounts[0].number"), "{text}");
        assert!(!text.contains("10000001234"), "{text}");
    }

    #[tokio::test]
    async fn disconnects_from_the_browser() {
        let browser = browser_with([]);
        let bank = bank(&browser);

        assert!(bank.is_connected().await.unwrap());
        assert!(bank.disconnect().await.unwrap());

        assert!(browser.was_dismissed());
        assert!(!bank.is_connected().await.unwrap());
        assert!(!bank.disconnect().await.unwrap());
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
