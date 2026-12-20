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
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod answer;
mod drawing;
mod motion;
mod placement;
mod tutorial;
pub use answer::{reading_time, show_answer, show_question};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<(i32, i32)>,
    caption: String,
    speed: f32,
    #[serde(default)]
    click: bool,
    #[serde(default)]
    verify: bool,
    /// An action cue can be translated to the display containing the window.
    /// Existing control targets stay in their verified display coordinates.
    #[cfg(target_os = "macos")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    frame: Option<WindowFrame>,
}

#[cfg(target_os = "macos")]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchCue {
    launch_speed: f32,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Request {
    Pointer(Mark),
    #[cfg(target_os = "macos")]
    Launch(LaunchCue),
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
    pointer: Option<[i32; 2]>,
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
                    pointer: None,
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
                    pointer: s.pointer,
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
            previous: None,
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
            #[cfg(target_os = "macos")]
            frame: None,
        }
    }
    fn dwell(&self) -> f64 {
        if self.click { 0.80 } else { 2.40 }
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

/// Only a completed, verified cue can become the next animation's origin.
/// Kept in the current session, never persisted or used for input.
pub struct PreviousPointer {
    position: Position,
    generation: u64,
    tip: (i32, i32),
    at: Instant,
    retired: Arc<AtomicBool>,
}

impl PreviousPointer {
    fn origin(self, obs: &Observation, generation: u64) -> Option<(i32, i32)> {
        // Retire a lingering pulse before the next pointer appears.
        self.retired.store(true, Ordering::Relaxed);
        (self.at.elapsed() < Duration::from_secs(12)
            && self.position == (obs.window, obs.frame)
            && self.generation == generation
            && obs.region.is_none())
        .then_some(self.tip)
    }
}

/// Dropping without fade cancels the mark, e.g. if an action fails revalidation.
pub struct Pointer {
    child: Option<Child>,
    #[cfg(target_os = "linux")]
    _backing: Option<skyhand_perception::linux::Display>,
    position: Position,
    driver: Arbiter,
    generation: u64,
    tip: Option<(i32, i32)>,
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
    pub fn fade(mut self) -> Option<PreviousPointer> {
        let retired = Arc::new(AtomicBool::new(false));
        let previous = self.tip.map(|tip| PreviousPointer {
            position: self.position,
            generation: self.generation,
            tip,
            at: Instant::now(),
            retired: retired.clone(),
        });
        std::thread::spawn(move || {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(4)
                && !retired.load(Ordering::Relaxed)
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
        previous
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
    target_from(None, obs, id, caption, speed, driver, check)
}

pub fn target_from(
    previous: Option<PreviousPointer>,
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
    tracked_pointer(
        previous,
        obs,
        Mark::new(x, y, caption, speed),
        driver,
        check,
    )
}

/// A visual cue for an already verified native action. No synthetic control
/// is added to the tree and the point is never used for input.
#[cfg(target_os = "macos")]
pub fn action_at(
    previous: Option<PreviousPointer>,
    obs: &Observation,
    point: (i32, i32),
    speed: f32,
    driver: &Arbiter,
    check: &dyn Fn() -> Result<()>,
) -> Result<Pointer> {
    let frame = obs.frame.context("Missing action window")?;
    let tree = obs.safety_view();
    let (x, y) = point;
    // On macOS, a zero display ID means the frame isn't fully on the
    // primary screen. Only AppKit in the helper can verify a second screen.
    let fits_primary = frame.x >= 0
        && frame.y >= 0
        && (frame.x as u32)
            .checked_add(frame.w)
            .is_some_and(|end| end <= obs.width)
        && (frame.y as u32)
            .checked_add(frame.h)
            .is_some_and(|end| end <= obs.height);
    ensure!(
        obs.window != 0
            && !obs.is_desktop()
            && !obs.secure
            && !tree.secure
            && !tree.elements.iter().any(|el| el.secure)
            && tree.app == obs.app
            && skyhand_core::Policy::default().allows(&tree.app, &tree.title)
            && obs.region.is_some() == obs.safety_tree.is_some()
            && (tree.window, tree.frame, tree.width, tree.height)
                == (obs.window, obs.frame, obs.width, obs.height)
            && obs.width > 0
            && obs.height > 0
            && (frame.display != 0) == fits_primary
            && (frame.x..frame.x.saturating_add_unsigned(frame.w)).contains(&x)
            && (frame.y..frame.y.saturating_add_unsigned(frame.h)).contains(&y),
        "Cannot verify the action location"
    );
    if let Some(region) = obs.region {
        region.verify(tree)?;
        ensure!(
            tree.fingerprint == obs.fingerprint
                && (region.x..region.x + region.width).contains(&(x as u32))
                && (region.y..region.y + region.height).contains(&(y as u32)),
            "Action outside the selected frame"
        );
    }
    let mut mark = Mark::new(x, y, None, speed);
    mark.frame = Some(frame);
    tracked_pointer(previous, obs, mark, driver, check)
}

/// Show activity after a launch handoff. This carries no app name, target
/// coordinates or window data and never needs Accessibility permission.
#[cfg(target_os = "macos")]
pub fn launch_cue(speed: f32, driver: &Arbiter) {
    let generation = driver.generation();
    let driver = driver.clone();
    let _ = std::thread::Builder::new()
        .name("Skyhand launch cue".into())
        .spawn(move || {
            let check = || {
                ensure!(
                    !driver.stopped() && !driver.held() && driver.generation() == generation,
                    "Launch cue interrupted"
                );
                Ok(())
            };
            let Ok((mut child, _)) = present(
                &LaunchCue {
                    launch_speed: speed,
                },
                None,
                &check,
            ) else {
                return;
            };
            let start = Instant::now();
            while check().is_ok() && start.elapsed() < Duration::from_secs(2) {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
}

fn tracked_pointer(
    previous: Option<PreviousPointer>,
    obs: &Observation,
    mut mark: Mark,
    driver: &Arbiter,
    check: &dyn Fn() -> Result<()>,
) -> Result<Pointer> {
    let position = (obs.window, obs.frame);
    let generation = driver.generation();
    mark.previous = previous.and_then(|p| p.origin(obs, generation));
    let guard = || {
        ensure!(!driver.held(), Held);
        ensure!(
            !driver.stopped() && generation == driver.generation(),
            "Pointer interrupted"
        );
        check()
    };
    // Revalidation of a screenshot needs the actual window pixels while
    // our pointer is visible. Tree-only actions don't need XComposite.
    #[cfg(target_os = "linux")]
    let backing = (!obs.png.is_empty())
        .then(|| skyhand_perception::linux::Display::preserve_window(obs.window, obs.frame))
        .transpose()?;
    let (child, _) = present(&mark, Some(position), &guard)?;
    Ok(Pointer {
        child: Some(child),
        #[cfg(target_os = "linux")]
        _backing: backing,
        position,
        driver: driver.clone(),
        generation,
        tip: obs.region.is_none().then_some((mark.x, mark.y)),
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
        #[cfg(target_os = "macos")]
        Request::Launch(cue) => {
            ensure!(cue.launch_speed.is_finite(), "invalid cursor speed");
            return mac::launch(cue.launch_speed);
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
    fn a_previous_pointer_expires_on_input_window_change_selection_or_delay() {
        let mut obs = Observation {
            window: 11,
            frame: Some(WindowFrame {
                x: 20,
                y: 30,
                w: 640,
                h: 480,
                display: 1,
            }),
            width: 1280,
            height: 800,
            ..Default::default()
        };
        let position = (obs.window, obs.frame);
        let prior = |age| PreviousPointer {
            position,
            tip: (300, 200),
            generation: 4,
            at: Instant::now() - Duration::from_secs(age),
            retired: Arc::default(),
        };
        let incoming = prior(0);
        let retired = incoming.retired.clone();
        assert_eq!(incoming.origin(&obs, 4), Some((300, 200)));
        assert!(retired.load(Ordering::Relaxed));
        assert_eq!(prior(13).origin(&obs, 4), None);
        assert_eq!(prior(0).origin(&obs, 5), None);
        obs.window = 12;
        assert_eq!(prior(0).origin(&obs, 4), None);
        obs.window = 11;
        obs.frame.as_mut().unwrap().x += 1;
        assert_eq!(prior(0).origin(&obs, 4), None);
        obs.frame = position.1;
        obs.region = Some(skyhand_core::Region::window(&obs).unwrap());
        assert_eq!(prior(0).origin(&obs, 4), None);
    }

    #[test]
    fn bounded_animation() {
        let duration = |speed| {
            Mark::new(0, 0, Some("Look"), speed)
                .motion(1920, 1080, 1.)
                .duration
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
            assert_eq!(click.dwell(), 0.80);
            let motion = click.motion(1920, 1080, 1.);
            assert!(
                motion.duration < guide.motion(1920, 1080, 1.).duration
                    && click.dwell() < guide.dwell()
            );
            let (sx, sy) = motion.point(0.);
            assert!((0.0..1920.).contains(&sx) && (0.0..1080.).contains(&sy));
            assert_ne!((f64::from(x), f64::from(y)), (sx, sy));
            assert_eq!(ARROW[0], (0, 0));
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn action_cues_validate_points_and_holds_before_spawning() {
        let mut obs = Observation {
            window: 9,
            frame: Some(WindowFrame {
                x: 40,
                y: 24,
                w: 600,
                h: 400,
                display: 1,
            }),
            width: 800,
            height: 600,
            app: "Editor".into(),
            ..Default::default()
        };
        let driver = Arbiter::default();
        let rejected = |obs: &Observation, point| {
            assert!(
                action_at(None, obs, point, 1., &driver, &|| panic!("past validation")).is_err()
            );
        };
        for point in [(39, 24), (40, 23), (640, 27), (45, 424)] {
            rejected(&obs, point);
        }
        obs.secure = true;
        rejected(&obs, (40, 24));
        obs.secure = false;
        obs.frame.as_mut().unwrap().w = u32::MAX;
        rejected(&obs, (40, 24));
        obs.frame.as_mut().unwrap().w = 600;
        obs.region = Some(
            skyhand_core::Region::window(&obs)
                .unwrap()
                .select(60, 60, 80, 60)
                .unwrap(),
        );
        obs.safety_tree = Some(Box::new(obs.clone()));
        rejected(&obs, (59, 60));
        rejected(&obs, (140, 60));
        rejected(&obs, (70, 120));
        for point in [(60, 60), (139, 119)] {
            let error = action_at(None, &obs, point, 1., &driver, &|| {
                anyhow::bail!("cancelled")
            })
            .err()
            .unwrap();
            assert_eq!(error.to_string(), "cancelled");
        }
        driver.hold(true);
        let error = action_at(None, &obs, (65, 65), 1., &driver, &|| panic!("held"))
            .err()
            .unwrap();
        assert!(error.is::<Held>());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_launch_cue_never_contains_target_coordinates() {
        let bytes = serde_json::to_vec(&LaunchCue { launch_speed: 1. }).unwrap();
        assert!(matches!(
            serde_json::from_slice::<Request>(&bytes),
            Ok(Request::Launch(_))
        ));
        assert!(serde_json::from_str::<Request>(r#"{"launch_speed":1,"x":24,"y":48}"#).is_err());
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
