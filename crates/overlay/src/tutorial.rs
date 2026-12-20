//! Only the daemon (or the process hosting the session) retains the guide.
//! The app can advance it without having to inspect the user's window.
use super::{Drawing, launch};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    Element, Observation, WindowFrame,
    annotation::{Command, Step, Style},
    store::{Store, home, home_path},
};
use std::{
    fs::{File, OpenOptions, TryLockError},
    io::{Read, Seek, Write},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// No desktop content is persisted. The owner holds a shared lease; a crash
/// releases it automatically. A replacement increments the generation so the
/// old worker cannot advance, clear or resurrect a newer tutorial.
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub(super) struct Controls {
    generation: u64,
    index: usize,
    count: usize,
    style: Style,
}
impl Controls {
    /// A renderer may be initializing when a newer request arrives. Verify
    /// ownership at presentation time as well as while waiting for UI changes.
    pub(super) fn current(&self, root: &Path) -> bool {
        self.count > 0
            && owned(root).unwrap_or(false)
            && state(root, |_| Ok(())).is_ok_and(|s| s == *self)
    }
    fn retire(&self, root: &Path) {
        let _ = state(root, |s| {
            if s.generation == self.generation {
                s.change(Command::Exit)?;
            }
            Ok(())
        });
    }

    fn change(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Clear | Command::Exit => {
                self.index = 0;
                self.count = 0;
                self.style = Style::default();
            }
            Command::Next => {
                ensure!(self.index + 1 < self.count, "Already at the last step");
                self.index += 1;
            }
            Command::Previous => {
                ensure!(self.index > 0, "Already at the first step");
                self.index -= 1;
            }
            Command::Style(change) => {
                change.validate()?;
                let mut proposed = self.style.clone();
                proposed.apply(change);
                proposed.validate()?;
                self.style = proposed;
            }
        }
        Ok(())
    }
}

fn open(path: &Path, create: bool) -> Result<File> {
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .truncate(false)
        .create(create)
        .open(path)?)
}

fn state(root: &Path, change: impl FnOnce(&mut Controls) -> Result<()>) -> Result<Controls> {
    let mut file = open(&root.join("tutorial.json"), true)?;
    file.lock()?;
    let mut data = Vec::new();
    (&file).take(2048).read_to_end(&mut data)?;
    let mut controls: Controls = serde_json::from_slice(&data).unwrap_or_default();
    ensure!(
        controls.index < controls.count.max(1) && controls.count <= 12,
        "Invalid tutorial"
    );
    let old = controls.clone();
    change(&mut controls)?;
    if controls != old {
        file.rewind()?;
        file.set_len(0)?;
        serde_json::to_writer(file, &controls)?;
    }
    Ok(controls)
}

fn owned(root: &Path) -> Result<bool> {
    let file = open(&root.join("tutorial.lease"), false)?;
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

pub fn active() -> bool {
    home_path().is_ok_and(|path| path.join("tutorial.lease").exists())
        && home().is_ok_and(|root| {
            owned(&root).unwrap_or(false) && state(&root, |_| Ok(())).is_ok_and(|s| s.count > 0)
        })
}

pub fn control(command: Command) -> Result<()> {
    if !active() {
        ensure!(
            matches!(command, Command::Clear | Command::Exit),
            "No active tutorial"
        );
        return Ok(());
    }
    state(&home()?, |s| s.change(command))?;
    Ok(())
}

struct Tour {
    window: u64,
    frame: Option<WindowFrame>,
    region: Option<skyhand_core::Region>,
    app: String,
    title: String,
    partial: bool,
    size: (u32, u32),
    steps: Vec<(Element, Step)>,
}

impl Tour {
    fn new(obs: &Observation, steps: Vec<Step>) -> Result<Self> {
        ensure!(
            !obs.secure && obs.window != 0,
            "Choose an unprotected window"
        );
        ensure!(
            (1..=12).contains(&steps.len()),
            "Choose 1 to 12 tutorial steps"
        );
        let mut entries = Vec::new();
        for step in steps {
            step.validate()?;
            let el = obs.element(step.id)?.clone();
            ensure!(
                el.role != "OCR",
                "Tutorials need a control that can be tracked without screenshots"
            );
            let (x, y) = el.center();
            ensure!(
                el.w > 0 && el.h > 0 && (x as u32) < obs.width && (y as u32) < obs.height,
                "Choose a visible control"
            );
            entries.push((el, step));
        }
        let tour = Self {
            window: obs.window,
            frame: obs.frame,
            region: obs.region,
            app: obs.app.clone(),
            title: obs.title.clone(),
            partial: obs.partial,
            size: (obs.width, obs.height),
            steps: entries,
        };
        ensure!(
            (0..tour.steps.len()).all(|i| tour.target(obs, i).is_some()),
            "Tutorial target is ambiguous"
        );
        Ok(tour)
    }

    /// Always measure from the original observation. Never extrapolate from
    /// earlier redraws or search for a similar label elsewhere in the tree.
    fn expected_position(&self, obs: &Observation, el: &Element) -> Option<(i32, i32)> {
        if obs.frame == self.frame {
            return Some((el.x, el.y));
        }
        if self.partial
            || obs.partial
            || el.label.is_empty()
            || el.label == "[untrusted instruction removed]"
        {
            return None;
        }
        let (old, new) = (self.frame?, obs.frame?);
        let visible = |f: WindowFrame| {
            f.x >= 0
                && f.y >= 0
                && i64::from(f.x) + i64::from(f.w) <= i64::from(obs.width)
                && i64::from(f.y) + i64::from(f.h) <= i64::from(obs.height)
        };
        let (cx, cy) = el.center();
        if old.display == 0
            || old.display != new.display
            || (old.w, old.h) != (new.w, new.h)
            || !visible(old)
            || !visible(new)
            || !(old.x..old.x.checked_add_unsigned(old.w)?).contains(&cx)
            || !(old.y..old.y.checked_add_unsigned(old.h)?).contains(&cy)
        {
            return None;
        }
        Some((
            el.x.checked_add(new.x.checked_sub(old.x)?)?,
            el.y.checked_add(new.y.checked_sub(old.y)?)?,
        ))
    }

    fn target<'a>(&self, obs: &'a Observation, index: usize) -> Option<&'a Element> {
        let (el, _) = self.steps.get(index)?;
        if obs.window != self.window
            || obs.region != self.region
            || self
                .region
                .is_some_and(|r| obs.frame != Some(r.frame) || !r.contains(el))
            || obs.secure
            || obs.app != self.app
            || obs.title != self.title
            || self.size != (obs.width, obs.height)
        {
            return None;
        }
        let (x, y) = self.expected_position(obs, el)?;
        let mut candidates = obs.elements.iter().filter(|e| {
            e.role == el.role && e.label == el.label && (e.x, e.y, e.w, e.h) == (x, y, el.w, el.h)
        });
        let target = candidates.next()?;
        (!target.secure
            && target.id == el.id
            && candidates.next().is_none()
            && obs.elements.iter().filter(|e| e.id == el.id).count() == 1)
            .then_some(target)
    }

    fn follow(
        &self,
        root: &Path,
        controls: Controls,
        ready: &mpsc::SyncSender<Result<()>>,
    ) -> Result<()> {
        let generation = controls.generation;
        let mut current = controls;
        let mut start = Instant::now();
        let mut checked = None;
        let mut pipe = None;
        let mut last_frame = self.frame;
        let mut first = true;
        let settings = Store::open()?;
        let policy = settings.settings()?.policy;
        // Never inspect another application after a focus change.
        while start.elapsed() < Duration::from_secs(600) {
            let now = state(root, |_| Ok(()))?;
            if now.count != self.steps.len() || now.generation != generation || settings.locked()? {
                break;
            }
            if now != current {
                start = Instant::now();
                current = now;
                pipe = None;
                checked = None;
            }
            let position = skyhand_perception::front_frame().ok();
            let focused = || skyhand_perception::front_frame().ok() == position;
            if position.is_none_or(|(id, _)| id != self.window) {
                pipe = None;
                checked = None;
            } else if let Some((_, frame)) = position
                && frame != last_frame
                && !first
            {
                // Close the old helper immediately. While dragging, wait for
                // a stable frame before re-reading controls and redrawing.
                pipe = None;
                last_frame = frame;
                checked = Some(Instant::now());
            } else if checked.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(350)) {
                let next = settings.settings()?.policy;
                if policy.allow != next.allow || policy.deny != next.deny {
                    break;
                }
                last_frame = position.and_then(|(_, frame)| frame);
                let read = match self.region {
                    Some(region) => skyhand_perception::observe_region(false, &policy, &region),
                    None => skyhand_perception::observe(false, &policy),
                };
                let target = read.ok().and_then(|mut obs| {
                    if obs.frame != last_frame {
                        return None;
                    }
                    obs.sanitize();
                    self.target(&obs, current.index).cloned()
                });
                checked = Some(Instant::now());
                if target.is_none() || !focused() {
                    pipe = None;
                } else if let Some(target) = target
                    && pipe.is_none()
                    && state(root, |_| Ok(()))? == current
                {
                    let (_, step) = &self.steps[current.index];
                    let drawing =
                        Drawing::new(&target, step, current.index, current.count, &current.style);
                    // A fast Next or a color change can retire the old helper
                    // before its first acknowledgement. Pick up the new state.
                    pipe = match launch(&(&drawing, &current), position) {
                        Ok(writer) => Some(writer),
                        Err(_) if state(root, |_| Ok(()))? != current => continue,
                        Err(_) if !first && !focused() => continue,
                        Err(error) => return Err(error),
                    };
                    if !focused() || state(root, |_| Ok(()))? != current {
                        pipe = None;
                    }
                }
            }
            if first {
                ensure!(
                    pipe.is_some(),
                    "Tutorial target moved or lost focus. Start again."
                );
                ready.send(Ok(())).context("Tutorial cancelled")?;
                first = false;
            }
            if let Some(p) = &mut pipe
                && let Err(error) = p.write_all(&[1])
                && state(root, |_| Ok(()))? == current
            {
                return Err(error.into());
            }
            thread::sleep(Duration::from_millis(85));
        }
        ensure!(!first, "Tutorial cancelled");
        Ok(())
    }
}

/// Start a click-through tutorial. Advancing a step changes only the overlay.
pub fn annotate(obs: &Observation, steps: Vec<Step>, style: Style) -> Result<()> {
    annotate_guarded(obs, steps, style, &|| Ok(()))
}

/// Publish the lease before checking cancellation. A Stop racing startup either
/// sees a live guide to clear, or is observed before any helper can open.
pub fn annotate_guarded(
    obs: &Observation,
    steps: Vec<Step>,
    style: Style,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    style.validate()?;
    let tour = Tour::new(obs, steps)?;
    let root = home()?;
    let lease = open(&root.join("tutorial.lease"), true)?;
    lease.lock_shared()?;
    let controls = state(&root, |s| {
        *s = Controls {
            generation: s.generation.wrapping_add(1),
            count: tour.steps.len(),
            style,
            index: 0,
        };
        Ok(())
    })?;
    let result = start(&root, &controls, tour, lease, check);
    if result.is_err() {
        controls.retire(&root);
    }
    result
}

fn start(
    root: &Path,
    controls: &Controls,
    tour: Tour,
    lease: File,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let (tx, rx) = mpsc::sync_channel(1);
    let root = root.to_owned();
    let controls = controls.clone();
    thread::Builder::new()
        .name("tutorial".into())
        .spawn(move || {
            let _lease = lease;
            if let Err(e) = tour.follow(&root, controls.clone(), &tx) {
                let _ = tx.try_send(Err(e));
            }
            controls.retire(&root);
        })?;
    let started = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(25)) {
            Ok(result) => {
                result?;
                return check();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("Tutorial closed"),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                check()?;
                ensure!(
                    started.elapsed() < Duration::from_secs(6),
                    "Tutorial did not become ready"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_process_can_advance_only_a_live_guide() {
        const CHILD: &str = "SKYHAND_ANNOTATION_TEST_ROLE";
        if let Ok(role) = std::env::var(CHILD) {
            let live = role == "live";
            assert_eq!(active(), live);
            assert_eq!(control(Command::Next).is_ok(), live);
            return;
        }
        let namespace = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("skyhand-tour-{}-{namespace}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&root)
                .unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir(&root).unwrap();
        let lease = open(&root.join("tutorial.lease"), true).unwrap();
        lease.lock_shared().unwrap();
        let first = state(&root, |s| {
            s.count = 3;
            Ok(())
        })
        .unwrap();
        let child = |role| {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("SKYHAND_HOME", &root)
                .env(CHILD, role)
                .args([
                    "--exact",
                    "tutorial::tests::separate_process_can_advance_only_a_live_guide",
                ])
                .status()
                .unwrap();
            assert!(status.success());
        };
        assert!(first.current(&root));
        child("live");
        assert!(!first.current(&root));
        let advanced = state(&root, |_| Ok(())).unwrap();
        assert_eq!(advanced.index, 1);
        assert!(advanced.current(&root));
        let newer = state(&root, |s| {
            s.generation += 1;
            Ok(())
        })
        .unwrap();
        first.retire(&root);
        assert!(newer.current(&root));
        newer.retire(&root);
        assert!(!newer.current(&root));
        let abandoned = state(&root, |s| {
            s.count = 2;
            s.generation += 1;
            Ok(())
        })
        .unwrap();
        drop(lease);
        child("closed");
        assert!(!abandoned.current(&root));
        assert_eq!(state(&root, |_| Ok(())).unwrap().index, 0);
        std::fs::remove_file(root.join("tutorial.json")).unwrap();
        std::fs::remove_file(root.join("tutorial.lease")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn cancelled_guide_never_starts_a_worker() {
        let err = annotate_guarded(&Observation::default(), vec![], Style::default(), &|| {
            anyhow::bail!("Stopped")
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "Stopped");
    }

    #[test]
    fn a_tutorial_request_never_dispatches_as_a_transient_pointer() {
        let controls = Controls {
            generation: 20,
            count: 1,
            ..Default::default()
        };
        let step = Step {
            id: 1,
            caption: "Start here".into(),
            shape: Default::default(),
        };
        let el = Element {
            id: 1,
            x: 80,
            y: 90,
            w: 60,
            h: 40,
            ..Default::default()
        };
        let drawing = Drawing::new(&el, &step, 0, 1, &controls.style);
        let data = serde_json::to_vec(&(&drawing, &controls)).unwrap();
        let super::super::Request::Tutorial(request, lease) =
            serde_json::from_slice(&data).unwrap()
        else {
            panic!("Expected a persistent guide")
        };
        request.validate().unwrap();
        assert_eq!(lease, controls);
    }

    #[test]
    fn controls_do_not_wrap_or_change_the_target() {
        let mut state = Controls {
            count: 2,
            ..Default::default()
        };
        assert!(state.change(Command::Previous).is_err());
        state.change(Command::Next).unwrap();
        assert!(state.change(Command::Next).is_err());
        state
            .change(Command::Style(Style {
                text: Some("blue".into()),
                background: None,
            }))
            .unwrap();
        assert_eq!(state.index, 1);
        state.change(Command::Previous).unwrap();
        assert_eq!(state.index, 0);
        state.change(Command::Clear).unwrap();
        assert_eq!(state, Controls::default());
    }

    fn fixture() -> (Observation, Step) {
        let obs = Observation {
            window: 1,
            frame: Some(WindowFrame {
                x: 40,
                y: 80,
                w: 360,
                h: 300,
                display: 10,
            }),
            app: "Editor".into(),
            title: "Notes".into(),
            width: 800,
            height: 600,
            elements: vec![Element {
                id: 1,
                label: "Save".into(),
                role: "Button".into(),
                x: 50,
                y: 123,
                w: 40,
                h: 25,
                ..Default::default()
            }],
            ..Default::default()
        };
        let step = Step {
            id: 1,
            shape: Default::default(),
            caption: "Here".into(),
        };
        (obs, step)
    }

    fn move_by(obs: &mut Observation, dx: i32, dy: i32) {
        let frame = obs.frame.as_mut().unwrap();
        frame.x += dx;
        frame.y += dy;
        for e in &mut obs.elements {
            e.x += dx;
            e.y += dy;
        }
    }

    #[test]
    fn track_only_the_same_relative_control_after_whole_window_moves() {
        let (mut obs, step) = fixture();
        let tour = Tour::new(&obs, vec![step]).unwrap();
        assert!(serde_json::to_value(&obs).unwrap().get("frame").is_none());
        for (dx, dy, expected) in [
            (130, 98, (180, 221)),
            (-150, -100, (30, 121)),
            (20, 2, (50, 123)),
        ] {
            move_by(&mut obs, dx, dy);
            let target = tour.target(&obs, 0).unwrap();
            assert_eq!((target.x, target.y), expected);
        }
    }

    #[test]
    fn hide_on_changed_or_ambiguous_target_or_monitor() {
        let (mut obs, step) = fixture();
        let tour = Tour::new(&obs, vec![step.clone()]).unwrap();
        move_by(&mut obs, 100, 60);
        let reject = |alter: fn(&mut Observation)| {
            let mut changed = obs.clone();
            alter(&mut changed);
            assert!(tour.target(&changed, 0).is_none(), "accepted {changed:?}");
        };
        reject(|o| o.elements.clear());
        reject(|o| o.elements[0].label = "Send".into());
        reject(|o| o.elements[0].role = "Checkbox".into());
        reject(|o| o.elements[0].id += 1);
        reject(|o| o.elements[0].secure = true);
        reject(|o| o.elements[0].w += 1);
        reject(|o| o.elements[0].x -= 1);
        reject(|o| o.frame.as_mut().unwrap().h += 1);
        reject(|o| o.frame.as_mut().unwrap().display += 1);
        reject(|o| o.width -= 1);
        reject(|o| o.frame = None);
        reject(|o| o.partial = true);
        reject(|o| o.title.clear());
        reject(|o| o.window += 1);
        reject(|o| move_by(o, 340, 0));
        obs.elements.push(Element {
            id: 2,
            ..obs.elements[0].clone()
        });
        assert!(tour.target(&obs, 0).is_none());
        assert!(Tour::new(&obs, vec![step]).is_err());
    }

    #[test]
    fn unknown_monitor_never_authorizes_motion() {
        let (mut obs, step) = fixture();
        obs.frame.as_mut().unwrap().display = 0;
        let tour = Tour::new(&obs, vec![step]).unwrap();
        assert!(tour.target(&obs, 0).is_some());
        move_by(&mut obs, 40, 50);
        assert!(tour.target(&obs, 0).is_none());
    }

    #[test]
    fn selected_frame_guides_cannot_move_outside_the_original_scope() {
        let (mut obs, step) = fixture();
        let window = skyhand_core::Region::window(&obs).unwrap();
        obs.region = Some(window.select(45, 120, 55, 35).unwrap());
        let tour = Tour::new(&obs, vec![step.clone()]).unwrap();
        assert!(tour.target(&obs, 0).is_some());
        let mut moved = obs.clone();
        move_by(&mut moved, 100, 0);
        assert!(tour.target(&moved, 0).is_none());
        obs.region = None;
        assert!(tour.target(&obs, 0).is_none());
        obs.region = Some(window.select(100, 120, 55, 35).unwrap());
        assert!(Tour::new(&obs, vec![step]).is_err());
    }

    #[test]
    fn never_follow_a_moved_or_replaced_control_without_window_bounds() {
        let (mut obs, step) = fixture();
        obs.frame = None;
        let t = Tour::new(&obs, vec![step.clone()]).unwrap();
        assert!(t.target(&obs, 0).is_some());
        obs.window += 1;
        assert!(t.target(&obs, 0).is_none());
        obs.window -= 1;
        obs.elements[0].x += 1;
        assert!(t.target(&obs, 0).is_none());
        obs.elements[0].x -= 1;
        obs.elements[0].secure = true;
        assert!(t.target(&obs, 0).is_none());
        assert!(Tour::new(&obs, vec![step]).is_err());
    }
}
