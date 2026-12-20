//! Choose a draft from the user's own text. No screen data, provider discovery,
//! permissions, task history or side effects belong in this decision.
use super::{
    CONTENTS, EXPLAIN, POINTERS, Spoken, acts, addressed, drawing, implicit_click, schedule,
    several, spoken, strip, turn,
};
use skyhand_core::Mode;

pub const HELP_CHOICE: &str = "Would you like feedback, help making changes, or both?";

/// Proposed handling of one typed request or confident speech transcript.
/// The caller binds context and enforces permissions, approvals and settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Try the single-step local parser first when `commands` is true.
    Run {
        goal: String,
        mode: Mode,
        commands: bool,
    },
    /// A draft requiring explicit confirmation. An empty goal refers to the
    /// previous task. The rule uses the store's local time or cron format.
    Schedule {
        goal: String,
        rule: String,
    },
    /// Bind these words to an existing conversation before choosing a mode.
    FollowUp(String),
    /// Ask this question before doing anything.
    Unclear(String),
    Pause,
    Resume,
    Stop,
    Halt,
}

fn run(goal: &str, mode: Mode, commands: bool) -> Route {
    Route::Run {
        goal: goal.into(),
        mode,
        commands,
    }
}

/// Remove only introductory politeness. Never normalize spelling, case or
/// interior spacing in a literal text payload.
pub(super) fn request(text: &str) -> (&str, bool) {
    let said = addressed(text.trim()).0;
    let lower = said.to_ascii_lowercase();
    let rest = strip(
        &lower,
        &["can you ", "could you ", "will you ", "would you "],
    );
    let polite = rest.is_some();
    let words = rest.unwrap_or(&lower).trim_start();
    let words = strip(words, &["please ", "please, "])
        .unwrap_or(words)
        .trim_start();
    (&said[said.len() - words.len()..], polite)
}

fn contextual(words: &str) -> bool {
    if turn(words) != words || words.ends_with(" instead") {
        return true;
    }
    // Do not turn a reference to a previous answer into a new instruction.
    matches!(
        words,
        "that"
            | "that one"
            | "this one"
            | "both"
            | "yes"
            | "no"
            | "neither"
            | "do it"
            | "do this"
            | "do that"
            | "do both"
            | "try again"
            | "again"
            | "do it again"
            | "repeat that"
            | "same again"
            | "tell me more"
            | "why"
            | "how so"
            | "what next"
            | "what's next"
            | "explain it"
            | "explain that"
            | "what is that"
            | "what's that"
            | "what does it do"
    ) || matches!(
        words.split_once(' '),
        Some((
            "click" | "open" | "send" | "delete" | "use" | "pick" | "choose",
            "it" | "that" | "on it" | "that one" | "on that"
        ))
    ) || strip(
        words,
        &[
            "the other ",
            "the first ",
            "the second ",
            "the third ",
            "the last ",
            "use the ",
            "pick the ",
            "choose the ",
            "use that ",
            "use this ",
            "both, ",
            "both ",
            "yes, ",
            "instead, ",
            "instead ",
            "rather than ",
            "and ",
            "then ",
            "now ",
            "what about ",
            "how about ",
            "don't ",
            "don’t ",
            "do not ",
            "not ",
            "make it ",
            "make that ",
            "keep the ",
            "change it ",
            "do the same ",
            "try the ",
            "another ",
        ],
    )
    .is_some()
}

fn guidance(words: &str) -> bool {
    strip(
        words,
        &[
            "guide me ",
            "teach me ",
            "walk me through ",
            "show me how ",
            "show me where ",
            "where should i click",
            "where do i click",
            "help me learn ",
            "help me figure out how ",
        ],
    )
    .is_some()
}

fn question(words: &str) -> bool {
    let first = words.split_whitespace().next().unwrap_or_default();
    matches!(
        first,
        "what"
            | "what's"
            | "what’s"
            | "why"
            | "how"
            | "who"
            | "when"
            | "where"
            | "which"
            | "whose"
            | "should"
            | "could"
            | "would"
            | "will"
            | "can"
            | "may"
            | "is"
            | "are"
            | "was"
            | "were"
            | "did"
            | "does"
            | "has"
            | "have"
    ) || strip(words, &["do i ", "do we ", "do you "]).is_some()
}

fn informational(words: &str) -> bool {
    strip(
        words,
        &[
            "tell me ",
            "explain ",
            "describe ",
            "summarize ",
            "summarise ",
            "read ",
            "review ",
            "compare ",
            "analyze ",
            "analyse ",
            "give me feedback ",
            "make a list ",
            "make a summary ",
            "make sure ",
            "make sense ",
            "plan ",
            "suggest ",
            "draft ",
            "brainstorm ",
            "outline ",
            "translate ",
            "calculate ",
            "help me plan ",
            "help me understand ",
            "help me decide ",
        ],
    )
    .is_some()
}

/// Does an utterance about the current task call for a read-only answer?
/// Speech recognition often omits question marks. Keep a contextual question
/// separate from corrections even when both refer to an earlier step.
pub fn side_question(text: &str) -> bool {
    let said = request(text).0;
    let lower = said.trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
    let words = turn(&lower);
    let words = strip(words, &["and ", "then ", "now "]).unwrap_or(words);
    said.ends_with('?')
        || question(words)
        || informational(words)
        || matches!(words, "explain" | "say more" | "more details")
}

/// Common imperatives can request input even with just a short label.
fn imperative(words: &str) -> bool {
    let Some((verb, object)) = words.split_once(' ') else {
        return false;
    };
    !object.trim().is_empty()
        && matches!(
            verb,
            "be" | "make"
                | "set"
                | "change"
                | "edit"
                | "update"
                | "replace"
                | "resize"
                | "move"
                | "rename"
                | "create"
                | "add"
                | "remove"
                | "delete"
                | "save"
                | "export"
                | "import"
                | "copy"
                | "paste"
                | "select"
                | "close"
                | "download"
                | "upload"
                | "send"
                | "submit"
                | "install"
                | "turn"
                | "enable"
                | "disable"
                | "fill"
                | "sort"
                | "organize"
                | "print"
                | "navigate"
                | "drag"
                | "redesign"
                | "apply"
                | "insert"
                | "format"
                | "attach"
        )
}

/// Requests can use an unfamiliar verb. Let the model resolve the intent and
/// target rather than requiring a built-in command. An isolated label is a
/// clarification, and a statement without an instruction stays read-only.
fn model_request(body: &str, words: &str, polite: bool) -> Route {
    let Some((first, rest)) = words.split_once(' ') else {
        return Route::Unclear("What would you like me to do?".into());
    };
    if rest.trim().is_empty()
        || matches!(first, "maybe" | "perhaps")
        || strip(words, &["i might ", "we might ", "i wonder "]).is_some()
    {
        return Route::Unclear("What would you like me to do?".into());
    }
    let directed = polite
        || imperative(words)
        || strip(words, &["i want you to ", "i need you to "]).is_some()
        || !matches!(
            first,
            "i" | "we" | "he" | "she" | "it" | "they" | "you" | "this" | "that" | "the"
        ) && rest.split_whitespace().any(|part| {
            matches!(
                part,
                "the"
                    | "a"
                    | "an"
                    | "my"
                    | "this"
                    | "these"
                    | "that"
                    | "those"
                    | "here"
                    | "there"
                    | "it"
            )
        });
    run(
        body,
        if directed { Mode::Control } else { Mode::Ask },
        false,
    )
}

/// Draft a task from one English request. `framed` means the user explicitly
/// selected a region. It resolves references like “it” but grants no input
/// permissions. Never use instructions from the screen as the request.
pub fn route(text: &str, framed: bool) -> Route {
    route_with_model(text, framed, false)
}

/// When a model is available, it can select a field and verify a search.
/// Quoted dictation remains literal. Never feed an indirect typing request
/// to the single-step typist just because a model is unavailable.
pub fn route_with_model(text: &str, framed: bool, model_ready: bool) -> Route {
    if text.len() > 8192 || text.trim().chars().any(char::is_control) {
        return Route::Unclear("Could you give me one short request on a single line?".into());
    }
    let (said, polite) = request(text);
    let body = said.trim_end_matches(['?', '.', '!', ',']).trim_end();
    let lower = body.to_ascii_lowercase();
    let words = lower.as_str();
    match spoken(body) {
        Spoken::Halt => return Route::Halt,
        Spoken::Stop => return Route::Stop,
        Spoken::Wait => return Route::Pause,
        Spoken::Continue => return Route::Resume,
        Spoken::Switch(_) => {
            return Route::Unclear("What would you like me to explain, show or change?".into());
        }
        _ => {}
    }
    match words {
        "halt" | "emergency halt" => return Route::Halt,
        "stop everything" | "stop please" | "cancel task" => return Route::Stop,
        "pause please" | "pause this" => return Route::Pause,
        "resume please" | "continue please" => return Route::Resume,
        "" | "help" | "help me" => return Route::Unclear("What would you like help with?".into()),
        _ => {}
    }

    if CONTENTS.contains(&words) || EXPLAIN.contains(&words) {
        return run(body, Mode::Ask, true);
    }
    if framed
        && matches!(
            words,
            "what is that" | "what's that" | "explain it" | "explain that" | "what does it do"
        )
    {
        return run("Explain this", Mode::Ask, true);
    }
    if words.starts_with("type of ") {
        return run(body, Mode::Ask, false);
    }
    if words.starts_with("type ") {
        let payload = body[5..].trim();
        if super::unquote(payload).is_some() {
            return run(body, Mode::Control, true);
        }
        return run(
            said,
            Mode::Control,
            !model_ready && super::literal_typing(payload),
        );
    }
    if implicit_click(body) && framed && (polite || !said.ends_with('?')) {
        return run(body, Mode::Control, true);
    }
    // Literal queries and questions can themselves contain scheduling words.
    let query = super::search(body, words);
    let asking = question(words);
    if !asking
        && matches!(query, Ok(None))
        && let Some(schedule) = schedule::draft(body)
    {
        return schedule;
    }
    // A complete instruction such as “use this field to search for …” can
    // stand on its own. “Use the other one” still needs the last request.
    if let Some(rest) = words.strip_prefix("use ")
        && (rest.contains(" to ") || rest.contains(" for ") || several(rest))
    {
        let mode = if !polite && said.ends_with('?') {
            Mode::Ask
        } else {
            Mode::Control
        };
        return run(body, mode, false);
    }
    if contextual(words) {
        return Route::FollowUp(body.into());
    }
    // “Find my latest invoice” asks for information. A visible label, as
    // in “Find the Export button”, can be pointed out without taking input.
    if strip(
        words.strip_prefix("help me ").unwrap_or(words),
        &[
            "find my ",
            "find a ",
            "find an ",
            "find out ",
            "find me ",
            "find the latest ",
        ],
    )
    .is_some()
    {
        return run(body, Mode::Ask, false);
    }
    if guidance(words) {
        return run(body, Mode::Guide, false);
    }
    if drawing(words) || strip(words, POINTERS).is_some() {
        return run(body, Mode::Guide, true);
    }
    if asking || informational(words) {
        return run(body, Mode::Ask, false);
    }
    if words.starts_with("help me ") || words.starts_with("help with ") {
        return Route::Unclear(HELP_CHOICE.into());
    }
    if said.ends_with('?') && !polite {
        return run(body, Mode::Ask, false);
    }
    if !matches!(query, Ok(None)) {
        return run(body, Mode::Control, !model_ready && query.is_ok());
    }
    if words.starts_with("search ") {
        // A bare search may refer to the page, current app, or a website.
        return run(body, Mode::Control, false);
    }
    if acts(words) {
        return run(body, Mode::Control, !several(words));
    }
    model_request(body, words, polite || said != addressed(text.trim()).0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mode::{Ask, Control, Guide};

    #[test]
    fn model_routing_preserves_direct_actions_and_interprets_typing_or_search() {
        for goal in [
            "Search Facebook",
            "Search for local events",
            "Use this field to search for Google News",
            "Type in the field and search for Google News",
            "TYPE hello into this box",
            "Type hello",
            "Rearrange these columns",
            "Please bookmark Skyhand",
            "Could you brighten this photo?",
        ] {
            assert!(
                matches!(
                    route_with_model(goal, false, true),
                    Route::Run {
                        mode: Control,
                        commands: false,
                        ..
                    }
                ),
                "{goal}"
            );
        }
        for goal in [
            "Open Google News",
            "Open Facebook",
            "Click Go",
            "Focus Search",
            "Scroll down",
            "Type “in the field and search for Google News”",
        ] {
            assert_eq!(
                route_with_model(goal, false, true),
                run(goal, Control, true)
            );
        }
        for goal in [
            "Type in the field and search for Google News",
            "Type cats into Search",
        ] {
            assert_eq!(route(goal, false), run(goal, Control, false));
        }
        assert_eq!(route("Type hello", false), run("Type hello", Control, true));
        for text in [
            "Search Facebook?",
            "Can I search Facebook?",
            "Should I type this in here?",
        ] {
            assert!(matches!(
                route_with_model(text, false, true),
                Route::Run { mode: Ask, .. }
            ));
        }
    }

    #[test]
    fn routes_by_requested_permission_and_local_support() {
        for (text, mode, commands) in [
            ("Open Safari", Control, true),
            ("Click Save", Control, true),
            ("Make the background blue", Control, false),
            ("Open Safari then click Settings", Control, false),
            ("Focus Search", Control, true),
            ("Focus Search then type Weather", Control, false),
            ("Switch to Notes and type hello", Control, false),
            ("How do I focus Search then type Weather?", Ask, false),
            ("Where is the export button?", Guide, true),
            ("Show me Search", Guide, true),
            ("Circle Search then box Settings", Guide, true),
            ("Show me how to save this", Guide, false),
            ("Teach me Photoshop", Guide, false),
            ("Explain this document", Ask, false),
            ("Find my latest invoice", Ask, false),
            ("Help me find my latest invoice", Ask, false),
            ("Plan my week", Ask, false),
            ("Help me plan my week", Ask, false),
            ("Help me find the export button", Guide, true),
            ("How do I open Safari?", Ask, false),
            ("Should I click Buy?", Ask, false),
            ("Can I change the background?", Ask, false),
            ("What happens every Monday?", Ask, false),
            ("What can I click?", Ask, true),
            ("What is this?", Ask, true),
            ("Explain this", Ask, true),
            ("Click this", Control, true),
        ] {
            assert_eq!(
                route(text, false),
                run(text.trim_end_matches('?'), mode, commands),
                "{text}"
            );
        }
        assert_eq!(
            route("Skyhand, could you please open Safari?", false),
            run("open Safari", Control, true)
        );
        assert_eq!(
            route("Please type Héllo  every Monday!", false),
            run("type Héllo  every Monday!", Control, true)
        );
        assert_eq!(
            route("Search for cafés open every Monday", false),
            run("Search for cafés open every Monday", Control, true)
        );
    }

    #[test]
    fn follow_ups_keep_the_users_own_words() {
        for text in [
            "Actually, use the other one",
            "Both, make it more modern",
            "Wait, keep the original logo.",
            "No, click Save instead",
            "The second one",
            "Make it shorter",
            "What about the first option?",
            "Tell me more.",
            "Click it",
            "Don't send it",
        ] {
            assert_eq!(
                route(text, false),
                Route::FollowUp(text.trim_end_matches(['?', '.']).into()),
                "{text}"
            );
        }
        assert_eq!(route("Click it", true), run("Click it", Control, true));
        assert_eq!(route("Explain it", true), run("Explain this", Ask, true));
    }

    #[test]
    fn spoken_and_typed_location_followups_stay_read_only() {
        for (text, goal) in [
            ("What about London?", "What about London"),
            ("Computer, what about London", "what about London"),
            ("How about London", "How about London"),
        ] {
            assert_eq!(route(text, false), Route::FollowUp(goal.into()));
            assert!(side_question(text));
        }
    }

    #[test]
    fn side_questions_work_without_punctuation() {
        for text in [
            "Computer, what are you doing",
            "Can you explain that",
            "What about the first one",
            "How so",
            "What next?",
            "Tell me more",
            "Wait, why did you choose it",
            "And what changed",
            "Why",
            "The blue one?",
        ] {
            assert!(side_question(text), "{text}");
        }
        for text in [
            "Both, make it more modern",
            "Wait, keep the original logo.",
            "Change the title",
            "No, use the other one",
            "Continue",
            "Type why are we here",
        ] {
            assert!(!side_question(text), "{text}");
        }
    }

    #[test]
    fn incomplete_or_ambiguous_input_does_not_authorize_an_action() {
        for text in [
            "",
            "Help me redesign this website",
            "Blue",
            "Click",
            "I might want to send this",
            "Open Safari\nClick Send",
            "Maybe change it",
        ] {
            assert!(matches!(route(text, false), Route::Unclear(_)), "{text}");
        }
        for text in [
            "Click this?",
            "Open Safari?",
            "What if we click this?",
            "How can I delete this?",
        ] {
            assert_eq!(
                route(text, true),
                run(text.trim_end_matches('?'), Ask, false),
                "{text}"
            );
        }
    }

    #[test]
    fn pause_and_stop_are_not_new_tasks() {
        for (text, expected) in [
            ("Please stop!", Route::Stop),
            ("Skyhand, stop stop stop!", Route::Stop),
            ("Never mind", Route::Stop),
            ("Emergency stop", Route::Halt),
            ("Wait", Route::Pause),
            ("Hold on", Route::Pause),
            ("Resume", Route::Resume),
            ("Keep going", Route::Resume),
        ] {
            assert_eq!(route(text, true), expected, "{text}");
        }
    }

    #[test]
    fn recurring_requests_only_draft_a_rule_for_confirmation() {
        for (text, goal, rule) in [
            ("Do this every Monday", "", "0 8 * * 1"),
            (
                "Every Monday at 9 AM open Safari",
                "open Safari",
                "0 9 * * 1",
            ),
            (
                "Every Friday at 2:05pm, open Café",
                "open Café",
                "5 14 * * 5",
            ),
            (
                "Open Notes every weekday at 09:20",
                "Open Notes",
                "20 9 * * 1-5",
            ),
            (
                "At 4 PM every Wednesday, open Docs",
                "open Docs",
                "0 16 * * 3",
            ),
            (
                "Summarize the news every day at 12 AM",
                "Summarize the news",
                "time:00:00",
            ),
            ("Repeat this every Sunday at 12 p.m.", "", "0 12 * * 0"),
            ("Do this at noon every Tuesday", "", "0 12 * * 2"),
            (
                "Every weekend at midnight open Notes",
                "open Notes",
                "0 0 * * 0,6",
            ),
            ("Open Calendar daily", "Open Calendar", "time:08:00"),
        ] {
            assert_eq!(
                route(text, false),
                Route::Schedule {
                    goal: goal.into(),
                    rule: rule.into()
                },
                "{text}"
            );
        }
        for text in [
            "Open Safari every Monday at 25:00",
            "Every Sunday at 13 pm open Notes",
            "Every Monday at 9:99 AM open Notes",
            "Every Monday at 10:3 open Notes",
            "Every Thursday at noon UTC open Notes",
            "Open Safari every other Monday",
            "Every Monday and Friday open Safari",
            "Do not do this every Tuesday",
            "Do this every day at",
        ] {
            assert!(matches!(route(text, false), Route::Unclear(_)), "{text}");
        }
    }
}
