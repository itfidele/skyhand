//! A transient answer belongs to one foreground window. Its only channel to
//! the renderer is a private pipe, with no tutorial lease or saved state.
use super::{Answer, present};
use anyhow::{Context, Result, ensure};
use skyhand_core::{Observation, annotation::Shape, store::Store};
use std::{
    cell::Cell,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

pub fn reading_time(text: &str) -> Duration {
    // Count long unbroken text too, including languages without word spaces.
    let words = text
        .split_whitespace()
        .count()
        .max(text.chars().count() / 6);
    Duration::from_secs((5 + (words as u64).div_ceil(3)).clamp(12, 30))
}

fn still_matches(original: &Observation, now: &Observation, id: Option<u32>) -> bool {
    if (now.window, now.frame, now.region) != (original.window, original.frame, original.region)
        || (now.width, now.height) != (original.width, original.height)
        || now.app != original.app
        || now.safety_view().title != original.safety_view().title
        || now.secure
        || now.safety_view().secure
        || now.safety_view().elements.iter().any(|e| e.secure)
    {
        return false;
    }
    // A panel can open underneath an answer without changing the title
    // or anchor. Retire it if the clear space we measured may be gone.
    let geometry = |e: &skyhand_core::Element| (e.x, e.y, e.w, e.h, e.secure);
    if !original.safety_view().elements.iter().map(geometry).eq(now
        .safety_view()
        .elements
        .iter()
        .map(geometry))
    {
        return false;
    }
    let Some(id) = id else { return true };
    let Ok(target) = original.element(id) else {
        return false;
    };
    let mut candidates = now.elements.iter().filter(|e| {
        e.role == target.role
            && e.label == target.label
            && (e.x, e.y, e.w, e.h) == (target.x, target.y, target.w, target.h)
    });
    candidates.next().is_some_and(|e| !e.secure && e.id == id)
        && candidates.next().is_none()
        && now.elements.iter().filter(|e| e.id == id).count() == 1
}

/// Revalidate without capturing pixels. Keep this off the display watchdog
/// thread so a slow accessibility provider cannot delay Stop or a focus exit.
fn track(
    original: &Observation,
    id: Option<u32>,
    cancel: &AtomicBool,
    refreshed: mpsc::Sender<Instant>,
    stopped: mpsc::Receiver<()>,
) -> Result<()> {
    let settings = Store::open()?;
    let policy = settings.settings()?.policy;
    let position = (original.window, original.frame);
    loop {
        let current = settings.settings()?.policy;
        if cancel.load(Ordering::Acquire)
            || settings.locked()?
            || current.allow != policy.allow
            || current.deny != policy.deny
            || skyhand_perception::front_frame()? != position
        {
            break;
        }
        let mut obs = match original.region {
            Some(region) => skyhand_perception::observe_region(false, &policy, &region)?,
            None => skyhand_perception::observe(false, &policy)?,
        };
        if obs.elements.iter().any(|e| e.secure) {
            break;
        }
        obs.sanitize();
        if !still_matches(original, &obs, id)
            || skyhand_perception::front_frame()? != position
            || refreshed.send(Instant::now()).is_err()
            || stopped.recv_timeout(Duration::from_millis(350))
                != Err(mpsc::RecvTimeoutError::Timeout)
        {
            break;
        }
    }
    Ok(())
}

/// Block on a background thread while the answer is on screen. `visible`
/// latches only once the renderer confirms it has presented the answer.
pub fn show_answer(
    obs: &Observation,
    anchor: Option<(u32, Shape)>,
    text: &str,
    cancel: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
) -> Result<()> {
    display(obs, anchor, text, cancel, visible, reading_time(text))
}

/// A question waits for its owner. The same focus, cancellation and
/// protected-window checks apply throughout the conversation.
pub fn show_question(
    obs: &Observation,
    anchor: Option<(u32, Shape)>,
    text: &str,
    cancel: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
) -> Result<()> {
    display(obs, anchor, text, cancel, visible, Duration::from_secs(600))
}

fn display(
    obs: &Observation,
    anchor: Option<(u32, Shape)>,
    text: &str,
    cancel: Arc<AtomicBool>,
    visible: Arc<AtomicBool>,
    lifetime: Duration,
) -> Result<()> {
    let cancelled = || cancel.load(Ordering::Acquire);
    if cancelled() {
        return Ok(());
    }
    let id = anchor.as_ref().map(|(id, _)| *id);
    let answer = Answer::new(obs, anchor, text)?;
    let position = (obs.window, obs.frame);
    let result = thread::scope(|scope| -> Result<()> {
        let (updated, updates) = mpsc::channel();
        let (_stop, stopped) = mpsc::channel();
        let cancel = &cancel;
        scope.spawn(move || {
            let _ = track(obs, id, cancel, updated, stopped);
        });
        let last = Cell::new(
            updates
                .recv_timeout(Duration::from_secs(3))
                .context("Cannot verify the answer window")?,
        );
        let check = || {
            ensure!(!cancelled(), "Answer cancelled");
            loop {
                match updates.try_recv() {
                    Ok(t) => last.set(t),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("Answer target changed"),
                }
            }
            ensure!(
                last.get().elapsed() < Duration::from_secs(2),
                "Answer target unavailable"
            );
            Ok(())
        };
        let (mut child, mut pipe) = present(&answer, Some(position), &check)?;
        visible.store(true, Ordering::Release);
        let deadline = Instant::now() + lifetime;
        while Instant::now() < deadline
            && check().is_ok()
            && skyhand_perception::front_frame().ok() == Some(position)
            && pipe.write_all(&[1]).is_ok()
        {
            thread::sleep(Duration::from_millis(60));
        }
        drop(pipe);
        let _ = child.kill();
        let _ = child.wait();
        Ok(())
    });
    if cancelled() { Ok(()) } else { result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Link, Request, Visual};
    use skyhand_core::{Element, WindowFrame};

    fn window() -> Observation {
        Observation {
            window: 7,
            app: "Browser".into(),
            title: "Private tab".into(),
            frame: Some(WindowFrame {
                x: 16,
                y: 30,
                w: 1240,
                h: 690,
                display: 1,
            }),
            width: 1280,
            height: 800,
            elements: vec![Element {
                id: 2,
                role: "Heading".into(),
                label: "Private label".into(),
                x: 120,
                y: 210,
                w: 360,
                h: 56,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn answer_wire_selects_bare_text_and_optional_mint_strokes() {
        for anchor in [None, Some((2, Shape::Circle))] {
            let answer = Answer::new(
                &window(),
                anchor.clone(),
                "The time in Washington is 1:44 AM.",
            )
            .unwrap();
            let line = serde_json::to_string(&answer).unwrap();
            assert!(!line.contains("Private") && !line.contains("Browser"));
            let Request::Answer(answer) = serde_json::from_str(&line).unwrap() else {
                panic!("answer must not launch a pointer or tutorial");
            };
            let scene = Visual::Answer(answer).layout(1280, 800, 1.).unwrap();
            assert!(scene.background.is_none());
            assert_eq!(scene.padding, 0);
            assert_eq!(scene.text, [255; 3]);
            assert_eq!(scene.accent, crate::MINT);
            assert_eq!(scene.strokes.is_empty(), anchor.is_none());
            assert_eq!(scene.pointer.is_some(), anchor.is_some());
            assert_eq!(scene.lines.join(" "), "The time in Washington is 1:44 AM.");
            assert!(scene.line_height > scene.font_size);
        }
    }

    #[test]
    fn changes_of_window_document_or_anchor_dismiss_the_answer() {
        let original = window();
        let matches = |current: &Observation| still_matches(&original, current, Some(2));
        assert!(matches(&original));
        for edit in [
            (|o: &mut Observation| o.window += 1) as fn(&mut Observation),
            |o| o.frame.as_mut().unwrap().x += 1,
            |o| o.frame.as_mut().unwrap().display += 1,
            |o| o.width += 1,
            |o| o.title.clear(),
            |o| o.secure = true,
            |o| o.elements[0].secure = true,
            |o| o.elements[0].label.clear(),
            |o| o.elements[0].x += 1,
            |o| o.elements[0].id += 1,
            |o| o.elements.clear(),
            |o| {
                o.elements.push(Element {
                    id: 3,
                    ..o.elements[0].clone()
                })
            },
            |o| {
                o.elements.push(Element {
                    id: 2,
                    ..Default::default()
                })
            },
        ] {
            let mut current = original.clone();
            edit(&mut current);
            assert!(!matches(&current));
        }
        let mut current = original.clone();
        current.elements.push(Element {
            id: 4,
            x: 50,
            y: 50,
            w: 180,
            h: 190,
            ..Default::default()
        });
        assert!(!still_matches(&original, &current, None));
        let mut current = original.clone();
        current.title.clear();
        assert!(!still_matches(&original, &current, None));
    }

    #[test]
    fn cancelled_and_invalid_replies_do_not_launch_a_renderer() {
        let visible = Arc::new(AtomicBool::new(false));
        let run = |cancel, text| {
            show_answer(
                &window(),
                None,
                text,
                Arc::new(AtomicBool::new(cancel)),
                visible.clone(),
            )
        };
        run(true, "Short answer").unwrap();
        assert!(run(false, "Please enter your password").is_err());
        assert!(!visible.load(Ordering::Acquire));
        assert_eq!(reading_time("Yes"), Duration::from_secs(12));
        assert_eq!(reading_time(&"word ".repeat(100)), Duration::from_secs(30));
    }

    #[test]
    fn missing_owner_or_stalled_verification_expires_the_answer() {
        let (tx, updates) = mpsc::channel();
        let mut link = Link {
            tutorial: None,
            updates,
            last: Instant::now() - Duration::from_secs(3),
        };
        assert!(!link.alive());
        tx.send(()).unwrap();
        assert!(link.alive());
        drop(tx);
        assert!(!link.alive());
    }
}
