use super::{Event, Input, Key, Modifiers, Sender, receive};
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::{CFMachPort, CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField as Field, CGEventFlags as Flags, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType as Kind, CGPreflightListenEventAccess,
};
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C-unwind" fn keyboard(
    _: CGEventTapProxy,
    kind: Kind,
    event: NonNull<CGEvent>,
    _: *mut c_void,
) -> *mut CGEvent {
    if matches!(kind, Kind::KeyDown | Kind::KeyUp) {
        // SAFETY: the event is borrowed for this callback only. Disabled tap
        // notifications carry no usable event and never reach this branch.
        let input = Some(unsafe { event.as_ref() });
        let field = |key| CGEvent::integer_value_field(input, key);
        let chord = Flags::MaskControl | Flags::MaskShift;
        let flags = CGEvent::flags(input) & (chord | Flags::MaskAlternate | Flags::MaskCommand);
        receive(Input {
            key: match field(Field::KeyboardEventKeycode) {
                49 => Key::Space,
                4 => Key::H,
                38 => Key::J,
                53 => Key::Escape,
                _ => Key::Other,
            },
            modifiers: if flags.is_empty() {
                Modifiers::None
            } else if flags == chord {
                Modifiers::ControlShift
            } else {
                Modifiers::Other
            },
            down: kind == Kind::KeyDown,
            repeat: field(Field::KeyboardEventAutorepeat) != 0,
            // Physical events have no injecting process or caller tag.
            injected: field(Field::EventSourceUnixProcessID) != 0
                || field(Field::EventSourceUserData) != 0,
        });
    }
    event.as_ptr()
}

pub(super) fn run(ready: &mut impl FnMut(), tx: &Sender<Event>) -> Result<()> {
    ensure!(CGPreflightListenEventAccess(), "Input Monitoring required");
    let mask = (1_u64 << Kind::KeyDown.0) | (1_u64 << Kind::KeyUp.0);
    // SAFETY: a passive listener on this worker's run loop. No context
    // pointer is shared, and the callback has static lifetime.
    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::ListenOnly,
            mask,
            Some(keyboard),
            std::ptr::null_mut(),
        )
    }
    .context("Cannot listen for shortcuts")?;
    let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0).context("No tap source")?;
    let run_loop = CFRunLoop::current().context("No event loop")?;
    // SAFETY: the system constant is immutable and valid for process lifetime.
    let mode = unsafe { kCFRunLoopDefaultMode }.context("No run loop mode")?;
    run_loop.add_source(Some(&source), Some(mode));
    CGEvent::tap_enable(&tap, true);
    if CGEvent::tap_is_enabled(&tap) {
        ready();
        while !tx.is_closed() && CGEvent::tap_is_enabled(&tap) {
            if matches!(
                CFRunLoop::run_in_mode(Some(mode), 0.5, true),
                CFRunLoopRunResult::Finished | CFRunLoopRunResult::Stopped
            ) {
                break;
            }
        }
    }
    source.invalidate();
    tap.invalidate();
    Ok(())
}
