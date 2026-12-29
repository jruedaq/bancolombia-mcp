//! Read-only queries to the bank through the browser.

use jiff::{ToSpan as _, civil::Date};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de};
use serde_json::Value;

use crate::{
    client::{BankClient, Query, today_in_colombia},
    error::{Error, Result},
    model::{Account, AccountKind, AccountQuery, Amounts, Period, Transaction, amount},
    session::SessionStore,
};

/// Keeps a misbehaving API from trapping us in an endless loop.
const MAX_PAGES: u32 = 200;

/// Full pages have 20 transactions today. If that changes, it will surely be to
/// another round number, so any other size belongs to the last page.
const PAGE_SIZE_STEP: usize = 5;

/// How far back the bank shows transactions. It does not say so when a search
/// starts earlier.
const HISTORY_DAYS: i64 = 120;

pub const HISTORY_NOTE: &str =
    "The bank only shows about the last 4 months, so older transactions may be missing.";

/// The bank's codes for the products that have their own query.
const CARD: &str = "TARJETA";
const FUND: &str = "FIDUCIARIO";

/// Fragments of the error the bank answers with, in lowercase, when a search
/// has no results.
const NO_RESULTS_FRAGMENTS: &[&str] = &["no tienes movimientos", "no encontrados"];

/// The bank as seen by the CLI and the MCP server.
#[derive(Debug, Clone)]
pub struct Bank {
    store: SessionStore,
}

/// What the customer has at the bank.
#[derive(Debug, Clone)]
pub struct Products {
    /// Including credit cards and investment funds.
    pub accounts: Vec<Account>,
    /// Names of those without a balance: `bcol` does not know how to ask for it,
    /// or the bank did not answer.
    pub others: Vec<String>,
}

impl Products {
    /// Names what the accounts leave out, if anything.
    pub fn note(&self) -> Option<String> {
        let names: Vec<_> = self
            .others
            .chunk_by(|a, b| a == b)
            .map(|same| match same.len() {
                1 => same[0].clone(),
                count => format!("{} ({count})", same[0]),
            })
            .collect();
        (!names.is_empty()).then(|| {
            let names = names.join(", ");
            format!("bcol could not get the balance of your other products: {names}.")
        })
    }
}

/// The movements of one account.
#[derive(Debug, Clone)]
pub struct Statement {
    pub account: Account,
    pub period: Period,
    pub transactions: Vec<Transaction>,
    /// What the customer should know about these results.
    pub note: Option<&'static str>,
}

impl Bank {
    pub fn new(store: SessionStore) -> Self {
        Self { store }
    }

    pub async fn products(&self) -> Result<Products> {
        let client = self.connect()?.ok_or(Error::NoSession)?;
        let result = fetch_products(&client).await;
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

async fn fetch_products(client: &BankClient) -> Result<Products> {
    let (mut accounts, mut others) = fetch_accounts(client).await?;
    for code in [CARD, FUND] {
        if others.iter().all(|product| product.bank_type != code) {
            continue;
        }
        let found = match code {
            CARD => fetch_cards(client).await,
            _ => fetch_funds(client).await,
        };
        match found {
            Ok(found) if found.is_empty() => {}
            Ok(found) => {
                accounts.extend(found);
                others.retain(|product| product.bank_type != code);
            }
            Err(Error::SessionEnded) => return Err(Error::SessionEnded),
            // The accounts are still useful without them.
            Err(error) => tracing::warn!(%error, "could not get every balance"),
        }
    }
    Ok(Products {
        accounts,
        others: others.into_iter().map(|product| product.name).collect(),
    })
}

/// Lists the accounts, and the other products that the bank only mentions.
async fn fetch_accounts(client: &BankClient) -> Result<(Vec<Account>, Vec<OtherProduct>)> {
    let AccountsResponse { data } = client.query(Query::Accounts).await?;
    if data
        .errors
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        tracing::warn!("the bank reported errors, so some accounts may be missing");
    }
    let accounts = data.accounts.into_iter().map(Into::into).collect();
    Ok((accounts, other_products(&data.products)))
}

async fn fetch_cards(client: &BankClient) -> Result<Vec<Account>> {
    let CardsResponse { data } = client.query(Query::Cards).await?;
    if data.pagination["hasMoreRecords"] == true {
        tracing::warn!("the bank has more credit cards than it listed");
    }
    Ok(data.cards.into_iter().map(Into::into).collect())
}

async fn fetch_funds(client: &BankClient) -> Result<Vec<Account>> {
    let FundsResponse { data } = client.query(Query::Funds).await?;
    Ok(data.customer_funds.into_iter().map(Into::into).collect())
}

async fn fetch_statement(
    client: &BankClient,
    query: &AccountQuery,
    period: Period,
) -> Result<Statement> {
    let (accounts, _) = fetch_accounts(client).await?;
    let account = query.find(&accounts)?.clone();
    let transactions = fetch_transactions(client, &account, period).await?;
    let oldest_day = today_in_colombia().saturating_sub(HISTORY_DAYS.days());
    Ok(Statement {
        account,
        period,
        transactions,
        note: (period.from < oldest_day).then_some(HISTORY_NOTE),
    })
}

async fn fetch_transactions(
    client: &BankClient,
    account: &Account,
    period: Period,
) -> Result<Vec<Transaction>> {
    let mut found = Vec::new();
    let mut full_page = 0;
    for page in 1..=MAX_PAGES {
        let batch = match fetch_page(client, account, period, page).await {
            // The bank answers with a generic failure past the last page.
            Err(rejection @ Error::Rejected { .. }) if page > 1 => {
                if !is_complete(client, account, period, &found).await? {
                    return Err(rejection);
                }
                Vec::new()
            }
            answer => answer?,
        };
        let size = batch.len();
        // It could also repeat the last page, or send an empty one.
        let is_new = !found.ends_with(&batch);
        if is_new {
            found.extend(batch);
        }
        if !is_new || size < full_page || !size.is_multiple_of(PAGE_SIZE_STEP) {
            return Ok(found.into_iter().map(Into::into).collect());
        }
        full_page = size;
    }
    Err(Error::TooManyTransactions)
}

/// Checks that nothing is older than what was `found`, to tell the end of the
/// results from a real failure.
async fn is_complete(
    client: &BankClient,
    account: &Account,
    period: Period,
    found: &[RawTransaction],
) -> Result<bool> {
    let oldest_day = found.iter().map(|t| t.date).min().unwrap_or(period.to);
    let known = found.iter().filter(|t| t.date == oldest_day).count();
    let rest = Period {
        from: period.from,
        to: oldest_day,
    };
    Ok(fetch_page(client, account, rest, 1).await?.len() <= known)
}

/// Asks for some transactions of a period, from the newest to the oldest.
async fn fetch_page(
    client: &BankClient,
    account: &Account,
    period: Period,
    page: u32,
) -> Result<Vec<RawTransaction>> {
    let query = Query::Transactions {
        number: account.number.clone(),
        bank_type: account.bank_type.clone(),
        from: period.from,
        to: period.to,
        page,
    };
    match client.query(query).await {
        Ok(TransactionsResponse { data }) => Ok(data.transactions),
        Err(Error::Rejected { message, .. }) if means_no_results(&message) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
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
    /// Everything else, in groups.
    #[serde(default)]
    products: Value,
    /// What the bank could not load, if anything.
    #[serde(default)]
    errors: Value,
}

#[derive(Deserialize)]
struct RawAccount {
    #[serde(rename = "type")]
    bank_type: String,
    number: String,
    /// The one next to it, `name`, is who owns the account.
    #[serde(default, rename = "customName")]
    custom_name: Value,
    #[serde(default = "pesos")]
    currency: String,
    balances: RawBalances,
}

#[derive(Deserialize)]
struct RawBalances {
    #[serde(deserialize_with = "amount::deserialize")]
    available: Decimal,
    current: Option<RawAmount>,
}

/// For amounts that could be missing.
#[derive(Deserialize)]
struct RawAmount(#[serde(deserialize_with = "amount::deserialize")] Decimal);

/// A product that the bank lists without a number or a balance.
struct OtherProduct {
    bank_type: String,
    name: String,
}

/// Reads `[{"products": [{"type": "TARJETA", "description": "Personal Visa"}]}]`.
fn other_products(groups: &Value) -> Vec<OtherProduct> {
    let items = |list: &Value| list.as_array().cloned().unwrap_or_default();
    items(groups)
        .iter()
        .flat_map(|group| items(&group["products"]))
        .map(|product| OtherProduct {
            bank_type: product["type"].as_str().unwrap_or_default().to_owned(),
            name: clean(product["description"].as_str().unwrap_or_default()),
        })
        .filter(|product| !product.name.is_empty())
        .collect()
}

fn pesos() -> String {
    "COP".to_owned()
}

impl From<RawAccount> for Account {
    fn from(raw: RawAccount) -> Self {
        Self {
            number: raw.number,
            name: first_name([&raw.custom_name]),
            kind: AccountKind::from_bank_type(&raw.bank_type),
            currency: raw.currency,
            amounts: Amounts {
                available: Some(raw.balances.available),
                total: raw.balances.current.map(|RawAmount(amount)| amount),
                ..Amounts::default()
            },
            bank_type: raw.bank_type,
        }
    }
}

#[derive(Deserialize)]
struct CardsResponse {
    data: CardsData,
}

#[derive(Deserialize)]
struct CardsData {
    cards: Vec<RawCard>,
    #[serde(default)]
    pagination: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCard {
    #[serde(default)]
    custom_name: Value,
    /// Name of the product.
    #[serde(default)]
    description: Value,
    customer_card: RawCustomerCard,
}

#[derive(Deserialize)]
struct RawCustomerCard {
    number: RawCardNumber,
    balance: Vec<RawCardBalance>,
}

#[derive(Deserialize)]
struct RawCardNumber {
    /// As in `************1234`.
    masked: String,
}

#[derive(Deserialize)]
struct RawCardBalance {
    description: String,
    currency: String,
    #[serde(deserialize_with = "amount::deserialize")]
    amount: Decimal,
}

impl From<RawCard> for Account {
    fn from(raw: RawCard) -> Self {
        let RawCustomerCard { number, balance } = raw.customer_card;
        let find = |description: &str, currency: &str| {
            balance
                .iter()
                .find(|b| b.description == description && b.currency == currency)
                .map(|b| b.amount)
        };
        Self {
            number: format!("*{}", number.masked.trim_start_matches('*')),
            name: first_name([&raw.custom_name, &raw.description]),
            kind: AccountKind::CreditCard,
            currency: pesos(),
            amounts: Amounts {
                available: find("SALDO_DISPONIBLE", "COP"),
                total: None,
                owed: find("DEUDA_A_LA_FECHA", "COP"),
                owed_usd: find("DEUDA_A_LA_FECHA", "USD"),
            },
            bank_type: CARD.to_owned(),
        }
    }
}

#[derive(Deserialize)]
struct FundsResponse {
    data: FundsData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FundsData {
    customer_funds: Vec<RawFund>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFund {
    number: String,
    #[serde(default)]
    custom_name: Value,
    /// Name of the fund, unlike in an account.
    #[serde(default)]
    name: Value,
    #[serde(deserialize_with = "amount::deserialize")]
    available_balance: Decimal,
    total_balance: Option<RawAmount>,
}

impl From<RawFund> for Account {
    fn from(raw: RawFund) -> Self {
        Self {
            number: raw.number,
            name: first_name([&raw.custom_name, &raw.name]),
            kind: AccountKind::Investment,
            currency: pesos(),
            amounts: Amounts {
                available: Some(raw.available_balance),
                total: raw.total_balance.map(|RawAmount(amount)| amount),
                ..Amounts::default()
            },
            bank_type: FUND.to_owned(),
        }
    }
}

/// Chooses the first name that has some text.
fn first_name<const N: usize>(names: [&Value; N]) -> Option<String> {
    names
        .into_iter()
        .filter_map(Value::as_str)
        .map(clean)
        .find(|name| !name.is_empty())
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

    /// Logs in to a bank with every product, where `pages` are the answers to
    /// each search of transactions.
    fn browser_with(pages: impl Into<Vec<Response>>) -> FakeBrowser {
        let mut pages = pages.into().into_iter();
        FakeBrowser::with_bank(move |question| match question["query"].as_str() {
            Some("accounts") => accounts(),
            Some("cards") => cards(),
            Some("funds") => funds(),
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
                "name": "TITULAR DE PRUEBA",
                "customName": " Viajes ",
                "currency": "COP",
                "balances": {"available": 1_234_567.89, "current": 1_300_000},
            },
            {
                "type": "CUENTA_CORRIENTE",
                "number": CHECKING,
                "name": "TITULAR DE PRUEBA",
                "customName": null,
                "balances": {"available": 0},
            },
        ]);
        let product = |kind: &str, name: &str| json!({"type": kind, "description": name});
        let products = json!([
            {"group": 2, "products": [
                product("TARJETA", "Personal Visa"),
                product("TARJETA", "Personal Visa"),
                product("TARJETA", "e-Card Mastercard"),
            ]},
            {"group": 4, "products": [
                product("FIDUCIARIO", "Fiduciario "),
                product("OTRO", "Producto nuevo"),
            ]},
        ]);
        let data = json!({"accounts": accounts, "products": products, "errors": []});
        (200, json!({"data": data}))
    }

    fn cards() -> Response {
        let card = |name: Value, number: &str, balance: &[(&str, &str, f64)]| {
            let balance: Vec<_> = balance
                .iter()
                .map(|(description, currency, amount)| {
                    json!({"description": description, "currency": currency, "amount": amount})
                })
                .collect();
            json!({
                "customName": name,
                "description": "VISA DE PRUEBA",
                "customerCard": {
                    "balance": balance,
                    "number": {"enc": "fake+secret==", "masked": number},
                },
            })
        };
        let cards = json!([
            card(
                Value::Null,
                "************4321",
                &[
                    ("DEUDA_A_LA_FECHA", "COP", 250_000.5),
                    ("SALDO_DISPONIBLE", "COP", 3_000_000.0),
                ],
            ),
            card(
                "Compras en línea".into(),
                "************8765",
                &[
                    ("SALDO_DISPONIBLE", "COP", 1_000_000.0),
                    ("DEUDA_A_LA_FECHA", "COP", 0.0),
                    ("DEUDA_A_LA_FECHA", "USD", 12.5),
                ],
            ),
        ]);
        let pagination = json!({"hasMoreRecords": false});
        (
            200,
            json!({"data": {"cards": cards, "pagination": pagination}}),
        )
    }

    fn funds() -> Response {
        let fund = json!({
            "number": "0000000009876",
            "name": "FONDO DE PRUEBA",
            "nameHolder": "TITULAR DE PRUEBA",
            "customName": null,
            "availableBalance": "1500000.50",
            "totalBalance": "2000000.00",
        });
        (200, json!({"data": {"customerFunds": [fund]}}))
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

    /// Five movements, two of them on the oldest day.
    fn full_page() -> Response {
        page([
            movement("2026/01/31", "PAGO NOMINA", 3_000_000.0, "DEBITO"),
            movement("2026/01/15", " COMPRA ", -45_900.5, "CREDITO"),
            movement("2026/01/10", "COMPRA", -10.0, "CREDITO"),
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
        ])
    }

    fn no_results() -> Response {
        let nested = json!({"description": "Aún no tienes movimientos en este producto."});
        let reason = "Movimientos no encontrados";
        (
            400,
            json!({"errors": [{"reason": reason, "message": nested.to_string()}]}),
        )
    }

    /// How the bank answers both to its own failures and past the last page.
    fn rejection() -> Response {
        let message = "Por el momento no podemos continuar con tu solicitud.";
        (
            400,
            json!({"errors": [{"reason": "", "code": "999", "message": message}]}),
        )
    }

    fn search(from: &str, to: &str, page: u32) -> Value {
        json!({
            "query": "transactions",
            "number": CHECKING,
            "type": "CUENTA_CORRIENTE",
            "from": from,
            "to": to,
            "page": page,
        })
    }

    #[tokio::test]
    async fn lists_accounts() {
        let accounts = bank(&browser_with([])).products().await.unwrap().accounts;

        assert_eq!(accounts.len(), 5);
        assert_eq!(accounts[0].name.as_deref(), Some("Viajes"));
        assert_eq!(accounts[0].amounts.available, Some(dec!(1234567.89)));
        assert_eq!(accounts[0].amounts.total, Some(dec!(1300000)));
        assert_eq!(accounts[0].amounts.owed, None);
        assert_eq!(accounts[1].name, None);
        assert_eq!(accounts[1].kind, AccountKind::Checking);
        assert_eq!(accounts[1].currency, "COP");
        assert_eq!(accounts[1].amounts.total, None);
    }

    #[tokio::test]
    async fn lists_credit_cards_and_funds() {
        let accounts = bank(&browser_with([])).products().await.unwrap().accounts;

        let [.., visa, online, fund] = &accounts[..] else {
            panic!("{accounts:?}");
        };
        assert_eq!(visa.kind, AccountKind::CreditCard);
        assert_eq!(visa.number, "*4321");
        assert_eq!(visa.name.as_deref(), Some("VISA DE PRUEBA"));
        let expected = Amounts {
            available: Some(dec!(3000000)),
            owed: Some(dec!(250000.5)),
            ..Amounts::default()
        };
        assert_eq!(visa.amounts, expected);
        assert_eq!(online.name.as_deref(), Some("Compras en línea"));
        assert_eq!(online.amounts.owed_usd, Some(dec!(12.5)));
        assert_eq!(fund.kind, AccountKind::Investment);
        assert_eq!(fund.number, "0000000009876");
        assert_eq!(fund.name.as_deref(), Some("FONDO DE PRUEBA"));
        let expected = Amounts {
            available: Some(dec!(1500000.5)),
            total: Some(dec!(2000000)),
            ..Amounts::default()
        };
        assert_eq!(fund.amounts, expected);
    }

    #[tokio::test]
    async fn names_the_products_without_a_balance() {
        let products = bank(&browser_with([])).products().await.unwrap();
        assert_eq!(products.others, ["Producto nuevo"]);

        for failure in [
            rejection(),
            (200, json!({"data": {"cards": []}})),
            (200, json!({})),
        ] {
            let browser = FakeBrowser::with_bank(move |question| match &question["query"] {
                query if query == "accounts" => accounts(),
                query if query == "funds" => funds(),
                _ => failure.clone(),
            });

            let products = bank(&browser).products().await.unwrap();

            assert_eq!(products.accounts.len(), 3);
            assert_eq!(
                products.note().unwrap(),
                "bcol could not get the balance of your other products: \
                 Personal Visa (2), e-Card Mastercard, Producto nuevo."
            );
        }
    }

    #[tokio::test]
    async fn a_session_can_end_between_products() {
        let browser = FakeBrowser::with_bank(|question| {
            if question["query"] == "accounts" {
                return accounts();
            }
            (401, json!({}))
        });

        let result = bank(&browser).products().await;

        assert!(matches!(result, Err(Error::SessionEnded)), "{result:?}");
    }

    #[tokio::test]
    async fn accounts_do_not_depend_on_the_other_products() {
        for data in [
            json!({"accounts": []}),
            json!({"accounts": [], "products": null}),
            json!({"accounts": [], "products": [{"products": [{"description": null}]}, 1]}),
        ] {
            let browser = FakeBrowser::with_bank(move |_| (200, json!({"data": data})));

            let products = bank(&browser).products().await.unwrap();

            assert_eq!(products.note(), None);
        }
    }

    #[tokio::test]
    async fn follows_every_page_until_an_incomplete_one() {
        let last = page([movement("2026/01/01", "RETIRO", -200_000.0, "CREDITO")]);
        let browser = browser_with([full_page(), last]);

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
                (date(2026, 1, 10), "COMPRA", dec!(-10)),
                (date(2026, 1, 2), "COMPRA", dec!(-10)),
                (date(2026, 1, 2), "COMPRA", dec!(-10)),
                (date(2026, 1, 1), "RETIRO", dec!(-200000)),
            ]
        );
        assert_eq!(
            browser.questions(),
            [
                json!({"query": "accounts"}),
                search("2026-01-01", "2026-01-31", 1),
                search("2026-01-01", "2026-01-31", 2),
            ]
        );
    }

    #[tokio::test]
    async fn the_bank_rejects_what_comes_after_the_last_page() {
        let oldest_day = page([
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
        ]);
        let browser = browser_with([full_page(), rejection(), oldest_day]);

        let statement = january_of("5678", &browser).await;

        assert_eq!(statement.transactions.len(), 5);
        assert_eq!(
            browser.questions()[2..],
            [
                search("2026-01-01", "2026-01-31", 2),
                search("2026-01-01", "2026-01-02", 1),
            ]
        );
    }

    #[tokio::test]
    async fn never_hides_that_some_transactions_are_missing() {
        let more = page([
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
            movement("2026/01/02", "COMPRA", -10.0, "CREDITO"),
            movement("2026/01/01", "RETIRO", -200_000.0, "CREDITO"),
        ]);
        for answers in [
            vec![rejection()],
            vec![full_page(), rejection(), more],
            vec![full_page(), rejection(), rejection()],
        ] {
            let browser = browser_with(answers);
            let account = "5678".parse().unwrap();
            let period = Period {
                from: date(2026, 1, 1),
                to: date(2026, 1, 31),
            };

            let result = bank(&browser).statement(&account, period).await;

            assert!(matches!(result, Err(Error::Rejected { .. })), "{result:?}");
        }
    }

    #[tokio::test]
    async fn stops_when_the_bank_repeats_the_last_page() {
        let browser = browser_with([full_page(), full_page()]);

        let statement = january_of("1234", &browser).await;

        assert_eq!(statement.transactions.len(), 5);
    }

    #[tokio::test]
    async fn explains_that_the_bank_hides_old_transactions() {
        let today = today_in_colombia();
        let browser = browser_with([no_results(), no_results()]);
        let account = "1234".parse().unwrap();
        for (days, note) in [(120, None), (121, Some(HISTORY_NOTE))] {
            let from = today.saturating_sub(days.days());
            let period = Period { from, to: today };

            let statement = bank(&browser).statement(&account, period).await.unwrap();

            assert_eq!(statement.note, note);
        }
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

        let error = bank(&browser).products().await.unwrap_err();

        assert!(matches!(error, Error::SessionEnded), "{error:?}");
        assert_eq!(error.exit_code(), 3);
        assert!(browser.was_dismissed());
        assert!(browser.store.load().unwrap().is_none());
        assert!(matches!(
            bank(&browser).products().await,
            Err(Error::NoSession)
        ));
    }

    #[tokio::test]
    async fn other_failures_keep_the_session() {
        let failure = json!({"message": "Intenta más tarde"});
        let browser = FakeBrowser::with_bank(move |_| (502, failure.clone()));

        let error = bank(&browser).products().await.unwrap_err();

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

        let error = bank(&browser).products().await.unwrap_err();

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
