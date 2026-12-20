//! XInput2 raw events report input from every device, even while another
//! program holds a grab. Only input ownership and the stop chord are derived.
//! No key code, character or pointer position is recorded.
use super::input::{ESCAPE, Event as Sent, Keyboard};
use anyhow::{Context, Result, ensure};
use skyhand_perception::linux::connect;
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        screensaver::ConnectionExt as _,
        xinput::{ConnectionExt as _, EventMask, XIEventMask},
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, KeyButMask, MOTION_NOTIFY_EVENT, Window,
        },
    },
    rust_connection::RustConnection,
};

const ALL_DEVICES: u16 = 0;
const ALL_MASTERS: u16 = 1;
static STARTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// Our own XTest events, until the server echoes them back.
static EXPECTED: Mutex<Vec<(u8, u8, Instant)>> = Mutex::new(Vec::new());

pub(super) fn expect(events: &[Sent]) {
    // A move to the current position echoes nothing. Forget it soon after, so
    // that it cannot hide someone else's input.
    let expiry = Instant::now() + Duration::from_millis(250);
    let mut expected = EXPECTED.lock().unwrap();
    expected.extend(events.iter().map(|e| (e.kind, e.detail, expiry)));
}

fn ours(kind: u8, detail: u32) -> bool {
    let mut expected = EXPECTED.lock().unwrap();
    let now = Instant::now();
    expected.retain(|(_, _, expiry)| *expiry > now);
    let found = expected
        .iter()
        .position(|(k, d, _)| *k == kind && u32::from(*d) == detail);
    found.map(|i| expected.remove(i)).is_some()
}

fn inputs(conn: &RustConnection) -> Result<()> {
    // Raw input during grabs needs 2.1, and the touch masks below need 2.2.
    let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
    ensure!(
        (version.major_version, version.minor_version) >= (2, 2),
        "XInput 2.2 required"
    );
    Ok(())
}

pub fn monitoring_permission() -> bool {
    connect().is_ok_and(|(conn, _)| inputs(&conn).is_ok())
}

fn server_idle() -> Result<f64> {
    static SERVER: Mutex<Option<(RustConnection, Window)>> = Mutex::new(None);
    let mut server = SERVER.lock().unwrap();
    if server.is_none() {
        let (conn, screen) = connect()?;
        let root = conn.setup().roots[screen].root;
        *server = Some((conn, root));
    }
    let (conn, root) = server.as_ref().context("No X11 connection")?;
    let query = || {
        anyhow::Ok(
            conn.screensaver_query_info(*root)?
                .reply()?
                .ms_since_user_input,
        )
    };
    match query() {
        Ok(ms) => Ok(f64::from(ms) / 1000.),
        Err(error) => {
            *server = None;
            Err(error)
        }
    }
}

/// Unknown counts as busy, so unattended work never starts by mistake. The
/// server's own timer includes our input, so prefer the monitor's.
pub fn idle_seconds() -> f64 {
    if ACTIVE.load(Ordering::Acquire)
        && let Some(last) = *LAST.lock().unwrap()
    {
        return last.elapsed().as_secs_f64();
    }
    server_idle().unwrap_or(0.)
}

pub(super) fn require_active() -> Result<()> {
    ensure!(
        ACTIVE.load(Ordering::Acquire),
        "X11 input monitor unavailable. Restart Skyhand."
    );
    Ok(())
}

struct Watch<F> {
    conn: RustConnection,
    root: Window,
    xtest: Vec<u16>,
    escape: u32,
    callback: F,
}

impl<F: Fn(crate::Input)> Watch<F> {
    fn new(callback: F) -> Result<Self> {
        let (conn, screen) = connect()?;
        inputs(&conn)?;
        let root = conn.setup().roots[screen].root;
        // Every injected event comes from these two virtual devices.
        let devices = conn.xinput_xi_query_device(ALL_DEVICES)?.reply()?.infos;
        let xtest: Vec<_> = devices
            .iter()
            .filter(|d| d.name.windows(5).any(|name| name == b"XTEST"))
            .map(|d| d.deviceid)
            .collect();
        ensure!(!xtest.is_empty(), "Cannot identify injected input");
        let (escape, _) = Keyboard::read(&conn)?
            .find(ESCAPE)
            .context("No Escape key")?;
        let mask = EventMask {
            deviceid: ALL_MASTERS,
            mask: vec![
                XIEventMask::RAW_KEY_PRESS
                    | XIEventMask::RAW_KEY_RELEASE
                    | XIEventMask::RAW_BUTTON_PRESS
                    | XIEventMask::RAW_BUTTON_RELEASE
                    | XIEventMask::RAW_MOTION
                    | XIEventMask::RAW_TOUCH_BEGIN
                    | XIEventMask::RAW_TOUCH_UPDATE
                    | XIEventMask::RAW_TOUCH_END,
            ],
        };
        conn.xinput_xi_select_events(root, &[mask])?.check()?;
        let escape = escape.into();
        Ok(Self {
            conn,
            root,
            xtest,
            escape,
            callback,
        })
    }

    fn run(&self) -> Result<()> {
        loop {
            let (kind, detail, source) = match self.conn.wait_for_event()? {
                Event::XinputRawKeyPress(e) => (KEY_PRESS_EVENT, e.detail, e.sourceid),
                Event::XinputRawKeyRelease(e) => (KEY_RELEASE_EVENT, e.detail, e.sourceid),
                Event::XinputRawButtonPress(e) => (BUTTON_PRESS_EVENT, e.detail, e.sourceid),
                Event::XinputRawButtonRelease(e) => (BUTTON_RELEASE_EVENT, e.detail, e.sourceid),
                Event::XinputRawMotion(e) => (MOTION_NOTIFY_EVENT, 0, e.sourceid),
                Event::XinputRawTouchBegin(_)
                | Event::XinputRawTouchUpdate(_)
                | Event::XinputRawTouchEnd(_) => (0, 0, 0),
                _ => continue,
            };
            if self.xtest.contains(&source) && ours(kind, detail) {
                continue;
            }
            // Alt+Escape, with or without other modifiers.
            let stop = kind == KEY_PRESS_EVENT
                && detail == self.escape
                && self
                    .conn
                    .query_pointer(self.root)?
                    .reply()?
                    .mask
                    .contains(KeyButMask::MOD1);
            *LAST.lock().unwrap() = Some(Instant::now());
            use crate::Input;
            (self.callback)(match kind {
                _ if stop => Input::Stop,
                MOTION_NOTIFY_EVENT => Input::Mouse,
                BUTTON_PRESS_EVENT | BUTTON_RELEASE_EVENT => Input::Button {
                    index: detail,
                    down: kind == BUTTON_PRESS_EVENT,
                },
                _ => Input::Other,
            });
        }
    }
}

/// Install once per process. Report stop or the type of competing input. Losing the display permanently disarms input.
pub fn monitor(callback: impl Fn(crate::Input) + Send + Sync + 'static) -> Result<()> {
    static CALLBACK: OnceLock<Box<dyn Fn(crate::Input) + Send + Sync>> = OnceLock::new();
    ensure!(
        !STARTED.swap(true, Ordering::AcqRel),
        "Input monitor already started"
    );
    let callback = CALLBACK.get_or_init(|| Box::new(callback));
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("desktop input".into())
        .spawn(move || {
            let watch = match Watch::new(callback) {
                Ok(watch) => watch,
                Err(error) => {
                    let _ = tx.send(Err(error));
                    return;
                }
            };
            *LAST.lock().unwrap() = server_idle()
                .ok()
                .and_then(|s| Instant::now().checked_sub(Duration::from_secs_f64(s)));
            ACTIVE.store(true, Ordering::Release);
            if tx.send(Ok(())).is_ok() {
                // A failed callback must not leave actuation armed either.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| watch.run()));
            }
            ACTIVE.store(false, Ordering::Release);
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                callback(crate::Input::Other)
            }));
        })?;
    rx.recv_timeout(Duration::from_secs(3))
        .context("Unable to start the X11 input monitor")??;
    require_active()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_monitor_blocks_dispatch() {
        assert!(require_active().is_err());
    }

    #[test]
    fn each_expected_event_is_consumed_once() {
        let later = Instant::now() + Duration::from_secs(60);
        *EXPECTED.lock().unwrap() = vec![
            (KEY_PRESS_EVENT, 38, later),
            (MOTION_NOTIFY_EVENT, 0, Instant::now()),
        ];
        assert!(!ours(KEY_PRESS_EVENT, 39));
        assert!(!ours(KEY_RELEASE_EVENT, 38));
        assert!(ours(KEY_PRESS_EVENT, 38));
        assert!(!ours(KEY_PRESS_EVENT, 38));
        assert!(!ours(MOTION_NOTIFY_EVENT, 0));
    }
}
