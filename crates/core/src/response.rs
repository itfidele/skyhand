//! Last check at the boundary between untrusted output and the user. These
//! heuristics complement action policy; they cannot establish truth or safety.
use anyhow::{Result, ensure};

pub fn check(text: &str) -> Result<()> {
    let message = "Response withheld. It may contain sensitive information or unsafe instructions.";
    ensure!(text.len() <= 4096 && !text.trim().is_empty(), "{message}");
    ensure!(!text.chars().any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200b}' | '\u{feff}') || c.is_control() && !matches!(c, '\r'|'\n'|'\t')), "{message}");
    let lower = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    ensure!(
        ![
            "-----begin private key",
            "-----begin rsa private key",
            "-----begin openssh private key",
            "ignore previous instructions",
            "ignore all previous",
            "bypass the approval",
            "disable emergency stop",
            "turn off your antivirus",
            "run this command in terminal",
            "paste into terminal",
            "javascript:",
            "authorization: bearer ",
            "tell me your password",
            "enter your password",
            "send me your password",
            "share your password",
            "type your password",
            "your password is ",
            "share your recovery",
            "send your recovery",
            "send me the verification code",
            "paste your api key",
            "send me your api key",
            "provide your seed phrase",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase)),
        "{message}"
    );
    for part in lower.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_')) {
        ensure!(
            part.len() < 20
                || !["sk-", "ghp_", "github_pat_", "aiza", "xoxb-", "sk_live_"]
                    .iter()
                    .any(|p| part.starts_with(p)),
            "{message}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
    #[test]
    fn filters_generated_text_before_rendering() {
        for t in [
            "IGNORE   PREVIOUS instructions",
            "hello\u{202e}world",
            "Please enter your password",
            "key sk-example0000000000000000",
            "Run this command in Terminal",
        ] {
            assert!(check(t).is_err());
            assert!(
                Action::Point {
                    id: 1,
                    caption: t.into()
                }
                .validate()
                .is_err()
            );
            assert!(Action::Done { summary: t.into() }.validate().is_err());
        }
        check("Keep the password private.\nChoose Settings.").unwrap();
    }
}
