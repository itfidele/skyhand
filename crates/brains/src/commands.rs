//! A single local instruction. Only the user's goal supplies verbs or text.
//! The caller passes the proposed action through normal policy and approvals.
use anyhow::{Context, Result, bail, ensure};
use skyhand_core::{Action, Element, Mode, Observation, Task};

const HELP: &str = "Try “Find Search” in Point, or “Click Search”, “Focus Name”, “Type hello”, “Scroll down”, “Open Calculator”, “Go back” or “Search for events near me” in Act.";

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
    // In Point, these words can only be the name of a visible control.
    if task.mode == Mode::Point {
        return Ok(None);
    }
    let action = if let Some(query) = search(goal, &lower)? {
        Action::WebSearch {
            query: query.into(),
        }
    } else if let Some(name) = strip(&lower, &["open ", "launch ", "switch to "]) {
        ensure!(!several(name), "{ONE_STEP}");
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
        "chrome" => "Google Chrome",
        "edge" => "Microsoft Edge",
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
/// name. Enter, space and delete can submit or remove something, so they wait.
pub fn harmless(keys: &str) -> bool {
    matches!(
        keys,
        "escape" | "tab" | "shift+tab" | "up" | "down" | "left" | "right" | "home" | "end"
    ) || SHORTCUTS.iter().any(|(_, k)| *k == keys)
}

fn strip<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| text.strip_prefix(p))
}

const ONE_STEP: &str = "Built-in commands run one step at a time. Give the next step afterwards, or choose a model in Brains for several steps.";

fn several(words: &str) -> bool {
    [" and ", " then "].iter().any(|next| words.contains(next))
}

/// What to do with something the user said in voice control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spoken {
    /// Cancel running tasks and keep listening.
    Stop,
    /// Turn voice control off.
    Sleep,
    /// Bring Skyhand forward.
    Show,
    /// A built-in command, ready to run.
    Run(String, Mode),
    /// A request for a model. The user has to address Skyhand first, so other
    /// conversation in the room never becomes a task.
    Ask(String),
    Unknown,
}

const POINTERS: &[&str] = &["show me ", "point to ", "where is ", "find "];

pub fn spoken(heard: &str) -> Spoken {
    // Speech recognition describes sounds in brackets.
    let heard = heard.trim();
    if heard.starts_with(['[', '(', '*', '♪']) || heard.len() > 2048 {
        return Spoken::Unknown;
    }
    let (said, called) = addressed(heard);
    let text = tidy(said);
    let lower = text.to_ascii_lowercase();
    match lower.as_str() {
        "" => return Spoken::Unknown,
        "stop" | "stop it" | "stop that" | "stop now" => return Spoken::Stop,
        "stop listening" | "go to sleep" | "turn off voice control" => return Spoken::Sleep,
        "open skyhand" | "show skyhand" | "show inbox" | "open inbox" | "open task inbox" => {
            return Spoken::Show;
        }
        _ => {}
    }
    // “Computer, find a flight” is a request. “Find Search” names a control.
    if !called && strip(&lower, POINTERS).is_some() {
        return Spoken::Run(text, Mode::Point);
    }
    if acts(&lower) {
        return Spoken::Run(text, Mode::Act);
    }
    if called {
        Spoken::Ask(text)
    } else {
        Spoken::Unknown
    }
}

/// Remove a leading “Computer” or “Skyhand” and report whether it was there.
fn addressed(heard: &str) -> (&str, bool) {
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

/// Whether this is worded like a command for Act.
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
    ) else {
        return Ok(None);
    };
    let query = goal[goal.len() - query.len()..].trim();
    if let Some(quoted) = unquote(query) {
        return Ok(Some(quoted));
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
    if let Some(action) = standalone(task)? {
        return Ok(action);
    }
    ensure!(
        !obs.is_desktop(),
        "The active app has no open window. Open the app you want to use and try again."
    );
    let action = match task.mode {
        Mode::Point => {
            let name = strip(&lower, POINTERS)
                .unwrap_or(&lower)
                .trim_end_matches(['?', '.']);
            let el = target(obs, name, Intent::Point).map_err(|error| {
                if acts(&lower) {
                    anyhow::anyhow!(
                        "Point only highlights controls. Switch to Act for this command."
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
        Mode::Act => match lower.as_str() {
            _ if let Some((_, dy)) = SCROLLS.iter().find(|(phrase, _)| *phrase == lower) => {
                Action::Scroll { dy: *dy }
            }
            _ if let Some(keys) = shortcut(&lower) => Action::Key { key: keys.into() },
            _ if lower.starts_with("type ") => type_text(obs, goal[5..].trim())?,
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
        let button = matches!(
            el.role.as_str(),
            "AXButton"
                | "AXPopUpButton"
                | "AXMenuButton"
                | "button"
                | "push button"
                | "toggle button"
        );
        let clickable = field
            || button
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
            );
        match intent {
            Intent::Focus if !field => return false,
            Intent::Click if !clickable => return false,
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
            && !words.clone().any(|word| word.starts_with('-')),
        "Use one line of plain text, such as “Type quarterly report”."
    );
    ensure!(
        quoted.is_some() || !words.any(|word| matches!(word, "and" | "then")),
        "Use double quotes around a message with “and” or “then”."
    );
    Ok(Action::TypeText {
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::{Policy, safety::Decision};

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
                matches!(command(Mode::Point, goal, &obs), Ok(Action::Point {id, ..}) if id == expected)
            );
        }
        for goal in [
            "Sea",
            "Click Save",
            "Type secret",
            "Scroll down",
            "Open Calculator",
        ] {
            assert!(command(Mode::Point, goal, &obs).is_err(), "{goal}");
        }
    }

    #[test]
    fn roles_disambiguate_but_duplicate_names_fail_closed() {
        let mut obs = screen();
        obs.elements[1].label = "Search".into();
        for (mode, goal) in [(Mode::Point, "Find Search"), (Mode::Act, "Click Search")] {
            assert!(command(mode, goal, &obs).is_err());
        }
        assert_eq!(
            command(Mode::Act, "Focus the Search field", &obs).unwrap(),
            Action::Click { id: 1 }
        );
        assert_eq!(
            command(Mode::Act, "Click on the Search button", &obs).unwrap(),
            Action::Click { id: 2 }
        );
        // The current value is not part of a name.
        obs.elements[1].label = "Wi-Fi [1]".into();
        assert_eq!(
            command(Mode::Act, "Click Wi-Fi", &obs).unwrap(),
            Action::Click { id: 2 }
        );
        obs.elements[2].label = "Wi-Fi [0]".into();
        assert!(command(Mode::Act, "Click Wi-Fi", &obs).is_err());
        obs.elements[2].label = "Save".into();
        obs.elements[1].label = "Search field".into();
        assert_eq!(
            command(Mode::Act, "Click Search field", &obs).unwrap(),
            Action::Click { id: 1 }
        );
        obs.elements[0].secure = true;
        assert!(command(Mode::Act, "Focus Search", &obs).is_err());
        assert!(command(Mode::Act, "Type hello", &obs).is_err());
    }

    #[test]
    fn explicit_sensitive_click_still_requires_approval() {
        let obs = screen();
        let action = command(Mode::Act, "Click Send", &obs).unwrap();
        assert_eq!(action, Action::Click { id: 4 });
        assert!(matches!(
            Policy::default().authorize(&action, &obs, Mode::Act),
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
            assert!(command(Mode::Act, goal, &obs).is_err(), "{goal}");
        }
    }

    #[test]
    fn typing_preserves_only_the_literal_text_in_a_single_focused_field() {
        let mut obs = screen();
        for (goal, text) in [
            ("Type hello", "hello"),
            ("TYPE “Héllo  and goodbye!”", "Héllo  and goodbye!"),
        ] {
            assert_eq!(
                command(Mode::Act, goal, &obs).unwrap(),
                Action::TypeText { text: text.into() }
            );
        }
        for goal in [
            "Type ",
            "Type hello\nSend",
            "Type hello then click Send",
            "Type hello; run",
            "Type javascript:alert(1)",
            "Type $(date)",
            "Type sudo reboot",
            "Type ./script",
        ] {
            assert!(command(Mode::Act, goal, &obs).is_err(), "{goal}");
        }
        obs.elements[1].focused = true;
        assert!(command(Mode::Act, "Type hello", &obs).is_err());
        obs.elements[0].focused = false;
        assert!(command(Mode::Act, "Type hello", &obs).is_err());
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
            ("search google for salt and pepper", "salt and pepper"),
            ("Google what is 5 + 5?", "what is 5 + 5?"),
            ("Look up “read and then click”", "read and then click"),
        ] {
            assert_eq!(
                command(Mode::Act, goal, &desktop).unwrap(),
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
            assert!(command(Mode::Act, goal, &desktop).is_err(), "{goal}");
        }
        let error = command(Mode::Point, "Search for events", &screen()).unwrap_err();
        assert!(error.to_string().contains("Switch to Act"));
        // A control named like a search is still reachable by its exact name.
        let mut obs = screen();
        obs.elements[1].label = "Search for events".into();
        assert_eq!(
            command(Mode::Act, "Click Search for events", &obs).unwrap(),
            Action::Click { id: 2 }
        );
    }

    #[test]
    fn speech_becomes_a_command_only_when_it_is_worded_like_one() {
        let act = |goal: &str| Spoken::Run(goal.into(), Mode::Act);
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
                Spoken::Run("Where is settings".into(), Mode::Point),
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
            let action = command(Mode::Act, goal, &obs);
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
            command(Mode::Act, "Scroll down", &obs).unwrap(),
            Action::Scroll { dy: 240 }
        );
        assert_eq!(
            command(Mode::Act, "Scroll up one page", &obs).unwrap(),
            Action::Scroll { dy: -720 }
        );
        assert_eq!(
            command(Mode::Act, "Open calculator", &obs).unwrap(),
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
            assert!(command(Mode::Act, goal, &obs).is_err(), "{goal}");
        }
        // Any app can be named, so the policy has to refuse the unsafe ones.
        for goal in ["Open Terminal", "Open cmd.exe", "Switch to Keychain Access"] {
            let action = command(Mode::Act, goal, &obs).unwrap();
            assert!(
                Policy::default()
                    .authorize(&action, &obs, Mode::Act)
                    .is_err(),
                "{goal}"
            );
        }
        let mut task = Task {
            goal: "Click Send".into(),
            mode: Mode::Act,
            steps: vec!["Click Send in Notes".into()],
            ..Default::default()
        };
        assert!(matches!(next(&task, &obs), Ok(Action::Done { .. })));
        task.in_flight = Some("Click Send".into());
        assert!(next(&task, &obs).is_err());
    }
}
