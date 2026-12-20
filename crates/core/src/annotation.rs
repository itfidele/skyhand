//! Passive instructions anchored to controls in the current window. No desktop
//! coordinates or input commands are accepted from a model.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    #[default]
    Circle,
    Rectangle,
    Arrow,
    /// Each coordinate is a percentage of the target's bounds, from top left.
    Path {
        points: Vec<[u8; 2]>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: u32,
    pub caption: String,
    #[serde(default)]
    pub shape: Shape,
}

impl Step {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.id != 0
                && !self.caption.trim().is_empty()
                && self.caption.chars().count() <= 110
                && !self.caption.chars().any(char::is_control),
            "Choose a visible control and a one-line caption of up to 110 characters"
        );
        if let Shape::Path { points } = &self.shape {
            ensure!(
                (2..=64).contains(&points.len())
                    && points.iter().flatten().all(|&n| n <= 100)
                    && points.windows(2).any(|p| p[0] != p[1]),
                "Use 2 to 64 distinct path points in the control, as percentages"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub text: Option<String>,
    pub background: Option<String>,
}
impl Style {
    pub fn validate(&self) -> Result<()> {
        for name in [&self.text, &self.background].into_iter().flatten() {
            ensure!(
                name.len() <= 24 && color(name).is_some(),
                "Use a named color or #RRGGBB"
            );
        }
        if let (Some(fg), Some(bg)) = (&self.text, &self.background) {
            ensure!(
                color(fg) != color(bg),
                "Choose different text and background colors"
            );
        }
        Ok(())
    }
    pub fn apply(&mut self, change: Self) {
        if change.text.is_some() {
            self.text = change.text;
        }
        if change.background.is_some() {
            self.background = change.background;
        }
    }
}

pub fn color(name: &str) -> Option<[u8; 3]> {
    let hex = match name.trim().to_ascii_lowercase().as_str() {
        "white" => 0xffffff,
        "black" => 0,
        "red" => 0xef4343,
        "orange" => 0xff9234,
        "yellow" => 0xffeb46,
        "lime" => 0xc7ff45,
        "green" => 0x14804a,
        "blue" => 0x245be7,
        "navy" => 0x061025,
        "cyan" => 0x42e3ef,
        "purple" => 0x7224cb,
        "pink" => 0xff80c9,
        "gray" | "grey" => 0x717782,
        s => {
            let digits = s.strip_prefix('#')?;
            if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(digits, 16).ok()?
        }
    };
    let [_, r, g, b] = hex.to_be_bytes();
    Some([r, g, b])
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Next,
    Previous,
    Clear,
    Exit,
    Style(Style),
}

/// Match whole phrases only. Never turn ordinary typing or an app command
/// that mentions a color into an overlay command.
pub fn parse(text: &str) -> Option<Command> {
    let normalized = text.trim_end_matches([' ', '.', '!']).to_ascii_lowercase();
    if let Some((first, second)) = normalized.split_once(" and ") {
        // Only one change to each colour can be combined. Never ignore a
        // trailing action or apply the first half of a malformed request.
        if second.contains(" and ") {
            return None;
        }
        let Command::Style(mut style) = parse(first.trim_end_matches(','))? else {
            return None;
        };
        let Command::Style(other) = parse(second)? else {
            return None;
        };
        if style.text.is_some() == other.text.is_some() {
            return None;
        }
        style.apply(other);
        style.validate().ok()?;
        return Some(Command::Style(style));
    }
    let words: Vec<_> = normalized.split_whitespace().collect();
    let words = words.strip_prefix(&["please"]).unwrap_or(&words);
    match words {
        ["next"] | ["next", "step"] | ["go", "to", "the", "next", "step"] => Some(Command::Next),
        ["previous"] | ["previous", "step"] | ["go", "back", "one", "step"] => {
            Some(Command::Previous)
        }
        ["clear"]
        | [
            "clear" | "hide" | "remove",
            "annotations" | "overlay" | "highlights" | "drawings",
        ]
        | [
            "clear" | "hide" | "remove",
            "the",
            "annotations" | "overlay" | "highlights" | "drawings",
        ]
        | ["end" | "stop", "tutorial"] => Some(Command::Clear),
        _ => {
            let words = match words {
                ["change" | "set" | "make", rest @ ..] => rest,
                _ => words,
            };
            let words = words.strip_prefix(&["the"]).unwrap_or(words);
            let words = match words {
                ["color" | "colour", "of", "the", rest @ ..] => rest,
                ["color" | "colour", "of", rest @ ..] => rest,
                _ => words,
            };
            let words = words.strip_prefix(&["overlay"]).unwrap_or(words);
            let [field @ ("text" | "background" | "caption"), rest @ ..] = words else {
                return None;
            };
            let rest = match rest {
                ["color" | "colour", rest @ ..] => rest,
                _ => rest,
            };
            let [value] = rest.strip_prefix(&["to"]).unwrap_or(rest) else {
                return None;
            };
            color(value)?;
            let mut style = Style::default();
            if *field == "background" {
                style.background = Some((*value).into());
            } else {
                style.text = Some((*value).into());
            }
            Some(Command::Style(style))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_unbounded_or_degenerate_geometry() {
        let step = |points| Step {
            id: 1,
            caption: "Search".into(),
            shape: Shape::Path { points },
        };
        let drawing = step(vec![[0, 100], [50, 0], [100, 100]]);
        drawing.validate().unwrap();
        assert_eq!(
            serde_json::from_str::<Step>(&serde_json::to_string(&drawing).unwrap()).unwrap(),
            drawing
        );
        for points in [
            vec![],
            vec![[1, 1]; 2],
            vec![[0, 0], [101, 0]],
            vec![[0, 0]; 65],
        ] {
            assert!(step(points).validate().is_err());
        }
        assert!(
            serde_json::from_str::<Step>(r#"{"id":2,"caption":"Next","shape":"circle","x":2}"#)
                .is_err()
        );
    }

    #[test]
    fn style_commands_are_narrow_and_merge() {
        let mut style = Style::default();
        for phrase in [
            "Please change the overlay text color to Red.",
            "Make the background #ABCdef",
        ] {
            let Some(Command::Style(change)) = parse(phrase) else {
                panic!()
            };
            style.apply(change);
        }
        assert_eq!(style.text.as_deref(), Some("red"));
        assert_eq!(
            color(style.background.as_deref().unwrap()),
            Some([171, 205, 239])
        );
        assert_eq!(parse("Next step"), Some(Command::Next));
        assert_eq!(parse("previous"), Some(Command::Previous));
        assert_eq!(parse("clear annotations"), Some(Command::Clear));
        assert_eq!(
            parse("Make the background navy and the text white."),
            Some(Command::Style(Style {
                text: Some("white".into()),
                background: Some("navy".into()),
            }))
        );
        assert_eq!(
            parse("change the color of the background to pink"),
            parse("make background pink")
        );
        assert!(
            Style {
                text: Some("white".into()),
                background: Some("#FFFFFF".into())
            }
            .validate()
            .is_err()
        );
        for s in [
            "go back",
            "type next",
            "change the text color to red and click Send",
            "make text red and background red",
            "text green and text red",
            "text white and clear",
            "background #+00010",
            "exit",
        ] {
            assert_eq!(parse(s), None);
        }
    }
}
