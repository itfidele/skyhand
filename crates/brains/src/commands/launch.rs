//! A direct launch can use only a known destination or browser. Parse the
//! entire request before returning an action, including any browser choice.
use super::{routing::request, strip, turn};
use skyhand_core::{Action, Browser, Site};

#[derive(Clone, Copy)]
enum Launch {
    Site(Site, Option<Browser>),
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

fn words(text: &str) -> Option<String> {
    if text.len() > 8192 || text.chars().any(char::is_control) {
        return None;
    }
    let (said, polite) = request(text);
    if said.ends_with('?') && !polite {
        return None;
    }
    let body = said.trim_end_matches(['.', '!', '?', ',']).trim_end();
    Some(body.to_ascii_lowercase())
}

fn browser_choice(target: &str) -> Option<(Site, &str)> {
    [" in ", " using ", " with ", " on "]
        .into_iter()
        .find_map(|separator| {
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

fn direct(words: &str) -> Option<Launch> {
    if let Some(name) = strip(words, &["open ", "launch ", "switch to "])
        && let Some(app) = browser(name.trim())
    {
        return Some(Launch::App(app));
    }
    let target = strip(words, &["open ", "launch ", "go to ", "visit "])?.trim();
    if let Some((site, choice)) = browser_choice(target) {
        let browser = match choice {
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
            _ => Some(browser(choice.strip_suffix(" browser").unwrap_or(choice))?),
        };
        return Some(Launch::Site(site, browser));
    }
    Some(Launch::Site(site(target)?, None))
}

/// Recognize a complete browser or site launch without consulting a model.
/// The caller must still enforce Control permission and normal safety checks.
pub fn launch_action(text: &str) -> Option<Action> {
    Some(match direct(&words(text)?)? {
        Launch::Site(site, browser) => Action::OpenSite { site, browser },
        Launch::App(browser) => Action::OpenApp {
            name: browser.name().into(),
        },
    })
}

fn revise(previous: Launch, correction: &str) -> Option<Launch> {
    let text = words(correction)?;
    let text = turn(&text);
    let text = text.strip_suffix(" instead").unwrap_or(text);
    let next = direct(text).or_else(|| {
        let choice = strip(text, &["use ", "try ", "in ", "using "])?;
        Some(Launch::App(browser(choice.trim())?))
    })?;
    Some(match (previous, next) {
        // “Open Google in any browser” → “Actually, open Chrome”.
        (Launch::Site(site, _), Launch::App(app)) => Launch::Site(site, Some(app)),
        (_, next) => next,
    })
}

/// Preserve an explicitly requested destination across browser corrections.
/// Only bind a recorded chain when every part is itself an unambiguous launch.
pub fn corrected_launch(original: &str, correction: &str) -> Option<String> {
    let mut history = original.split("\nUser correction: ");
    let initial = direct(&words(history.next()?)?)?;
    let previous = history.try_fold(initial, revise)?;
    Some(match revise(previous, correction)? {
        Launch::App(browser) => format!("Open {}", browser.name()),
        Launch::Site(site, None) => format!("Open {}", site.name()),
        Launch::Site(site, Some(browser)) => format!("Open {} in {}", site.name(), browser.name()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Route, Spoken, route, spoken, standalone};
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
            assert_eq!(local(text), Action::OpenSite { site, browser }, "{text}");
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
                    browser: Some(Browser::Chrome)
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
