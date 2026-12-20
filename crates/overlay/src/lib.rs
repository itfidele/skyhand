//! A dedicated native process owns the nonactivating window on its main thread.
//! Capture filters exclude all of our executables, including this helper.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    Observation, WindowFrame,
    safety::{Arbiter, Held},
};
use std::{
    io::{BufRead, Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

mod answer;
mod drawing;
mod placement;
mod tutorial;
pub use answer::show_answer;
use drawing::Drawing;
use placement::Answer;
pub use tutorial::{active, annotate, annotate_guarded, control};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    x: i32,
    y: i32,
    caption: String,
    speed: f32,
    #[serde(default)]
    click: bool,
    #[serde(default)]
    verify: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Pointer(Mark),
    Tutorial(Drawing, tutorial::Controls),
    Answer(Answer),
}

/// Tutorials and passive answers use the same input-transparent native surface.
enum Visual {
    Tutorial(Drawing),
    Answer(Answer),
}

struct Scene {
    strokes: Vec<Vec<[i32; 2]>>,
    label: [i32; 4],
    lines: Vec<String>,
    font_size: i32,
    line_height: i32,
    padding: i32,
    text: [u8; 3],
    accent: [u8; 3],
    background: Option<[u8; 3]>,
}

impl Visual {
    fn layout(self, width: i32, height: i32, scale: f64) -> Result<Scene> {
        let px = |n: i32| (f64::from(n) * scale).round() as i32;
        match self {
            Self::Tutorial(drawing) => {
                let s = drawing.layout(width, height, scale)?;
                Ok(Scene {
                    strokes: s.strokes,
                    label: s.label,
                    lines: s.lines,
                    font_size: px(14),
                    line_height: px(20),
                    padding: px(8),
                    text: s.text,
                    accent: [199, 255, 69],
                    background: Some(s.background),
                })
            }
            Self::Answer(answer) => {
                let s = answer.layout(width, height, scale)?;
                Ok(Scene {
                    strokes: s.strokes,
                    label: s.label,
                    lines: s.lines,
                    font_size: s.font_size,
                    line_height: s.line_height,
                    padding: 0,
                    text: [255; 3],
                    accent: MINT,
                    background: None,
                })
            }
        }
    }
}

// Shared geometry for the native arrow and its two four-point stars.
// The tip is always (0, 0), including on scaled displays.
const ARROW: [(i32, i32); 7] = [
    (0, 0),
    (5, 25),
    (10, 18),
    (16, 28),
    (21, 25),
    (15, 15),
    (24, 14),
];
const STARS: [(i32, i32, i32); 2] = [(23, -2, 7), (32, 6, 4)];
const MINT: [u8; 3] = [100, 248, 209];
const INK: [u8; 3] = [9, 20, 40];
const FADE: f64 = 0.20;

#[cfg(any(target_os = "macos", windows))]
fn star(x: i32, y: i32, r: i32) -> [(i32, i32); 8] {
    let s = (r + 1) / 4;
    [
        (0, -r),
        (s, -s),
        (r, 0),
        (s, s),
        (0, r),
        (-s, s),
        (-r, 0),
        (-s, -s),
    ]
    .map(|(dx, dy)| (x + dx, y + dy))
}

impl Mark {
    fn new(x: i32, y: i32, caption: Option<&str>, speed: f32) -> Self {
        Self {
            x,
            y,
            caption: caption
                .unwrap_or(skyhand_core::PRODUCT)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(110)
                .collect(),
            speed,
            click: caption.is_none(),
            verify: true,
        }
    }
    fn duration(&self) -> f64 {
        let seconds = if self.click { 0.20 } else { 0.38 };
        seconds / f64::from(self.speed.clamp(0.25, 4.0))
    }
    fn dwell(&self) -> f64 {
        if self.click { 0.35 } else { 2.40 }
    }
    // A short independent approach. Do not query, move or grab the OS cursor.
    fn origin(&self, width: i32, height: i32) -> (i32, i32) {
        let offset = |target: i32, size: i32, distance: i32| {
            if target + distance < size {
                target + distance
            } else {
                (target - distance).max(0)
            }
        };
        (offset(self.x, width, 45), offset(self.y, height, 30))
    }
    fn verify_position(&self) -> Result<()> {
        if self.verify {
            signal(VERIFY_POSITION)?;
            let mut ready = [0];
            std::io::stdin().lock().read_exact(&mut ready)?;
            ensure!(ready == [1], "Pointer cancelled");
        }
        Ok(())
    }
}

/// Plain guidance without a tracked target.
pub fn show(x: i32, y: i32, caption: &str, speed: f32) -> Result<()> {
    let mut request = Mark::new(x, y, Some(caption), speed);
    request.verify = false;
    launch(&request, None).map(drop)
}

type Position = (u64, Option<WindowFrame>);
/// Dropping without fade cancels the mark, e.g. if an action fails revalidation.
pub struct Pointer {
    child: Option<Child>,
    position: Position,
    driver: Arbiter,
    generation: u64,
}
impl Drop for Pointer {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
impl Pointer {
    /// Let the animation finish only while this window still owns the target.
    pub fn fade(mut self) {
        std::thread::spawn(move || {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(4)
                && !self.driver.stopped()
                && !self.driver.held()
                && self.generation == self.driver.generation()
                && skyhand_perception::front_frame().ok() == Some(self.position)
            {
                if let Some(child) = &mut self.child
                    && matches!(child.try_wait(), Ok(Some(_)))
                {
                    let _ = self.child.take();
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
        });
    }
}

/// A guide keeps its explanatory caption. An action shows only a Skyhand badge.
pub fn target(
    obs: &Observation,
    id: u32,
    caption: Option<&str>,
    speed: f32,
    driver: &Arbiter,
    check: &dyn Fn() -> Result<()>,
) -> Result<Pointer> {
    let el = obs.element(id)?;
    let (x, y) = el.center();
    ensure!(
        obs.window != 0
            && !obs.secure
            && el.w > 0
            && el.h > 0
            && (x as u32) < obs.width
            && (y as u32) < obs.height,
        "Choose a visible control"
    );
    if let Some(caption) = caption {
        skyhand_core::response::check(caption)?;
    }
    let mark = Mark::new(x, y, caption, speed);
    let position = (obs.window, obs.frame);
    let generation = driver.generation();
    let guard = || {
        check()?;
        ensure!(!driver.held(), Held);
        ensure!(
            !driver.stopped() && generation == driver.generation(),
            "Pointer interrupted"
        );
        Ok(())
    };
    let (child, _) = present(&mark, Some(position), &guard)?;
    Ok(Pointer {
        child: Some(child),
        position,
        driver: driver.clone(),
        generation,
    })
}

const VERIFY_POSITION: u8 = 2;
const MAX_REQUEST: usize = 64 * 1024;

/// The window may move during process startup or layout. The helper asks for
/// permission before showing the guide, then acknowledges its presentation.
fn acknowledge(
    output: &mut impl Read,
    pipe: &mut impl Write,
    verify: Option<impl FnOnce() -> bool>,
) -> Result<()> {
    let mut ack = [0];
    if let Some(verify) = verify {
        output.read_exact(&mut ack)?;
        ensure!(ack == [VERIFY_POSITION], "overlay protocol error");
        ensure!(verify(), "Guide window moved");
        pipe.write_all(&[1])?;
    }
    output.read_exact(&mut ack)?;
    ensure!(ack == [1], "overlay protocol error");
    Ok(())
}

/// A tutorial stays visible while the owner keeps this pipe open. No screen
/// text, element labels, window IDs or drawings go in the shared controls.
fn launch(request: &impl Serialize, position: Option<Position>) -> Result<ChildStdin> {
    let (mut child, pipe) = present(request, position, &|| Ok(()))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pipe)
}

/// Keep ownership of the helper during setup and animation. A cancelled or
/// timed-out startup must not later present a pointer on a different window.
fn present(
    request: &impl Serialize,
    position: Option<Position>,
    check: &dyn Fn() -> Result<()>,
) -> Result<(Child, ChildStdin)> {
    check()?;
    let mut data = serde_json::to_vec(request)?;
    data.push(b'\n');
    ensure!(data.len() <= MAX_REQUEST, "Overlay request too large");
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    let mut child = command
        .arg("__overlay")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let (tx, rx) = mpsc::sync_channel(1);
    let input = child.stdin.take();
    let output = child.stdout.take();
    std::thread::spawn(move || {
        let exchange = || -> Result<ChildStdin> {
            let mut pipe = input.context("overlay stdin")?;
            pipe.write_all(&data)?;
            let mut output = output.context("overlay stdout")?;
            let verify = position
                .map(|expected| move || skyhand_perception::front_frame().ok() == Some(expected));
            acknowledge(&mut output, &mut pipe, verify)?;
            Ok(pipe)
        };
        let _ = tx.send(exchange());
    });
    let wait = || -> Result<ChildStdin> {
        let started = Instant::now();
        loop {
            check()?;
            ensure!(
                started.elapsed() < Duration::from_secs(5),
                "Overlay timed out"
            );
            match rx.recv_timeout(Duration::from_millis(16)) {
                Ok(pipe) => {
                    let pipe = pipe?;
                    check()?;
                    if let Some(expected) = position {
                        ensure!(
                            skyhand_perception::front_frame()? == expected,
                            "The target window moved"
                        );
                    }
                    return Ok(pipe);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(_) => anyhow::bail!("Overlay closed"),
            }
        }
    };
    match wait() {
        Ok(pipe) => Ok((child, pipe)),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

pub fn serve() -> Result<()> {
    let mut line = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_REQUEST as u64)
        .read_until(b'\n', &mut line)?;
    ensure!(
        line.len() < MAX_REQUEST || line.ends_with(b"\n"),
        "Incomplete overlay request"
    );
    let (drawing, link) = match serde_json::from_slice(&line)? {
        Request::Pointer(mark) => {
            ensure!(mark.speed.is_finite(), "invalid cursor speed");
            return std::cfg_select! {
                target_os = "macos" => mac::present(mark),
                windows => win::present(mark),
                target_os = "linux" => linux::present(mark),
                _ => anyhow::bail!("native overlay unavailable"),
            };
        }
        Request::Tutorial(drawing, controls) => {
            drawing.validate()?;
            let root = skyhand_core::store::home()?;
            ensure!(controls.current(&root), "Tutorial cancelled");
            (Visual::Tutorial(drawing), Link::new(Some((root, controls))))
        }
        Request::Answer(answer) => {
            answer.validate()?;
            (Visual::Answer(answer), Link::new(None))
        }
    };
    std::cfg_select! {
        target_os = "macos" => mac::draw(drawing, link),
        windows => win::draw(drawing, link),
        target_os = "linux" => linux::draw(drawing, link),
        _ => anyhow::bail!("native overlay unavailable"),
    }
}

/// Exit on EOF, including a parent crash. A stalled accessibility provider can
/// also block refreshes. Never leave a stale mark visible in that case.
struct Link {
    tutorial: Option<(std::path::PathBuf, tutorial::Controls)>,
    updates: mpsc::Receiver<()>,
    last: Instant,
}
impl Link {
    fn new(tutorial: Option<(std::path::PathBuf, tutorial::Controls)>) -> Self {
        let (tx, updates) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut pulse = [0];
            while input.read_exact(&mut pulse).is_ok() && pulse == [1] && tx.send(()).is_ok() {}
        });
        Self {
            tutorial,
            updates,
            last: Instant::now(),
        }
    }
    fn alive(&mut self) -> bool {
        match self.updates.try_recv() {
            Ok(()) => self.last = Instant::now(),
            Err(mpsc::TryRecvError::Disconnected) => return false,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        self.last.elapsed() < Duration::from_secs(2)
            && self
                .tutorial
                .as_ref()
                .is_none_or(|(root, controls)| controls.current(root))
    }

    fn verify_position(&mut self) -> Result<()> {
        signal(VERIFY_POSITION)?;
        self.updates
            .recv_timeout(Duration::from_secs(2))
            .context("Guide window changed")?;
        self.last = Instant::now();
        ensure!(self.alive(), "Overlay cancelled");
        Ok(())
    }
}

fn arrived() -> Result<()> {
    signal(1)
}

fn signal(byte: u8) -> Result<()> {
    let mut output = std::io::stdout().lock();
    output.write_all(&[byte])?;
    output.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_during_helper_startup_withholds_permission_to_show() {
        let mut reply = Vec::new();
        let signals = [VERIFY_POSITION, 1];
        assert!(acknowledge(&mut &signals[..], &mut reply, Some(|| false)).is_err());
        assert!(reply.is_empty());
        assert!(acknowledge(&mut &[1][..], &mut reply, Some(|| true)).is_err());
        assert!(reply.is_empty());
        acknowledge(&mut &signals[..], &mut reply, Some(|| true)).unwrap();
        assert_eq!(reply, [1]);
    }

    #[test]
    fn bounded_animation() {
        let duration = |speed| {
            Mark {
                x: 0,
                y: 0,
                speed,
                caption: String::new(),
                click: false,
                verify: true,
            }
            .duration()
        };
        assert!(duration(0.0) < 2.0);
        assert!(duration(1.0) > duration(2.0));
        assert!(duration(100.0) > 0.08);
    }
    #[test]
    fn a_click_has_its_own_short_badge_and_independent_approach() {
        for (x, y) in [(0, 0), (1919, 1079), (300, 500)] {
            let click = Mark::new(x, y, None, 1.);
            let guide = Mark::new(x, y, Some("Look here"), 1.);
            assert_eq!(click.caption, "Skyhand");
            assert_eq!(guide.caption, "Look here");
            assert!(click.verify && guide.verify && click.click && !guide.click);
            assert!(click.duration() < guide.duration() && click.dwell() < guide.dwell());
            let (sx, sy) = click.origin(1920, 1080);
            assert!((0..1920).contains(&sx) && (0..1080).contains(&sy));
            assert_ne!((x, y), (sx, sy));
            assert_eq!(ARROW[0], (0, 0));
        }
    }
    #[test]
    fn cancelled_and_out_of_bounds_marks_cannot_start_a_renderer() {
        let mut obs = Observation {
            window: 4,
            width: 640,
            height: 480,
            elements: vec![skyhand_core::Element {
                id: 1,
                w: 30,
                h: 30,
                x: 644,
                ..Default::default()
            }],
            ..Default::default()
        };
        let driver = Arbiter::default();
        assert!(
            target(&obs, 1, None, 1., &driver, &|| panic!(
                "past geometry check"
            ))
            .is_err()
        );
        obs.elements[0].x = 20;
        assert!(target(&obs, 1, None, 1., &driver, &|| anyhow::bail!("cancelled")).is_err());
        driver.hold(true);
        assert!(
            target(&obs, 1, None, 1., &driver, &|| Ok(()))
                .err()
                .unwrap()
                .is::<Held>()
        );
        driver.hold(false);
        driver.interrupt(true);
        assert!(target(&obs, 1, Some("Here"), 1., &driver, &|| Ok(())).is_err());
    }
}
