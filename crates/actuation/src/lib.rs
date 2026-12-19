//! The caller owns policy and approval. This boundary revalidates observations
//! against live OS state before dispatch. Never retry an ambiguous AX result.
use anyhow::{Result, ensure};
use skyhand_core::{Action, Observation};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{idle_seconds, monitor, monitoring_permission};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{idle_seconds, monitor, monitoring_permission};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{idle_seconds, monitor, monitoring_permission};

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
    action.validate()?;
    ensure!(!obs.secure, "Protected input is active");
    check()?;
    #[cfg(target_os = "macos")]
    return mac::dispatch(action, obs, check, before_pixel);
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
    fn canceled_step_does_not_reach_driver() {
        let result = perform(
            &Action::Key {
                key: "enter".into(),
            },
            &Observation::default(),
            &|| anyhow::bail!("stop"),
        );
        assert_eq!(result.unwrap_err().to_string(), "stop");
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
