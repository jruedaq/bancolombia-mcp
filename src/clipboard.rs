//! Copies text with the tools each system already has.

use std::{
    io::{self, Write as _},
    process::{Command, Stdio},
};

/// Returns whether `text` is now on the clipboard.
pub fn copy(text: &str) -> bool {
    let programs: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else if cfg!(windows) {
        // PowerShell would garble accents if it read them from its input.
        &[&[
            "powershell",
            "-NoProfile",
            "-Command",
            "Set-Clipboard -Value $env:BCOL_TEXT",
        ]]
    } else {
        &[
            &["wl-copy"],
            &["xclip", "-selection", "clipboard"],
            &["xsel", "--clipboard", "--input"],
        ]
    };
    programs
        .iter()
        .any(|program| run(program, text).unwrap_or(false))
}

/// Gives `text` to a program, both as its input and in `BCOL_TEXT`.
fn run(program: &[&str], text: &str) -> io::Result<bool> {
    let mut child = Command::new(program[0])
        .args(&program[1..])
        .env("BCOL_TEXT", text)
        // `pbcopy` garbles accents unless the locale says how to read them.
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        // The Linux programs stay in the background, and would keep our own
        // output open.
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(text.as_bytes())?;
    }
    Ok(child.wait()?.success())
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "macos", windows))]
    #[ignore = "replaces what is on the clipboard"]
    #[test]
    fn copied_text_keeps_its_accents() {
        let text = "/Users/José Ñandú/extensión";

        assert!(super::copy(text));

        let is_the_same: &[&str] = if cfg!(windows) {
            &[
                "powershell",
                "-NoProfile",
                "-Command",
                "if ((Get-Clipboard) -cne $env:BCOL_TEXT) { exit 1 }",
            ]
        } else {
            &["sh", "-c", r#"[ "$(pbpaste)" = "$BCOL_TEXT" ]"#]
        };
        assert!(super::run(is_the_same, text).unwrap());
    }
}
