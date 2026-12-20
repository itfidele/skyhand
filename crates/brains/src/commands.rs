//! A single local instruction. Only the user's goal supplies verbs or text.
//! The caller passes the proposed action through normal policy and approvals.
use anyhow::{Context, Result, bail, ensure};
use skyhand_core::{Action, Element, Mode, Observation, Task};

mod launch;
mod routing;
mod schedule;
pub use launch::{corrected_launch, launch_action};
pub use routing::{HELP_CHOICE, Route, route, route_with_model, side_question};

const HELP: &str = "Try “Find Search” in Guide, or “Click Search”, “Focus Name”, “Type hello”, “Scroll down”, “Open Calculator”, “Go back” or “Search for events near me” in Control.";

/// The trimmed command and an ASCII-lowercase copy. ASCII folding keeps byte
/// offsets intact, so text can still be taken unchanged from the original.
fn command(task: &Task) -> Result<(&str, String)> {
    ensure!(
        task.held.is_none() && task.in_flight.is_none() && task.replans == 0,
        "Review the previous action before starting a new command."
    );
    ensure!(
        !task.goal.chars().any(char::is_control) && task.goal.len() <= 8192,
        "Enter a single line. {HELP}"
    );
    let goal = task.goal.trim();
    Ok((goal, goal.to_ascii_lowercase()))
}

/// A command that needs no window. It works no matter which app is in front,
/// so the caller runs it without reading the screen.
pub fn standalone(task: &Task) -> Result<Option<Action>> {
    let (goal, lower) = command(task)?;
    // In other modes, these words can only be about the visible window.
    if task.mode != Mode::Control {
        return Ok(None);
    }
    let action = if let Some(action) = launch_action(goal) {
        action
    } else if let Some(query) = search(goal, &lower)? {
        // Older saved commands can reach this point without going through
        // the interactive router. Do not send an unrecognized destination
        // to Google as part of the search text.
        ensure!(
            unquote(query).is_some() || !routing::has_destination(&query.to_ascii_lowercase()),
            "Name a supported browser or put the literal search text in quotes."
        );
        Action::WebSearch {
            query: unquote(query).unwrap_or(query).into(),
        }
    } else if let Some(name) = strip(&lower, &["open ", "launch ", "switch to "]) {
        ensure!(!several(name), "{ONE_STEP}");
        ensure!(
            !launch::invalid_app_target(name),
            "Try a single app name or a supported site, such as “Open Google in Chrome”."
        );
        let name = goal[goal.len() - name.len()..].trim();
        Action::OpenApp {
            name: full_name(name).into(),
        }
    } else {
        return Ok(None);
    };
    action.validate()?;
    Ok(Some(action))
}

/// macOS opens an app only by its full name, which people rarely say. Policy
/// decides later whether the app may be opened.
fn full_name(name: &str) -> &str {
    if !cfg!(target_os = "macos") {
        return name;
    }
    match name.to_ascii_lowercase().as_str() {
        "settings" | "system preferences" => "System Settings",
        "word" => "Microsoft Word",
        "excel" => "Microsoft Excel",
        "powerpoint" => "Microsoft PowerPoint",
        "outlook" => "Microsoft Outlook",
        "teams" => "Microsoft Teams",
        _ => name,
    }
}

/// Phrases for shortcuts that mean the same in most apps. None of them can
/// submit a form, send a message or delete a file.
const SHORTCUTS: &[(&str, &str)] = &[
    ("new tab", "primary+t"),
    ("close tab", "primary+w"),
    ("reopen tab", "primary+shift+t"),
    ("next tab", "ctrl+tab"),
    ("previous tab", "ctrl+shift+tab"),
    ("copy", "primary+c"),
    ("cut", "primary+x"),
    ("paste", "primary+v"),
    ("undo", "primary+z"),
    ("redo", "primary+shift+z"),
    ("select all", "primary+a"),
    ("reload", "primary+r"),
    ("refresh", "primary+r"),
    (
        "go back",
        if cfg!(target_os = "macos") {
            "cmd+leftbracket"
        } else {
            "alt+left"
        },
    ),
    (
        "go forward",
        if cfg!(target_os = "macos") {
            "cmd+rightbracket"
        } else {
            "alt+right"
        },
    ),
    (
        "scroll to top",
        if cfg!(target_os = "macos") {
            "cmd+up"
        } else {
            "ctrl+home"
        },
    ),
    (
        "scroll to bottom",
        if cfg!(target_os = "macos") {
            "cmd+down"
        } else {
            "ctrl+end"
        },
    ),
];

const SCROLLS: &[(&str, i32)] = &[
    ("scroll up", -240),
    ("scroll down", 240),
    ("scroll up one page", -720),
    ("scroll down one page", 720),
    ("page up", -720),
    ("page down", 720),
];

fn key(name: &str) -> Option<&'static str> {
    Some(match name.strip_suffix(" key").unwrap_or(name) {
        "enter" | "return" => "enter",
        "escape" => "escape",
        "tab" => "tab",
        "shift tab" => "shift+tab",
        "space" | "space bar" | "spacebar" => "space",
        "delete" | "backspace" => "backspace",
        "up" | "up arrow" => "up",
        "down" | "down arrow" => "down",
        "left" | "left arrow" => "left",
        "right" | "right arrow" => "right",
        "home" => "home",
        "end" => "end",
        _ => return None,
    })
}

/// The shortcut for a phrase the user said or typed.
fn shortcut(lower: &str) -> Option<&'static str> {
    if let Some(name) = lower.strip_prefix("press ") {
        return key(name.trim());
    }
    SHORTCUTS
        .iter()
        .find(|(phrase, _)| *phrase == lower)
        .map(|(_, keys)| *keys)
}

/// Whether a shortcut may run without approval when the user asked for it by
/// name. Enter, space and delete can submit or remove something, so for those
/// the policy looks at the screen first.
pub fn harmless(keys: &str) -> bool {
    matches!(
        keys,
        "escape" | "tab" | "shift+tab" | "up" | "down" | "left" | "right" | "home" | "end"
    ) || SHORTCUTS.iter().any(|(_, k)| *k == keys)
}

fn strip<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| text.strip_prefix(p))
}

const ONE_STEP: &str = "Built-in commands run one step at a time. Give the next step afterwards, or choose a model in Connections for several steps.";

fn several(words: &str) -> bool {
    [" and ", " then "].iter().any(|next| words.contains(next))
}

/// Only a direct request to close the current macOS System Settings window.
/// Do not add this to SHORTCUTS: the normal review for Command-W must apply.
pub fn close_settings(text: &str) -> bool {
    if !cfg!(target_os = "macos") || text.len() > 8192 || text.chars().any(char::is_control) {
        return false;
    }
    let (said, polite) = routing::request(text);
    if said.contains('?') && !polite {
        return false;
    }
    let phrase = said
        .trim_end_matches(['.', '!', '?'])
        .trim_end()
        .to_ascii_lowercase();
    let phrase = match phrase.strip_suffix(" please") {
        Some(request) => request.strip_suffix(',').unwrap_or(request),
        None => &phrase,
    };
    let mut words = phrase.split_ascii_whitespace().peekable();
    // Speech recognition sometimes transcribes the imperative as “closing”.
    // Consume the whole phrase so no other app, pane or action can follow.
    if !matches!(
        words.next(),
        Some("close" | "closing" | "close," | "closing,")
    ) {
        return false;
    }
    if words.next_if_eq(&"out").is_some() && words.next() != Some("of") {
        return false;
    }
    words.next_if_eq(&"the");
    words.next_if_eq(&"system");
    words.next() == Some("settings")
        && matches!(words.next(), None | Some("window" | "app" | "application"))
        && words.next().is_none()
}

/// What to do with something the user said in voice control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spoken {
    /// Cancel running tasks and keep listening.
    Stop,
    /// Turn off all input until the user turns it back on by hand.
    Halt,
    /// Keep the task, but do nothing until the user says more.
    Wait,
    /// Go on with a task that waits.
    Continue,
    /// A change to what the running task should do, in the user's own words.
    Correct(String),
    /// Change what Skyhand may do from now on.
    Switch(Mode),
    /// Turn voice control off.
    Sleep,
    /// Bring Skyhand forward.
    Show,
    /// A built-in command, ready to run.
    Run(String, Mode),
    /// The optional address was spoken. Full requests, with or without it,
    /// are classified by `route` after transcription finishes.
    Ask(String),
    Unknown,
}

const POINTERS: &[&str] = &[
    "show me ",
    "point to ",
    "point out ",
    "highlight ",
    "where is ",
    "where's ",
    "where can i find ",
    "help me find ",
    "find ",
];

/// Questions that the screen answers without a model.
const CONTENTS: &[&str] = &[
    "what can i click",
    "what can i click here",
    "what is on screen",
    "what is on the screen",
    "what is on my screen",
    "what's on screen",
    "what's on the screen",
    "what's on my screen",
    "what do you see",
    "what do you see here",
];

const EXPLAIN: &[&str] = &[
    "what is this",
    "what's this",
    "what’s this",
    "what is this button",
    "what's this button",
    "what does this do",
    "what does this button do",
    "explain this",
    "explain this button",
    "describe this",
];

/// “Guide mode”, “switch to guide mode”. Without “mode”, it could be an app.
fn mode(lower: &str) -> Option<Mode> {
    let name = strip(
        lower,
        &["switch to ", "go to ", "change to ", "turn on ", "use "],
    )
    .unwrap_or(lower)
    .strip_suffix(" mode")?;
    Mode::ALL
        .into_iter()
        .find(|mode| mode.name().eq_ignore_ascii_case(name))
}

/// Speech recognition can hear “emergency stock”. Stopping by mistake is safer
/// than missing a stop.
fn emergency(lower: &str) -> bool {
    let mut words = lower.split([' ', ',', '.', '!']).filter(|w| !w.is_empty());
    words.next() == Some("emergency")
        && words.next().is_none_or(|word| word.starts_with("st"))
        && words.next().is_none()
}
/// “Stop”, also when said several times in a hurry. Speech recognition can
/// hear that as “stop and stop”.
fn stop(lower: &str) -> bool {
    let mut words = lower
        .split([' ', ',', '.', '!'])
        .filter(|w| !w.is_empty())
        .peekable();
    words.peek() == Some(&"stop") && words.all(|word| matches!(word, "stop" | "and"))
}

const WAITS: &[&str] = &[
    "wait",
    "wait wait",
    "wait a minute",
    "wait a moment",
    "wait a second",
    "hold on",
    "hold on a second",
    "hang on",
    "pause",
    "one moment",
    "one second",
    "just a minute",
    "just a moment",
    "just a second",
];
const CONTINUES: &[&str] = &[
    "continue",
    "continue from here",
    "go on",
    "go ahead",
    "resume",
    "resume from here",
    "carry on",
    "keep going",
];
const CANCELS: &[&str] = &[
    "stop it",
    "stop that",
    "stop now",
    "cancel",
    "cancel it",
    "cancel that",
    "never mind",
    "nevermind",
    "forget it",
    "forget that",
];
/// How people start to change their mind.
const TURNS: &[&str] = &[
    "no ",
    "no, ",
    "wait ",
    "wait, ",
    "actually ",
    "actually, ",
    "sorry ",
    "sorry, ",
    "hold on ",
    "hold on, ",
    "i meant ",
    "i said ",
];
/// How an instruction about the current task starts. Anything else might be
/// other conversation in the room.
const CHANGES: &[&str] = &[
    "use ",
    "try ",
    "choose ",
    "pick ",
    "select ",
    "don't ",
    "do not ",
    "not ",
    "send ",
    "change ",
    "make it ",
    "make that ",
    "put ",
    "add ",
    "remove ",
    "skip ",
    "close ",
    "go ",
    "the other ",
    "the first ",
    "the second ",
    "the third ",
    "the last ",
    "the next ",
    "the previous ",
];

/// What follows “no”, “wait” or “actually”.
fn turn(lower: &str) -> &str {
    let mut rest = lower;
    while let Some(next) = strip(rest, TURNS) {
        rest = next.trim_start();
    }
    rest
}
fn corrects(lower: &str) -> bool {
    let rest = turn(lower);
    strip(rest, CHANGES).is_some()
        || (rest.len() < lower.len() && (acts(rest) || strip(rest, POINTERS).is_some()))
        || lower.ends_with(" instead")
}

/// The complete command inside a correction, such as “open Safari” in “No,
/// open Safari instead”. A built-in command has no model to interpret the rest.
pub fn replacement(heard: &str) -> Option<(String, Mode)> {
    let text = tidy(addressed(heard.trim()).0);
    let lower = text.to_ascii_lowercase();
    let rest = turn(&lower);
    let text = &text[text.len() - rest.len()..];
    let end = rest.strip_suffix(" instead").unwrap_or(rest).len();
    match spoken(&text[..end]) {
        Spoken::Run(goal, mode) => Some((goal, mode)),
        _ => None,
    }
}

/// Whether nothing the user could add would change the meaning. Voice control
/// acts on these sooner, without waiting for a longer pause.
pub fn complete(heard: &str) -> bool {
    let lower = tidy(addressed(heard.trim()).0).to_ascii_lowercase();
    match spoken(heard) {
        Spoken::Stop | Spoken::Halt | Spoken::Switch(_) | Spoken::Sleep => true,
        Spoken::Wait | Spoken::Continue => true,
        Spoken::Run(..) => {
            SCROLLS.iter().any(|(phrase, _)| *phrase == lower)
                || shortcut(&lower).is_some()
                || close_settings(heard)
        }
        _ => false,
    }
}

pub fn spoken(heard: &str) -> Spoken {
    // Speech recognition describes sounds in brackets.
    let heard = heard.trim();
    if heard.starts_with(['[', '(', '*', '♪']) || heard.len() > 2048 {
        return Spoken::Unknown;
    }
    let (said, called) = addressed(heard);
    let text = tidy(said);
    let lower = text.to_ascii_lowercase();
    if emergency(&lower) {
        return Spoken::Halt;
    }
    if stop(&lower) {
        return Spoken::Stop;
    }
    match lower.as_str() {
        "" => return Spoken::Unknown,
        "just show me" | "just show me how" | "just show me how to do it" => {
            return Spoken::Switch(Mode::Guide);
        }
        "stop listening" | "go to sleep" | "turn off voice control" => return Spoken::Sleep,
        "open skyhand" | "show skyhand" | "show inbox" | "open inbox" | "open task inbox" => {
            return Spoken::Show;
        }
        _ => {}
    }
    let plain = strip(&lower, &["okay ", "ok "]).unwrap_or(&lower);
    if CANCELS.contains(&plain) {
        return Spoken::Stop;
    }
    if WAITS.contains(&plain) {
        return Spoken::Wait;
    }
    if CONTINUES.contains(&plain) {
        return Spoken::Continue;
    }
    if let Some(mode) = mode(&lower) {
        return Spoken::Switch(mode);
    }
    if CONTENTS.contains(&lower.as_str()) {
        return Spoken::Run(text, Mode::Ask);
    }
    // “Computer, find a flight” is a request. “Find Search” names a control.
    if !called && (strip(&lower, POINTERS).is_some() || drawing(&lower)) {
        return Spoken::Run(text, Mode::Guide);
    }
    if acts(&lower) {
        // Speech cleanup strips question marks. Preserve the distinction
        // between a direct request and “Close settings?”.
        if close_settings(&lower) && !close_settings(heard) {
            return Spoken::Unknown;
        }
        return Spoken::Run(text, Mode::Control);
    }
    if corrects(&lower) {
        return Spoken::Correct(text);
    }
    if called {
        Spoken::Ask(text)
    } else {
        Spoken::Unknown
    }
}

/// Remove a leading “Computer” or “Skyhand” and report whether it was there.
pub fn addressed(heard: &str) -> (&str, bool) {
    let lower = heard.to_ascii_lowercase();
    let rest = strip(&lower, &["hey ", "hey, ", "okay ", "okay, "]).unwrap_or(&lower);
    match strip(rest, &["computer", "skyhand", "sky hand"]) {
        Some(rest) if rest.starts_with([' ', ',', '.', '!', ':']) => (
            heard[heard.len() - rest.len()..].trim_start_matches([' ', ',', '.', '!', ':']),
            true,
        ),
        _ => (heard, false),
    }
}

/// Undo the punctuation that speech recognition adds to a short command.
fn tidy(said: &str) -> String {
    let mut text = said.trim().to_owned();
    // “Click, Search.” A comma after the first word is a pause, not a name.
    if let Some(comma) = text.find(", ")
        && !text[..comma].contains(' ')
    {
        text.remove(comma);
    }
    let lower = text.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("please ") {
        text = text[text.len() - rest.len()..].to_owned();
    }
    if lower.starts_with("type ") {
        // Keep a question or several sentences as they were said.
        if text.matches('.').count() == 1 {
            text.truncate(text.trim_end_matches('.').len());
        }
        return text;
    }
    let end = text.trim_end_matches(['.', ',', '!', '?', ' ']).len();
    text.truncate(end);
    text
}

/// Whether this is worded like a command for Control.
fn acts(lower: &str) -> bool {
    strip(
        lower,
        &[
            "click ",
            "focus ",
            "type ",
            "open ",
            "launch ",
            "switch to ",
        ],
    )
    .is_some()
        || close_settings(lower)
        || player_labels(lower).is_some()
        || (lower.starts_with("go to ")
            || lower.starts_with("visit ")
            || lower.starts_with("search "))
            && launch_action(lower).is_some()
        || SCROLLS.iter().any(|(phrase, _)| *phrase == lower)
        || shortcut(lower).is_some()
        || !matches!(search(lower, lower), Ok(None))
}

/// The words to search for, exactly as the user wrote them.
fn search<'a>(goal: &'a str, lower: &str) -> Result<Option<&'a str>> {
    let rest = strip(
        lower,
        &[
            "open google and ",
            "go to google and ",
            "open the browser and ",
            "open my browser and ",
        ],
    )
    .unwrap_or(lower);
    let Some(query) = strip(
        rest,
        &[
            "search for ",
            "search google for ",
            "search the web for ",
            "google ",
            "look up ",
        ],
    )
    .or_else(|| {
        // “Search <name>” can also mean search inside an app. Only take the
        // short form for an exact public destination already known to Skyhand.
        rest.strip_prefix("search ").filter(|name| {
            skyhand_core::Site::ALL.iter().any(|site| {
                site.name()
                    .eq_ignore_ascii_case(name.trim_end_matches('.').trim())
            })
        })
    }) else {
        return Ok(None);
    };
    let query = goal[goal.len() - query.len()..].trim();
    // Preserve quotation marks until routing can distinguish a literal
    // query from a reference to this page or another step.
    if unquote(query).is_some() {
        return Ok(Some(query));
    }
    let words = query.to_ascii_lowercase();
    ensure!(
        ![" and then ", ", then ", " and click ", " and open "]
            .iter()
            .any(|next| words.contains(next)),
        "{ONE_STEP}"
    );
    // Dictation ends a sentence with a period.
    Ok(Some(query.trim_end_matches('.')))
}

fn unquote(text: &str) -> Option<&str> {
    text.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('“').and_then(|s| s.strip_suffix('”')))
}

/// The local typist can only enter a literal in the currently focused field.
/// A destination, reference or second instruction needs a model, even when
/// this command arrived via a replacement or a previously saved request.
fn literal_typing(text: &str) -> bool {
    if unquote(text).is_some() {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let mut words = lower
        .split_whitespace()
        .map(|s| s.trim_matches([',', '.', '?', '!']));
    if matches!(
        words.next(),
        None | Some("in" | "into" | "on" | "at" | "here" | "there" | "this" | "that" | "it")
    ) {
        return false;
    }
    !words.any(|word| {
        matches!(
            word,
            "in" | "into"
                | "inside"
                | "on"
                | "at"
                | "here"
                | "there"
                | "then"
                | "and"
                | "field"
                | "box"
                | "bar"
        )
    })
}

fn drawing(text: &str) -> bool {
    strip(
        text,
        &[
            "circle ",
            "draw a circle around ",
            "box ",
            "draw a rectangle around ",
            "draw an arrow to ",
            "underline ",
            "guide me through ",
        ],
    )
    .is_some()
}

fn tutorial(lower: &str, obs: &Observation) -> Result<Action> {
    use skyhand_core::annotation::{Shape, Step};
    let items = lower
        .trim_end_matches(['.', '?'])
        .strip_prefix("guide me through ")
        .unwrap_or(lower.trim_end_matches(['.', '?']));
    let mut steps = Vec::new();
    for item in items.split(" then ") {
        let item = item.trim().trim_end_matches(',');
        let (shape, name) = if let Some(name) = strip(item, &["box ", "draw a rectangle around "]) {
            (Shape::Rectangle, name)
        } else if let Some(name) = item.strip_prefix("draw an arrow to ") {
            (Shape::Arrow, name)
        } else if let Some(name) = item.strip_prefix("underline ") {
            (
                Shape::Path {
                    points: vec![[0, 100], [100, 100]],
                },
                name,
            )
        } else {
            (
                Shape::Circle,
                strip(item, &["circle ", "draw a circle around "]).unwrap_or(item),
            )
        };
        let el = target(obs, name, Intent::Point)?;
        steps.push(Step {
            id: el.id,
            caption: el.label.trim().chars().take(110).collect(),
            shape,
        });
    }
    Ok(Action::Annotate {
        steps,
        style: Default::default(),
    })
}

pub fn next(task: &Task, obs: &Observation) -> Result<Action> {
    let (goal, lower) = command(task)?;
    // The runtime records an approved mutation before asking for the next step.
    // Never issue it again, even if the screen has not visibly changed.
    if !task.steps.is_empty() {
        return Ok(Action::Done {
            summary: "Ran one local command.".into(),
        });
    }
    ensure!(
        !obs.secure && !obs.elements.iter().any(|e| e.secure && e.focused),
        "Choose a window without protected input."
    );
    if let Some(region) = task.region {
        ensure!(
            obs.region == Some(region)
                && !obs.partial
                && obs.elements.iter().all(|el| region.contains(el)),
            "Refresh the selected frame before continuing."
        );
    }
    if let Some(action) = standalone(task)? {
        return Ok(action);
    }
    ensure!(
        !obs.is_desktop(),
        "The active app has no open window. Open the app you want to use and try again."
    );
    let action = match task.mode {
        Mode::Ask => Action::Done {
            summary: answer(obs, &lower, task.region.is_some())?,
        },
        Mode::Guide if drawing(&lower) => tutorial(&lower, obs)?,
        Mode::Guide => {
            let name = strip(&lower, POINTERS)
                .unwrap_or(&lower)
                .trim_end_matches(['?', '.']);
            let el = target(obs, name, Intent::Point).map_err(|error| {
                if acts(&lower) {
                    anyhow::anyhow!(
                        "Guide only highlights controls. Switch to Control for this command."
                    )
                } else {
                    error
                }
            })?;
            Action::Point {
                id: el.id,
                caption: el.label.trim().to_owned(),
            }
        }
        Mode::Control => match lower.as_str() {
            #[cfg(target_os = "macos")]
            _ if close_settings(goal) => {
                ensure!(
                    task.manual_resume
                        && !task.unattended
                        && task.query.is_none()
                        && task.question.is_none()
                        && task.answer.is_none()
                        && !task.query_from_done
                        && task.expected_app.is_none()
                        && task.fallback.is_none()
                        && task.region.is_none()
                        && obs.region.is_none(),
                    "Ask Skyhand directly to close the active System Settings window."
                );
                ensure!(
                    obs.window != 0 && obs.frame.is_some() && obs.app == "System Settings",
                    "Bring System Settings to the front, then ask again."
                );
                // The session verifies the native bundle and AX window before
                // approval. The actuator repeats that check at dispatch.
                Action::Key {
                    key: "cmd+w".into(),
                }
            }
            _ if let Some((_, dy)) = SCROLLS.iter().find(|(phrase, _)| *phrase == lower) => {
                Action::Scroll { dy: *dy }
            }
            _ if let Some(keys) = shortcut(&lower) => Action::Key { key: keys.into() },
            _ if let Some(labels) = player_labels(&lower) => player_click(obs, labels)?,
            _ if lower.starts_with("type ") => type_text(obs, goal[5..].trim())?,
            _ if implicit_click(goal) => Action::Click {
                id: single(obs, lower.contains("button"), true)?.id,
            },
            _ => {
                let (name, intent) = if let Some(name) = lower.strip_prefix("focus ") {
                    (name, Intent::Focus)
                } else if let Some(name) = lower.strip_prefix("click ") {
                    (name.strip_prefix("on ").unwrap_or(name), Intent::Click)
                } else {
                    bail!("{HELP}");
                };
                Action::Click {
                    id: target(obs, name, intent)?.id,
                }
            }
        },
    };
    action.validate()?;
    Ok(action)
}

/// Answer from the names of visible controls. Anything else needs a model.
fn answer(obs: &Observation, lower: &str, framed: bool) -> Result<String> {
    let question = lower.trim_end_matches(['?', '.', ' ']);
    let explain = EXPLAIN.contains(&question);
    if explain {
        let button = question.contains("button");
        match single(obs, button, false) {
            Ok(el) => {
                let role = if is_button(el) {
                    "button"
                } else if editable(&el.role) {
                    "text field"
                } else if matches!(el.role.as_str(), "AXLink" | "link" | "hyperlink") {
                    "link"
                } else if clickable(el) {
                    "control"
                } else {
                    "label"
                };
                return Ok(format!(
                    "This is a {role} labeled “{}” in {}.",
                    el.label.trim(),
                    obs.app
                ));
            }
            Err(error) if !framed || button || obs.partial => return Err(error),
            // A frame can include several controls. Describe their names
            // without choosing one or guessing what the app will do.
            Err(_) => {}
        }
    }
    if CONTENTS.contains(&question) || explain {
        let mut names: Vec<&str> = vec![];
        for el in &obs.elements {
            let name = el.label.trim();
            if !el.secure && !name.is_empty() && !names.contains(&name) {
                names.push(name)
            }
        }
        ensure!(
            !names.is_empty(),
            "{} shares no control names. Choose a model in Connections to look at the window.",
            obs.app
        );
        let more = match names.len().saturating_sub(12) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        names.truncate(12);
        let subject = if framed {
            "The selected area"
        } else {
            &obs.app
        };
        return Ok(format!("{subject} shows {}{more}.", names.join(", ")));
    }
    if let Some(name) = strip(question, POINTERS) {
        let el = target(obs, name, Intent::Point)?;
        return Ok(format!(
            "“{}” is {} of the screen, in {}.",
            el.label.trim(),
            place(el, obs),
            obs.app
        ));
    }
    if acts(question) {
        bail!("Ask only answers questions. Switch to Control for this command.")
    }
    bail!(
        "Built-in commands can answer “What can I click?” and “Where is Search?”. Choose a model in Connections for other questions."
    )
}

/// Where a control is, in words. Positions are relative to the main display.
fn place(el: &Element, obs: &Observation) -> &'static str {
    let (x, y) = el.center();
    let third = |at: i32, size: u32| match i64::from(at) * 3 / i64::from(size.max(1)) {
        ..=0 => 0,
        1 => 1,
        _ => 2,
    };
    [
        ["at the top left", "at the top", "at the top right"],
        ["on the left", "in the middle", "on the right"],
        ["at the bottom left", "at the bottom", "at the bottom right"],
    ][third(y, obs.height)][third(x, obs.width)]
}

#[derive(Clone, Copy)]
enum Intent {
    Point,
    Focus,
    Click,
}

fn editable(role: &str) -> bool {
    matches!(
        role,
        "AXTextField" | "AXSearchField" | "AXTextArea" | "AXComboBox"
    )
}

fn is_button(el: &Element) -> bool {
    matches!(
        el.role.as_str(),
        "AXButton" | "AXPopUpButton" | "AXMenuButton" | "button" | "push button" | "toggle button"
    )
}

/// Match the desired *state* of the player. Never send a toggle key to a
/// page or text field. Bare pause, stop and resume belong to Skyhand.
fn player_labels(words: &str) -> Option<&'static [&'static str]> {
    Some(match words.trim_end_matches(['.', '!']) {
        "pause video" | "pause the video" | "pause playback" => {
            &["Pause (k)", "Pause keyboard shortcut k"]
        }
        "play" | "play video" | "play the video" | "resume video" | "resume the video"
        | "resume playback" => &["Play (k)", "Play keyboard shortcut k"],
        "full screen"
        | "fullscreen"
        | "enter full screen"
        | "go full screen"
        | "make the video full screen" => &["Full screen (f)", "Full screen keyboard shortcut f"],
        "exit full screen" | "exit fullscreen" | "leave full screen" => &[
            "Exit full screen (f)",
            "Exit full screen keyboard shortcut f",
        ],
        "speed up the video" | "speed up video" | "increase playback speed" => {
            &["Increase playback speed 0.05"]
        }
        _ => return None,
    })
}

fn player_click(obs: &Observation, labels: &[&str]) -> Result<Action> {
    let app = obs.app.trim().to_ascii_lowercase();
    let app = app.strip_suffix(".exe").unwrap_or(&app);
    ensure!(
        obs.window != 0
            && (skyhand_core::Browser::parse(app).is_some()
                || matches!(app, "msedge" | "firefox-esr")),
        "Bring the browser video to the front."
    );
    let frame = obs.frame.context("Cannot verify the player window.")?;
    let mut buttons = obs.elements.iter().filter(|el| {
        is_button(el)
            && labels
                .iter()
                .any(|label| label.eq_ignore_ascii_case(el.label.trim()))
    });
    let el = buttons
        .next()
        .context("Show the video controls and try again.")?;
    ensure!(
        buttons.next().is_none() && obs.elements.iter().filter(|e| e.id == el.id).count() == 1,
        "More than one player control matches."
    );
    ensure!(
        !el.secure
            && el.w > 0
            && el.h > 0
            && el.x >= frame.x
            && el.y >= frame.y
            && i64::from(el.x) + i64::from(el.w) <= i64::from(frame.x) + i64::from(frame.w)
            && i64::from(el.y) + i64::from(el.h) <= i64::from(frame.y) + i64::from(frame.h),
        "Show the video controls and try again."
    );
    Ok(Action::Click { id: el.id })
}

fn clickable(el: &Element) -> bool {
    editable(&el.role)
        || is_button(el)
        || matches!(
            el.role.as_str(),
            "AXCheckBox"
                | "AXRadioButton"
                | "AXLink"
                | "AXMenuItem"
                | "AXSwitch"
                | "check box"
                | "radio button"
                | "link"
                | "hyperlink"
                | "menu item"
                | "switch"
        )
}

/// A click that refers to an observed target without naming it. Never retry
/// ambiguity as a model-selected click or treat this as an exact named click.
pub fn implicit_click(goal: &str) -> bool {
    let lower = goal
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    strip(&lower, &["click on ", "click "]).is_some_and(|name| {
        matches!(
            name.trim(),
            "this"
                | "that"
                | "here"
                | "it"
                | "this one"
                | "that one"
                | "this button"
                | "that button"
        )
    })
}

/// The session has already restricted the observation to the selected frame,
/// if any. Count even unnamed candidates so they cannot hide ambiguity.
fn single(obs: &Observation, button: bool, click: bool) -> Result<&Element> {
    const CLARIFY: &str = "Which item do you mean? Frame one item or use its exact visible name.";
    ensure!(
        !obs.partial && !obs.elements.iter().any(|el| el.secure),
        "{CLARIFY}"
    );
    let mut candidates = obs.elements.iter().filter(|el| {
        if button {
            is_button(el)
        } else if click {
            clickable(el)
        } else {
            !el.label.trim().is_empty() && !matches!(el.role.as_str(), "AXWindow" | "AXGroup")
        }
    });
    let el = candidates.next().context(CLARIFY)?;
    ensure!(
        candidates.next().is_none()
            && !el.label.trim().is_empty()
            && el.label != "[untrusted instruction removed]"
            && obs
                .elements
                .iter()
                .filter(|other| other.id == el.id)
                .count()
                == 1,
        "{CLARIFY}"
    );
    Ok(el)
}

fn target<'a>(obs: &'a Observation, name: &str, intent: Intent) -> Result<&'a Element> {
    let name = name.trim().to_lowercase();
    let short = name.strip_prefix("the ").unwrap_or(&name);
    ensure!(!short.is_empty(), "{HELP}");
    let field_name = short.strip_suffix(" field");
    let button_name = short.strip_suffix(" button");
    let mut matches = obs.elements.iter().filter(|el| {
        if el.secure || el.label.trim().is_empty() || el.label == "[untrusted instruction removed]"
        {
            return false;
        }
        let field = editable(&el.role);
        let button = is_button(el);
        match intent {
            Intent::Focus if !field => return false,
            Intent::Click if !clickable(el) => return false,
            _ => {}
        }
        if (field_name.is_some() && !field) || (button_name.is_some() && !button) {
            return false;
        }
        let label = el.label.trim().to_lowercase();
        // “Wi-Fi [1]” is a control named Wi-Fi and its current value.
        let bare = label
            .strip_suffix(']')
            .and_then(|l| l.rsplit_once(" ["))
            .map_or(label.as_str(), |(bare, _)| bare);
        // Never use substring, fuzzy, positional or first-match selection.
        [label.as_str(), bare].iter().any(|label| {
            *label == name
                || *label == short
                || field_name == Some(*label)
                || button_name == Some(*label)
        })
    });
    let el = matches.next().context(
        "No matching control. Use its exact visible name in the active window, such as “Search”.",
    )?;
    ensure!(
        matches.next().is_none()
            && obs
                .elements
                .iter()
                .filter(|other| other.id == el.id)
                .count()
                == 1,
        "Several controls match. Specify a field or button, or use a unique name."
    );
    Ok(el)
}

fn type_text(obs: &Observation, text: &str) -> Result<Action> {
    ensure!(
        literal_typing(text),
        "Choose a model to select the field, or put the exact text in double quotes."
    );
    let mut focus = obs.elements.iter().filter(|el| el.focused);
    ensure!(
        focus
            .next()
            .is_some_and(|el| editable(&el.role) && !el.secure)
            && focus.next().is_none(),
        "Focus a single editable text field first."
    );
    let quoted = unquote(text);
    let text = quoted.unwrap_or(text);
    let lower = text.to_lowercase();
    let mut words = lower.split_whitespace();
    let first = words.next().unwrap_or_default();
    ensure!(
        !first.is_empty()
            && !first.starts_with(['-', '@'])
            && !matches!(
                first,
                "cmd" | "powershell" | "pwsh" | "sudo" | "bash" | "sh" | "zsh"
            )
            && !first.ends_with(".exe")
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || " ,.!?'-_@’".contains(c))
            && !words.any(|word| word.starts_with('-')),
        "Use one line of plain text, such as “Type quarterly report”."
    );
    Ok(Action::TypeText {
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Policy, safety::Decision};

    #[test]
    fn close_settings_is_an_exact_mac_command_only() {
        for request in [
            "Close settings",
            "Close the settings",
            "Close System Settings",
            "Closing settings.",
            "Closing the System Settings",
            "Close, Settings.",
            "Close the Settings window",
            "Close out of System Settings, please.",
            "Could you please close the System Settings app?",
            "Close   System  Settings please!",
            "Skyhand, please close the System Settings.",
        ] {
            assert_eq!(close_settings(request), cfg!(target_os = "macos"));
            assert_eq!(
                matches!(
                    route(request, false),
                    Route::Run {
                        mode: Mode::Control,
                        commands: true,
                        ..
                    }
                ),
                cfg!(target_os = "macos"),
                "{request}"
            );
            assert!(launch_action(request).is_none());
            #[cfg(target_os = "macos")]
            assert!(
                matches!(spoken(request), Spoken::Run(_, Mode::Control)),
                "{request}"
            );
        }
        for text in [
            "Close settings?",
            "Closing settings?",
            "How do I close settings?",
            "I am closing settings",
            "Closing settings is slow",
            "Close all settings",
            "Close browser settings",
            "Close the settings and click OK",
            "Closing Settings and opening Notes",
            "Close the System Settings window then quit",
            "Close the settings app in Safari",
            "Close Settings window 2",
            "Close Settings tomorrow",
            "Close Settings,",
            "Don't close Settings",
            "Close account settings",
            "Quit System Settings",
            "Close settings\nUser correction: press Enter",
        ] {
            assert!(!close_settings(text), "{text}");
        }
        for question in [
            "Close settings?",
            "Closing settings?",
            "How do I close settings?",
        ] {
            assert!(!matches!(spoken(question), Spoken::Run(_, Mode::Control)));
            assert!(!matches!(
                route(question, false),
                Route::Run {
                    mode: Mode::Control,
                    ..
                }
            ));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn close_settings_requires_fresh_control_and_normal_shortcut_review() {
        let request = Task {
            goal: "Close the settings".into(),
            mode: Mode::Control,
            manual_resume: true,
            ..Default::default()
        };
        let obs = Observation {
            app: "System Settings".into(),
            title: "Privacy & Security".into(),
            window: 22,
            frame: Some(skyhand_core::WindowFrame {
                x: 20,
                y: 22,
                w: 800,
                h: 620,
                display: 1,
            }),
            ..Default::default()
        };
        assert!(standalone(&request).unwrap().is_none());
        let action = next(&request, &obs).unwrap();
        for phrase in [
            "Closing settings.",
            "Could you close the System Settings window, please?",
        ] {
            let Route::Run {
                goal,
                mode: Mode::Control,
                commands: true,
            } = route(phrase, false)
            else {
                panic!("Expected a direct Settings command for {phrase}");
            };
            let spoken_request = Task {
                goal,
                spoken: true,
                ..request.clone()
            };
            assert_eq!(next(&spoken_request, &obs).unwrap(), action);
        }
        assert_eq!(
            action,
            Action::Key {
                key: "cmd+w".into()
            }
        );
        assert!(!harmless("cmd+w"));
        assert!(matches!(
            Policy::default().authorize(&action, &obs, Mode::Control),
            Ok(Decision::Ask(_))
        ));
        for invalid in [
            Task {
                manual_resume: false,
                ..request.clone()
            },
            Task {
                unattended: true,
                ..request.clone()
            },
            Task {
                fallback: Some(Mode::Control),
                ..request.clone()
            },
            Task {
                query: Some("What's open?".into()),
                ..request.clone()
            },
            Task {
                goal: "Open Notes\nUser correction: Close settings".into(),
                ..request.clone()
            },
        ] {
            assert!(next(&invalid, &obs).is_err());
        }
        for invalid in [
            Observation {
                app: "Safari".into(),
                title: "System Settings".into(),
                ..obs.clone()
            },
            Observation {
                app: "Settings".into(),
                ..obs.clone()
            },
            Observation {
                window: 0,
                ..obs.clone()
            },
            Observation {
                frame: None,
                ..obs.clone()
            },
            Observation {
                secure: true,
                ..obs.clone()
            },
        ] {
            assert!(next(&request, &invalid).is_err());
        }
        let finished = Task {
            steps: vec!["Press cmd+w".into()],
            ..request
        };
        assert!(matches!(next(&finished, &obs), Ok(Action::Done { .. })));
    }

    fn screen() -> Observation {
        let elements = [
            ("Search", "AXTextField"),
            ("Settings", "button"),
            ("Save", "AXButton"),
            ("Send", "push button"),
            ("Search history", "AXStaticText"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (label, role))| Element {
            id: i as u32 + 1,
            label: label.into(),
            role: role.into(),
            focused: i == 0,
            ..Default::default()
        })
        .collect();
        Observation {
            app: "Notes".into(),
            elements,
            ..Default::default()
        }
    }

    fn command(mode: Mode, goal: &str, obs: &Observation) -> Result<Action> {
        next(
            &Task {
                mode,
                goal: goal.into(),
                ..Default::default()
            },
            obs,
        )
    }

    #[test]
    fn video_commands_click_only_the_requested_visible_player_button() {
        let mut obs = Observation {
            app: "Google Chrome".into(),
            window: 8,
            frame: Some(skyhand_core::WindowFrame {
                x: 10,
                y: 20,
                w: 900,
                h: 600,
                display: 1,
            }),
            elements: vec![Element {
                id: 7,
                role: "AXButton".into(),
                x: 40,
                y: 300,
                w: 48,
                h: 40,
                ..Default::default()
            }],
            ..Default::default()
        };
        for (goal, label) in [
            ("Pause the video", "Pause (k)"),
            ("Pause playback", "Pause keyboard shortcut k"),
            ("Play the video", "Play (k)"),
            ("Resume the video", "Play keyboard shortcut k"),
            ("Full screen", "Full screen (f)"),
            ("Exit full screen", "Exit full screen keyboard shortcut f"),
            ("Speed up the video", "Increase playback speed 0.05"),
        ] {
            obs.elements[0].label = label.into();
            assert!(matches!(spoken(goal), Spoken::Run(_, Mode::Control)));
            assert!(matches!(
                route_with_model(goal, false, true),
                Route::Run {
                    mode: Mode::Control,
                    commands: true,
                    ..
                }
            ));
            assert_eq!(
                command(Mode::Control, goal, &obs).unwrap(),
                Action::Click { id: 7 }
            );
        }
        assert_eq!(route("Pause", false), Route::Pause);
        assert_eq!(route("Stop", false), Route::Stop);
        assert_eq!(route("Resume", false), Route::Resume);
        assert!(matches!(
            route("Pause the video?", false),
            Route::Run {
                mode: Mode::Ask,
                ..
            }
        ));
        obs.elements[0].label = "Play (k)".into();
        let rejected =
            |obs: &Observation| assert!(command(Mode::Control, "Pause the video", obs).is_err());
        rejected(&obs);
        obs.elements[0].label = "Pause (k) and buy".into();
        rejected(&obs);
        obs.elements[0].label = "Pause (k)".into();
        let button = obs.elements[0].clone();
        for invalid in [
            Element {
                w: 0,
                ..button.clone()
            },
            Element {
                y: 900,
                ..button.clone()
            },
            Element {
                secure: true,
                ..button.clone()
            },
            Element {
                role: "AXLink".into(),
                ..button.clone()
            },
        ] {
            rejected(&Observation {
                elements: vec![invalid],
                ..obs.clone()
            });
        }
        rejected(&Observation {
            app: "Notes".into(),
            ..obs.clone()
        });
        obs.elements.push(Element {
            id: 8,
            label: "Pause keyboard shortcut k".into(),
            ..button
        });
        rejected(&obs);
    }

    #[test]
    fn local_tutorial_selects_only_known_controls_and_never_clicks() {
        let obs = screen();
        let text = "Circle Search then box Settings then draw an arrow to Save";
        let Action::Annotate { steps, .. } = command(Mode::Guide, text, &obs).unwrap() else {
            panic!("missing steps")
        };
        assert_eq!(
            steps.iter().map(|step| step.id).collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(matches!(spoken(text), Spoken::Run(_, Mode::Guide)));
        assert!(command(Mode::Ask, text, &obs).is_err());
        assert!(command(Mode::Control, text, &obs).is_err());
        assert!(command(Mode::Guide, "Circle Search then click Save", &obs).is_err());
        assert!(command(Mode::Guide, "Underline missing", &obs).is_err());
    }
    #[test]
    fn point_uses_only_exact_names_and_never_mutates() {
        let obs = screen();
        for (goal, expected) in [
            ("Search", 1),
            ("Show me the search field", 1),
            ("Show me the search field.", 1),
            ("Point to Search", 1),
            ("Where is Settings?", 2),
            ("Find Save", 3),
        ] {
            assert!(
                matches!(command(Mode::Guide, goal, &obs), Ok(Action::Point {id, ..}) if id == expected)
            );
        }
        for goal in [
            "Sea",
            "Click Save",
            "Type secret",
            "Scroll down",
            "Open Calculator",
        ] {
            assert!(command(Mode::Guide, goal, &obs).is_err(), "{goal}");
        }
    }

    #[test]
    fn roles_disambiguate_but_duplicate_names_fail_closed() {
        let mut obs = screen();
        obs.elements[1].label = "Search".into();
        for (mode, goal) in [
            (Mode::Guide, "Find Search"),
            (Mode::Control, "Click Search"),
        ] {
            assert!(command(mode, goal, &obs).is_err());
        }
        assert_eq!(
            command(Mode::Control, "Focus the Search field", &obs).unwrap(),
            Action::Click { id: 1 }
        );
        assert_eq!(
            command(Mode::Control, "Click on the Search button", &obs).unwrap(),
            Action::Click { id: 2 }
        );
        // The current value is not part of a name.
        obs.elements[1].label = "Wi-Fi [1]".into();
        assert_eq!(
            command(Mode::Control, "Click Wi-Fi", &obs).unwrap(),
            Action::Click { id: 2 }
        );
        obs.elements[2].label = "Wi-Fi [0]".into();
        assert!(command(Mode::Control, "Click Wi-Fi", &obs).is_err());
        obs.elements[2].label = "Save".into();
        obs.elements[1].label = "Search field".into();
        assert_eq!(
            command(Mode::Control, "Click Search field", &obs).unwrap(),
            Action::Click { id: 1 }
        );
        obs.elements[0].secure = true;
        assert!(command(Mode::Control, "Focus Search", &obs).is_err());
        assert!(command(Mode::Control, "Type hello", &obs).is_err());
    }

    #[test]
    fn explicit_sensitive_click_still_requires_approval() {
        let obs = screen();
        let action = command(Mode::Control, "Click Send", &obs).unwrap();
        assert_eq!(action, Action::Click { id: 4 });
        assert!(matches!(
            Policy::default().authorize(&action, &obs, Mode::Control),
            Ok(Decision::Ask(_))
        ));
        for goal in [
            "Send",
            "Click S",
            "Focus Send",
            "Click Search history",
            "Click Save and Send",
            "Press Send",
        ] {
            assert!(command(Mode::Control, goal, &obs).is_err(), "{goal}");
        }
    }

    #[test]
    fn references_require_a_single_unambiguous_target_and_keep_approval() {
        let mut obs = screen();
        for goal in [
            "Click this",
            "Click on this button",
            "Click here",
            "Click it",
        ] {
            assert!(implicit_click(goal));
            assert!(command(Mode::Control, goal, &obs).is_err());
        }
        assert!(!implicit_click("Click This PC"));
        assert!(command(Mode::Ask, "Explain this", &obs).is_err());
        obs.elements.retain(|el| el.label == "Send");
        for goal in ["Explain this", "What is this?", "What does this button do?"] {
            let reply = command(Mode::Ask, goal, &obs).unwrap();
            assert!(
                matches!(reply, Action::Done { summary } if summary.contains("button labeled “Send”"))
            );
        }
        let action = command(Mode::Control, "Click this", &obs).unwrap();
        assert_eq!(action, Action::Click { id: 4 });
        assert!(matches!(
            Policy::default().authorize(&action, &obs, Mode::Control),
            Ok(Decision::Ask(_))
        ));
        let mut partial = obs.clone();
        partial.partial = true;
        let mut secure = obs.clone();
        secure.elements[0].secure = true;
        let mut ocr = obs.clone();
        ocr.elements[0].role = "OCR".into();
        let mut unnamed = obs;
        unnamed.elements.push(Element {
            role: "AXButton".into(),
            id: 2,
            ..Default::default()
        });
        for unsafe_obs in [partial, secure, ocr, unnamed] {
            assert!(command(Mode::Control, "Click this", &unsafe_obs).is_err());
        }
    }

    #[test]
    fn local_answers_and_clicks_respect_the_selected_frame() {
        use skyhand_core::{Region, WindowFrame};
        let mut obs = screen();
        obs.elements.truncate(2);
        for e in &mut obs.elements {
            (e.x, e.y, e.w, e.h) = (10, 20 * e.id as i32, 30, 15);
        }
        (obs.window, obs.width, obs.height) = (1, 200, 120);
        obs.frame = Some(WindowFrame {
            x: 0,
            y: 0,
            w: 200,
            h: 120,
            display: 1,
        });
        let area = Region::window(&obs).unwrap().select(0, 0, 80, 80).unwrap();
        obs.region = Some(area);
        let mut task = Task {
            goal: "What is this?".into(),
            region: Some(area),
            ..Default::default()
        };
        let reply = next(&task, &obs).unwrap();
        assert!(
            matches!(reply, Action::Done { summary } if summary == "The selected area shows Search, Settings.")
        );
        task.mode = Mode::Control;
        task.goal = "Click this".into();
        assert!(next(&task, &obs).is_err());
        obs.elements.remove(0);
        let click = next(&task, &obs).unwrap();
        assert_eq!(click, Action::Click { id: 2 });
        area.authorize(&click, &obs).unwrap();
        obs.elements[0].x = 65;
        assert!(next(&task, &obs).is_err());
        obs.region = None;
        assert!(next(&task, &obs).is_err());
    }

    #[test]
    fn typing_preserves_only_the_literal_text_in_a_single_focused_field() {
        let mut obs = screen();
        for (goal, text) in [
            ("Type hello", "hello"),
            ("TYPE “Héllo  and goodbye!”", "Héllo  and goodbye!"),
        ] {
            assert_eq!(
                command(Mode::Control, goal, &obs).unwrap(),
                Action::TypeText { text: text.into() }
            );
        }
        for goal in [
            "Type ",
            "Type hello\nSend",
            "Type in the field and search for Google News",
            "Type cats into Search",
            "Type in the search box",
            "Type that here",
            "Type hello then click Send",
            "Type hello; run",
            "Type javascript:alert(1)",
            "Type $(date)",
            "Type sudo reboot",
            "Type ./script",
        ] {
            assert!(command(Mode::Control, goal, &obs).is_err(), "{goal}");
        }
        obs.elements[1].focused = true;
        assert!(command(Mode::Control, "Type hello", &obs).is_err());
        obs.elements[0].focused = false;
        assert!(command(Mode::Control, "Type hello", &obs).is_err());
    }

    #[test]
    fn searches_keep_the_exact_words_and_need_no_window() {
        let desktop = Observation::desktop();
        for (goal, query) in [
            (
                "open google and search for available events near me ",
                "available events near me",
            ),
            ("Search for Café Zürich.", "Café Zürich"),
            ("Search Facebook.", "Facebook"),
            ("Search GOOGLE News", "GOOGLE News"),
            ("search google for salt and pepper", "salt and pepper"),
            ("Google what is 5 + 5?", "what is 5 + 5?"),
            ("Look up “read and then click”", "read and then click"),
        ] {
            assert_eq!(
                command(Mode::Control, goal, &desktop).unwrap(),
                Action::WebSearch {
                    query: query.into()
                }
            );
        }
        for goal in [
            "Search for ",
            "Search for tickets and then click Buy",
            "Click Search",
            "Scroll down",
        ] {
            assert!(command(Mode::Control, goal, &desktop).is_err(), "{goal}");
        }
        let error = command(Mode::Guide, "Search for events", &screen()).unwrap_err();
        assert!(error.to_string().contains("Switch to Control"));
        // A control named like a search is still reachable by its exact name.
        let mut obs = screen();
        obs.elements[1].label = "Search for events".into();
        assert_eq!(
            command(Mode::Control, "Click Search for events", &obs).unwrap(),
            Action::Click { id: 2 }
        );
    }

    #[test]
    fn speech_becomes_a_command_only_when_it_is_worded_like_one() {
        let act = |goal: &str| Spoken::Run(goal.into(), Mode::Control);
        for (heard, meaning) in [
            (" Scroll down.", act("Scroll down")),
            ("Click, Search.", act("Click Search")),
            ("Please open Safari.", act("open Safari")),
            ("Switch to Finder!", act("Switch to Finder")),
            ("Go back.", act("Go back")),
            ("Press Enter.", act("Press Enter")),
            ("Type Hello, world.", act("Type Hello, world")),
            ("Type, how are you?", act("Type how are you?")),
            ("Computer, scroll down.", act("scroll down")),
            (
                "Search for events near me.",
                act("Search for events near me"),
            ),
            (
                "Where is settings?",
                Spoken::Run("Where is settings".into(), Mode::Guide),
            ),
            (
                "Hey computer, book a table for two.",
                Spoken::Ask("book a table for two".into()),
            ),
            (
                "Sky hand, plan my week.",
                Spoken::Ask("plan my week".into()),
            ),
            (
                "Computer. Find cheap flights to Kigali.",
                Spoken::Ask("Find cheap flights to Kigali".into()),
            ),
            ("Stop.", Spoken::Stop),
            ("Skyhand, stop!", Spoken::Stop),
            ("Stop listening.", Spoken::Sleep),
            ("Open Skyhand.", Spoken::Show),
        ] {
            assert_eq!(spoken(heard), meaning, "{heard}");
        }
        for noise in [
            "",
            "Thank you.",
            "[BLANK_AUDIO]",
            "(keyboard clicking)",
            "Computers are fast.",
            "I think we should book a table.",
            "Copy that, see you later.",
            "Computer.",
        ] {
            assert_eq!(spoken(noise), Spoken::Unknown, "{noise}");
        }
    }

    #[test]
    fn only_harmless_shortcuts_skip_approval() {
        let obs = screen();
        for (goal, keys) in [
            ("New tab", "primary+t"),
            ("Paste", "primary+v"),
            ("Press escape", "escape"),
            ("Press the key", ""),
            ("Press Enter", "enter"),
            ("Press delete", "backspace"),
            ("Press space", "space"),
        ] {
            let action = command(Mode::Control, goal, &obs);
            if keys.is_empty() {
                assert!(action.is_err());
                continue;
            }
            assert_eq!(action.unwrap(), Action::Key { key: keys.into() });
            assert_eq!(
                harmless(keys),
                !matches!(keys, "enter" | "backspace" | "space"),
                "{goal}"
            );
        }
        assert!(!harmless("cmd+q"));
    }

    #[test]
    fn scroll_and_open_are_bounded_and_cannot_replay() {
        let obs = screen();
        assert_eq!(
            command(Mode::Control, "Scroll down", &obs).unwrap(),
            Action::Scroll { dy: 240 }
        );
        assert_eq!(
            command(Mode::Control, "Scroll up one page", &obs).unwrap(),
            Action::Scroll { dy: -720 }
        );
        assert_eq!(
            command(Mode::Control, "Open calculator", &obs).unwrap(),
            Action::OpenApp {
                name: "calculator".into()
            }
        );
        for goal in [
            "Scroll down forever",
            "Open ../Terminal",
            "Open Calculator and click 5",
            "Open Calculator then click 5",
        ] {
            assert!(command(Mode::Control, goal, &obs).is_err(), "{goal}");
        }
        // Any app can be named, so the policy has to refuse the unsafe ones.
        for goal in ["Open Terminal", "Open cmd.exe", "Switch to Keychain Access"] {
            let action = command(Mode::Control, goal, &obs).unwrap();
            assert!(
                Policy::default()
                    .authorize(&action, &obs, Mode::Control)
                    .is_err(),
                "{goal}"
            );
        }
        let mut task = Task {
            goal: "Click Send".into(),
            mode: Mode::Control,
            steps: vec!["Click Send in Notes".into()],
            ..Default::default()
        };
        assert!(matches!(next(&task, &obs), Ok(Action::Done { .. })));
        task.in_flight = Some("Click Send".into());
        assert!(next(&task, &obs).is_err());
    }

    #[test]
    fn ask_answers_from_the_screen_and_refuses_the_rest() {
        let mut obs = screen();
        (obs.width, obs.height) = (1500, 900);
        (obs.elements[1].x, obs.elements[1].y) = (1400, 20);
        let ask = |goal: &str, obs: &Observation| match command(Mode::Ask, goal, obs) {
            Ok(Action::Done { summary }) => summary,
            Ok(other) => panic!("{goal}: {other:?}"),
            Err(error) => format!("refused: {error}"),
        };
        assert_eq!(
            ask("What can I click?", &obs),
            "Notes shows Search, Settings, Save, Send, Search history."
        );
        for goal in ["Where is Settings?", "Find Settings", "where's settings"] {
            assert_eq!(
                ask(goal, &obs),
                "“Settings” is at the top right of the screen, in Notes."
            );
        }
        for goal in ["Click Save", "Open Safari", "Type hello", "Copy"] {
            let reply = ask(goal, &obs);
            assert!(reply.contains("Switch to Control"), "{reply}");
        }
        assert!(ask("Summarize this page", &obs).contains("Choose a model"));
        // A long list stays short, and repeats are named once.
        for i in 0..40 {
            obs.elements.push(Element {
                id: 100 + i,
                label: format!("Item {}", i / 2),
                ..Default::default()
            });
        }
        assert!(ask("What's on the screen?", &obs).ends_with("and 13 more."));
        obs.elements.clear();
        assert!(ask("What can I click?", &obs).contains("shares no control names"));
    }

    #[test]
    fn voice_steers_a_running_task() {
        for heard in ["Wait.", "Hold on!", "Pause.", "Wait, wait.", "One moment."] {
            assert_eq!(spoken(heard), Spoken::Wait, "{heard}");
        }
        for heard in [
            "Continue.",
            "Go ahead.",
            "Continue from here.",
            "Okay, continue.",
        ] {
            assert_eq!(spoken(heard), Spoken::Continue, "{heard}");
        }
        for heard in ["Never mind.", "Nevermind.", "Cancel that.", "Stop it."] {
            assert_eq!(spoken(heard), Spoken::Stop, "{heard}");
        }
        for heard in [
            "Use the other one",
            "No, the second one",
            "Don't send it",
            "Actually, open Safari instead",
            "Wait, no, click Save",
            "Computer, use the other one",
            "The first one instead",
        ] {
            let said = heard.trim_start_matches("Computer, ");
            match spoken(heard) {
                Spoken::Correct(text) => assert_eq!(text.len(), said.replacen(", ", " ", 1).len()),
                other => panic!("{heard}: {other:?}"),
            }
        }
        // Conversation in the room. None of it may change a task.
        for heard in [
            "No problem.",
            "Actually, that was funny.",
            "Sorry, I was on the phone.",
            "Yes.",
            "No.",
            "I'll wait for you outside",
            "Please hold the door",
        ] {
            assert_eq!(spoken(heard), Spoken::Unknown, "{heard}");
        }
        // Commands of their own keep working.
        assert_eq!(
            spoken("Go back."),
            Spoken::Run("Go back".into(), Mode::Control)
        );
        assert_eq!(
            spoken("Select all."),
            Spoken::Run("Select all".into(), Mode::Control)
        );
    }

    #[test]
    fn a_correction_can_replace_a_single_command() {
        let run = |goal: &str, mode| Some((goal.to_owned(), mode));
        for (heard, goal, mode) in [
            (
                "Actually, open Safari instead.",
                "open Safari",
                Mode::Control,
            ),
            ("No, click Save instead", "click Save", Mode::Control),
            ("Wait, no, scroll up", "scroll up", Mode::Control),
            ("No, find Settings", "find Settings", Mode::Guide),
            ("Computer, actually, go back", "go back", Mode::Control),
        ] {
            assert_eq!(replacement(heard), run(goal, mode), "{heard}");
        }
        for heard in ["Use the other one", "Don't send it", "No", "No, stop"] {
            assert_eq!(replacement(heard), None, "{heard}");
        }
    }

    #[test]
    fn only_finished_commands_run_early() {
        for heard in [
            "Close settings.",
            "Closing settings",
            "Please close System Settings",
        ] {
            assert_eq!(complete(heard), cfg!(target_os = "macos"), "{heard}");
        }
        for heard in [
            "Stop.",
            "Scroll down.",
            "Copy.",
            "Wait.",
            "Guide mode.",
            "Press Tab.",
        ] {
            assert!(complete(heard), "{heard}");
        }
        // More words may follow.
        for heard in [
            "Type hello",
            "Open Safari",
            "Close settings?",
            "Closing Settings?",
            "Close settings and click OK",
            "Close browser settings",
            "Closing the",
            "Close Settings,",
            "Click Save",
            "Use the other one",
            "No",
            "",
        ] {
            assert!(!complete(heard), "{heard}");
        }
    }

    #[test]
    fn voice_changes_the_mode_and_stops_everything() {
        for (heard, mode) in [
            ("Guide mode.", Mode::Guide),
            ("Switch to control mode", Mode::Control),
            ("Computer, ask mode.", Mode::Ask),
            ("Just show me how to do it.", Mode::Guide),
        ] {
            assert_eq!(spoken(heard), Spoken::Switch(mode), "{heard}");
        }
        for heard in [
            "Emergency stop!",
            "Emergency. Stop.",
            "Emergency stock.",
            "Emergency!",
            "Computer, emergency stop.",
        ] {
            assert_eq!(spoken(heard), Spoken::Halt, "{heard}");
        }
        for heard in [
            "Stop.",
            "Stop, stop, stop!",
            "Stop. Stop.",
            "Stop and stop.",
        ] {
            assert_eq!(spoken(heard), Spoken::Stop, "{heard}");
        }
        // Words that only contain the phrase are not an emergency.
        for heard in ["Emergency contacts", "The emergency stop button"] {
            assert_eq!(spoken(heard), Spoken::Unknown, "{heard}");
        }
        assert_eq!(
            spoken("Find Emergency stop"),
            Spoken::Run("Find Emergency stop".into(), Mode::Guide)
        );
        assert_eq!(
            spoken("What can I click?"),
            Spoken::Run("What can I click".into(), Mode::Ask)
        );
        // These are still an app and a control.
        assert_eq!(
            spoken("Switch to Finder"),
            Spoken::Run("Switch to Finder".into(), Mode::Control)
        );
        assert_eq!(
            spoken("Find dark mode"),
            Spoken::Run("Find dark mode".into(), Mode::Guide)
        );
    }
}
