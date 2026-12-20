//! macOS prompts are process-local. A status poll never requests access and
//! permission changes are always made by the user in the system interface.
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
use std::sync::atomic::{AtomicBool, Ordering};

static QUEUED: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];

/// The only callers that can request screen access are explicit permission
/// actions. Do not group it with the two permissions needed for control.
pub(super) fn request(index: usize) -> Result<bool> {
    enqueue(&QUEUED, index, || {
        std::thread::Builder::new()
            .name("Skyhand permission".into())
            .spawn(move || autoreleasepool(|_| prompt_if_needed(index)))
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
