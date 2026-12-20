//! The caller owns policy and approval. This boundary revalidates observations
//! against live OS state before dispatch. Never retry an ambiguous AX result.
use anyhow::{Result, ensure};
use skyhand_core::{Action, Observation, safety::Held};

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

/// The site is fixed and every other byte is escaped, so a query can neither
/// change the address nor add a command-line option.
fn search_url(query: &str) -> String {
    use std::fmt::Write;
    let mut url = String::from("https://www.google.com/search?q=");
    for byte in query.trim().bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte.into())
            }
            b' ' => url.push('+'),
            _ => _ = write!(url, "%{byte:02X}"),
        }
    }
    url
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
                site: skyhand_core::Site::Google,
                browser: Some(skyhand_core::Browser::Chrome),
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
        assert_eq!(
            search_url(" events near me "),
            "https://www.google.com/search?q=events+near+me"
        );
        assert_eq!(
            search_url("a&b=#/?\"%é"),
            "https://www.google.com/search?q=a%26b%3D%23%2F%3F%22%25%C3%A9"
        );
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
