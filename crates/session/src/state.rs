//! The state of the whole session in one place. Every task runs under a number.
//! Stop and corrections retire that number, so late work is refused instead of
//! being applied to a screen that has moved on.
//!
//! | State | Recovers through |
//! | --- | --- |
//! | Idle, Listening | Ready for the next task. |
//! | Observing, Thinking, Acting | The running task, or Stop. |
//! | Speaking | The end of the reply, or Stop. |
//! | Waiting for approval | An answer in the inbox, or another task. |
//! | Waiting for the mouse | Idle mouse and a fresh check of the original target. |
//! | Interrupted | A new run of the corrected task. |
//! | Paused | Explicit Continue, or another task. |
//! | Stopped, Error | Only a new task. |
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Listening,
    Observing,
    Thinking,
    Acting,
    Speaking,
    WaitingForApproval,
    WaitingForMouse,
    Interrupted,
    Paused,
    Stopped,
    Error,
}
impl Phase {
    /// A short status for the floating bar.
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Ready",
            Self::Listening => "Listening",
            Self::Observing => "Looking at the screen",
            Self::Thinking => "Thinking",
            Self::Acting => "Acting",
            Self::Speaking => "Speaking",
            Self::WaitingForApproval => "Waiting for approval",
            Self::WaitingForMouse => "Waiting for the mouse",
            Self::Interrupted => "Interrupted",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
            Self::Error => "Something went wrong",
        }
    }
    /// A task is using the screen or a model.
    pub fn working(self) -> bool {
        matches!(
            self,
            Self::Observing | Self::Thinking | Self::Acting | Self::WaitingForMouse
        )
    }
}

/// What a running task reports. Stop and corrections come from the user
/// instead, through `Controller::stop` and `Controller::interrupt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Observe,
    Think,
    Act,
    Speak,
    AskApproval,
    WaitForMouse,
    Pause,
    Finish,
    Fail,
}

/// Where an event leads, or None if it makes no sense in this state.
fn next(phase: Phase, event: Event) -> Option<Phase> {
    use Phase::*;
    match (phase, event) {
        (Observing | Thinking | Acting | WaitingForMouse, Event::Observe) => Some(Observing),
        (Observing | Thinking | Acting | WaitingForMouse, Event::Think) => Some(Thinking),
        // Input always follows a decision, never directly a new screen.
        (Thinking, Event::Act) => Some(Acting),
        (Thinking, Event::AskApproval) => Some(WaitingForApproval),
        (Observing | Thinking | Acting, Event::WaitForMouse) => Some(WaitingForMouse),
        (Observing | Thinking | Acting | WaitingForMouse, Event::Pause) => Some(Paused),
        (Idle | Listening | Thinking, Event::Speak) => Some(Speaking),
        (Observing | Thinking | Acting | Speaking, Event::Finish) => Some(Idle),
        (Observing | Thinking | Acting | WaitingForMouse | Speaking, Event::Fail) => Some(Error),
        _ => None,
    }
}

/// These run beside the task, so each has its own flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Activity {
    pub microphone: bool,
    pub capture: bool,
    pub playback: bool,
}

#[derive(Default)]
struct Machine {
    phase: Phase,
    activity: Activity,
    run: u64,
    /// Shown instead of `phase` while a task waits for the user. The task keeps
    /// its own state underneath, to go on from there.
    hold: Option<Phase>,
}
impl Machine {
    /// With the microphone on, an idle session is listening.
    fn enter(&mut self, phase: Phase) {
        self.phase = match phase {
            Phase::Idle | Phase::Listening if self.activity.microphone => Phase::Listening,
            Phase::Idle | Phase::Listening => Phase::Idle,
            other => other,
        };
    }
}

/// Shared by the task, the socket and the watchdog. No caller holds it while
/// waiting for a model, the screen or the user.
#[derive(Clone, Default)]
pub struct Controller(Arc<Mutex<Machine>>);

impl Controller {
    fn machine(&self) -> MutexGuard<'_, Machine> {
        // The fields are plain values, so a panic elsewhere cannot leave them
        // half written. Stop must keep working after one.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn phase(&self) -> Phase {
        let m = self.machine();
        m.hold.filter(|_| m.phase.working()).unwrap_or(m.phase)
    }
    /// The user started to talk over a task, or asked it to wait.
    pub fn hold(&self, paused: bool) {
        self.machine().hold = Some(if paused {
            Phase::Paused
        } else {
            Phase::Interrupted
        });
    }
    pub fn release(&self) {
        self.machine().hold = None;
    }
    pub fn activity(&self) -> Activity {
        self.machine().activity
    }
    /// Start a task. Any earlier one can no longer report or act.
    pub fn begin(&self) -> u64 {
        let mut m = self.machine();
        m.run += 1;
        m.activity.capture = false;
        m.enter(Phase::Thinking);
        m.run
    }
    /// Report from the task that `begin` numbered.
    pub fn apply(&self, run: u64, event: Event) -> Result<Phase> {
        let mut m = self.machine();
        if m.run != run {
            bail!("This work was cancelled")
        }
        let Some(phase) = next(m.phase, event) else {
            bail!("Cannot {event:?} while {}", m.phase.label().to_lowercase())
        };
        m.enter(phase);
        m.activity.capture = phase == Phase::Observing;
        m.activity.playback = phase == Phase::Speaking;
        Ok(m.phase)
    }
    fn cancel(&self, phase: Phase) {
        let mut m = self.machine();
        // Retire a task that is between two reports too.
        m.run += 1;
        m.activity.capture = false;
        m.activity.playback = false;
        if !matches!(m.phase, Phase::Idle | Phase::Listening) {
            m.enter(phase);
        }
    }
    /// The user cancelled everything.
    pub fn stop(&self) {
        self.cancel(Phase::Stopped)
    }
    /// The task itself noticed that it was stopped, unless it was already replaced.
    pub fn end(&self, run: u64) {
        if self.machine().run == run {
            self.stop()
        }
    }
    /// The user corrected the task. It starts over from a new observation.
    pub fn interrupt(&self) {
        self.cancel(Phase::Interrupted)
    }
    pub fn microphone(&self, on: bool) {
        let mut m = self.machine();
        m.activity.microphone = on;
        let phase = m.phase;
        m.enter(phase);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phase::*;

    const PHASES: [Phase; 12] = [
        Idle,
        Listening,
        Observing,
        Thinking,
        Acting,
        Speaking,
        WaitingForApproval,
        WaitingForMouse,
        Interrupted,
        Paused,
        Stopped,
        Error,
    ];
    const EVENTS: [Event; 9] = [
        Event::Observe,
        Event::Think,
        Event::Act,
        Event::Speak,
        Event::AskApproval,
        Event::WaitForMouse,
        Event::Pause,
        Event::Finish,
        Event::Fail,
    ];

    fn at(phase: Phase) -> (Controller, u64) {
        let c = Controller::default();
        let run = c.begin();
        c.machine().activity.microphone = phase == Listening;
        c.machine().phase = phase;
        (c, run)
    }

    #[test]
    fn every_state_and_event() {
        for phase in PHASES {
            for event in EVENTS {
                let expected = match event {
                    Event::Observe if phase.working() => Some(Observing),
                    Event::Think if phase.working() => Some(Thinking),
                    Event::Act if phase == Thinking => Some(Acting),
                    Event::AskApproval if phase == Thinking => Some(WaitingForApproval),
                    Event::WaitForMouse if matches!(phase, Observing | Thinking | Acting) => {
                        Some(WaitingForMouse)
                    }
                    Event::Pause if phase.working() => Some(Paused),
                    Event::Speak if matches!(phase, Idle | Listening | Thinking) => Some(Speaking),
                    Event::Finish if matches!(phase, Observing | Thinking | Acting | Speaking) => {
                        Some(Idle)
                    }
                    Event::Fail if phase.working() || phase == Speaking => Some(Error),
                    _ => None,
                };
                let (c, run) = at(phase);
                assert_eq!(
                    c.apply(run, event).ok(),
                    expected,
                    "{phase:?} and {event:?}"
                );
                // A refused event changes nothing.
                assert_eq!(c.phase(), expected.unwrap_or(phase));
            }
        }
    }

    #[test]
    fn stop_wins_from_every_state_and_only_a_new_task_recovers() {
        for phase in PHASES {
            let (c, run) = at(phase);
            c.stop();
            let resting = matches!(phase, Idle | Listening);
            assert_eq!(c.phase(), if resting { phase } else { Stopped });
            let stopped = c.phase();
            for event in EVENTS {
                assert!(c.apply(run, event).is_err(), "{phase:?} and {event:?}");
            }
            assert_eq!(c.phase(), stopped);
            let next = c.begin();
            assert_eq!(c.phase(), Thinking);
            assert!(c.apply(run, Event::Act).is_err() && c.apply(next, Event::Act).is_ok());
        }
    }

    #[test]
    fn a_correction_retires_the_old_run_but_not_the_task() {
        let (c, old) = at(Acting);
        c.interrupt();
        assert_eq!(c.phase(), Interrupted);
        // The interrupted run ends, and must not turn this into a failure.
        assert!(c.apply(old, Event::Fail).is_err());
        assert_eq!(c.phase(), Interrupted);
        let new = c.begin();
        assert_eq!(c.apply(new, Event::Observe).unwrap(), Observing);
    }

    #[test]
    fn a_hold_covers_the_task_without_changing_it() {
        let (c, run) = at(Thinking);
        c.hold(false);
        assert_eq!(c.phase(), Interrupted);
        // A model may answer while the user talks. Its reply is still valid.
        c.apply(run, Event::Observe).unwrap();
        c.hold(true);
        assert_eq!(c.phase(), Paused);
        c.release();
        assert_eq!(c.phase(), Observing);
        // Nothing to hold back, so the microphone's state shows.
        c.apply(run, Event::Finish).unwrap();
        c.microphone(true);
        c.hold(false);
        assert_eq!(c.phase(), Listening);
        // Stop is never hidden behind a pause.
        let (c, _) = at(Acting);
        c.hold(true);
        c.stop();
        assert_eq!(c.phase(), Stopped);
    }

    #[test]
    fn microphone_capture_and_playback_are_independent() {
        let c = Controller::default();
        c.microphone(true);
        assert_eq!(c.phase(), Listening);
        let run = c.begin();
        c.apply(run, Event::Observe).unwrap();
        assert_eq!(
            c.activity(),
            Activity {
                microphone: true,
                capture: true,
                playback: false
            }
        );
        // Turning the microphone off leaves the task alone.
        c.microphone(false);
        assert_eq!(c.phase(), Observing);
        c.microphone(true);
        assert_eq!(c.apply(run, Event::Finish).unwrap(), Listening);
        c.apply(run, Event::Speak).unwrap();
        let activity = c.activity();
        assert!(activity.microphone && activity.playback && !activity.capture);
        c.stop();
        assert!(c.activity().microphone && !c.activity().playback);
        c.microphone(false);
        assert_eq!(c.phase(), Stopped);
    }

    #[test]
    fn stop_works_after_a_panic_elsewhere() {
        let (c, _) = at(Acting);
        let other = c.clone();
        let _ = std::thread::spawn(move || {
            let _held = other.0.lock().unwrap();
            panic!("expected by this test")
        })
        .join();
        c.stop();
        assert_eq!(c.phase(), Stopped);
    }
}
