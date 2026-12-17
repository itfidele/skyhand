//! Doing things on the desktop: opening programs, keys, typing, the mouse,
//! screenshots and recordings. macOS uses Quartz events directly.

use crate::commands::{normalize_shortcut, program, Step, FOLDERS, RANGE};
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const OPEN_PAUSE: Duration = Duration::from_millis(220);
pub const WAIT: Duration = Duration::from_millis(400);
pub const CLICK_PAUSE: Duration = Duration::from_millis(15);
pub const SLOW_FRAMES: u32 = 16;
pub const SLOW_FRAME_DELAY: Duration = Duration::from_millis(12);
pub const TYPING_CHUNK: usize = 12;
/// Typing is sent in pieces of 60 characters, 12 ms apart (main.js:907).
pub const TYPING_PIECE: usize = 60;
pub const TYPING_PIECE_DELAY: Duration = Duration::from_millis(12);
/// Pause after each AI step: 55 ms, or 250 ms with slow mouse (main.js:913).
pub const STEP_PAUSE: Duration = Duration::from_millis(55);
pub const SLOW_STEP_PAUSE: Duration = Duration::from_millis(250);
/// Pause before a quick command acts, except label, open and record (main.js:1333).
pub const LOCAL_PAUSE: Duration = Duration::from_millis(35);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// How far the pointer may drift before Skyhand decides you took over.
pub fn pointer_tolerance(mode: &str) -> f64 {
    match mode {
        "standard" => 10.0,
        "controller" => 16.0,
        _ => 5.0, // "sensitive", the macOS default
    }
}

pub struct Options {
    /// Model actions pause after opening programs and watch the pointer.
    pub from_model: bool,
    pub slow: bool,
    pub pointer_mode: String,
    /// Where the pointer was left after the previous AI batch. If you moved
    /// it while the AI was thinking, the task pauses instead of fighting you.
    pub expected_start: Option<Point>,
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// Run a checked batch of steps. Returns the result message, if any.
pub fn execute(steps: &[Step], opts: &Options, status: &dyn Fn(&str)) -> Result<String, String> {
    let bounds = sys::main_display();
    let tolerance = pointer_tolerance(&opts.pointer_mode);
    let mut last = sys::cursor();
    if opts.from_model {
        if crate::guard::stopped() {
            return Err("Stopped · You pressed Esc".into());
        }
        if let Some(expected) = opts.expected_start {
            if distance(expected, last) > tolerance {
                return Err("Paused · You took control".into());
            }
        }
    }
    let mut result = String::new();
    let check = |last: Point| -> Result<Point, String> {
        let current = sys::cursor();
        if opts.from_model {
            if crate::guard::stopped() {
                return Err("Stopped · You pressed Esc".into());
            }
            if distance(current, last) > tolerance || sys::typing() {
                return Err("Paused · You took control".into());
            }
        }
        Ok(current)
    };
    let total = steps.len();
    for (index, s) in steps.iter().enumerate() {
        let a = s.action.as_str();
        if !["label", "line", "box", "open", "record"].contains(&a) {
            check(last)?;
        }
        if total > 1 {
            status(&format!("[{}/{}] {}", index + 1, total, s.describe()));
        } else {
            status(&format!("{}…", s.describe()));
        }
        match a {
            "label" | "box" | "line" => {
                // Draw it on screen for 7 s and say where it went.
                let p = to_screen(s.x.unwrap_or(500.0), s.y.unwrap_or(400.0), bounds);
                let size = [
                    s.w.unwrap_or(0.0) * bounds.width / RANGE,
                    s.h.unwrap_or(0.0) * bounds.height / RANGE,
                ];
                crate::overlay::mark(
                    a,
                    [p.x - bounds.x, p.y - bounds.y, size[0], size[1]],
                    s.text.as_deref().unwrap_or(""),
                );
                let note = mark_text(s, bounds);
                result = join(&result, &note);
                continue;
            }
            "copy_region" => {
                sys::copy_region(region_px(s, bounds))?;
                result = join(&result, "Screenshot copied");
                continue;
            }
            "record" => {
                let file = record(s.seconds.unwrap_or(1))?;
                result = join(&result, &format!("Saved {}", file.display()));
                continue;
            }
            "open" => {
                open_program(s.text.as_deref().unwrap_or(""))?;
                if opts.from_model {
                    sleep(OPEN_PAUSE);
                }
                continue;
            }
            "wait" => {
                sleep(WAIT);
                continue;
            }
            _ => {}
        }
        if !sys::trusted() {
            return Err("Allow Accessibility in Settings to control apps.".into());
        }
        let pointer_input = a.contains("click") || a == "scroll";
        if let (Some(x), Some(y)) = (s.x, s.y) {
            if a == "move" || pointer_input {
                let target = to_screen(x, y, bounds);
                let start = last;
                let frames = if opts.slow { SLOW_FRAMES } else { 1 };
                for i in 1..=frames {
                    check(last)?;
                    let f = i as f64 / frames as f64;
                    last = Point {
                        x: (start.x + (target.x - start.x) * f).round(),
                        y: (start.y + (target.y - start.y) * f).round(),
                    };
                    sys::move_to(last);
                    if frames > 1 {
                        sleep(SLOW_FRAME_DELAY);
                    }
                }
                if a.contains("click") {
                    sleep(CLICK_PAUSE);
                    check(last)?;
                }
            }
        }
        match a {
            "click" => sys::click(last, false, 1),
            "double_click" => sys::click(last, false, 2),
            "right_click" => sys::click(last, true, 1),
            "scroll" => {
                check(last)?;
                sys::scroll(s.dy.unwrap_or(0));
            }
            "press" => press(s.text.as_deref().unwrap_or(""))?,
            "type" => {
                let chars: Vec<char> = s.text.as_deref().unwrap_or("").chars().collect();
                for piece in chars.chunks(TYPING_PIECE) {
                    check(last)?;
                    sys::type_text(&piece.iter().collect::<String>());
                    sleep(TYPING_PIECE_DELAY);
                }
            }
            _ => {}
        }
        if opts.from_model {
            sleep(if opts.slow { SLOW_STEP_PAUSE } else { STEP_PAUSE });
        }
        last = sys::cursor();
    }
    Ok(result)
}

fn join(a: &str, b: &str) -> String {
    if a.is_empty() { b.to_string() } else { format!("{a} {b}") }
}

fn to_screen(x: f64, y: f64, b: Rect) -> Point {
    Point {
        x: b.x + (b.width - 1.0).min((x * b.width / RANGE).round()),
        y: b.y + (b.height - 1.0).min((y * b.height / RANGE).round()),
    }
}

fn region_px(s: &Step, b: Rect) -> Rect {
    let x = (b.width * s.x.unwrap_or(0.0) / RANGE).floor();
    let y = (b.height * s.y.unwrap_or(0.0) / RANGE).floor();
    Rect {
        x: b.x + x,
        y: b.y + y,
        width: (b.width * s.w.unwrap_or(RANGE) / RANGE).floor().max(1.0),
        height: (b.height * s.h.unwrap_or(RANGE) / RANGE).floor().max(1.0),
    }
}

fn mark_text(s: &Step, b: Rect) -> String {
    let p = to_screen(s.x.unwrap_or(500.0), s.y.unwrap_or(400.0), b);
    let what = match s.action.as_str() {
        "label" => "Label",
        "box" => "Box",
        _ => "Line",
    };
    let text = s.text.as_deref().map(|t| format!(" “{t}”")).unwrap_or_default();
    format!("{what}{text} at {},{} px", p.x as i64, p.y as i64)
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn folder_path(name: &str) -> PathBuf {
    let sub = match name {
        "desktop" => "Desktop",
        "downloads" => "Downloads",
        "documents" => "Documents",
        "pictures" => "Pictures",
        _ => if cfg!(target_os = "macos") { "Movies" } else { "Videos" },
    };
    home().join(sub)
}

pub fn open_program(name: &str) -> Result<(), String> {
    if FOLDERS.contains(&name) {
        let path = folder_path(name);
        return launch(&[path.to_string_lossy().as_ref()], &format!("Could not open the {name} folder."));
    }
    let (_, mac, other) = program(name).ok_or("Unsupported app")?;
    if cfg!(target_os = "macos") {
        launch(&["-a", mac], &format!("Could not open {mac}."))
    } else {
        launch(&[other], &format!("Could not open {name}."))
    }
}

fn launch(args: &[&str], failure: &str) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    match Command::new(opener).args(args).output() {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(failure.to_string()),
    }
}

fn record(seconds: i64) -> Result<PathBuf, String> {
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let dir = folder_path("videos");
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("Skyhand-{ms}.mov"));
    sys::record(seconds, &file)?;
    Ok(file)
}

/// A JPEG of the main display for an AI request (longest side 1440 px,
/// quality 78) plus a tiny pixel fingerprint for spotting "nothing changed".
pub fn frame() -> Result<(Vec<u8>, Vec<u8>), String> {
    sys::frame()
}

/// Whether two fingerprints show the same screen (average change under 1.5 of 255).
pub fn same_screen(a: &[u8], b: &[u8]) -> bool {
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let total: u64 = a.iter().zip(b).map(|(x, y)| (*x as i16 - *y as i16).unsigned_abs() as u64).sum();
    (total as f64 / a.len() as f64) < 1.5
}

pub fn cursor() -> Point {
    sys::cursor()
}

pub fn escape_down() -> bool {
    sys::escape_down()
}

pub fn notify(message: &str) {
    sys::notify(message)
}

const MODIFIERS: &[(&str, u64)] = &[
    ("primary", 1 << 20),
    ("meta", 1 << 20),
    ("shift", 1 << 17),
    ("ctrl", 1 << 18),
    ("alt", 1 << 19),
];

/// macOS virtual key code for a chord part.
fn key_code(k: &str) -> Option<u16> {
    let named = match k {
        "enter" => 36,
        "tab" => 48,
        "space" => 49,
        "escape" => 53,
        "backspace" => 51,
        "delete" => 117,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "pageup" => 116,
        "pagedown" => 121,
        "primary" | "meta" => 55,
        "ctrl" => 59,
        "shift" => 56,
        "alt" => 58,
        "-" => 27,
        "=" => 24,
        "," => 43,
        "." => 47,
        "/" => 44,
        "[" => 33,
        "]" => 30,
        _ => {
            let mut chars = k.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            const LETTERS: [u16; 26] =
                [0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16, 6];
            const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
            return match c {
                'a'..='z' => Some(LETTERS[c as usize - 'a' as usize]),
                '0'..='9' => Some(DIGITS[c as usize - '0' as usize]),
                _ => None,
            };
        }
    };
    Some(named)
}

pub fn press(value: &str) -> Result<(), String> {
    let normalized = normalize_shortcut(value);
    let chord: Vec<&str> = normalized.split('+').collect();
    let modifier = |k: &str| MODIFIERS.iter().find(|m| m.0 == k).map(|m| m.1);
    if chord.len() > 5
        || chord.iter().enumerate().any(|(i, k)| key_code(k).is_none() || (i < chord.len() - 1 && modifier(k).is_none()))
    {
        return Err("Unsupported shortcut".into());
    }
    let mut mask = 0u64;
    let mut held = Vec::new();
    for k in &chord {
        mask |= modifier(k).unwrap_or(0);
        sys::key(key_code(k).unwrap(), true, mask);
        held.push(*k);
    }
    for k in held.iter().rev() {
        mask &= !modifier(k).unwrap_or(0);
        sys::key(key_code(k).unwrap(), false, mask);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod sys {
    use super::{Point, Rect, TYPING_CHUNK};
    use std::ffi::c_void;
    use std::path::Path;
    use std::process::Command;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type Ev = *mut c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> Ev;
        fn CGEventGetLocation(e: Ev) -> CGPoint;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, p: CGPoint, button: u32) -> Ev;
        fn CGEventCreateScrollWheelEvent(source: *const c_void, units: u32, count: u32, wheel1: i32, ...) -> Ev;
        fn CGEventCreateKeyboardEvent(source: *const c_void, code: u16, down: bool) -> Ev;
        fn CGEventKeyboardSetUnicodeString(e: Ev, len: usize, s: *const u16);
        fn CGEventSetFlags(e: Ev, flags: u64);
        fn CGEventSetIntegerValueField(e: Ev, field: u32, value: i64);
        fn CGEventPost(tap: u32, e: Ev);
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
        fn AXIsProcessTrusted() -> bool;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(p: *const c_void);
    }

    fn emit(e: Ev) {
        if e.is_null() {
            return;
        }
        unsafe {
            CGEventPost(0, e);
            CFRelease(e);
        }
    }

    pub fn cursor() -> Point {
        unsafe {
            let e = CGEventCreate(std::ptr::null());
            if e.is_null() {
                return Point { x: 0.0, y: 0.0 };
            }
            let p = CGEventGetLocation(e);
            CFRelease(e);
            Point { x: p.x, y: p.y }
        }
    }

    pub fn main_display() -> Rect {
        let r = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        Rect { x: r.origin.x, y: r.origin.y, width: r.size.width, height: r.size.height }
    }

    pub fn trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    /// True while you are typing (a key went down in the last 32 ms).
    pub fn typing() -> bool {
        unsafe { CGEventSourceSecondsSinceLastEventType(1, 10) < 0.032 }
    }

    pub fn move_to(p: Point) {
        unsafe { emit(CGEventCreateMouseEvent(std::ptr::null(), 5, CGPoint { x: p.x, y: p.y }, 0)) }
    }

    pub fn click(p: Point, right: bool, count: i64) {
        let kinds: [u32; 2] = if right { [3, 4] } else { [1, 2] };
        for i in 1..=count {
            for kind in kinds {
                unsafe {
                    let e = CGEventCreateMouseEvent(std::ptr::null(), kind, CGPoint { x: p.x, y: p.y }, right as u32);
                    if !e.is_null() {
                        CGEventSetIntegerValueField(e, 1, i);
                    }
                    emit(e);
                }
            }
        }
    }

    pub fn scroll(dy: i64) {
        unsafe { emit(CGEventCreateScrollWheelEvent(std::ptr::null(), 0, 1, (-dy) as i32)) }
    }

    pub fn key(code: u16, down: bool, mask: u64) {
        unsafe {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            if !e.is_null() {
                CGEventSetFlags(e, mask);
            }
            emit(e);
        }
    }

    pub fn type_text(value: &str) {
        let chars: Vec<char> = value.chars().collect();
        for chunk in chars.chunks(TYPING_CHUNK) {
            let units: Vec<u16> = chunk.iter().collect::<String>().encode_utf16().collect();
            for down in [true, false] {
                unsafe {
                    let e = CGEventCreateKeyboardEvent(std::ptr::null(), 0, down);
                    if !e.is_null() {
                        CGEventSetFlags(e, 0);
                        CGEventKeyboardSetUnicodeString(e, units.len(), units.as_ptr());
                    }
                    emit(e);
                }
            }
        }
    }

    pub fn copy_region(r: Rect) -> Result<(), String> {
        let region = format!("-R{},{},{},{}", r.x as i64, r.y as i64, r.width as i64, r.height as i64);
        let ok = Command::new("/usr/sbin/screencapture")
            .args(["-x", "-c", &region])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok { Ok(()) } else { Err("Expected a PNG screenshot".into()) }
    }

    pub fn record(seconds: i64, file: &Path) -> Result<(), String> {
        let ok = Command::new("/usr/sbin/screencapture")
            .args(["-x", "-v", &format!("-V{seconds}")])
            .arg(file)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && file.exists() { Ok(()) } else { Err("Could not record the screen. Allow Screen Recording in Settings.".into()) }
    }

    pub fn frame() -> Result<(Vec<u8>, Vec<u8>), String> {
        let path = std::env::temp_dir().join(format!("skyhand-frame-{}.jpg", std::process::id()));
        let shot = Command::new("/usr/sbin/screencapture")
            .args(["-x", "-m", "-t", "jpg"])
            .arg(&path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !shot || !path.exists() {
            return Err("No screen image from the desktop. Allow Screen Recording in Settings.".into());
        }
        let _ = Command::new("/usr/bin/sips")
            .args(["-Z", "1440", "-s", "format", "jpeg", "-s", "formatOptions", "78"])
            .arg(&path)
            .output();
        let data = std::fs::read(&path).map_err(|_| "No screen image from the desktop.".to_string());
        // A tiny 48 px copy is enough to tell whether the screen changed.
        let thumb = path.with_extension("bmp");
        let _ = Command::new("/usr/bin/sips")
            .args(["-Z", "48", "-s", "format", "bmp"])
            .arg(&path)
            .arg("--out")
            .arg(&thumb)
            .output();
        let fingerprint = std::fs::read(&thumb)
            .ok()
            .and_then(|b| {
                let offset = u32::from_le_bytes(b.get(10..14)?.try_into().ok()?) as usize;
                b.get(offset..).map(<[u8]>::to_vec)
            })
            .unwrap_or_default();
        let _ = std::fs::remove_file(&thumb);
        let _ = std::fs::remove_file(&path);
        data.map(|d| (d, fingerprint))
    }

    pub fn escape_down() -> bool {
        unsafe { CGEventSourceKeyState(1, 53) }
    }

    /// A macOS notification; the message is passed as an argument, never as script text.
    pub fn notify(message: &str) {
        let _ = Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv", "-e", "display notification (item 1 of argv) with title \"Skyhand\"", "-e", "end run", "--", message])
            .output();
    }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    //! Other systems: the commands are understood, but desktop control is macOS-only here.
    use super::{Point, Rect};
    use std::path::Path;
    const ONLY: &str = "Desktop control needs macOS in this version.";
    pub fn cursor() -> Point {
        Point { x: 0.0, y: 0.0 }
    }
    pub fn main_display() -> Rect {
        Rect { x: 0.0, y: 0.0, width: 1920.0, height: 1080.0 }
    }
    pub fn trusted() -> bool {
        false
    }
    pub fn typing() -> bool {
        false
    }
    pub fn move_to(_: Point) {}
    pub fn click(_: Point, _: bool, _: i64) {}
    pub fn scroll(_: i64) {}
    pub fn key(_: u16, _: bool, _: u64) {}
    pub fn type_text(_: &str) {}
    pub fn copy_region(_: Rect) -> Result<(), String> {
        Err(ONLY.into())
    }
    pub fn record(_: i64, _: &Path) -> Result<(), String> {
        Err(ONLY.into())
    }
    pub fn frame() -> Result<(Vec<u8>, Vec<u8>), String> {
        Err(ONLY.into())
    }
    pub fn escape_down() -> bool {
        false
    }
    pub fn notify(_: &str) {}
}
