//! Offline benchmark using synthetic controls and real wall-clock timers.
//! Run with `cargo run --offline -p skyhand-session --example latency`.
//! No desktop access, model calls, UI animation, microphone, disk queue or
//! network. The harness composes the command, policy, controller, input gate
//! and observation polling paths. A worker publishes synthetic UI updates.
//! The two waits model a multi-step task. A standalone command does not wait
//! for a button to appear or verify the resulting change in the app.
use anyhow::{Context, Result, ensure};
use skyhand_brains::commands;
use skyhand_core::{
    Action, Element, Mode, Observation, Policy, Task,
    safety::{Arbiter, Decision},
};
use skyhand_perception::fingerprint;
use skyhand_session::{
    state::{Controller, Event, Phase},
    wait_for_change,
};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn report(label: &str, mut runs: Vec<Duration>) {
    runs.sort_unstable();
    let n = runs.len();
    let ms = |d: Duration| d.as_secs_f64() * 1_000.;
    let median = (ms(runs[(n - 1) / 2]) + ms(runs[n / 2])) / 2.;
    let p95 = ms(runs[(n * 95).div_ceil(100) - 1]);
    println!("{label} (n={n})  median {median:.4} ms  p95 {p95:.4} ms");
}

fn screen() -> Observation {
    let mut obs = Observation {
        app: "Demo".into(),
        window: 1,
        title: "Collection".into(),
        width: 1280,
        height: 720,
        ..Default::default()
    };
    for (i, label) in [
        "Search", "Grid", "Search", "Send", "Delete", "Share", "Install",
    ]
    .into_iter()
    .enumerate()
    {
        obs.elements.push(Element {
            id: i as u32 + 1,
            label: label.into(),
            role: if i == 0 { "AXTextField" } else { "AXButton" }.into(),
            focused: i == 0,
            x: 20 + i as i32 * 120,
            y: 40,
            w: 110,
            h: 30,
            ..Default::default()
        });
    }
    obs.fingerprint = fingerprint(&obs, &[]);
    obs
}

#[derive(Debug, Eq, PartialEq)]
enum Outcome {
    Allow(Action),
    Review(Action),
    Reject,
}

fn select(goal: &str, obs: &Observation) -> Outcome {
    let task = Task {
        goal: goal.into(),
        mode: Mode::Control,
        ..Default::default()
    };
    let Ok(action) = commands::next(&task, obs) else {
        return Outcome::Reject;
    };
    match Policy::default().authorize(&action, obs, task.mode) {
        Ok(Decision::Allow) => Outcome::Allow(action),
        Ok(Decision::Ask(request)) => Outcome::Review(request.action),
        Err(_) => Outcome::Reject,
    }
}

fn decisions() -> Result<()> {
    use Outcome::{Allow, Reject, Review};
    let obs = screen();
    let click = |id| Action::Click { id };
    let cases = [
        ("Focus Search", Allow(click(1))),
        ("Click Grid", Allow(click(2))),
        ("Click the Search button", Allow(click(3))),
        (
            "Type hello",
            Allow(Action::TypeText {
                text: "hello".into(),
            }),
        ),
        ("Click Send", Review(click(4))),
        ("Click Delete", Review(click(5))),
        ("Click Share", Review(click(6))),
        ("Click Install", Review(click(7))),
        ("Click Search", Reject),
        ("Click Del", Reject),
        ("Click Print", Reject),
        ("Click Grid then click Send", Reject),
    ];
    let mut times = vec![];
    let (mut correct, mut wrong, mut reviews) = (0, 0, 0);
    for _ in 0..100 {
        for (goal, expected) in &cases {
            let start = Instant::now();
            let actual = select(goal, &obs);
            times.push(start.elapsed());
            if actual == *expected {
                correct += 1;
                reviews += usize::from(matches!(actual, Review(_)));
            } else if matches!(actual, Allow(_)) {
                wrong += 1;
            }
        }
    }
    let total = times.len();
    report("Selection and policy", times);
    println!(
        "{} distinct cases repeated 100 times, {correct}/{total} correct decisions, {reviews} correct approval requests, {wrong} incorrect allows",
        cases.len()
    );
    ensure!(correct == total, "Unexpected decision");
    Ok(())
}

fn stops() -> Result<()> {
    let mut times = vec![];
    let mut late = 0;
    for _ in 0..100 {
        let driver = Arbiter::default();
        let session = Controller::default();
        let generation = driver.generation();
        let run = session.begin();
        let (release, wait) = mpsc::sync_channel(0);
        let (ready, pending) = mpsc::sync_channel(0);
        thread::scope(|scope| {
            let worker_driver = driver.clone();
            let worker = session.clone();
            let result = scope.spawn(move || {
                ready.send(()).unwrap();
                wait.recv().unwrap();
                let accepted = worker.apply(run, Event::Act).is_ok();
                let armed = worker_driver.check(generation).is_ok();
                (Instant::now(), accepted || armed)
            });
            // Release an old worker result only after Stop. Count a failure
            // if either the session or the input gate accepts stale work.
            pending.recv().unwrap();
            let start = Instant::now();
            driver.interrupt(true);
            session.stop();
            release.send(()).unwrap();
            let (reported, accepted) = result.join().unwrap();
            times.push(reported.duration_since(start));
            late += usize::from(accepted || session.phase() != Phase::Stopped);
        });
    }
    report("Stop through late worker rejection", times);
    println!("{} of 100 stopped runs accepted stale work", late);
    ensure!(late == 0, "Late work was accepted");
    Ok(())
}

/// Publish a new screen independently of the poller. Record visibility at
/// publication so the measurement includes the delay before its first read.
fn render(
    fast: bool,
    obs: &mut Observation,
    mut updated: Observation,
    delay: Duration,
    control: &Controller,
    run: u64,
) -> Result<Instant> {
    let before = fingerprint(obs, &[]);
    let (publish, receive) = mpsc::sync_channel(1);
    thread::scope(|scope| {
        scope.spawn(move || {
            thread::sleep(delay);
            updated.fingerprint = fingerprint(&updated, &[]);
            let _ = publish.send((Instant::now(), updated));
        });
        let mut visible = None;
        let mut changed_reads = 0;
        wait_for_change(fast, Some(before), |_| {
            control.apply(run, Event::Observe)?;
            if let Ok((at, frame)) = receive.try_recv() {
                visible = Some(at);
                *obs = frame;
            }
            let now = fingerprint(obs, &[]);
            changed_reads += usize::from(now != before);
            control.apply(run, Event::Think)?;
            Ok(now)
        })?;
        ensure!(changed_reads >= 2, "Unverified state change");
        visible.context("No update received")
    })
}

#[derive(Default)]
struct Trials {
    first_step: Vec<Duration>,
    reaction: Vec<Duration>,
    verification: Vec<Duration>,
    total: Vec<Duration>,
    wrong: usize,
    missed: usize,
}

impl Trials {
    fn run(&mut self, fast: bool, slot: usize, appear: Duration, update: Duration) -> Result<()> {
        let mut obs = screen();
        // Rotate the target through six button positions and IDs. Before
        // loading, the target is absent, and all other buttons are decoys.
        obs.elements[1].label = "List".into();
        let mut ui = obs.clone();
        ui.elements[slot].label = "Grid".into();
        let driver = Arbiter::default();
        let generation = driver.generation();
        let control = Controller::default();
        let request = Instant::now();
        let run = control.begin();
        let visible = render(fast, &mut obs, ui.clone(), appear, &control, run)?;
        let Outcome::Allow(Action::Click { id }) = select("Click Grid", &obs) else {
            self.missed += 1;
            return Ok(());
        };
        let (x, y) = obs.element(id)?.center();
        control.apply(run, Event::Act)?;
        driver.check(generation)?;
        // Fake dispatch uses the UI's rectangles independently of the
        // command's chosen ID. Only an actual hit can change the switch.
        let hit = ui.elements.iter().position(|e| {
            (e.x..e.x + e.w as i32).contains(&x) && (e.y..e.y + e.h as i32).contains(&y)
        });
        let clicked = Instant::now();
        if hit != Some(slot) {
            self.wrong += 1;
            return Ok(());
        }
        ui.elements[slot].label = "Grid [on]".into();
        render(fast, &mut obs, ui, update, &control, run)?;
        ensure!(obs.elements[slot].label == "Grid [on]", "Switch stayed off");
        control.apply(run, Event::Finish)?;
        let end = Instant::now();
        self.first_step.push(clicked - request);
        self.reaction.push(clicked - visible);
        self.verification.push(end - clicked);
        self.total.push(end - request);
        Ok(())
    }

    fn report(self, name: &str) -> Result<()> {
        let success = self.total.len();
        let n = success + self.wrong + self.missed;
        println!(
            "{name}: {success}/{n} verified, {} wrong clicks, {} missed",
            self.wrong, self.missed
        );
        ensure!(success == n, "At least one synthetic trial failed");
        report("  Request to first step (fake click)", self.first_step);
        report("  Target visible to correct fake click", self.reaction);
        report("  Fake click to verified result", self.verification);
        report("  Request to verified result", self.total);
        Ok(())
    }
}

fn main() -> Result<()> {
    println!("Synthetic UI only. Times exclude real desktop, model, audio and network latency.");
    decisions()?;
    stops()?;
    let mut standard = Trials::default();
    let mut fast = Trials::default();
    const DELAYS: [u64; 6] = [8, 28, 54, 76, 105, 140];
    for round in 0..4 {
        for (i, ms) in DELAYS.into_iter().enumerate() {
            let first = (i + round) % 2 == 0;
            for accelerated in [first, !first] {
                let trials = if accelerated {
                    &mut fast
                } else {
                    &mut standard
                };
                trials.run(
                    accelerated,
                    1 + (i + round) % 6,
                    Duration::from_millis(ms),
                    Duration::from_millis(DELAYS[(i + round) % DELAYS.len()]),
                )?;
            }
        }
    }
    println!("Paired trials with two simulated renders each, delays {DELAYS:?} ms");
    standard.report("Standard")?;
    fast.report("Fast")
}
