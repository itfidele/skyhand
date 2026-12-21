//! Remember that we have asked, never that the OS has granted access.
//! Status polls are read-only. Only the user can change the system grants.
use anyhow::{Context, Result};
use objc2::rc::autoreleasepool;
use objc2_application_services::{
    AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary};
use objc2_core_graphics::{
    CGPreflightListenEventAccess, CGPreflightScreenCaptureAccess, CGRequestListenEventAccess,
    CGRequestScreenCaptureAccess,
};
use std::{
    fs::File,
    io::{self, ErrorKind},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

static QUEUED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

fn control_prompt(index: usize) -> Option<&'static str> {
    match index {
        1 => Some("asked-accessibility"),
        2 => Some("asked-input-monitoring"),
        _ => None,
    }
}

// Reserve the first prompt before opening it. macOS can relaunch the app
// immediately, and two copies can start concurrently. An existing flag never
// authorizes input. Direct the user to System Settings on subsequent attempts.
fn claim_prompt(root: &Path, name: &str) -> io::Result<bool> {
    match File::create_new(root.join(name)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// Automatic setup may only request the two desktop control permissions.
pub(super) fn request(index: usize) -> Result<bool> {
    let Some(name) = control_prompt(index) else {
        return Ok(false);
    };
    schedule(index, Some(name))
}

/// The settings button runs on the background executor. Screen capture is
/// requested only here and only in response to an explicit click.
pub(super) fn open_settings(index: usize) -> Result<()> {
    if let Some(name) = control_prompt(index)
        && skyhand_core::store::home().is_ok_and(|root| root.join(name).exists())
    {
        return super::platform::permission(index);
    }
    if schedule(index, control_prompt(index))? {
        return Ok(());
    }
    super::platform::permission(index)
}

fn schedule(index: usize, marker: Option<&'static str>) -> Result<bool> {
    enqueue(&QUEUED, index, || {
        std::thread::Builder::new()
            .name("Skyhand permission".into())
            .spawn(move || {
                if let Some(name) = marker
                    && let Ok(root) = skyhand_core::store::home()
                    && matches!(claim_prompt(&root, name), Ok(false))
                {
                    return;
                }
                autoreleasepool(|_| prompt_if_needed(index))
            })
            .map(drop)
    })
}

fn enqueue(
    queued: &[AtomicBool; 3],
    index: usize,
    submit: impl FnOnce() -> std::io::Result<()>,
) -> Result<bool> {
    let Some(flag) = queued.get(index) else {
        // Microphone and notifications use their own authorization APIs.
        return Ok(false);
    };
    if flag.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    if let Err(error) = submit() {
        flag.store(false, Ordering::Release);
        return Err(error).context("Could not start the permission request");
    }
    Ok(true)
}

fn prompt_if_needed(index: usize) {
    match index {
        0 if !CGPreflightScreenCaptureAccess() => {
            CGRequestScreenCaptureAccess();
        }
        1 => {
            // SAFETY: the trust check has no arguments. The prompt option
            // takes a Boolean. The dictionary lives through the native call.
            unsafe {
                if !AXIsProcessTrusted() {
                    let options = CFDictionary::from_slices(
                        &[kAXTrustedCheckOptionPrompt],
                        &[CFBoolean::new(true)],
                    );
                    AXIsProcessTrustedWithOptions(Some(options.as_opaque()));
                }
            }
        }
        2 if !CGPreflightListenEventAccess() => {
            CGRequestListenEventAccess();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_actions_can_ask_for_screen_microphone_or_notifications() {
        for index in [0, 3, 4, usize::MAX] {
            assert!(!request(index).unwrap());
        }
    }

    #[test]
    fn control_prompt_history_survives_relaunch_and_is_private_to_each_profile() -> Result<()> {
        let installed = tempfile::tempdir()?;
        let preview = tempfile::tempdir()?;
        for index in [1, 2] {
            let name = control_prompt(index).unwrap();
            assert!(claim_prompt(installed.path(), name)?);
            assert!(!claim_prompt(installed.path(), name)?);
            assert!(claim_prompt(preview.path(), name)?);
        }
        Ok(())
    }

    #[test]
    fn control_requests_are_independent_and_do_not_request_screen_access() {
        let queued = [const { AtomicBool::new(false) }; 3];
        for index in [1, 2] {
            assert!(enqueue(&queued, index, || Ok(())).unwrap());
            assert!(!enqueue(&queued, index, || panic!("duplicate")).unwrap());
        }
        assert!(!queued[0].load(Ordering::Acquire));
        assert!(enqueue(&queued, 0, || Ok(())).unwrap());
        for other in [3, 4, usize::MAX] {
            assert!(!enqueue(&queued, other, || panic!("not a desktop permission")).unwrap());
        }
    }

    #[test]
    fn failed_scheduling_does_not_consume_the_prompt() {
        let queued = [const { AtomicBool::new(false) }; 3];
        assert!(
            enqueue(&queued, 2, || Err(std::io::Error::other(
                "worker unavailable"
            )))
            .is_err()
        );
        assert!(enqueue(&queued, 2, || Ok(())).unwrap());
    }

    #[test]
    fn a_second_request_cannot_queue_while_the_first_is_starting() {
        let queued = [const { AtomicBool::new(false) }; 3];
        let scheduled = enqueue(&queued, 2, || {
            assert!(!enqueue(&queued, 2, || panic!("overlapping requests")).unwrap());
            Ok(())
        });
        assert!(scheduled.unwrap());
    }
}
