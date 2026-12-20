//! A passive global listener. Only the two gestures cross to the UI. No
//! typed text, raw key codes or unrelated key history are retained.
use async_channel::{Receiver, Sender};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
#[path = "shortcuts/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "shortcuts/mac.rs"]
mod platform;
#[cfg(windows)]
#[path = "shortcuts/windows.rs"]
mod platform;

pub const LABELS: [&str; 4] = ["Ctrl+Shift+Space", "Ctrl+Shift+H", "Ctrl+Shift+J", "Off"];
static SETTING: AtomicU8 = AtomicU8::new(0);

pub fn set(id: u8) {
    SETTING.store(id, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Toggle,
    Exit,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    // These three indices match LABELS.
    Space,
    H,
    J,
    Escape,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Modifiers {
    None,
    ControlShift,
    Other,
}

struct Input {
    key: Key,
    modifiers: Modifiers,
    down: bool,
    repeat: bool,
    injected: bool,
}

#[derive(Default)]
struct Gestures {
    down: [bool; 4],
    escape: Option<Instant>,
}

impl Gestures {
    fn accept(&mut self, input: Input, id: u8, now: Instant) -> Option<Event> {
        if input.injected || input.repeat {
            return None;
        }
        if input.key != Key::Other {
            let was_down = std::mem::replace(&mut self.down[input.key as usize], input.down);
            if was_down || !input.down {
                return None;
            }
        } else if !input.down {
            return None;
        }
        let previous = self.escape.take();
        match (input.key, input.modifiers) {
            (Key::Escape, Modifiers::None) => {
                if previous.is_some_and(|t| now.duration_since(t) <= Duration::from_millis(500)) {
                    return Some(Event::Exit);
                }
                self.escape = Some(now);
                None
            }
            (key @ (Key::Space | Key::H | Key::J), Modifiers::ControlShift) if key as u8 == id => {
                Some(Event::Toggle)
            }
            _ => None,
        }
    }
}

// Mac event taps and Windows keyboard hooks run on their installing thread.
// The callback never waits on the UI or permits a panic to cross native code.
thread_local! {
    static LISTENER: RefCell<Option<(Gestures, Sender<Event>)>> = const { RefCell::new(None) };
}

fn receive(input: Input) {
    let _ = std::panic::catch_unwind(|| {
        LISTENER.with_borrow_mut(|listener| {
            if let Some((keys, tx)) = listener
                && let Some(event) =
                    keys.accept(input, SETTING.load(Ordering::Relaxed), Instant::now())
            {
                let _ = tx.try_send(event);
            }
        });
    });
}

/// Retry after permission changes, sleep or a disconnected display. Neither
/// the listener nor the retries request OS permissions or consume keystrokes.
pub fn listen(id: u8) -> Receiver<Event> {
    set(id);
    let (tx, rx) = async_channel::unbounded();
    let sender = tx.clone();
    let worker = std::thread::Builder::new()
        .name("session shortcuts".into())
        .spawn(move || {
            let mut unavailable = false;
            while !sender.is_closed() {
                LISTENER.set(Some((Gestures::default(), sender.clone())));
                let mut ready = || {
                    unavailable = false;
                    let _ = sender.try_send(Event::Ready);
                };
                #[cfg(any(target_os = "linux", target_os = "macos", windows))]
                let _ = platform::run(&mut ready, &sender);
                LISTENER.set(None);
                if !unavailable {
                    let _ = sender.try_send(Event::Unavailable);
                    unavailable = true;
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    if worker.is_err() {
        let _ = tx.try_send(Event::Unavailable);
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(key: Key, down: bool) -> Input {
        Input {
            key,
            down,
            repeat: false,
            injected: false,
            modifiers: if key == Key::Escape {
                Modifiers::None
            } else {
                Modifiers::ControlShift
            },
        }
    }

    #[test]
    fn toggle_requires_the_configured_chord_and_a_new_press() {
        let now = Instant::now();
        for (i, k) in [Key::Space, Key::H, Key::J].into_iter().enumerate() {
            let mut keys = Gestures::default();
            let id = i as u8;
            assert_eq!(
                keys.accept(
                    Input {
                        injected: true,
                        ..key(k, true)
                    },
                    id,
                    now
                ),
                None
            );
            assert_eq!(keys.accept(key(k, true), id, now), Some(Event::Toggle));
            assert_eq!(keys.accept(key(k, true), id, now), None);
            assert_eq!(keys.accept(key(k, false), id, now), None);
            assert_eq!(
                keys.accept(
                    Input {
                        repeat: true,
                        ..key(k, true)
                    },
                    id,
                    now
                ),
                None
            );
            assert_eq!(keys.accept(key(k, true), id + 1, now), None);
            keys.accept(key(k, false), id, now);
            assert_eq!(
                keys.accept(
                    Input {
                        modifiers: Modifiers::Other,
                        ..key(k, true)
                    },
                    id,
                    now
                ),
                None
            );
        }
    }

    #[test]
    fn exit_needs_two_separate_plain_escapes_in_half_a_second() {
        let start = Instant::now();
        let mut keys = Gestures::default();
        let mut press = |event, ms| keys.accept(event, 3, start + Duration::from_millis(ms));
        let esc = |down| key(Key::Escape, down);
        assert_eq!(press(esc(true), 0), None);
        assert_eq!(press(esc(true), 20), None);
        press(esc(false), 40);
        assert_eq!(
            press(
                Input {
                    injected: true,
                    ..esc(true)
                },
                80
            ),
            None
        );
        assert_eq!(press(esc(true), 501), None);
        press(esc(false), 510);
        press(key(Key::Other, true), 520);
        assert_eq!(press(esc(true), 550), None);
        press(esc(false), 560);
        assert_eq!(
            press(
                Input {
                    modifiers: Modifiers::Other,
                    ..esc(true)
                },
                570
            ),
            None
        );
        press(esc(false), 580);
        assert_eq!(press(esc(true), 600), None);
        press(esc(false), 620);
        assert_eq!(press(esc(true), 900), Some(Event::Exit));
        press(esc(false), 920);
        assert_eq!(press(esc(true), 980), None);
    }
}
