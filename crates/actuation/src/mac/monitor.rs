//! One passive session tap. Do not retain key codes, characters or events.
//! Only activity categories and the global stop chord cross the tap.
use super::SOURCE_TAG;
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{CFMachPort, CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType as Kind, CGPreflightListenEventAccess,
};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

static STARTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);

type Callback = Box<dyn Fn(crate::Input) + Send + Sync>;

thread_local! {
    static NOTIFY: std::cell::OnceCell<Callback> = const { std::cell::OnceCell::new() };
}

fn mask() -> u64 {
    [
        Kind::LeftMouseDown,
        Kind::LeftMouseUp,
        Kind::RightMouseDown,
        Kind::RightMouseUp,
        Kind::MouseMoved,
        Kind::LeftMouseDragged,
        Kind::RightMouseDragged,
        Kind::KeyDown,
        Kind::KeyUp,
        Kind::FlagsChanged,
        Kind::ScrollWheel,
        Kind::TabletPointer,
        Kind::TabletProximity,
        Kind::OtherMouseDown,
        Kind::OtherMouseUp,
        Kind::OtherMouseDragged,
    ]
    .iter()
    .fold(0, |mask, kind| mask | (1_u64 << kind.0))
}

fn activity(kind: Kind, tag: i64, pid: i64, option_esc: bool) -> Option<bool> {
    if tag == SOURCE_TAG && pid == i64::from(std::process::id()) {
        return None;
    }
    Some(kind == Kind::KeyDown && option_esc)
}

fn notify(event: crate::Input) {
    // A failed callback must neither unwind through Core Graphics nor leave
    // the actuation path armed.
    let result = std::panic::catch_unwind(|| NOTIFY.with(|f| f.get().map(|cb| cb(event))));
    if !matches!(result, Ok(Some(()))) {
        ACTIVE.store(false, Ordering::Release);
    }
}

unsafe extern "C-unwind" fn receive(
    _: CGEventTapProxy,
    kind: Kind,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    if matches!(
        kind,
        Kind::TapDisabledByTimeout | Kind::TapDisabledByUserInput
    ) {
        ACTIVE.store(false, Ordering::Release);
        notify(crate::Input::Other);
    } else {
        // SAFETY: for ordinary input callbacks the event is borrowed for this
        // call. Disabled-tap notifications above never dereference that argument.
        let input = Some(unsafe { event.as_ref() });
        let field = |key| CGEvent::integer_value_field(input, key);
        let option_esc = kind == Kind::KeyDown
            && CGEvent::flags(input).contains(CGEventFlags::MaskAlternate)
            && field(CGEventField::KeyboardEventKeycode) == 53;
        if let Some(stop) = activity(
            kind,
            field(CGEventField::EventSourceUserData),
            field(CGEventField::EventSourceUnixProcessID),
            option_esc,
        ) {
            use crate::Input;
            notify(match kind {
                _ if stop => Input::Stop,
                Kind::MouseMoved | Kind::ScrollWheel => Input::Mouse,
                Kind::LeftMouseDown
                | Kind::RightMouseDown
                | Kind::OtherMouseDown
                | Kind::LeftMouseUp
                | Kind::RightMouseUp
                | Kind::OtherMouseUp
                | Kind::LeftMouseDragged
                | Kind::RightMouseDragged
                | Kind::OtherMouseDragged => Input::Button {
                    index: field(CGEventField::MouseEventButtonNumber) as u32,
                    down: !matches!(
                        kind,
                        Kind::LeftMouseUp | Kind::RightMouseUp | Kind::OtherMouseUp
                    ),
                },
                _ => Input::Other,
            });
        }
    }
    event.as_ptr()
}

pub(super) fn require_active() -> Result<()> {
    ensure!(
        ACTIVE.load(Ordering::Acquire),
        "Input monitor unavailable. Check Input Monitoring and restart."
    );
    Ok(())
}

pub fn monitoring_permission() -> bool {
    CGPreflightListenEventAccess()
}

/// Install once per process. Keep `callback` nonblocking. It receives only
/// the stop chord or the kind of competing input. A disabled
/// tap permanently disarms actuation until the user restarts the process.
pub fn monitor(callback: impl Fn(crate::Input) + Send + Sync + 'static) -> Result<()> {
    ensure!(
        monitoring_permission(),
        "Input Monitoring permission required for Control"
    );
    ensure!(
        !STARTED.swap(true, Ordering::AcqRel),
        "Input monitor already started"
    );
    let (ready, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("desktop input".into())
        .spawn(move || {
            NOTIFY.with(|f| {
                let _ = f.set(Box::new(callback));
            });
            // SAFETY: a listen-only tap observes the current login session. The
            // callback has static lifetime and no user data. Its thread-local
            // callback remains installed until this run loop is destroyed.
            let tap = unsafe {
                CGEvent::tap_create(
                    CGEventTapLocation::SessionEventTap,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::ListenOnly,
                    mask(),
                    Some(receive),
                    std::ptr::null_mut(),
                )
            };
            let Some(tap) = tap else { return };
            let Some(source) = CFMachPort::new_run_loop_source(None, Some(&tap), 0) else {
                return;
            };
            let Some(run_loop) = CFRunLoop::current() else {
                return;
            };
            // SAFETY: system-provided immutable run-loop mode, valid for process lifetime.
            let Some(mode) = (unsafe { kCFRunLoopDefaultMode }) else {
                return;
            };
            run_loop.add_source(Some(&source), Some(mode));
            CGEvent::tap_enable(&tap, true);
            if !CGEvent::tap_is_enabled(&tap) {
                return;
            }
            ACTIVE.store(true, Ordering::Release);
            if ready.send(()).is_ok() {
                while ACTIVE.load(Ordering::Acquire) && CGEvent::tap_is_enabled(&tap) {
                    let result = CFRunLoop::run_in_mode(Some(mode), 0.05, true);
                    if matches!(
                        result,
                        CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
                    ) {
                        break;
                    }
                }
            }
            if ACTIVE.swap(false, Ordering::AcqRel) {
                notify(crate::Input::Other)
            }
            source.invalidate();
            tap.invalidate();
        })?;
    rx.recv_timeout(Duration::from_secs(3))
        .context("Unable to start input tap. Check Input Monitoring permission.")?;
    require_active()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_own_inputs_are_ignored() {
        let pid = i64::from(std::process::id());
        assert_eq!(activity(Kind::KeyDown, SOURCE_TAG, pid, true), None);
        assert_eq!(
            activity(Kind::MouseMoved, SOURCE_TAG, pid + 1, false),
            Some(false)
        );
        assert_eq!(activity(Kind::KeyUp, 0, pid, true), Some(false));
        assert_eq!(activity(Kind::KeyDown, 0, 0, false), Some(false));
        assert_eq!(activity(Kind::KeyDown, 0, 0, true), Some(true));
    }

    #[test]
    fn motion_and_hotkey_are_observed() {
        for k in [
            Kind::KeyDown,
            Kind::MouseMoved,
            Kind::LeftMouseDragged,
            Kind::FlagsChanged,
            Kind::ScrollWheel,
        ] {
            assert_ne!(mask() & (1u64 << k.0), 0);
        }
    }

    #[test]
    fn disabled_monitor_blocks_dispatch() {
        assert!(require_active().is_err());
    }
}
