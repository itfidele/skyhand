//! One passive session tap. Do not retain key codes, characters or events.
//! Only activity categories and the global stop chord cross the tap.
use super::SOURCE_TAG;
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{CFMachPort, CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType as Kind, CGMouseButton,
    CGPreflightListenEventAccess,
};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

struct Worker {
    thread: JoinHandle<()>,
    /// A late startup after a timeout must never be mistaken for a ready tap.
    confirmed: bool,
}
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static BUTTONS: AtomicU64 = AtomicU64::new(0);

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
    } else if let crate::Input::Button { index, down } = event
        && let Some(mask) = 1u64.checked_shl(index)
    {
        if down {
            BUTTONS.fetch_or(mask, Ordering::Relaxed);
        } else {
            BUTTONS.fetch_and(!mask, Ordering::Relaxed);
        }
    }
}

/// A button-up may have arrived while the previous tap was unavailable.
/// Reconcile the standard buttons and any other button known to be down.
fn reconcile_buttons(
    previous: u64,
    down: impl Fn(u32) -> bool,
    mut send: impl FnMut(crate::Input),
) {
    let mut check = previous | 0b111;
    while check != 0 {
        let index = check.trailing_zeros();
        let held = down(index);
        if held != (previous & (1u64 << index) != 0) {
            send(crate::Input::Button { index, down: held });
        }
        check &= check - 1;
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
        "Input monitor unavailable. Check Input Monitoring and try again."
    );
    Ok(())
}

pub fn monitoring_permission() -> bool {
    CGPreflightListenEventAccess()
}

/// A healthy tap keeps its original callback. A failed or disabled tap can
/// be replaced only after its thread exits, on the next permission check.
pub fn monitor(callback: impl Fn(crate::Input) + Send + Sync + 'static) -> Result<()> {
    ensure!(
        monitoring_permission(),
        "Input Monitoring permission required for Control"
    );
    ensure_worker(&WORKER, &ACTIVE, move |ready| run(callback, ready))
}

fn ensure_worker(
    worker: &Mutex<Option<Worker>>,
    active: &AtomicBool,
    start: impl FnOnce(mpsc::SyncSender<()>) + Send + 'static,
) -> Result<()> {
    let mut worker = worker
        .lock()
        .map_err(|_| anyhow::anyhow!("Input monitor unavailable"))?;
    if let Some(previous) = worker.as_ref() {
        if previous.confirmed && active.load(Ordering::Acquire) && !previous.thread.is_finished() {
            return Ok(());
        }
        // The run loop may still be invalidating the old tap. Never race it
        // with a second install, even after a timed-out startup.
        let since = Instant::now();
        while !previous.thread.is_finished() && since.elapsed() < Duration::from_millis(250) {
            std::thread::sleep(Duration::from_millis(5));
        }
        ensure!(
            previous.thread.is_finished(),
            "Input monitor is restarting. Try again."
        );
    }
    active.store(false, Ordering::Release);
    let (ready, rx) = mpsc::sync_channel(0);
    let current = worker.insert(Worker {
        thread: std::thread::Builder::new()
            .name("desktop input".into())
            .spawn(move || start(ready))?,
        confirmed: false,
    });
    rx.recv_timeout(Duration::from_secs(3))
        .context("Unable to start input tap. Check Input Monitoring permission.")?;
    ensure!(
        active.load(Ordering::Acquire),
        "Input monitor was disabled. Try again."
    );
    current.confirmed = true;
    Ok(())
}

struct ArmedTap;
impl Drop for ArmedTap {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
        // Invalidate outstanding input even when the tap went away
        // without posting an explicit disabled notification.
        notify(crate::Input::Other);
    }
}

fn run(callback: impl Fn(crate::Input) + Send + Sync + 'static, ready: mpsc::SyncSender<()>) {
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
        source.invalidate();
        tap.invalidate();
        return;
    }
    let armed = ArmedTap;
    ACTIVE.store(true, Ordering::Release);
    reconcile_buttons(
        BUTTONS.load(Ordering::Relaxed),
        |index| {
            CGEventSource::button_state(
                CGEventSourceStateID::CombinedSessionState,
                CGMouseButton(index),
            )
        },
        notify,
    );
    if ready.send(()).is_ok() {
        let mut checked = Instant::now();
        while ACTIVE.load(Ordering::Acquire) && CGEvent::tap_is_enabled(&tap) {
            if checked.elapsed() >= Duration::from_secs(1) {
                if !monitoring_permission() {
                    break;
                }
                checked = Instant::now();
            }
            let result = CFRunLoop::run_in_mode(Some(mode), 0.05, true);
            if matches!(
                result,
                CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
            ) {
                break;
            }
        }
    }
    drop(armed);
    source.invalidate();
    tap.invalidate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_or_disabled_tap_retries_without_duplicating_a_working_tap() {
        use std::sync::Arc;
        let worker = Mutex::new(None);
        let active = Arc::new(AtomicBool::new(false));
        // Simulate a worker exiting before a tap could be created.
        assert!(ensure_worker(&worker, &active, |_| {}).is_err());
        for _ in 0..2 {
            let (stop, stopping) = mpsc::channel();
            let (off, disabled) = mpsc::channel();
            let flag = active.clone();
            ensure_worker(&worker, &active, move |ready| {
                flag.store(true, Ordering::Release);
                ready.send(()).unwrap();
                stopping.recv_timeout(Duration::from_secs(3)).unwrap();
                flag.store(false, Ordering::Release);
                off.send(()).unwrap();
            })
            .unwrap();
            // A second attach must share the running worker.
            ensure_worker(&worker, &active, |_| panic!("duplicate tap")).unwrap();
            stop.send(()).unwrap();
            disabled.recv_timeout(Duration::from_secs(3)).unwrap();
        }
    }

    #[test]
    fn replacing_a_tap_reconciles_missed_button_releases_and_held_buttons() {
        use crate::Input::Button;
        let mut changes = vec![];
        reconcile_buttons(
            1 | (1 << 5),
            |index| index == 1,
            |event| changes.push(event),
        );
        assert_eq!(
            changes,
            [
                Button {
                    index: 0,
                    down: false
                },
                Button {
                    index: 1,
                    down: true
                },
                Button {
                    index: 5,
                    down: false
                },
            ]
        );
        reconcile_buttons(1, |index| index == 0, |_| panic!("spurious input"));
    }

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
