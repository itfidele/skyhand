//! A direct launch can use only a known destination or browser. Parse the
//! entire request before returning an action, including any browser choice.
use super::{
    routing::{independent_lookup, request},
    strip, turn, unquote,
};
use skyhand_core::{Action, Browser, Site};

enum Launch {
    Site(Site, Option<Browser>, Option<String>),
    App(Browser),
}

fn browser(name: &str) -> Option<Browser> {
    // A single observed keyboard slip, only in an explicit browser position.
    // Never fuzzy-match URLs, arbitrary installed apps or search text.
    match name {
        "chrkme" => Some(Browser::Chrome),
        _ => Browser::parse(name),
    }
}

fn site(name: &str) -> Option<Site> {
    if name == "google search" {
        return Some(Site::Google);
    }
    let address = name.strip_prefix("https://").unwrap_or(name);
    let host = address.strip_suffix('/').unwrap_or(address);
    Site::ALL.into_iter().find(|site| {
        let canonical = site
            .url()
            .trim_start_matches("https://")
            .trim_end_matches('/');
        name.eq_ignore_ascii_case(site.name())
            || host == canonical
            || canonical.strip_prefix("www.") == Some(host)
    })
}

fn words(text: &str) -> Option<&str> {
    if text.len() > 8192 || text.chars().any(char::is_control) {
        return None;
    }
    let (said, polite) = request(text);
    if said.ends_with('?') && !polite {
        return None;
    }
    Some(said.trim_end_matches(['.', '!', '?', ',']).trim_end())
}

const BROWSER_SEPARATORS: [&str; 4] = [" in ", " using ", " with ", " on "];

fn browser_choice(target: &str) -> Option<(Site, &str)> {
    BROWSER_SEPARATORS.into_iter().find_map(|separator| {
        let (name, choice) = target.split_once(separator)?;
        Some((site(name.trim())?, choice.trim()))
    })
}

/// Don't reinterpret an unsupported site request as the name of an app.
pub(super) fn invalid_app_target(target: &str) -> bool {
    let target = target.trim();
    browser_choice(target).is_some()
        || target.contains(" --")
        || target.starts_with("www.")
        || target.split_whitespace().next().is_some_and(|word| {
            word.contains('.') && !word.ends_with(".exe") && !word.ends_with(".app")
        })
}

// Distinguish an explicit default browser from an unsupported browser.
fn selected_browser(choice: &str) -> Option<Option<Browser>> {
    Some(match choice {
        "a browser"
        | "any browser"
        | "any web browser"
        | "my browser"
        | "the browser"
        | "browser"
        | "default browser"
        | "default web browser"
        | "the default browser"
        | "my default browser" => None,
        _ => Some(Browser::parse(
            choice.strip_suffix(" browser").unwrap_or(choice),
        )?),
    })
}

fn engine(name: &str) -> Option<Site> {
    site(name.trim()).filter(|s| matches!(s, Site::YouTube | Site::Google))
}

/// “Search YouTube in Safari for …” and “Open YouTube in Safari and
/// search for …” both name a single destination, with no intermediate input.
fn search_prefix(lower: &str) -> Option<(Option<Site>, Option<&str>, &str)> {
    if let Some(query) = strip(lower, &["search for ", "look up "]) {
        return Some((None, None, query));
    }
    if let Some(query) = strip(lower, &["search the web for ", "google "]) {
        return Some((Some(Site::Google), None, query));
    }
    let (target, query) = if let Some(rest) = strip(lower, &["search on ", "search "]) {
        rest.split_once(" for ")?
    } else {
        strip(lower, &["open ", "go to "])?.split_once(" and search for ")?
    };
    if let Some((site @ (Site::YouTube | Site::Google), choice)) = browser_choice(target) {
        Some((Some(site), Some(choice), query))
    } else {
        Some((Some(engine(target)?), None, query))
    }
}

/// Peel off only complete destinations. Any remaining reference, second
/// destination or instruction must keep the lookup out of the local path.
fn targeted_search(body: &str, lower: &str) -> Option<Launch> {
    let (mut destination, prefix, raw) = search_prefix(lower)?;
    let start = lower.len() - raw.len();
    let suffix = BROWSER_SEPARATORS.into_iter().find_map(|separator| {
        let (query, suffix) = raw.rsplit_once(separator)?;
        Some((query.trim_end(), selected_browser(suffix.trim())?))
    });
    if prefix.is_some() && suffix.is_some() {
        return None;
    }
    let (mut query, browser) = match prefix {
        Some(choice) => (raw, selected_browser(choice)?),
        None => suffix.unwrap_or((raw, None)),
    };
    if destination.is_none()
        && let Some((text, name)) = query.rsplit_once(" on ")
        && let Some(site) = engine(name)
    {
        destination = Some(site);
        query = text.trim_end();
    } else if destination != Some(Site::YouTube) && prefix.is_none() && suffix.is_none() {
        // Ordinary Google lookups keep their existing WebSearch behavior.
        return None;
    }
    // ASCII case folding preserves byte positions, including non-ASCII text.
    let query = body[start..start + query.len()].trim();
    if !independent_lookup(query) {
        return None;
    }
    Some(Launch::Site(
        destination.unwrap_or(Site::Google),
        browser,
        Some(unquote(query).unwrap_or(query).to_owned()),
    ))
}

fn direct(body: &str) -> Option<Launch> {
    let lower = body.to_ascii_lowercase();
    let words = lower.as_str();
    if let Some(search) = targeted_search(body, words) {
        return Some(search);
    }
    if let Some(name) = strip(words, &["open ", "launch ", "switch to "])
        && let Some(app) = browser(name.trim())
    {
        return Some(Launch::App(app));
    }
    let target = strip(words, &["open ", "launch ", "go to ", "visit "])?.trim();
    if let Some((site, choice)) = browser_choice(target) {
        let browser = selected_browser(choice).or_else(|| browser(choice).map(Some))?;
        return Some(Launch::Site(site, browser, None));
    }
    Some(Launch::Site(site(target)?, None, None))
}

/// Recognize a complete browser or site launch without consulting a model.
/// The caller must still enforce Control permission and normal safety checks.
pub fn launch_action(text: &str) -> Option<Action> {
    Some(match direct(words(text)?)? {
        Launch::Site(site, browser, query) => Action::OpenSite {
            site,
            browser,
            query,
        },
        Launch::App(browser) => Action::OpenApp {
            name: browser.name().into(),
        },
    })
}

fn revise(previous: Launch, correction: &str) -> Option<Launch> {
    let body = words(correction)?;
    let lower = body.to_ascii_lowercase();
    let text = turn(&lower);
    let start = body.len() - text.len();
    let text = text.strip_suffix(" instead").unwrap_or(text);
    let next = direct(&body[start..start + text.len()]).or_else(|| {
        let choice = strip(text, &["use ", "try ", "in ", "using "])?;
        Some(Launch::App(browser(choice.trim())?))
    })?;
    Some(match (previous, next) {
        // “Open Google in any browser” → “Actually, open Chrome”.
        (Launch::Site(site, _, query), Launch::App(app)) => Launch::Site(site, Some(app), query),
        (_, next) => next,
    })
}

/// Preserve an explicitly requested destination across browser corrections.
/// Only bind a recorded chain when every part is itself an unambiguous launch.
pub fn corrected_launch(original: &str, correction: &str) -> Option<String> {
    let mut history = original.split("\nUser correction: ");
    let initial = direct(words(history.next()?)?)?;
    let previous = history.try_fold(initial, revise)?;
    Some(match revise(previous, correction)? {
        Launch::App(browser) => format!("Open {}", browser.name()),
        Launch::Site(site, browser, query) => {
            let mut goal = match query {
                Some(query) => format!("Search for “{query}” on {}", site.name()),
                None => format!("Open {}", site.name()),
            };
            if let Some(browser) = browser {
                goal.push_str(" in ");
                goal.push_str(browser.name());
            }
            goal
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Route, Spoken, route, route_with_model, spoken, standalone};
    use skyhand_core::{Mode, Task};

    fn local(text: &str) -> Action {
        let Route::Run {
            goal,
            mode: Mode::Control,
            commands: true,
        } = route(text, false)
        else {
            panic!("Expected a local Control command for {text}");
        };
        let mut task = Task {
            goal,
            mode: Mode::Control,
            ..Default::default()
        };
        let action = standalone(&task).unwrap().unwrap();
        assert_eq!(Some(action.clone()), launch_action(text));
        for mode in [Mode::Guide, Mode::Ask] {
            task.mode = mode;
            assert!(standalone(&task).unwrap().is_none());
        }
        action
    }

    #[test]
    fn sites_and_browser_names_take_the_same_local_path_for_voice_and_typing() {
        use Browser::*;
        use Site::*;
        for (text, site, browser) in [
            ("Open Facebook.", Facebook, None),
            ("Please open Facebook in Chrome", Facebook, Some(Chrome)),
            ("Visit https://www.wikipedia.org/", Wikipedia, None),
            ("go to youtube.com", YouTube, None),
            ("open google in any browser", Google, None),
            ("Open Google News in any browser", GoogleNews, None),
            ("Please open Google.", Google, None),
            ("Go to Google in the default browser", Google, None),
            ("visit https://news.google.com/", GoogleNews, None),
            ("Computer, open Google in Chrome.", Google, Some(Chrome)),
            ("Open Google News using Safari", GoogleNews, Some(Safari)),
            ("Launch Google.com with Firefox", Google, Some(Firefox)),
            ("Open Google on Microsoft Edge", Google, Some(Edge)),
            ("open Google News in Brave Browser", GoogleNews, Some(Brave)),
        ] {
            assert!(
                matches!(spoken(text), Spoken::Run(_, Mode::Control)),
                "{text}"
            );
            assert_eq!(
                local(text),
                Action::OpenSite {
                    site,
                    browser,
                    query: None
                },
                "{text}"
            );
        }
        for text in [
            "open Chrome",
            "Open Google Chrome",
            "open chrkme",
            "switch to Chrome",
        ] {
            assert_eq!(
                local(text),
                Action::OpenApp {
                    name: "Google Chrome".into()
                }
            );
        }
    }

    #[test]
    fn a_browser_correction_retains_the_known_destination() {
        let first = "open google in any browser";
        for change in [
            "open chrkme",
            "Use Chrome",
            "Actually, open Google Chrome instead.",
        ] {
            let fixed = corrected_launch(first, change).unwrap();
            assert_eq!(fixed, "Open Google in Google Chrome");
            assert_eq!(
                local(&fixed),
                Action::OpenSite {
                    site: Site::Google,
                    browser: Some(Browser::Chrome),
                    query: None,
                }
            );
        }
        assert_eq!(
            corrected_launch(
                "open google news\nUser correction: open chrkme",
                "use safari"
            )
            .unwrap(),
            "Open Google News in Safari"
        );
        assert_eq!(
            corrected_launch("open Chrome", "open Firefox").unwrap(),
            "Open Firefox"
        );
    }

    #[test]
    fn targeted_lookups_keep_the_query_separate_from_the_destination() {
        use Browser::*;
        use Site::*;
        for (text, site, browser, query) in [
            ("Search YouTube for NASA Mars", YouTube, None, "NASA Mars"),
            (
                "Search YouTube for NASA Mars in Chrome.",
                YouTube,
                Some(Chrome),
                "NASA Mars",
            ),
            (
                "Please search for NASA Mars on YouTube in Safari",
                YouTube,
                Some(Safari),
                "NASA Mars",
            ),
            (
                "Search for NASA Mars using Firefox",
                Google,
                Some(Firefox),
                "NASA Mars",
            ),
            (
                "Search for tickets using Safari",
                Google,
                Some(Safari),
                "tickets",
            ),
            (
                "Search Google for Café  Zürich with Brave Browser",
                Google,
                Some(Brave),
                "Café  Zürich",
            ),
            (
                "Computer, search for “Life on Mars” on YouTube using Microsoft Edge.",
                YouTube,
                Some(Edge),
                "Life on Mars",
            ),
            (
                "Open YouTube and search for jazz in my default browser",
                YouTube,
                None,
                "jazz",
            ),
            ("Search for jazz on YouTube", YouTube, None, "jazz"),
            (
                "Open YouTube in Firefox and search for jazz",
                YouTube,
                Some(Firefox),
                "jazz",
            ),
            (
                "Search YouTube in Safari for jazz",
                YouTube,
                Some(Safari),
                "jazz",
            ),
            (
                "Search for jazz on Google in Chrome",
                Google,
                Some(Chrome),
                "jazz",
            ),
        ] {
            assert!(
                matches!(spoken(text), Spoken::Run(_, Mode::Control)),
                "{text}"
            );
            assert_eq!(route_with_model(text, false, true), route(text, false));
            assert!(matches!(
                route(text, true),
                Route::Run {
                    mode: Mode::Control,
                    commands: false,
                    ..
                }
            ));
            assert_eq!(
                local(text),
                Action::OpenSite {
                    site,
                    browser,
                    query: Some(query.into())
                },
                "{text}"
            );
        }
        let updated = corrected_launch(
            "Search YouTube for NASA Mars in Chrome",
            "Actually, use Safari instead.",
        )
        .unwrap();
        assert_eq!(
            local(&updated),
            Action::OpenSite {
                site: YouTube,
                browser: Some(Safari),
                query: Some("NASA Mars".into())
            }
        );
    }

    #[test]
    fn ambiguous_lookups_cannot_fall_back_to_a_default_search() {
        for goal in [
            "Search YouTube for NASA Mars in Tor",
            "Search for NASA Mars using Tor",
            "Search for NASA Mars on YouTube in Tor",
            "Search for tickets with Maps",
            "Search for the selected text on YouTube in Chrome",
            "Search for news on YouTube in Chrome then click Buy",
            "Search YouTube for cats and open the video",
            "Search Google for cats on YouTube",
            "Search for NASA Mars on YouTube.evil.example",
            "Search for jazz on Facebook in Edge",
            "Search YouTube for cats using Chrome --incognito",
            "Search YouTube for “ ” in Chrome",
            "Search YouTube for this",
            "Search YouTube for cats in Chrome in Safari",
            "Search YouTube in Safari for cats in Chrome",
            "Open YouTube in Safari and search for cats then click Buy",
        ] {
            assert_eq!(launch_action(goal), None, "{goal}");
            assert!(
                matches!(
                    route_with_model(goal, false, true),
                    Route::Run {
                        commands: false,
                        ..
                    }
                ),
                "{goal}"
            );
            let task = Task {
                goal: goal.into(),
                mode: Mode::Control,
                ..Default::default()
            };
            assert!(!matches!(standalone(&task), Ok(Some(_))), "{goal}");
        }
        for goal in [
            "Search YouTube for Mars?",
            "How do I search for jazz on YouTube in Safari?",
        ] {
            assert!(matches!(
                route(goal, false),
                Route::Run {
                    mode: Mode::Ask,
                    ..
                }
            ));
            assert_eq!(launch_action(goal), None);
        }
    }

    #[test]
    fn no_partial_matches_or_fuzzy_web_targets() {
        for text in [
            "open Google in Tor",
            "open Google and click Pay",
            "open Google then type hello",
            "open google.com.evil.example",
            "open facebook.com.evil.example",
            "open https://www.facebook.com/login",
            "open facebook and send a message",
            "search Facebook",
            "open https://google.com/private",
            "open bank.com",
            "open Chrome --incognito",
            "open chrkmee",
            "click chrkme",
            "type open chrkme",
            "search Google for chrkme",
            "go to Google and search for weather",
            "open Google?",
            "do not open Chrome",
            "open Google\nUser correction: click Pay",
        ] {
            assert_eq!(launch_action(text), None, "{text}");
            assert_eq!(corrected_launch("open google", text), None, "{text}");
            assert_eq!(corrected_launch(text, "open Chrome"), None, "{text}");
        }
        let history = "open Google\nUser correction: open Chrome";
        assert_eq!(launch_action(history), None);
        assert_eq!(corrected_launch("open Google", history), None);
    }

    #[test]
    fn unsupported_destinations_cannot_be_opened_as_apps() {
        let search = Task {
            goal: "Search for Facebook".into(),
            mode: Mode::Control,
            ..Default::default()
        };
        assert!(
            matches!(standalone(&search).unwrap(), Some(Action::WebSearch { query }) if query == "Facebook")
        );
        for goal in [
            "open Google News in Tor",
            "open google.com.evil.example",
            "open facebook.com.evil.example",
            "open https://www.facebook.com/login",
            "open facebook and send a message",
            "open https://google.com/private",
            "open bank.com",
            "open Chrome --incognito",
        ] {
            let task = Task {
                goal: goal.into(),
                mode: Mode::Control,
                ..Default::default()
            };
            assert!(standalone(&task).is_err(), "{goal}");
        }
    }
}
