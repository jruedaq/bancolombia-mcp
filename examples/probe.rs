//! Describes how the bank's API answers today, without revealing personal data.
//! Its report helps to support accounts that the author does not have.
//!
//! ```sh
//! bcol ingresar
//! cargo run --example probe
//! ```
//!
//! The report lists field names, types, counts and signs. The only values it
//! prints are upper-case codes such as `CUENTA_DE_AHORRO`, and pagination
//! numbers.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    time::Duration,
};

use bancolombia_mcp::{
    bank::{ACCOUNTS_PATH, TRANSACTIONS_PATH},
    client::{BankClient, api_url, today_in_colombia},
    error::Error,
    paths::Paths,
    session::SessionStore,
};
use jiff::ToSpan as _;
use serde_json::{Value, json};

const MAX_PAGES: u32 = 4;
const DAYS: i64 = 90;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let store = SessionStore::open(&Paths::discover()?);
    let session = store.load()?.ok_or(Error::NoSession)?;
    let names: Vec<_> = session.headers().map(|(name, _)| name).collect();
    println!("headers de la sesión: {}", names.join(" "));

    let client = BankClient::new(session, api_url())?;
    let accounts: Value = client.get(ACCOUNTS_PATH).await?;
    println!("\n== cuentas ==\n{}", shape(&accounts, 0));

    let mut described = BTreeSet::new();
    for account in accounts["data"]["accounts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let kind = account["type"].as_str().unwrap_or_default();
        if described.insert(kind) {
            describe_transactions(&client, &account["number"], kind).await;
        }
    }
    Ok(())
}

async fn describe_transactions(client: &BankClient, number: &Value, kind: &str) {
    println!("\n== movimientos de {} ==", code_or_mask(kind));
    let to = today_in_colombia();
    let from = to.saturating_sub(DAYS.days());
    let mut previous = None;
    for key in 1..=MAX_PAGES {
        let body = json!({
            "account": {"number": number, "type": kind},
            "pagination": {"key": key},
            "filter": {
                "dateFrom": from.strftime("%Y/%m/%d").to_string(),
                "dateTo": to.strftime("%Y/%m/%d").to_string(),
                "description": "",
            },
        });
        let page: Value = match client.post(TRANSACTIONS_PATH, &body).await {
            Ok(page) => page,
            Err(error) => {
                println!("página {key}: {}", mask_digits(&error.to_string()));
                return;
            }
        };
        if key == 1 {
            println!("{}", shape(&page, 0));
        }
        let transactions = page["data"]["transactions"].clone();
        let repeated = previous.as_ref() == Some(&transactions);
        println!(
            "página {key}: {} movimientos, repetida: {repeated}, paginación: {}",
            transactions.as_array().map_or(0, Vec::len),
            pagination(&page),
        );
        if key == 1 {
            describe_signs(&transactions);
        }
        if repeated || transactions.as_array().is_none_or(Vec::is_empty) {
            return;
        }
        previous = Some(transactions);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Reports, for each movement type, how many amounts are positive or negative.
fn describe_signs(transactions: &Value) {
    let mut signs = BTreeMap::<String, [u32; 2]>::new();
    for transaction in transactions.as_array().into_iter().flatten() {
        let kind = code_or_mask(transaction["type"].as_str().unwrap_or_default());
        let negative = transaction["amount"].as_f64().unwrap_or_default() < 0.0;
        signs.entry(kind).or_default()[usize::from(negative)] += 1;
    }
    for (kind, [positive, negative]) in signs {
        println!("tipo {kind}: {positive} con monto positivo, {negative} con monto negativo");
    }
}

/// Collects fields that look like pagination, wherever they are.
fn pagination(value: &Value) -> Value {
    fn visit(value: &Value, found: &mut serde_json::Map<String, Value>) {
        match value {
            Value::Object(fields) => {
                for (name, field) in fields {
                    let lowercase = name.to_lowercase();
                    let related = ["pag", "next", "more", "total", "size", "key", "last"]
                        .iter()
                        .any(|word| lowercase.contains(word));
                    match field {
                        Value::Bool(_) if related => {
                            found.insert(name.clone(), field.clone());
                        }
                        // Page counters are small; larger numbers may be money.
                        Value::Number(number) if related => {
                            let small = number.as_i64().filter(|n| (0..1000).contains(n));
                            let shown = small.map_or(json!("<número>"), |n| json!(n));
                            found.insert(name.clone(), shown);
                        }
                        _ => visit(field, found),
                    }
                }
            }
            // Items are movements, not page data.
            Value::Array(_) => {}
            _ => {}
        }
    }
    let mut found = serde_json::Map::new();
    visit(value, &mut found);
    Value::Object(found)
}

/// Describes field names and types. Array items are merged into one shape.
fn shape(value: &Value, depth: usize) -> String {
    let indent = "  ".repeat(depth + 1);
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(_) => "bool".to_owned(),
        Value::Number(number) if number.is_f64() => "decimal".to_owned(),
        Value::Number(_) => "entero".to_owned(),
        Value::String(text) => describe_text(text),
        Value::Array(items) => {
            let shapes: BTreeSet<_> = items.iter().map(|item| shape(item, depth)).collect();
            let shapes: Vec<_> = shapes.into_iter().collect();
            format!("[{} × {}]", items.len(), shapes.join(" | "))
        }
        Value::Object(fields) => {
            let mut text = String::from("{\n");
            for (name, field) in fields {
                let name = mask_digits(name);
                let _ = writeln!(text, "{indent}{name}: {}", shape(field, depth + 1));
            }
            text + &"  ".repeat(depth) + "}"
        }
    }
}

/// Shows codes as they are, and dates by their format. Any other text is only
/// described by its type.
fn describe_text(text: &str) -> String {
    let masked = mask_digits(text);
    if is_code(text) {
        format!("texto `{text}`")
    } else if !text.is_empty() && masked.chars().all(|c| "#/-:.T Z".contains(c)) {
        let digits_only = masked.chars().all(|c| c == '#');
        if digits_only {
            "texto de dígitos".to_owned()
        } else {
            format!("texto con formato `{masked}`")
        }
    } else {
        "texto".to_owned()
    }
}

/// Codes have several upper-case words joined by underscores, or are one of the
/// few words that classify movements and currencies. Names never match.
fn is_code(text: &str) -> bool {
    const WORDS: &[&str] = &["DEBITO", "CREDITO", "COP", "USD", "ACTIVA", "INACTIVA"];
    let upper = text
        .chars()
        .all(|c| c.is_ascii_uppercase() || c == '_' || c == ' ');
    upper && (text.contains('_') || WORDS.contains(&text))
}

fn code_or_mask(text: &str) -> String {
    if is_code(text) {
        text.to_owned()
    } else {
        "<otro>".to_owned()
    }
}

fn mask_digits(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect()
}
