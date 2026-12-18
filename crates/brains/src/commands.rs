//! A single local instruction. Only the user's goal supplies verbs or text.
//! The caller passes the proposed action through normal policy and approvals.
use anyhow::{Context, Result, bail, ensure};
use skyhand_core::{Action, Element, Mode, Observation, Task};

const HELP: &str = "Try “Find Search” in POINT, or “Click Search”, “Focus Name”, “Type hello”, “Scroll down” or “Open Calculator” in ACT.";

pub fn next(task: &Task, obs: &Observation) -> Result<Action> {
    ensure!(
        task.held.is_none() && task.in_flight.is_none() && task.replans == 0,
        "Review the previous action before starting a new command."
    );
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
    ensure!(
        !task.goal.chars().any(char::is_control) && task.goal.len() <= 8192,
        "Enter a single line. {HELP}"
    );
    let goal = task.goal.trim();
    // ASCII folding keeps byte offsets intact for the untouched Type payload.
    let lower = goal.to_ascii_lowercase();
    let action = match task.mode {
        Mode::Point => {
            let name = ["show me ", "point to ", "where is ", "find "]
                .iter()
                .find_map(|prefix| lower.strip_prefix(prefix))
                .unwrap_or(&lower)
                .trim_end_matches(['?', '.']);
            let el = target(obs, name, Intent::Point)?;
            Action::Point {
                id: el.id,
                caption: el.label.trim().to_owned(),
            }
        }
        Mode::Act => match lower.as_str() {
            "scroll up" => Action::Scroll { dy: -240 },
            "scroll down" => Action::Scroll { dy: 240 },
            "scroll up one page" => Action::Scroll { dy: -720 },
            "scroll down one page" => Action::Scroll { dy: 720 },
            _ if lower.starts_with("type ") => type_text(obs, goal[5..].trim())?,
            _ if let Some(name) = lower.strip_prefix("open ") => {
                let app = match name.trim() {
                    "calculator" => "Calculator",
                    #[cfg(target_os = "macos")]
                    "finder" => "Finder",
                    #[cfg(target_os = "macos")]
                    "textedit" => "TextEdit",
                    #[cfg(windows)]
                    "file explorer" => "File Explorer",
                    #[cfg(windows)]
                    "notepad" => "Notepad",
                    #[cfg(windows)]
                    "paint" => "Paint",
                    #[cfg(target_os = "linux")]
                    "files" | "file manager" => "Files",
                    #[cfg(target_os = "linux")]
                    "text editor" => "Text Editor",
                    _ => bail!("That app is outside the local list. Try “Open Calculator”."),
                };
                Action::OpenApp { name: app.into() }
            }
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
        // Never use substring, fuzzy, positional or first-match selection.
        label == name
            || label == short
            || field_name == Some(label.as_str())
            || button_name == Some(label.as_str())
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
    let quoted = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('“').and_then(|s| s.strip_suffix('”')));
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
            "Press Enter",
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
                name: "Calculator".into()
            }
        );
        for goal in [
            "Scroll down forever",
            "Open Terminal",
            "Open cmd.exe",
            "Open Calculator and click 5",
        ] {
            assert!(command(Mode::Act, goal, &obs).is_err());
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
