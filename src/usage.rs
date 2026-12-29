//! Help and usage errors in Spanish. clap only writes them in English.

use std::error::Error as _;

use clap::error::{ContextKind, ContextValue, ErrorKind};

/// Everything clap adds on its own to the help of our commands.
const TRANSLATIONS: &[(&str, &str)] = &[
    ("Usage:", "Uso:"),
    ("Commands:", "Comandos:"),
    ("Arguments:", "Argumentos:"),
    ("Options:", "Opciones:"),
    ("[OPTIONS]", "[OPCIONES]"),
    ("<COMMAND>", "<COMANDO>"),
    ("[default:", "[por defecto:"),
    ("[possible values:", "[opciones:"),
    ("Print help", "Muestra esta ayuda"),
    ("Print version", "Muestra la versión"),
];

/// Returns the text to show if the person asked for help or for the version.
pub fn requested_text(error: &clap::Error) -> Option<String> {
    matches!(
        error.kind(),
        ErrorKind::DisplayHelp
            | ErrorKind::DisplayVersion
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    )
    .then(|| {
        TRANSLATIONS
            .iter()
            .fold(error.render().to_string(), |text, (english, spanish)| {
                text.replace(english, spanish)
            })
    })
}

/// Explains what is wrong with the command that was typed.
pub fn explain(error: &clap::Error) -> String {
    let context = |kind| error.get(kind).map(ToString::to_string);
    let argument = context(ContextKind::InvalidArg).unwrap_or_default();
    let value = context(ContextKind::InvalidValue).unwrap_or_default();
    let mut text = match error.kind() {
        ErrorKind::InvalidSubcommand => {
            let command = context(ContextKind::InvalidSubcommand).unwrap_or_default();
            format!("no existe el comando `{command}`")
        }
        ErrorKind::UnknownArgument => format!("no se esperaba `{argument}`"),
        ErrorKind::MissingRequiredArgument => format!("falta indicar {argument}"),
        ErrorKind::InvalidValue if value.is_empty() => format!("falta el valor de `{argument}`"),
        ErrorKind::InvalidValue => format!("`{value}` no es válido para `{argument}`"),
        ErrorKind::ValueValidation => {
            let reason = error.source().map(ToString::to_string).unwrap_or_default();
            format!("`{value}` no es válido para `{argument}`: {reason}")
        }
        ErrorKind::ArgumentConflict => format!("`{argument}` solo se puede usar una vez"),
        _ => "no entendí el comando".to_owned(),
    };
    if let Some(valid) = context(ContextKind::ValidValue) {
        text += &format!("; opciones: {valid}");
    }
    let suggestion = [ContextKind::SuggestedSubcommand, ContextKind::SuggestedArg]
        .into_iter()
        .find_map(|kind| best_suggestion(error.get(kind)?));
    if let Some(suggestion) = suggestion {
        text += &format!(" (¿quisiste decir `{suggestion}`?)");
    }
    text
}

/// clap sorts its suggestions from the least to the most similar.
fn best_suggestion(suggestions: &ContextValue) -> Option<&String> {
    match suggestions {
        ContextValue::String(only) => Some(only),
        ContextValue::Strings(several) => several.last(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::*;
    use crate::cli::Cli;

    fn error(args: &[&str]) -> clap::Error {
        Cli::try_parse_from([&["bcol"], args].concat()).expect_err("the command is wrong")
    }

    #[test]
    fn help_has_no_english_left() {
        for args in [
            &[][..],
            &["--help"],
            &["movimientos", "--help"],
            &["extension", "--help"],
            &["extension", "instalar", "--help"],
        ] {
            let help = requested_text(&error(args)).expect("this shows the help");
            for word in [
                "Usage",
                "Commands",
                "Options",
                "Arguments",
                "OPTIONS",
                "Print",
                "possible",
            ] {
                assert!(!help.contains(word), "{word} in {help}");
            }
        }
    }

    #[test]
    fn explains_common_mistakes() {
        let cases: [(&[&str], &str); 8] = [
            (
                &["cuenta"],
                "no existe el comando `cuenta` (¿quisiste decir `cuentas`?)",
            ),
            (&["saldo", "--todo"], "no se esperaba `--todo`"),
            (&["movimientos"], "falta indicar <CUENTA>"),
            (
                &["movimientos", "12"],
                "`12` no es válido para `<CUENTA>`: escribe al menos los últimos 4 dígitos de la cuenta",
            ),
            (
                &["saldo", "--formato"],
                "falta el valor de `--formato <FORMATO>`; opciones: tabla, json, csv",
            ),
            (
                &["saldo", "--formato", "xml"],
                "`xml` no es válido para `--formato <FORMATO>`; opciones: tabla, json, csv",
            ),
            (
                &["movimientos", "1234", "--desde", "ayer"],
                "`ayer` no es válido para `--desde <FECHA>`: escribe la fecha como 2026-01-31",
            ),
            (
                &["saldo", "--formato=csv", "--formato=json"],
                "`--formato <FORMATO>` solo se puede usar una vez",
            ),
        ];
        for (args, expected) in cases {
            let error = error(args);
            assert_eq!(requested_text(&error), None, "{args:?}");
            assert_eq!(explain(&error), expected, "{args:?}");
        }
    }
}
