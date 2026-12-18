//! XTest input. Presses and releases leave in one batch, so a failure cannot
//! leave a modifier held down.
use super::{Gate, monitor};
use anyhow::{Context, Result, bail, ensure};
use skyhand_core::Observation;
use skyhand_perception::linux::Display;
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, KeyButMask, MOTION_NOTIFY_EVENT,
        },
        xtest::ConnectionExt as _,
    },
};

const SHIFT: u32 = 0xffe1;
const CONTROL: u32 = 0xffe3;
const ALT: u32 = 0xffe9;
pub(super) const ESCAPE: u32 = 0xff1b;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Event {
    pub kind: u8,
    pub detail: u8,
    point: (i16, i16),
}
fn event(kind: u8, detail: u8) -> Event {
    let point = (0, 0);
    Event {
        kind,
        detail,
        point,
    }
}

/// The first two keysyms of every key: plain and shifted, in the first layout.
pub(super) struct Keyboard {
    first: u8,
    width: usize,
    symbols: Vec<u32>,
}

impl Keyboard {
    pub fn read(conn: &impl Connection) -> Result<Self> {
        let setup = conn.setup();
        let count = setup.max_keycode - setup.min_keycode + 1;
        let map = conn
            .get_keyboard_mapping(setup.min_keycode, count)?
            .reply()?;
        ensure!(map.keysyms_per_keycode > 0, "No keyboard layout");
        Ok(Self {
            first: setup.min_keycode,
            width: map.keysyms_per_keycode.into(),
            symbols: map.keysyms,
        })
    }

    /// A key code, and whether Shift is needed to reach the symbol.
    pub fn find(&self, symbol: u32) -> Option<(u8, bool)> {
        (0..self.width.min(2)).find_map(|level| {
            let index = self
                .symbols
                .chunks_exact(self.width)
                .position(|key| key[level] == symbol)?;
            Some((self.first + u8::try_from(index).ok()?, level == 1))
        })
    }

    fn plain(&self, symbol: u32) -> Result<u8> {
        match self.find(symbol) {
            Some((code, false)) => Ok(code),
            _ => bail!("This keyboard layout lacks a required key"),
        }
    }

    fn character(&self, c: char) -> Result<Vec<u8>> {
        // Latin-1 keysyms equal their code points. Others use the Unicode range.
        let symbol = match u32::from(c) {
            code @ (0x20..=0x7e | 0xa0..=0xff) => code,
            code => 0x0100_0000 | code,
        };
        let (code, shifted) = self
            .find(symbol)
            .with_context(|| format!("Cannot type {c:?} with this keyboard layout"))?;
        Ok(if shifted {
            vec![self.plain(SHIFT)?, code]
        } else {
            vec![code]
        })
    }

    fn shortcut(&self, shortcut: &str) -> Result<Vec<u8>> {
        let lower = shortcut.to_ascii_lowercase();
        let mut parts = lower.split('+');
        let key = parts.next_back().context("Missing key")?;
        let mut chord = Vec::new();
        for modifier in parts {
            let code = self.plain(match modifier {
                "ctrl" | "control" | "primary" | "cmd" | "command" => CONTROL,
                "alt" | "opt" | "option" => ALT,
                "shift" => SHIFT,
                _ => bail!("Unsupported modifier"),
            })?;
            ensure!(!chord.contains(&code), "Duplicate modifier");
            chord.push(code);
        }
        chord.push(self.plain(match key {
            "enter" | "return" => 0xff0d,
            "tab" => 0xff09,
            "space" => 0x20,
            "delete" => 0xffff,
            "backspace" => 0xff08,
            "esc" | "escape" => ESCAPE,
            "home" => 0xff50,
            "end" => 0xff57,
            "pageup" => 0xff55,
            "pagedown" => 0xff56,
            "left" => 0xff51,
            "up" => 0xff52,
            "right" => 0xff53,
            "down" => 0xff54,
            _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => {
                key.as_bytes()[0].into()
            }
            _ => bail!("Unsupported keyboard key"),
        })?);
        Ok(chord)
    }
}

/// Wheel clicks, at 120 units each like other platforms. Positive scrolls down.
fn wheel(dy: i32) -> (u8, u32) {
    let button = if dy > 0 { 5 } else { 4 };
    (button, dy.unsigned_abs().div_ceil(120).clamp(1, 9))
}

pub(super) struct Driver {
    display: Display,
    keyboard: Keyboard,
}

impl Driver {
    pub fn new() -> Result<Self> {
        let display = Display::new()?;
        display
            .conn
            .xtest_get_version(2, 2)?
            .reply()
            .context("The X11 XTEST extension is required")?;
        let keyboard = Keyboard::read(&display.conn)?;
        Ok(Self { display, keyboard })
    }

    pub fn character(&self, c: char) -> Result<Vec<u8>> {
        self.keyboard.character(c)
    }

    pub fn shortcut(&self, key: &str) -> Result<Vec<u8>> {
        self.keyboard.shortcut(key)
    }

    pub fn press(&self, chord: &[u8], check: Gate, before_pixel: Gate) -> Result<()> {
        let events: Vec<_> = chord
            .iter()
            .map(|code| event(KEY_PRESS_EVENT, *code))
            .chain(
                chord
                    .iter()
                    .rev()
                    .map(|code| event(KEY_RELEASE_EVENT, *code)),
            )
            .collect();
        self.send(&events, check, before_pixel)
    }

    pub fn click(&self, point: (i32, i32), check: Gate, before_pixel: Gate) -> Result<()> {
        let events = [
            motion(point)?,
            event(BUTTON_PRESS_EVENT, 1),
            event(BUTTON_RELEASE_EVENT, 1),
        ];
        self.send(&events, check, before_pixel)
    }

    pub fn scroll(
        &self,
        obs: &Observation,
        dy: i32,
        check: Gate,
        before_pixel: Gate,
    ) -> Result<()> {
        let window = self.display.active()?;
        ensure!(
            window.app == obs.app && window.title == obs.title,
            "Foreground window changed"
        );
        let pointer = self
            .display
            .conn
            .query_pointer(self.display.root().root)?
            .reply()?;
        let mut events = Vec::new();
        // Scroll over the focused window, never an unrelated background app.
        if self
            .display
            .hit(&window, (pointer.root_x.into(), pointer.root_y.into()))
            .is_err()
        {
            self.display.hit(&window, window.center())?;
            events.push(motion(window.center())?);
        }
        let (button, count) = wheel(dy);
        for _ in 0..count {
            events.push(event(BUTTON_PRESS_EVENT, button));
            events.push(event(BUTTON_RELEASE_EVENT, button));
        }
        self.send(&events, check, before_pixel)
    }

    fn send(&self, events: &[Event], check: Gate, before_pixel: Gate) -> Result<()> {
        let conn = &self.display.conn;
        let root = self.display.root().root;
        // A chord must not inherit a key or button that someone is holding.
        let held = conn.query_keymap()?.reply()?.keys;
        let mask = u16::from(conn.query_pointer(root)?.reply()?.mask);
        let buttons = KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3;
        ensure!(
            held.iter().all(|byte| *byte == 0) && mask & u16::from(buttons) == 0,
            "Release physical input first"
        );
        // The key codes above come from the first layout, without Caps Lock.
        // XKB reports the active layout in bits 13 and 14.
        let keys = events.iter().any(|e| e.kind == KEY_PRESS_EVENT);
        ensure!(
            !keys || mask & (u16::from(KeyButMask::LOCK) | 0x6000) == 0,
            "Turn off Caps Lock and select your first keyboard layout"
        );
        before_pixel()?;
        check()?;
        monitor::expect(events);
        let sent = events
            .iter()
            .map(|e| conn.xtest_fake_input(e.kind, e.detail, 0, root, e.point.0, e.point.1, 0))
            .collect::<Result<Vec<_>, _>>()?;
        conn.flush()?;
        for reply in sent {
            reply.check()?;
        }
        Ok(())
    }
}

fn motion((x, y): (i32, i32)) -> Result<Event> {
    let point = (x.try_into()?, y.try_into()?);
    Ok(Event {
        kind: MOTION_NOTIFY_EVENT,
        detail: 0,
        point,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keyboard() -> Keyboard {
        let keys = [
            [0x61, 0x41], // a A
            [0x31, 0x21], // 1 !
            [SHIFT, 0],
            [CONTROL, 0],
            [0x26, 0x32], // & 2, as on a French keyboard
            [0xff0d, 0],
        ];
        Keyboard {
            first: 8,
            width: 2,
            symbols: keys.concat(),
        }
    }

    #[test]
    fn characters_use_shift_only_when_needed() {
        let k = keyboard();
        assert_eq!(k.character('a').unwrap(), [8]);
        assert_eq!(k.character('A').unwrap(), [10, 8]);
        assert_eq!(k.character('!').unwrap(), [10, 9]);
        assert!(k.character('é').is_err());
    }

    #[test]
    fn shortcuts_are_limited() {
        let k = keyboard();
        assert_eq!(k.shortcut("primary+shift+a").unwrap(), [11, 10, 8]);
        assert_eq!(k.shortcut("Enter").unwrap(), [13]);
        for bad in ["ctrl+ctrl+a", "super+a", "ctrl+f4", "ctrl+2", ""] {
            assert!(k.shortcut(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn scroll_direction_and_bounds() {
        assert_eq!(wheel(240), (5, 2));
        assert_eq!(wheel(-1), (4, 1));
        assert_eq!(wheel(1000), (5, 9));
    }
}
