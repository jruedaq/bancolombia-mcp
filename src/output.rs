//! Prints results as tables for people, or as JSON and CSV for other programs.

use std::{io::Write, ops::Range};

use clap::ValueEnum;
use comfy_table::{
    Attribute, Cell, CellAlignment, Color, ColumnConstraint, ContentArrangement, Table,
    presets::UTF8_FULL_CONDENSED,
};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;

use crate::{
    bank::Statement,
    error::{Error, Result},
    model::{Account, Amounts, Balance, Totals},
};

/// The fields of [`Amounts`], as columns.
const AMOUNTS: [&str; 4] = ["available", "total", "owed", "owed_usd"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Table,
    Json,
    Csv,
}

/// Prints every account with its number, which is only partial for credit cards.
pub fn accounts(out: &mut impl Write, accounts: &[Account], format: Format) -> Result<()> {
    match format {
        Format::Json => json(out, &accounts),
        Format::Csv => {
            let columns = ["number", "name", "kind", "currency"];
            csv(out, &[&columns[..], &AMOUNTS].concat(), accounts)
        }
        Format::Table => {
            let headers = ["Type", "Number", "Name", "Available", "Total", "Owed"];
            let mut table = table(headers, 3..6);
            if accounts.iter().all(|account| account.name.is_none()) {
                hide(&mut table, 2);
            }
            hide_amounts(&mut table, accounts.iter().map(|a| &a.amounts), 4, 5);
            for account in accounts {
                let [available, total, owed] = amounts(&account.amounts, &account.currency);
                table.add_row([
                    Cell::new(account.kind.label()),
                    Cell::new(&account.number),
                    Cell::new(account.name.as_deref().unwrap_or_default()),
                    available,
                    total,
                    owed,
                ]);
            }
            Ok(writeln!(out, "{table}")?)
        }
    }
}

/// Prints how much there is in each account, without its full number.
pub fn balances(out: &mut impl Write, balances: &[Balance], format: Format) -> Result<()> {
    match format {
        Format::Json => json(out, &balances),
        Format::Csv => {
            let columns = ["account", "name", "kind", "currency"];
            csv(out, &[&columns[..], &AMOUNTS].concat(), balances)
        }
        Format::Table => {
            let mut table = table(["Account", "Available", "Total", "Owed"], 1..4);
            hide_amounts(&mut table, balances.iter().map(|b| &b.amounts), 2, 3);
            for balance in balances {
                let [available, total, owed] = amounts(&balance.amounts, &balance.currency);
                table.add_row([
                    Cell::new(format!("{} *{}", balance.kind.label(), balance.account)),
                    available,
                    total,
                    owed,
                ]);
            }
            Ok(writeln!(out, "{table}")?)
        }
    }
}

pub fn statement(out: &mut impl Write, statement: &Statement, format: Format) -> Result<()> {
    let transactions = &statement.transactions;
    match format {
        Format::Json => json(out, transactions),
        Format::Csv => {
            let columns = ["date", "description", "amount", "reference"];
            csv(out, &columns, transactions)
        }
        Format::Table => {
            let account = &statement.account;
            writeln!(
                out,
                "{} {}, {} to {}",
                account.kind.label(),
                account.masked_number(),
                statement.period.from,
                statement.period.to,
            )?;
            if transactions.is_empty() {
                return Ok(writeln!(out, "No transactions.")?);
            }
            let mut table = table(["Date", "Description", "Amount", "Reference"], 2..3);
            if transactions.iter().all(|t| t.reference.is_none()) {
                hide(&mut table, 3);
            }
            for transaction in transactions {
                let color = if transaction.amount.is_sign_negative() {
                    Color::Red
                } else {
                    Color::Green
                };
                table.add_row([
                    Cell::new(transaction.date),
                    Cell::new(&transaction.description),
                    Cell::new(money(transaction.amount, &account.currency)).fg(color),
                    Cell::new(transaction.reference.as_deref().unwrap_or_default()),
                ]);
            }
            let totals = Totals::of(transactions);
            Ok(writeln!(
                out,
                "{table}\nIn {}   Out {}   Net {}",
                money(totals.money_in, &account.currency),
                money(totals.money_out, &account.currency),
                money(totals.net, &account.currency),
            )?)
        }
    }
}

/// The cells for what is available, the total and what is owed.
fn amounts(amounts: &Amounts, currency: &str) -> [Cell; 3] {
    let dollars = amounts.owed_usd.filter(|owed| !owed.is_zero());
    [
        vec![(amounts.available, currency)],
        vec![(amounts.total, currency)],
        vec![(amounts.owed, currency), (dollars, "USD")],
    ]
    .map(|amounts| {
        let lines: Vec<_> = amounts
            .into_iter()
            .filter_map(|(amount, currency)| Some(money(amount?, currency)))
            .collect();
        Cell::new(lines.join("\n"))
    })
}

/// Hides the columns that say nothing: the totals when everything is available,
/// and the debts when there are no credit cards.
fn hide_amounts<'a>(
    table: &mut Table,
    mut amounts: impl Iterator<Item = &'a Amounts> + Clone,
    total: usize,
    owed: usize,
) {
    if amounts
        .clone()
        .all(|a| a.total.is_none() || a.total == a.available)
    {
        hide(table, total);
    }
    if amounts.all(|a| a.owed.is_none() && a.owed_usd.is_none()) {
        hide(table, owed);
    }
}

/// Formats an amount as it is written in Colombia: `-$1.234.567,89`.
pub fn money(amount: Decimal, currency: &str) -> String {
    let rounded = amount.round_dp(2);
    let text = format!("{:.2}", rounded.abs());
    let (whole, cents) = text.split_once('.').unwrap_or((&text, "00"));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    let sign = if rounded < Decimal::ZERO { "-" } else { "" };
    let suffix = match currency {
        "COP" => String::new(),
        other => format!(" {other}"),
    };
    format!("{sign}${grouped},{cents}{suffix}")
}

fn table<const N: usize>(headers: [&str; N], amount_columns: Range<usize>) -> Table {
    let mut table = Table::new();
    table
        .load_style(UTF8_FULL_CONDENSED)
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(headers.map(|header| Cell::new(header).add_attribute(Attribute::Bold)));
    for index in amount_columns {
        if let Some(column) = table.column_mut(index) {
            column.set_cell_alignment(CellAlignment::Right);
        }
    }
    table
}

fn hide(table: &mut Table, column: usize) {
    if let Some(column) = table.column_mut(column) {
        column.set_constraint(ColumnConstraint::Hidden);
    }
}

fn json(out: &mut impl Write, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer_pretty(&mut *out, value).map_err(|error| Error::Output(error.into()))?;
    Ok(writeln!(out)?)
}

/// Writes one row per item, with the given fields as columns.
fn csv(out: &mut impl Write, columns: &[&str], items: &[impl Serialize]) -> Result<()> {
    let failed = |error: csv::Error| Error::Output(error.into());
    let mut writer = csv::Writer::from_writer(out);
    writer.write_record(columns).map_err(failed)?;
    for item in items {
        let item = serde_json::to_value(item).map_err(|error| Error::Output(error.into()))?;
        let row = columns.iter().map(|column| csv_field(&item[column]));
        writer.write_record(row).map_err(failed)?;
    }
    Ok(writer.flush()?)
}

fn csv_field(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        // A spreadsheet would run this text as a formula, and other people
        // choose what goes in the description of a transfer.
        Value::String(text) if text.starts_with(['=', '+', '-', '@']) => format!("'{text}"),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use rust_decimal::dec;
    use serde_json::json;

    use super::*;
    use crate::model::{AccountKind, Period, Transaction};

    fn account() -> Account {
        Account {
            number: "10000001234".to_owned(),
            name: None,
            kind: AccountKind::Savings,
            currency: "COP".to_owned(),
            amounts: Amounts {
                available: Some(dec!(1234567.89)),
                total: Some(dec!(1234567.89)),
                ..Amounts::default()
            },
            bank_type: "CUENTA_DE_AHORRO".to_owned(),
        }
    }

    fn card(owed: Decimal, owed_usd: Decimal) -> Account {
        Account {
            number: "*4321".to_owned(),
            name: Some("VISA PRUEBA".to_owned()),
            kind: AccountKind::CreditCard,
            amounts: Amounts {
                available: Some(dec!(3000000)),
                total: None,
                owed: Some(owed),
                owed_usd: Some(owed_usd),
            },
            ..account()
        }
    }

    fn sample(transactions: Vec<Transaction>) -> Statement {
        Statement {
            account: account(),
            period: Period {
                from: date(2026, 1, 1),
                to: date(2026, 1, 31),
            },
            transactions,
            note: None,
        }
    }

    fn movement(description: &str, amount: Decimal) -> Transaction {
        Transaction {
            date: date(2026, 1, 5),
            description: description.to_owned(),
            amount,
            reference: None,
        }
    }

    fn render(print: impl FnOnce(&mut Vec<u8>) -> Result<()>) -> String {
        let mut out = Vec::new();
        print(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn writes_money_as_in_colombia() {
        let cases = [
            (dec!(0), "$0,00"),
            (dec!(-0.001), "$0,00"),
            (dec!(999.9), "$999,90"),
            (dec!(1000), "$1.000,00"),
            (dec!(-1234567.891), "-$1.234.567,89"),
        ];
        for (amount, expected) in cases {
            assert_eq!(money(amount, "COP"), expected);
        }
        assert_eq!(money(dec!(1500.5), "USD"), "$1.500,50 USD");
    }

    #[test]
    fn balances_hide_the_account_number_in_every_format() {
        let balances_ = Balance::of(&[account()]);
        for format in [Format::Table, Format::Json, Format::Csv] {
            let output = render(|out| balances(out, &balances_, format));
            assert!(output.contains("1234"), "{output}");
            assert!(!output.contains("10000001234"), "{output}");
        }
    }

    #[test]
    fn tables_leave_out_the_columns_that_say_nothing() {
        let table = |list: &[Account]| {
            let full = render(|out| accounts(out, list, Format::Table));
            let short = render(|out| balances(out, &Balance::of(list), Format::Table));
            for header in ["Total", "Owed"] {
                assert_eq!(
                    full.contains(header),
                    short.contains(header),
                    "{full}{short}"
                );
            }
            full
        };

        let plain = table(&[account()]);
        for header in ["Name", "Total", "Owed"] {
            assert!(!plain.contains(header), "{plain}");
        }

        let mut held = account();
        held.amounts.available = Some(dec!(0));
        let held = table(&[held]);
        assert!(
            held.contains("Total") && held.contains("$1.234.567,89"),
            "{held}"
        );

        let cards = table(&[account(), card(dec!(250000), dec!(0))]);
        assert!(
            cards.contains("$250.000,00") && !cards.contains("USD"),
            "{cards}"
        );
        let abroad = table(&[card(dec!(0), dec!(12.5))]);
        assert!(
            abroad.contains("$0,00") && abroad.contains("$12,50 USD"),
            "{abroad}"
        );
    }

    #[test]
    fn json_is_ready_for_other_programs() {
        let statement_ = sample(vec![movement("COMPRA", dec!(-45900.50))]);

        let output = render(|out| statement(out, &statement_, Format::Json));

        assert_eq!(
            serde_json::from_str::<Value>(&output).unwrap(),
            json!([{
                "date": "2026-01-05",
                "description": "COMPRA",
                "amount": -45900.5,
                "reference": null,
            }])
        );
    }

    #[test]
    fn csv_quotes_text_and_disarms_formulas() {
        let statement_ = sample(vec![
            movement("Almuerzo, café", dec!(-25000)),
            movement("=HYPERLINK(\"x\")", dec!(10)),
        ]);

        let output = render(|out| statement(out, &statement_, Format::Csv));

        assert_eq!(
            output,
            "date,description,amount,reference\n\
             2026-01-05,\"Almuerzo, café\",-25000,\n\
             2026-01-05,\"'=HYPERLINK(\"\"x\"\")\",10,\n"
        );
    }

    #[test]
    fn tables_show_totals() {
        let statement_ = sample(vec![
            movement("PAGO NOMINA", dec!(3000000)),
            movement("COMPRA", dec!(-45900.50)),
        ]);

        let output = render(|out| statement(out, &statement_, Format::Table));

        assert!(output.starts_with("Savings *1234, 2026-01-01 to 2026-01-31\n"));
        assert!(output.contains("-$45.900,50"), "{output}");
        assert!(!output.contains("Reference"), "{output}");
        assert!(
            output.contains("In $3.000.000,00   Out $45.900,50   Net $2.954.099,50"),
            "{output}"
        );
    }

    #[test]
    fn empty_results_are_explained_in_tables_and_valid_in_json() {
        let empty = sample(Vec::new());

        assert_eq!(
            render(|out| statement(out, &empty, Format::Table)),
            "Savings *1234, 2026-01-01 to 2026-01-31\nNo transactions.\n"
        );
        assert_eq!(render(|out| statement(out, &empty, Format::Json)), "[]\n");
        assert_eq!(render(|out| accounts(out, &[], Format::Json)), "[]\n");
    }
}
