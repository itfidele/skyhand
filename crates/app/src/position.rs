//! Keep the floating window as small as its contents. GPUI's resize alone
//! preserves the left edge, so a wider composer would jump to the right.
use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) fn resize(
    w: &mut Window,
    cx: &mut Context<Panel>,
    width: f32,
    height: f32,
    center: bool,
) {
    let handle = HasWindowHandle::window_handle(&*w).ok().map(|h| h.as_raw());
    #[cfg(target_os = "macos")]
    if let Some(RawWindowHandle::AppKit(raw)) = handle {
        use objc2_app_kit::{NSStatusWindowLevel, NSView, NSWindowCollectionBehavior};
        use objc2_foundation::{NSPoint, NSRect, NSSize};
        // SAFETY: this is GPUI's live NSView, borrowed on the UI thread.
        // Retain the owning window, never the unowned raw pointer.
        let view = unsafe { &*raw.ns_view.as_ptr().cast::<NSView>() };
        if let Some(window) = view.window() {
            // As with GPUI's setContentSize, defer AppKit callbacks until
            // after rendering. Move and resize in a single frame.
            cx.foreground_executor()
                .spawn(async move {
                    if center {
                        // The first layout and each transition between badge
                        // and composer center the panel. Keep it visible above
                        // other apps without making it key or unminimizing it.
                        window.setHidesOnDeactivate(false);
                        window.setLevel(NSStatusWindowLevel);
                        window.setCollectionBehavior(
                            NSWindowCollectionBehavior::CanJoinAllSpaces
                                | NSWindowCollectionBehavior::FullScreenAuxiliary,
                        );
                    }
                    let old = window.frame();
                    let mut frame = window.frameRectForContentRect(NSRect::new(
                        NSPoint::new(0., 0.),
                        NSSize::new(width.into(), height.into()),
                    ));
                    frame.origin.x = old.origin.x;
                    frame.origin.y = old.origin.y + old.size.height - frame.size.height;
                    if let Some(screen) = window.screen() {
                        let area = screen.visibleFrame();
                        if center {
                            frame.origin.x =
                                (area.origin.x + (area.size.width - frame.size.width) / 2.).round();
                            frame.origin.y = area.origin.y + area.size.height - frame.size.height;
                        }
                        frame.origin.y = frame.origin.y.max(area.origin.y);
                    }
                    window.setFrame_display(frame, true);
                })
                .detach();
            return;
        }
    }
    w.resize(size(px(width), px(height)));
    #[cfg(not(target_os = "macos"))]
    if center && let Some(display) = w.display(cx) {
        let area = display.visible_bounds();
        let scale = w.scale_factor();
        let x = ((area.origin.x.as_f32() + (area.size.width.as_f32() - width) * 0.5) * scale)
            .round() as i32;
        let y = (area.origin.y.as_f32() * scale).round() as i32;
        #[cfg(windows)]
        if let Some(RawWindowHandle::Win32(raw)) = handle {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                HWND_TOPMOST, IsWindow, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos,
            };
            // A synchronous WM_MOVE can reenter GPUI while rendering.
            // Queue after its own resize on this same UI thread.
            cx.foreground_executor()
                .spawn(async move {
                    // SAFETY: check the window is still alive before moving it.
                    unsafe {
                        let hwnd = raw.hwnd.get() as _;
                        if IsWindow(hwnd) == 0 {
                            return;
                        }
                        SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                })
                .detach();
        }
        // Wayland leaves placement to the compositor.
        #[cfg(target_os = "linux")]
        if let Some(RawWindowHandle::Xcb(raw)) = handle
            && let Ok((conn, _)) = x11rb::connect(None)
        {
            use x11rb::connection::Connection;
            use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt};
            let _ = conn.configure_window(raw.window.get(), &ConfigureWindowAux::new().x(x).y(y));
            let _ = request_above(&conn, raw.window.get());
            let _ = conn.flush();
        }
    }
}

/// Ask the X11 window manager to add the above state to the mapped bar.
/// Replacing the state property directly could undo fullscreen or hiding.
#[cfg(target_os = "linux")]
fn request_above(
    conn: &impl x11rb::connection::Connection,
    window: u32,
) -> Result<(), x11rb::errors::ReplyError> {
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};
    // Queue the requests together so they share one round trip.
    let root = conn.get_geometry(window)?;
    let state = conn.intern_atom(false, b"_NET_WM_STATE")?;
    let above = conn.intern_atom(false, b"_NET_WM_STATE_ABOVE")?;
    let event = ClientMessageEvent::new(
        32,
        window,
        state.reply()?.atom,
        // EWMH ADD, one state atom, source = application.
        [1, above.reply()?.atom, 0, 1, 0],
    );
    conn.send_event(
        false,
        root.reply()?.root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )?;
    Ok(())
}
