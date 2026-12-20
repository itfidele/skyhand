//! Narrow English grammar for a recurring task draft. Unrecognized recurrence
//! or clock syntax asks for clarification, never an immediate one-off action.
use super::Route;

const DAYS: [&str; 7] = [
    "sunday",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
];

/// First token and unconsumed text. The original byte offsets remain valid
/// because the caller uses ASCII folding only.
fn split(words: &str) -> (&str, &str) {
    let (word, rest) = words.split_once([' ', ',']).unwrap_or((words, ""));
    (word, rest.trim_start_matches([' ', ',']))
}

fn day(name: &str) -> Option<&'static str> {
    match name {
        "day" | "daily" => Some("*"),
        "weekday" | "weekdays" => Some("1-5"),
        "weekend" | "weekends" => Some("0,6"),
        _ => DAYS
            .iter()
            .position(|&d| name.strip_suffix('s').unwrap_or(name) == d)
            .map(|i| ["0", "1", "2", "3", "4", "5", "6"][i]),
    }
}

fn clock(words: &str) -> Option<(u8, u8, &str)> {
    let (word, mut rest) = split(words);
    match word {
        "noon" => return Some((12, 0, rest)),
        "midnight" => return Some((0, 0, rest)),
        _ => {}
    }
    let mut number = word;
    let mut period = "";
    for suffix in ["am", "pm", "a.m.", "p.m.", "a.m", "p.m"] {
        if let Some(time) = word.strip_suffix(suffix) {
            number = time;
            period = suffix;
            break;
        }
        let (next, tail) = split(rest);
        if next == suffix {
            period = suffix;
            rest = tail;
            break;
        }
    }
    let (hour, minute) = number.split_once(':').unwrap_or((number, "00"));
    if !(1..=2).contains(&hour.len())
        || minute.len() != 2
        || !hour
            .bytes()
            .chain(minute.bytes())
            .all(|n| n.is_ascii_digit())
    {
        return None;
    }
    let mut h = hour.parse::<u8>().ok()?;
    let m = minute.parse::<u8>().ok()?;
    if !period.is_empty() {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + if period.starts_with('p') { 12 } else { 0 };
    }
    (h < 24 && m < 60).then_some((h, m, rest))
}

fn parse(text: &str, lower: &str, start: usize) -> Option<Route> {
    let mut before = lower[..start].trim_end_matches([' ', ',']);
    // A suffix can be introduced as "on Mondays" or "for every Monday".
    before = before
        .strip_suffix(" on")
        .or_else(|| before.strip_suffix(" for"))
        .unwrap_or(before);
    let (token, after) = split(&lower[start..]);
    let (name, mut after) = if token == "every" {
        split(after)
    } else {
        (token, after)
    };
    let day = day(name)?;
    let (h, m) = if let Some(time) = after.strip_prefix("at ") {
        let (h, m, remaining) = clock(time.trim_start())?;
        after = remaining;
        (h, m)
    } else if let Some((goal, time)) = before
        .rsplit_once(" at ")
        .or_else(|| before.strip_prefix("at ").map(|t| ("", t)))
    {
        let (h, m, remaining) = clock(time.trim_start())?;
        if !remaining.is_empty() {
            return None;
        }
        before = goal;
        (h, m)
    } else {
        // Match the default time already shown in Schedules.
        (8, 0)
    };
    let (first, _) = split(after);
    if first.starts_with(|c: char| c.is_ascii_digit())
        || matches!(
            first,
            "at" | "and"
                | "or"
                | "except"
                | "from"
                | "until"
                | "starting"
                | "am"
                | "pm"
                | "utc"
                | "gmt"
                | "est"
                | "pst"
                | "morning"
                | "evening"
                | "night"
        )
        || after.contains(" every ")
    {
        return None;
    }
    let goal = match (before, after) {
        ("" | "on" | "schedule" | "repeat", _) => &text[text.len() - after.len()..],
        (_, "") => &text[..before.len()],
        _ => return None,
    };
    let goal = match goal.to_ascii_lowercase().as_str() {
        "do this" | "do that" | "do it" | "run this" | "run that" | "run it" | "repeat this"
        | "repeat that" | "repeat it" | "schedule this" | "schedule it" | "this" | "that"
        | "it" => String::new(),
        _ => goal.to_owned(),
    };
    let rule = if day == "*" {
        format!("time:{h:02}:{m:02}")
    } else {
        format!("{m} {h} * * {day}")
    };
    Some(Route::Schedule { goal, rule })
}

pub(super) fn draft(text: &str) -> Option<Route> {
    let lower = text.to_ascii_lowercase();
    let mut start = 0;
    for word in lower.split_inclusive(' ') {
        let token = word.trim_end_matches([' ', ',']);
        if matches!(token, "every" | "daily" | "weekdays" | "weekends")
            || token.ends_with('s') && day(token).is_some()
        {
            if super::strip(
                &lower,
                &["stop ", "cancel ", "never ", "don't ", "don’t ", "do not "],
            )
            .is_some()
            {
                return Some(Route::Unclear(
                    "To stop a recurring task, open Schedules in Settings and remove its rule."
                        .into(),
                ));
            }
            return Some(parse(text, &lower, start).unwrap_or_else(|| {
                Route::Unclear(
                    "Which day and local time should I use? Try “every Monday at 9 AM”.".into(),
                )
            }));
        }
        start += word.len();
    }
    None
}
