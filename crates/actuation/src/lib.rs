//! The caller owns policy and approval. This boundary revalidates observations
//! against live OS state before dispatch. Never retry an ambiguous AX result.
use anyhow::{Result, ensure};
use skyhand_core::{Action, Browser, Observation, Site, safety::Held};

/// Passive activity only. Never retain typed characters or pointer positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Stop,
    Other,
    Mouse,
    Button { index: u32, down: bool },
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{
    handoff_browser, idle_seconds, matches_app, monitor, monitoring_permission, scroll_point,
};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{idle_seconds, matches_app, monitor, monitoring_permission};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{idle_seconds, matches_app, monitor, monitoring_permission};

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn matches_app(_: &str, _: &str) -> bool {
    false
}

/// Only a local OpenSite action can select a browser or a search provider.
/// Encode the query as one parameter on a fixed HTTPS destination.
fn browser_destination(action: &Action) -> Result<(String, Option<Browser>)> {
    use std::fmt::Write;
    // macOS also calls this through a direct handoff outside perform_paced.
    action.validate()?;
    let (site, browser, query) = match action {
        Action::WebSearch { query } => (Site::Google, None, Some(query.as_str())),
        Action::OpenSite {
            site,
            browser,
            query,
        } => (*site, *browser, query.as_deref()),
        _ => anyhow::bail!("Expected a browser destination"),
    };
    let mut url = String::from(site.url());
    let Some(query) = query else {
        return Ok((url, browser));
    };
    url.push_str(match site {
        Site::Google => "search?q=",
        Site::YouTube => "results?search_query=",
        _ => anyhow::bail!("Unsupported search destination"),
    });
    for byte in query.trim().bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte.into())
            }
            b' ' => url.push('+'),
            _ => _ = write!(url, "%{byte:02X}"),
        }
    }
    Ok((url, browser))
}

/// The OS may have accepted some or all of the action. Repeating it
/// could insert text twice or open the same destination again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partial;
impl std::fmt::Display for Partial {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("The action may have started. Check the result before continuing.")
    }
}

/// No app has this name, so nothing was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Missing;
impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(
            "Could not open an app with that name. Check the name, or open it yourself first.",
        )
    }
}

/// Type one character at a time. `send` verifies the field and then the gate.
/// If the user spoke in between, nothing was sent, so it does both again.
fn each<T>(
    items: impl IntoIterator<Item = T>,
    mut send: impl FnMut(&T) -> Result<()>,
) -> Result<()> {
    for (n, item) in items.into_iter().enumerate() {
        loop {
            match send(&item) {
                Err(error) if error.is::<Held>() => continue,
                Err(error) if n > 0 => return Err(error.context(Partial)),
                result => break result?,
            }
        }
    }
    Ok(())
}

/// Skip the idle gate only for attended work. The cancellation check is mandatory.
pub fn perform(action: &Action, obs: &Observation, check: &dyn Fn() -> Result<()>) -> Result<()> {
    perform_guarded(action, obs, check, &|| Ok(()))
}

/// `before_pixel` should return an error immediately if another driver is active.
/// On resume, refresh the observation instead of replaying stale coordinates.
pub fn perform_guarded(
    action: &Action,
    obs: &Observation,
    check: &dyn Fn() -> Result<()>,
    before_pixel: &dyn Fn() -> Result<()>,
) -> Result<()> {
    perform_paced(action, obs, check, before_pixel, None)
}

/// Optional visible movement for verified macOS fallback clicks. A native
/// accessibility action, when available, still needs no physical movement.
pub fn perform_paced(
    action: &Action,
    obs: &Observation,
    check: &dyn Fn() -> Result<()>,
    before_pixel: &dyn Fn() -> Result<()>,
    speed: Option<f32>,
) -> Result<()> {
    action.validate()?;
    ensure!(
        speed.is_none_or(|v| (0.25..=4.0).contains(&v)),
        "Invalid cursor speed"
    );
    ensure!(!obs.secure, "Protected input is active");
    check()?;
    #[cfg(target_os = "macos")]
    return mac::dispatch(action, obs, check, before_pixel, speed);
    #[cfg(windows)]
    return win::dispatch(action, obs, check, before_pixel);
    #[cfg(target_os = "linux")]
    return linux::dispatch(action, obs, check, before_pixel);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    anyhow::bail!("Unsupported desktop platform")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_or_cancelled_pacing_stops_before_dispatch() {
        let click = Action::Click { id: 1 };
        let obs = Observation::default();
        for speed in [0., -1., f32::INFINITY, f32::NAN, 500.] {
            let err = perform_paced(&click, &obs, &|| panic!(), &|| panic!(), Some(speed));
            assert_eq!(err.unwrap_err().to_string(), "Invalid cursor speed");
        }
        let err = perform_paced(
            &click,
            &obs,
            &|| anyhow::bail!("stop"),
            &|| panic!(),
            Some(1.),
        );
        assert_eq!(err.unwrap_err().to_string(), "stop");
    }

    #[test]
    fn canceled_step_does_not_reach_driver() {
        for action in [
            Action::Key {
                key: "enter".into(),
            },
            Action::OpenSite {
                site: Site::Google,
                browser: Some(Browser::Chrome),
                query: None,
            },
            Action::OpenSite {
                site: Site::YouTube,
                browser: Some(Browser::Firefox),
                query: Some("Mars moons".into()),
            },
        ] {
            let result = perform(&action, &Observation::default(), &|| anyhow::bail!("stop"));
            assert_eq!(result.unwrap_err().to_string(), "stop");
        }
    }

    #[test]
    fn typing_goes_on_after_a_hold_without_repeating_anything() {
        let type_with = |interrupt: &dyn Fn(usize) -> Result<()>| {
            let (mut typed, mut calls) = (String::new(), 0);
            let result = each("hello".chars(), |c| {
                calls += 1;
                interrupt(calls)?;
                typed.push(*c);
                Ok(())
            });
            (typed, result)
        };
        let (typed, result) = type_with(&|call| {
            ensure!(!matches!(call, 1 | 4 | 5), Held);
            Ok(())
        });
        assert!(result.is_ok());
        assert_eq!(typed, "hello");
        // A stop after the first character says that some text is there.
        let (typed, result) = type_with(&|call| {
            ensure!(call < 3, "Stopped");
            Ok(())
        });
        assert_eq!(typed, "he");
        assert!(result.unwrap_err().is::<Partial>());
        let (typed, result) = type_with(&|_| anyhow::bail!("Stopped"));
        assert!(typed.is_empty() && !result.unwrap_err().is::<Partial>());
    }

    #[test]
    fn search_words_cannot_change_the_address() {
        let web = |query: &str| {
            browser_destination(&Action::WebSearch {
                query: query.into(),
            })
            .unwrap()
        };
        assert_eq!(
            web(" events near me "),
            (
                "https://www.google.com/search?q=events+near+me".into(),
                None
            )
        );
        assert_eq!(
            web("a&b=#/?\"%é").0,
            "https://www.google.com/search?q=a%26b%3D%23%2F%3F%22%25%C3%A9"
        );
    }

    #[test]
    fn local_sites_keep_the_selected_browser_and_use_only_supported_search_paths() {
        let destination = |site, browser, query: Option<&str>| {
            browser_destination(&Action::OpenSite {
                site,
                browser,
                query: query.map(str::to_owned),
            })
        };
        for browser in [
            None,
            Some(Browser::Chrome),
            Some(Browser::Edge),
            Some(Browser::Safari),
            Some(Browser::Firefox),
            Some(Browser::Brave),
        ] {
            for site in Site::ALL {
                assert_eq!(
                    destination(site, browser, None).unwrap(),
                    (site.url().into(), browser)
                );
            }
            assert_eq!(
                destination(Site::YouTube, browser, Some("NASA + Mars&x=é#1")).unwrap(),
                (
                    "https://www.youtube.com/results?search_query=NASA+%2B+Mars%26x%3D%C3%A9%231"
                        .into(),
                    browser
                )
            );
            assert_eq!(
                destination(Site::Google, browser, Some("Mars moons")).unwrap(),
                ("https://www.google.com/search?q=Mars+moons".into(), browser)
            );
        }
        for site in [Site::Facebook, Site::GoogleNews, Site::Wikipedia] {
            assert!(destination(site, None, Some("Mars")).is_err());
        }
        for invalid in [" ", "Mars\nVenus"] {
            assert!(destination(Site::YouTube, None, Some(invalid)).is_err());
        }
    }

    #[test]
    fn secure_input_rejected_before_io() {
        let obs = Observation {
            secure: true,
            ..Default::default()
        };
        let step = Action::TypeText {
            text: "test".into(),
        };
        assert!(perform(&step, &obs, &|| panic!("must not dispatch")).is_err());
    }
}
