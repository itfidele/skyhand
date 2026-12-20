//! Bind the focused X11 client to a local process using XRes. Neither
//! WM_CLASS nor _NET_WM_PID is reliable proof of process identity.
use anyhow::{Context, Result, ensure};
use skyhand_core::WindowFrame;
use std::{env, fs};
use x11rb::{
    connection::Connection,
    protocol::{
        composite::{ConnectionExt as _, Redirect},
        randr::ConnectionExt as _,
        res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
        xproto::*,
    },
    rust_connection::RustConnection,
};

pub fn connect() -> Result<(RustConnection, usize)> {
    ensure!(
        env::var("DISPLAY").is_ok_and(|s| s.starts_with(':'))
            && env::var_os("WAYLAND_DISPLAY").is_none()
            && !env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("wayland")),
        "Skyhand needs a local X11 session. Wayland and remote displays are unsupported."
    );
    let (conn, screen) = x11rb::connect(None)?;
    ensure!(
        !conn.query_extension(b"XWAYLAND")?.reply()?.present,
        "Xwayland cannot monitor the whole desktop"
    );
    Ok((conn, screen))
}

pub(super) fn check_res(conn: &RustConnection) -> Result<()> {
    let version = conn.res_query_version(1, 2)?.reply()?;
    ensure!(
        (version.server_major, version.server_minor) >= (1, 2),
        "XRes 1.2 required"
    );
    Ok(())
}

pub(super) fn check_composite(conn: &RustConnection) -> Result<()> {
    let version = conn.composite_query_version(0, 4)?.reply()?;
    ensure!(
        (version.major_version, version.minor_version) >= (0, 2),
        "XComposite 0.2 required"
    );
    Ok(())
}

#[derive(PartialEq, Eq, Hash)]
pub struct WindowInfo {
    pub xid: Window,
    pub app: String,
    pub pid: u32,
    pub title: String,
    pub display: (u32, u32),
    origin: (i32, i32),
    pub(super) size: (u16, u16),
}

pub struct Display {
    pub conn: RustConnection,
    screen: usize,
}

impl Display {
    pub fn new() -> Result<Self> {
        let (conn, screen) = connect()?;
        check_res(&conn)?;
        Ok(Self { conn, screen })
    }

    fn atom(&self, name: &[u8]) -> Result<Atom> {
        let atom = self.conn.intern_atom(true, name)?.reply()?.atom;
        ensure!(atom != 0, "Window manager lacks EWMH support");
        Ok(atom)
    }

    pub fn root(&self) -> &Screen {
        &self.conn.setup().roots[self.screen]
    }

    pub(super) fn frame(&self, win: &WindowInfo) -> WindowFrame {
        WindowFrame {
            x: win.origin.0,
            y: win.origin.1,
            w: win.size.0.into(),
            h: win.size.1.into(),
            display: self.monitor(win).unwrap_or(0),
        }
    }

    /// X11 can present several monitors as one screen. Require RandR 1.5
    /// and an unambiguous physical output before moving a guide.
    fn monitor(&self, win: &WindowInfo) -> Option<u64> {
        let version = self.conn.randr_query_version(1, 5).ok()?.reply().ok()?;
        if (version.major_version, version.minor_version) < (1, 5) {
            return None;
        }
        let root = self.root().root;
        let reply = self
            .conn
            .randr_get_monitors(root, true)
            .ok()?
            .reply()
            .ok()?;
        let (x, y) = win.origin;
        let mut matching = reply.monitors.iter().filter(|m| {
            let (left, top) = (i32::from(m.x), i32::from(m.y));
            x >= left
                && y >= top
                && x + i32::from(win.size.0) <= left + i32::from(m.width)
                && y + i32::from(win.size.1) <= top + i32::from(m.height)
        });
        let m = matching.next()?;
        let [output] = m.outputs.as_slice() else {
            return None;
        };
        if matching.next().is_some() {
            return None;
        }
        Some(crate::window_key(
            root,
            (output, m.name, m.x, m.y, m.width, m.height),
        ))
    }

    /// The server vouches for the process ID. Only the kernel names the binary.
    pub fn process(&self, xid: Window) -> Result<(u32, String)> {
        let ids = self
            .conn
            .res_query_client_ids(&[ClientIdSpec {
                client: xid,
                mask: ClientIdMask::LOCAL_CLIENT_PID,
            }])?
            .reply()?
            .ids;
        let pid = ids
            .iter()
            .find(|id| id.spec.mask == ClientIdMask::LOCAL_CLIENT_PID)
            .and_then(|id| id.value.first().copied())
            .context("Missing X11 local process ID")?;
        ensure!(pid > 1, "Invalid X11 local process ID");
        let path = fs::read_link(format!("/proc/{pid}/exe"))?;
        let app = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("Unknown X11 application")?;
        // The kernel appends this once a package update replaces a running binary.
        Ok((pid, app.trim_end_matches(" (deleted)").to_owned()))
    }

    /// Managed windows, most recently raised last.
    pub fn windows(&self) -> Result<Vec<Window>> {
        let list = self.atom(b"_NET_CLIENT_LIST_STACKING")?;
        let reply = self
            .conn
            .get_property(false, self.root().root, list, AtomEnum::WINDOW, 0, 1024)?
            .reply()?;
        Ok(reply.value32().context("No X11 window list")?.collect())
    }

    /// Ask the window manager to raise a window. It also restores minimized ones.
    pub fn focus(&self, xid: Window) -> Result<()> {
        const DIRECT_USER_ACTION: u32 = 2;
        let event = ClientMessageEvent::new(
            32,
            xid,
            self.atom(b"_NET_ACTIVE_WINDOW")?,
            [DIRECT_USER_ACTION, x11rb::CURRENT_TIME, 0, 0, 0],
        );
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn
            .send_event(false, self.root().root, mask, event)?
            .check()?;
        Ok(())
    }

    /// Confirm that a click at this point lands in `window`. The server skips
    /// windows with an empty input region, such as our own overlay.
    pub fn hit(&self, window: &WindowInfo, (x, y): (i32, i32)) -> Result<()> {
        ensure!(window.contains((x, y)), "Target is outside its window");
        let root = self.root().root;
        let mut parent = root;
        for _ in 0..16 {
            let child = self
                .conn
                .translate_coordinates(root, parent, x.try_into()?, y.try_into()?)?
                .reply()?
                .child;
            if child == window.xid {
                return Ok(());
            }
            if child == x11rb::NONE {
                break;
            }
            parent = child;
        }
        anyhow::bail!("Another window covers this control")
    }

    pub(super) fn behind(&self) -> Result<(Window, u32)> {
        let kind = self.atom(b"_NET_WM_WINDOW_TYPE")?;
        let normal = self.atom(b"_NET_WM_WINDOW_TYPE_NORMAL")?;
        let dialog = self.atom(b"_NET_WM_WINDOW_TYPE_DIALOG")?;
        for xid in self.windows()?.into_iter().rev() {
            if self.conn.get_window_attributes(xid)?.reply()?.map_state != MapState::VIEWABLE {
                continue;
            }
            let property = self
                .conn
                .get_property(false, xid, kind, AtomEnum::ATOM, 0, 1)?
                .reply()?;
            if let Some(value) = property.value32().and_then(|mut values| values.next())
                && value != normal
                && value != dialog
            {
                continue;
            }
            let (pid, app) = self.process(xid)?;
            if pid != std::process::id() && !app.to_lowercase().starts_with("skyhand") {
                return Ok((xid, pid));
            }
        }
        anyhow::bail!("Open the target window first")
    }

    pub(super) fn focused_client(&self) -> Result<Window> {
        let conn = &self.conn;
        let screen = &conn.setup().roots[self.screen];
        let property = conn
            .get_property(
                false,
                screen.root,
                self.atom(b"_NET_ACTIVE_WINDOW")?,
                AtomEnum::WINDOW,
                0,
                1,
            )?
            .reply()?;
        let xid = property
            .value32()
            .and_then(|mut ids| ids.next())
            .context("No active X11 window")?;
        ensure!(
            xid != 0 && xid != screen.root,
            "Focus an application window"
        );
        let mut focus = conn.get_input_focus()?.reply()?.focus;
        for _ in 0..12 {
            if focus == xid || focus == screen.root || focus <= 1 {
                break;
            }
            focus = conn.query_tree(focus)?.reply()?.parent;
        }
        ensure!(
            focus == xid,
            "Focus changed or another window has keyboard input"
        );
        Ok(xid)
    }

    pub fn active(&self) -> Result<WindowInfo> {
        let conn = &self.conn;
        let screen = &conn.setup().roots[self.screen];
        let xid = self.focused_client()?;
        let (pid, app) = self.process(xid)?;
        ensure!(
            pid != std::process::id() && !app.to_lowercase().starts_with("skyhand"),
            "Focus another application"
        );
        let title = conn
            .get_property(
                false,
                xid,
                self.atom(b"_NET_WM_NAME")?,
                self.atom(b"UTF8_STRING")?,
                0,
                1024,
            )?
            .reply()?;
        ensure!(
            title.bytes_after == 0 && title.format == 8,
            "Missing or invalid X11 window title"
        );
        let title = String::from_utf8(title.value)?;
        ensure!(
            !title.trim().is_empty() && !title.chars().any(char::is_control),
            "Invalid window title"
        );
        let g = conn.get_geometry(xid)?.reply()?;
        let pos = conn
            .translate_coordinates(xid, screen.root, 0, 0)?
            .reply()?;
        ensure!(
            pos.same_screen
                && g.root == screen.root
                && conn.get_window_attributes(xid)?.reply()?.map_state == MapState::VIEWABLE,
            "Window is not visible"
        );
        Ok(WindowInfo {
            xid,
            pid,
            app,
            title,
            display: (
                screen.width_in_pixels.into(),
                screen.height_in_pixels.into(),
            ),
            origin: (pos.dst_x.into(), pos.dst_y.into()),
            size: (g.width, g.height),
        })
    }

    /// The X server keeps this window's pixels up to date, even where it
    /// is obscured, until this connection closes. No pixels are read here.
    fn redirect(&self, window: &WindowInfo) -> Result<()> {
        check_composite(&self.conn)?;
        let (w, h) = window.size;
        ensure!(
            u64::from(w) * u64::from(h) <= 16_777_216,
            "Window too large to capture"
        );
        self.conn
            .composite_redirect_window(window.xid, Redirect::AUTOMATIC)?
            .check()?;
        Ok(())
    }

    /// Start redirection *before* mapping the pointer. On X11 without a
    /// compositor, redirecting an already obscured window loses the pixels
    /// under the pointer. Keep this connection alive until the overlay exits.
    pub fn preserve_window(window: u64, frame: Option<WindowFrame>) -> Result<Self> {
        let display = Self::new()?;
        let active = display.active()?;
        ensure!(
            crate::window_key(active.pid, active.xid) == window
                && Some(display.frame(&active)) == frame,
            "The active window changed. Refresh the target."
        );
        display.redirect(&active)?;
        Ok(display)
    }

    /// Only read a window's own backing pixmap. Reading the root or cropping
    /// display pixels could expose unrelated applications and overlays.
    pub fn capture(&self, window: &WindowInfo) -> Result<Vec<u8>> {
        self.redirect(window)?;
        let conn = &self.conn;
        let (w, h) = window.size;
        let pixmap = conn.generate_id()?;
        conn.composite_name_window_pixmap(window.xid, pixmap)?
            .check()?;
        let g = conn.get_geometry(pixmap)?.reply()?;
        ensure!(
            (g.width, g.height) == window.size
                && matches!(g.depth, 24 | 32)
                && conn.setup().image_byte_order == ImageOrder::LSB_FIRST
                && conn
                    .setup()
                    .pixmap_formats
                    .iter()
                    .any(|fmt| fmt.depth == g.depth && fmt.bits_per_pixel == 32),
            "Window resized or unsupported X11 pixel format"
        );
        let mut data = conn
            .get_image(ImageFormat::Z_PIXMAP, pixmap, 0, 0, w, h, u32::MAX)?
            .reply()?
            .data;
        ensure!(
            data.len() == usize::from(w) * usize::from(h) * 4,
            "Bad X11 capture length"
        );
        for px in data.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            if g.depth == 24 {
                px[3] = 255;
            } else if px[3] == 0 {
                px.fill(0);
            }
        }
        crate::place_window(
            window.display,
            window.origin,
            (w.into(), h.into()),
            u32::from(w) * 4,
            &data,
        )
    }
}

impl WindowInfo {
    pub fn center(&self) -> (i32, i32) {
        (
            self.origin.0 + i32::from(self.size.0) / 2,
            self.origin.1 + i32::from(self.size.1) / 2,
        )
    }

    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        let (left, top) = self.origin;
        x >= 0
            && y >= 0
            && (x as u32) < self.display.0
            && (y as u32) < self.display.1
            && (left..left + i32::from(self.size.0)).contains(&x)
            && (top..top + i32::from(self.size.1)).contains(&y)
    }
}

pub fn frontmost() -> Result<(i32, String)> {
    let win = Display::new()?.active()?;
    Ok((win.pid.try_into()?, win.app))
}
