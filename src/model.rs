//! The customer's accounts and movements, in the form `bcol` works with.
//!
//! JSON, CSV and the MCP server all share the field names of these types.

use std::{collections::HashSet, str::FromStr};

use jiff::{ToSpan as _, civil::Date};
use rmcp::schemars::{self, JsonSchema};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::error::{Error, Result};

/// Fewer digits than this could match the wrong account by accident.
const MIN_ACCOUNT_DIGITS: usize = 4;

/// Numbers at least this long could be somebody's phone, identity document or
/// account.
const MIN_PERSONAL_DIGITS: usize = 7;

/// What people write between the digits of a long number.
const DIGIT_SEPARATORS: [char; 3] = ['-', '.', ' '];

const DEFAULT_PERIOD_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Savings,
    Checking,
    CreditCard,
    Investment,
    Other,
}

impl AccountKind {
    /// Interprets the bank's own codes, such as `CUENTA_DE_AHORRO`.
    pub fn from_bank_type(code: &str) -> Self {
        if code.contains("AHORRO") {
            Self::Savings
        } else if code.contains("CORRIENTE") {
            Self::Checking
        } else {
            Self::Other
        }
    }

    /// Name shown to the customer.
    pub fn label(self) -> &'static str {
        match self {
            Self::Savings => "Savings",
            Self::Checking => "Checking",
            Self::CreditCard => "Credit card",
            Self::Investment => "Investment",
            Self::Other => "Other",
        }
    }
}

/// The money in an account, or the debt of a credit card. What does not apply
/// or the bank does not say is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Amounts {
    /// What can be used right now. In a credit card that is credit, not money
    /// that the customer has.
    #[serde(serialize_with = "amount::serialize_optional")]
    #[schemars(with = "Option<f64>")]
    pub available: Option<Decimal>,
    /// Everything in the account, even what cannot be used right now.
    #[serde(serialize_with = "amount::serialize_optional")]
    #[schemars(with = "Option<f64>")]
    pub total: Option<Decimal>,
    /// What the customer owes on a credit card, in `currency`.
    #[serde(serialize_with = "amount::serialize_optional")]
    #[schemars(with = "Option<f64>")]
    pub owed: Option<Decimal>,
    /// What the customer owes on a credit card in US dollars, besides `owed`.
    #[serde(serialize_with = "amount::serialize_optional")]
    #[schemars(with = "Option<f64>")]
    pub owed_usd: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    /// The bank only gives the last digits of a credit card, as in `*1234`.
    pub number: String,
    /// Name that the customer gave to the account, or that of the product.
    pub name: Option<String>,
    pub kind: AccountKind,
    pub currency: String,
    #[serde(flatten)]
    pub amounts: Amounts,
    /// The bank's code for the kind of account, which it expects back when
    /// asked for movements.
    #[serde(skip)]
    pub bank_type: String,
}

impl Account {
    /// Enough for its owner to recognize the account, as in `*1234`.
    pub fn masked_number(&self) -> String {
        format!("*{}", ending(&digits(&self.number), MIN_ACCOUNT_DIGITS))
    }
}

/// An [`Account`] without its full number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Balance {
    /// Last digits of the account number, enough to tell it from the others.
    pub account: String,
    /// Name that the customer gave to the account, or that of the product.
    pub name: Option<String>,
    pub kind: AccountKind,
    pub currency: String,
    #[serde(flatten)]
    pub amounts: Amounts,
}

impl Balance {
    pub fn of(accounts: &[Account]) -> Vec<Self> {
        let numbers: Vec<_> = accounts.iter().map(|a| digits(&a.number)).collect();
        accounts
            .iter()
            .zip(shortest_endings(&numbers))
            .map(|(account, ending)| Self {
                account: ending.to_owned(),
                name: account.name.as_deref().map(mask_long_numbers),
                kind: account.kind,
                currency: account.currency.clone(),
                amounts: account.amounts.clone(),
            })
            .collect()
    }
}

/// Returns the ending of each number, with as few digits as it takes to tell
/// different numbers apart.
fn shortest_endings(numbers: &[String]) -> Vec<&str> {
    let count_distinct = |texts: &[&str]| texts.iter().collect::<HashSet<_>>().len();
    let whole: Vec<_> = numbers.iter().map(String::as_str).collect();
    let longest = numbers.iter().map(String::len).max().unwrap_or_default();
    (MIN_ACCOUNT_DIGITS..longest)
        .map(|length| -> Vec<_> { numbers.iter().map(|n| ending(n, length)).collect() })
        .find(|endings| count_distinct(endings) == count_distinct(&whole))
        .unwrap_or(whole)
}

fn ending(digits: &str, length: usize) -> &str {
    &digits[digits.len().saturating_sub(length)..]
}

fn digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

/// The whole number of an account, or enough of its last digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountQuery(String);

impl FromStr for AccountQuery {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let digits = digits(text);
        if digits.len() < MIN_ACCOUNT_DIGITS {
            return Err(Error::AccountTooShort);
        }
        Ok(Self(digits))
    }
}

impl AccountQuery {
    /// Finds the only account that matches.
    pub fn find<'a>(&self, accounts: &'a [Account]) -> Result<&'a Account> {
        let Self(wanted) = self;
        if let Some(account) = accounts.iter().find(|a| digits(&a.number) == *wanted) {
            return Ok(account);
        }
        let mut matches = accounts
            .iter()
            .filter(|account| digits(&account.number).ends_with(wanted));
        let query = || wanted.clone();
        let first = matches
            .next()
            .ok_or_else(|| Error::AccountNotFound { query: query() })?;
        if matches.any(|other| other.number != first.number) {
            return Err(Error::AmbiguousAccount { query: query() });
        }
        Ok(first)
    }
}

/// A range of dates that includes both ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Period {
    pub from: Date,
    pub to: Date,
}

impl Period {
    /// Ends `today` unless told otherwise, and starts 30 days before its end.
    pub fn new(from: Option<Date>, to: Option<Date>, today: Date) -> Result<Self> {
        let to = to.unwrap_or(today);
        let from = from.unwrap_or_else(|| to.saturating_sub(DEFAULT_PERIOD_DAYS.days()));
        if from > to {
            return Err(Error::InvalidPeriod { from, to });
        }
        Ok(Self { from, to })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Transaction {
    /// Day of the movement, as YYYY-MM-DD.
    #[schemars(with = "String")]
    pub date: Date,
    /// Text written by the bank or by a third party.
    pub description: String,
    /// Positive when money came in, negative when it went out.
    #[serde(serialize_with = "amount::serialize")]
    #[schemars(with = "f64")]
    pub amount: Decimal,
    pub reference: Option<String>,
}

impl Transaction {
    /// Shortens the long numbers in its texts, which often identify other people.
    pub fn masked(self) -> Self {
        Self {
            description: mask_long_numbers(&self.description),
            reference: self.reference.as_deref().map(mask_long_numbers),
            ..self
        }
    }
}

/// Leaves only the last digits of each long number, as in `*1234`.
fn mask_long_numbers(text: &str) -> String {
    let in_number = |c: &char| c.is_ascii_digit() || DIGIT_SEPARATORS.contains(c);
    let characters: Vec<_> = text.chars().collect();
    characters
        .chunk_by(|a, b| in_number(a) == in_number(b))
        .map(|run| {
            let run = String::from_iter(run);
            let digits = digits(&run);
            if digits.len() < MIN_PERSONAL_DIGITS {
                return run;
            }
            let masked = format!("*{}", ending(&digits, MIN_ACCOUNT_DIGITS));
            run.replace(run.trim_matches(DIGIT_SEPARATORS), &masked)
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Totals {
    /// Sum of the positive amounts.
    #[serde(serialize_with = "amount::serialize")]
    #[schemars(with = "f64")]
    pub money_in: Decimal,
    /// Sum of the negative amounts, as a positive number.
    #[serde(serialize_with = "amount::serialize")]
    #[schemars(with = "f64")]
    pub money_out: Decimal,
    /// `money_in` minus `money_out`.
    #[serde(serialize_with = "amount::serialize")]
    #[schemars(with = "f64")]
    pub net: Decimal,
}

impl Totals {
    pub fn of(transactions: &[Transaction]) -> Self {
        let net: Decimal = transactions.iter().map(|t| t.amount).sum();
        let money_in = transactions
            .iter()
            .map(|t| t.amount)
            .filter(Decimal::is_sign_positive)
            .sum();
        Self {
            money_in,
            money_out: money_in - net,
            net,
        }
    }
}

/// Converts between JSON numbers and exact decimals.
pub mod amount {
    use rust_decimal::Decimal;
    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer, de};
    use serde_json::{Number, Value};

    /// Reads a number, even if it comes as text. The shortest text form of a
    /// number matches what the bank wrote for any amount of up to 15 digits.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
        let text = match Value::deserialize(deserializer)? {
            Value::Number(number) => number.to_string(),
            Value::String(text) => text,
            _ => return Err(de::Error::custom("the amount is not a number")),
        };
        text.parse()
            .or_else(|_| Decimal::from_scientific(&text))
            .map_err(|_| de::Error::custom("the amount is out of range"))
    }

    pub fn serialize<S: Serializer>(amount: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
        let number: Number = amount
            .normalize()
            .to_string()
            .parse()
            .expect("a decimal is also a JSON number");
        number.serialize(serializer)
    }

    pub fn serialize_optional<S: Serializer>(
        amount: &Option<Decimal>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match amount {
            Some(amount) => serialize(amount, serializer),
            None => serializer.serialize_none(),
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use rust_decimal::dec;
    use serde_json::json;

    use super::*;

    fn account(number: &str) -> Account {
        Account {
            number: number.to_owned(),
            name: Some("Prueba".to_owned()),
            kind: AccountKind::Savings,
            currency: "COP".to_owned(),
            amounts: Amounts {
                available: Some(dec!(1500000.50)),
                ..Amounts::default()
            },
            bank_type: "CUENTA_DE_AHORRO".to_owned(),
        }
    }

    fn find<'a>(accounts: &'a [Account], query: &str) -> Result<&'a Account> {
        query.parse::<AccountQuery>()?.find(accounts)
    }

    #[test]
    fn interprets_the_kinds_of_account() {
        let cases = [
            ("CUENTA_DE_AHORRO", AccountKind::Savings),
            ("CUENTA_CORRIENTE", AccountKind::Checking),
            ("CUENTA_NUEVA", AccountKind::Other),
        ];
        for (code, expected) in cases {
            assert_eq!(AccountKind::from_bank_type(code), expected, "{code}");
        }
    }

    #[test]
    fn finds_an_account_by_its_last_digits() {
        let accounts = [account("10000001234"), account("20000005678")];

        for query in ["1234", "*1234", "00001234", "100-000012-34", "10000001234"] {
            let found = find(&accounts, query).unwrap();
            assert_eq!(found.number, "10000001234", "{query}");
        }
    }

    #[test]
    fn never_guesses_which_account_was_meant() {
        let accounts = [account("10000001234"), account("20000001234")];

        assert!(matches!(
            find(&accounts, "1234"),
            Err(Error::AmbiguousAccount { .. })
        ));
        assert!(matches!(
            find(&accounts, "9999"),
            Err(Error::AccountNotFound { .. })
        ));
        assert!(matches!(
            find(&accounts, "234"),
            Err(Error::AccountTooShort)
        ));
        assert!(find(&accounts, "20000001234").is_ok());
    }

    #[test]
    fn a_full_number_wins_over_longer_ones_with_the_same_ending() {
        let accounts = [account("991234"), account("1234")];
        assert_eq!(find(&accounts, "1234").unwrap().number, "1234");
    }

    #[test]
    fn a_number_listed_twice_is_still_one_account() {
        let accounts = [account("10000001234"), account("10000001234")];
        assert!(find(&accounts, "1234").is_ok());
    }

    #[test]
    fn balances_reveal_as_few_digits_as_possible() {
        let ids = |numbers: &[&str]| -> Vec<String> {
            let accounts: Vec<_> = numbers.iter().map(|n| account(n)).collect();
            let balances = Balance::of(&accounts);
            balances.into_iter().map(|b| b.account).collect()
        };

        assert_eq!(ids(&["10000001234", "20000005678"]), ["1234", "5678"]);
        assert_eq!(ids(&["10000011234", "20000021234"]), ["11234", "21234"]);
        assert_eq!(ids(&["10000001234", "10000001234"]), ["1234", "1234"]);
        assert_eq!(ids(&["123", "10000001234"]), ["123", "1234"]);
        assert!(ids(&[]).is_empty());
    }

    #[test]
    fn balances_shorten_the_number_in_a_name() {
        let named = Account {
            name: Some("Ahorro 100-000012-34".to_owned()),
            ..account("10000001234")
        };
        let balances = Balance::of(&[named]);
        assert_eq!(balances[0].name.as_deref(), Some("Ahorro *1234"));
    }

    #[test]
    fn balances_lead_back_to_their_account() {
        let accounts = [account("10000011234"), account("20000021234")];
        for (balance, account) in Balance::of(&accounts).iter().zip(&accounts) {
            assert_eq!(find(&accounts, &balance.account).unwrap(), account);
        }
    }

    #[test]
    fn periods_default_to_the_last_30_days() {
        let today = date(2026, 3, 15);

        let default = Period::new(None, None, today).unwrap();
        assert_eq!((default.from, default.to), (date(2026, 2, 13), today));

        let past = Period::new(None, Some(date(2026, 1, 31)), today).unwrap();
        assert_eq!(past.from, date(2026, 1, 1));

        assert!(matches!(
            Period::new(Some(date(2026, 3, 16)), None, today),
            Err(Error::InvalidPeriod { .. })
        ));
    }

    #[test]
    fn masked_transactions_keep_only_the_ending_of_long_numbers() {
        let cases = [
            ("TRANSF A NEQUI 9990001234", "TRANSF A NEQUI *1234"),
            ("CTA 100-000012-34, CC 9.990.005.678", "CTA *1234, CC *5678"),
            ("999 000 1234 - José", "*1234 - José"),
            ("1234567", "*4567"),
            ("PAGO PSE 123456", "PAGO PSE 123456"),
            ("CUOTA 1 DE 12 - 2026", "CUOTA 1 DE 12 - 2026"),
            ("", ""),
        ];
        for (text, expected) in cases {
            let transaction = Transaction {
                date: date(2026, 1, 5),
                description: text.to_owned(),
                amount: dec!(-1234567.89),
                reference: Some(text.to_owned()),
            };

            let masked = transaction.clone().masked();

            assert_eq!(masked.description, expected);
            assert_eq!(masked.reference.as_deref(), Some(expected));
            assert_eq!(masked.amount, transaction.amount);
        }
    }

    #[test]
    fn totals_separate_what_came_in_from_what_went_out() {
        let movement = |amount| Transaction {
            date: date(2026, 1, 5),
            description: String::new(),
            amount,
            reference: None,
        };

        let totals = Totals::of(&[
            movement(dec!(100.10)),
            movement(dec!(-30.05)),
            movement(dec!(-0.05)),
        ]);

        assert_eq!(totals.money_in, dec!(100.10));
        assert_eq!(totals.money_out, dec!(30.10));
        assert_eq!(totals.net, dec!(70.00));
    }

    #[test]
    fn amounts_keep_their_exact_value() {
        let cases = [
            ("0.1", "0.1"),
            ("1234567890123.45", "1234567890123.45"),
            ("-50000", "-50000"),
            ("1500000.0", "1500000"),
            ("\"1500000.50\"", "1500000.5"),
        ];
        for (sent, written) in cases {
            let mut json = serde_json::Deserializer::from_str(sent);
            let parsed = amount::deserialize(&mut json).unwrap();
            let number = amount::serialize(&parsed, serde_json::value::Serializer).unwrap();
            assert_eq!(number.to_string(), written);
        }
    }

    #[test]
    fn account_json_has_stable_names() {
        assert_eq!(
            serde_json::to_value(account("10000001234")).unwrap(),
            json!({
                "number": "10000001234",
                "name": "Prueba",
                "kind": "savings",
                "currency": "COP",
                "available": 1_500_000.5,
                "total": null,
                "owed": null,
                "owed_usd": null,
            })
        );
    }
}
