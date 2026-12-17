//! Smart approval: AI actions run on their own, and Skyhand only stops to
//! ask when a batch looks risky (deleting, sending, buying, publishing,
//! security changes, destructive terminal commands or shortcuts).
//! Also the Esc watcher that stops a running task at once.

use crate::commands::Step;
use regex::Regex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::LazyLock;
use std::thread;
use std::time::Duration;

/// Words in the AI's stated goal or in labels that mean "ask first".
static RISKY_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(delet\w*|remov\w*|eras\w*|trash\w*|wip(e|ing)|destroy\w*|discard\w*|uninstall\w*|format(ting)? (the )?(disk|drive)|empty(ing)? (the )?(trash|bin)|send\w*|submit\w*|post(ing)? (it|this|the)|publish\w*|tweet\w*|reply all|purchas\w*|buy\w*|checkout|check out|place (the |an )?order|pay(ing|ment)?|transfer\w*|wire money|donat\w*|subscrib\w*|unsubscrib\w*|deactivat\w*|cancel\w* (my |the )?(subscription|account|order|plan)|close (my |the )?account|commit\w*|push(ing)? (to|the)|merg(e|ing) (the )?(pull|pr|branch)|deploy\w*|releas\w* (the|a|version)|password\w*|passcode|credit card|security setting\w*|firewall|filevault|privacy setting\w*|overwrit\w*|replace all|shut ?down|restart (the )?(mac|computer)|factory reset|sign(ing)? out|log(ging)? out)\b",
    )
    .expect("valid pattern")
});

/// Typed text that would be destructive if it ran in a terminal or database.
static RISKY_TYPING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(\brm\s+-|\brm\s+\S|\bsudo\b|\bmkfs|\bdiskutil\s+(erase|partition|zero)|\bdd\s+if=|git\s+push\s+(-f|--force)|git\s+reset\s+--hard|\bdrop\s+(table|database)|\btruncate\s+table|\bdelete\s+from\b|:\(\)\s*\{|\bshutdown\b|\breboot\b|\bkillall\b|\bchmod\s+-R|\bchown\s+-R|\bcurl\b[^|]*\|\s*(ba|z)?sh)",
    )
    .expect("valid pattern")
});

/// Shortcuts that delete or quit right away on macOS.
const RISKY_CHORDS: &[(&str, &str)] = &[
    ("primary+backspace", "moves the selection to the Trash"),
    ("primary+delete", "moves the selection to the Trash"),
    ("primary+alt+backspace", "deletes the selection immediately"),
    ("alt+primary+backspace", "deletes the selection immediately"),
    ("primary+shift+backspace", "empties the Trash"),
    ("shift+primary+backspace", "empties the Trash"),
    ("primary+shift+alt+backspace", "empties the Trash without asking"),
    ("primary+q", "quits the app (unsaved work may be lost)"),
    ("primary+alt+escape", "opens Force Quit"),
    ("ctrl+primary+q", "locks the screen"),
];

/// Why this batch needs a yes, or None when it can just run.
pub fn assess(steps: &[Step], intent: &str) -> Option<String> {
    if let Some(s) = steps.iter().find(|s| s.sensitive) {
        return Some(format!("the AI marked “{}” as sensitive", s.describe()));
    }
    if let Some(m) = RISKY_WORDS.find(intent) {
        return Some(format!("the goal mentions “{}”", m.as_str()));
    }
    for s in steps {
        let text = s.text.as_deref().unwrap_or("");
        match s.action.as_str() {
            "press" => {
                if let Some((_, why)) = RISKY_CHORDS.iter().find(|(c, _)| *c == text) {
                    return Some(format!("{text} {why}"));
                }
            }
            "type" => {
                if let Some(m) = RISKY_TYPING.find(text) {
                    return Some(format!("it would type the command “{}”", m.as_str().trim()));
                }
            }
            "label" | "box" | "line" => {}
            _ => {}
        }
    }
    None
}

static STOP: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Watch for Esc while a task runs (polled every 25 ms).
pub fn start_watch() {
    STOP.store(false, Ordering::SeqCst);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    thread::spawn(|| loop {
        if WATCHING.load(Ordering::SeqCst) && crate::desktop::escape_down() {
            STOP.store(true, Ordering::SeqCst);
        }
        thread::sleep(Duration::from_millis(25));
    });
}

pub fn stop_watch() {
    STOP.store(false, Ordering::SeqCst);
}

/// True once Esc was pressed during the current task.
pub fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn step(action: &str, text: &str) -> Step {
        Step::with_text(action, text)
    }
    #[test]
    fn risky() {
        assert!(assess(&[step("click", "")], "Delete the old screenshots").is_some());
        assert!(assess(&[step("click", "")], "Send the email to Sam").is_some());
        assert!(assess(&[step("press", "primary+backspace")], "").is_some());
        assert!(assess(&[step("type", "sudo rm -rf /tmp/x")], "").is_some());
        assert!(assess(&[Step { sensitive: true, ..step("click", "") }], "").is_some());
        assert!(assess(&[step("click", ""), step("type", "cats")], "Search the web for cats").is_none());
        assert!(assess(&[step("press", "primary+l")], "Open the address bar").is_none());
        assert!(assess(&[step("type", "formula")], "Fill in the form").is_none());
    }
}
