//! The socket owns queue mutations. Only the worker executes model steps.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    COMMANDS, Mode, Region, Task, VERSION,
    safety::Arbiter,
    store::{Record, Settings, Store, home, home_path},
};
use skyhand_session::{
    local_launch, lock,
    state::{Activity, Controller, Event, Phase},
};
#[cfg(windows)]
use std::net::{TcpListener as Listener, TcpStream as Stream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
mod files;
pub mod login;
/// How long a task waits for “Continue”.
const PATIENCE: Duration = Duration::from_secs(600);
pub const PDF_RULE: &str = "Move PDFs from Downloads to ~/Documents/PDFs";
/// Independent of release tags and Cargo's package version. Bump when either
/// endpoint would interpret a command differently. Unversioned agents are 0.
const IPC_PROTOCOL: u16 = 4;
/// The task and the exact version the user was looking at when they started
/// speaking or composing a follow-up. Never infer it from the newest row.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    pub id: i64,
    pub updated: i64,
}
impl From<&Record> for Target {
    fn from(r: &Record) -> Self {
        Self {
            id: r.id,
            updated: r.updated,
        }
    }
}
impl Target {
    fn current(self, db: &Store) -> Result<Record> {
        let record = db.get(self.id)?;
        ensure!(
            record.updated == self.updated,
            "This task changed. Review it before trying again."
        );
        Ok(record)
    }
}

/// Only the current conversation or an explicit selection in Activity can
/// resume a completed request. The client binds replies before transcription.
pub fn can_follow(record: &Record) -> bool {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    let recent = now.saturating_sub(PATIENCE);
    let valid = now.saturating_sub(Duration::from_secs(86400));
    !record.task.unattended
        && record.task.query.is_none()
        && record.task.brain != COMMANDS
        && record.task.active != COMMANDS
        && record.task.active != "Named rule"
        && !(record.task.mode == Mode::Control
            && record.task.goal.trim().eq_ignore_ascii_case(PDF_RULE))
        && (record.state == "running"
            || record.state == "question"
                && record.task.question.is_some()
                && record.updated > valid.as_millis() as i64
            || matches!(record.state.as_str(), "paused" | "approval" | "done")
                && record.updated > recent.as_millis() as i64)
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Request {
    Ping,
    /// End the agent so that a newer version can replace it. Refused mid-task.
    Quit,
    /// The app sees a macOS grant the agent may not have picked up yet.
    /// This is never a portable quit or an instruction to cancel work.
    RestartForPermissions {
        granted: [bool; 2],
        version: String,
    },
    Status,
    /// Interactive task from the bar. Mouse-only interruptions may resume after idle.
    Start {
        goal: String,
        mode: Mode,
        commands: bool,
        spoken: bool,
        speech_ms: u64,
        fallback: Option<Mode>,
        region: Option<Region>,
        #[serde(default)]
        resume_window: Option<u64>,
    },
    Submit {
        goal: String,
        mode: Mode,
        #[serde(default)]
        commands: bool,
        #[serde(default)]
        spoken: bool,
        #[serde(default)]
        speech_ms: u64,
        #[serde(default)]
        focus_ms: u64,
        /// Let a model take over in this mode if built-in commands cannot.
        #[serde(default)]
        fallback: Option<Mode>,
    },
    Review {
        id: i64,
        approve: bool,
        updated: i64,
    },
    Stop,
    /// End interactive work without cancelling scheduled tasks.
    Exit,
    /// Stop, and refuse new work until `Unlock`.
    Halt,
    /// The user turned control back on after an emergency stop.
    Unlock,
    /// Hold a model task while its follow-up is being edited.
    Compose(Target),
    /// Change exactly the task the user addressed.
    Interrupt {
        target: Target,
        text: String,
    },
    /// Ask about a plan without changing or resuming it.
    Question {
        target: Target,
        text: String,
    },
    /// Attach the user's current frame or narrow the one already on this task.
    Framed {
        target: Target,
        text: String,
        region: Region,
        side: bool,
    },
    /// Withdraw a single local command. A complete replacement, if present,
    /// becomes a fresh local task with no inherited approvals.
    Replace {
        target: Target,
        command: Option<(String, Mode)>,
        speech_ms: u64,
    },
    /// The user started to talk. Send no input until the words are known.
    Hold,
    /// The words were not about the task. Undo `Hold`.
    Release,
    /// Keep the task, and wait for the user to say more.
    Pause,
    /// Go on after a pause.
    Resume(Target),
    /// Continue the running task in another mode.
    Switch(Mode),
    /// Whether the app has the microphone on.
    Listening(bool),
    Schedule(String, String),
    Remove(i64),
}
impl Request {
    /// An old background agent must still be discoverable, stoppable and
    /// replaceable. Everything else requires matching command semantics.
    fn portable(&self) -> bool {
        matches!(
            self,
            Self::Ping | Self::Status | Self::Quit | Self::Stop | Self::Halt
        )
    }
    pub fn encode(&self, key: &str) -> Result<String> {
        // The former protocol expected a bare enum after the key. A tuple
        // cannot be mistaken for any such command, even across a restart race.
        Ok(if self.portable() {
            serde_json::to_string(&(key, self))?
        } else {
            serde_json::to_string(&(key, (IPC_PROTOCOL, self)))?
        })
    }
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Message {
    Versioned(u16, Request),
    Bare(Request),
}
impl Message {
    fn checked(self) -> Result<Request> {
        match self {
            Self::Versioned(IPC_PROTOCOL, req) => Ok(req),
            Self::Bare(req) if req.portable() => Ok(req),
            _ => bail!(
                "Skyhand and its background agent use different protocols. Reopen the updated app."
            ),
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub protocol: u16,
    /// Assigned to this submission, even if another task arrived meanwhile.
    #[serde(default)]
    pub submitted: Option<i64>,
    pub jobs: Vec<Record>,
    pub schedules: Vec<(i64, String, String)>,
    pub error: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default)]
    pub activity: Activity,
    /// An emergency stop is on.
    #[serde(default)]
    pub locked: bool,
    /// Accessibility and Input Monitoring as seen by this agent. Absent
    /// on older agents and platforms without separate macOS privacy grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_access: Option<[bool; 2]>,
}

fn control_access() -> Option<[bool; 2]> {
    #[cfg(all(target_os = "macos", not(test)))]
    {
        Some([
            skyhand_perception::accessibility_permission(),
            skyhand_actuation::monitoring_permission(),
        ])
    }
    #[cfg(all(target_os = "macos", test))]
    {
        // Unit tests never probe the workstation's privacy settings.
        Some([false, false])
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}
impl Status {
    pub fn outdated(&self) -> bool {
        self.protocol != IPC_PROTOCOL || self.version != VERSION
    }
    /// Distinguish an incompatible agent from one that may safely be
    /// replaced. Never route new jobs to an old agent while waiting for it.
    fn needs_restart(&self) -> Result<bool> {
        if !self.outdated() {
            return Ok(false);
        }
        ensure!(
            self.protocol <= IPC_PROTOCOL,
            "A newer Skyhand agent is running. Open the updated app."
        );
        ensure!(
            !self.jobs.iter().any(|job| job.state == "running"),
            "The previous Skyhand agent is working. Wait for it to finish or use Stop all."
        );
        Ok(true)
    }
}
#[cfg(unix)]
fn connect() -> Result<(Stream, String)> {
    Ok((Stream::connect(home()?.join("agent.sock"))?, String::new()))
}
#[cfg(windows)]
fn connect() -> Result<(Stream, String)> {
    let (port, key): (u16, String) =
        serde_json::from_slice(&fs::read(home()?.join("agent.endpoint"))?)?;
    Ok((Stream::connect(("127.0.0.1", port))?, key))
}
pub fn request(req: Request) -> Result<Status> {
    let (mut stream, key) = connect()?;
    stream.set_read_timeout(Some(Duration::from_secs(6)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    writeln!(stream, "{}", req.encode(&key)?)?;
    let reply: Status = serde_json::from_reader(stream.take(16 * 1024 * 1024))?;
    if let Some(e) = reply.error {
        bail!("{e}")
    }
    Ok(reply)
}

/// Installer probe. Never starts a worker, stops a task, or creates a profile.
/// A leftover socket or endpoint alone is not evidence of a running agent.
pub fn quit_if_idle() -> Result<()> {
    stop_idle_agent(Request::Quit)
}

/// Only the calling app can check the app process's own permissions. The
/// agent checks its own grants and workload before exiting. Normal status
/// polling will start a fresh agent from the same app bundle.
pub fn restart_for_permissions() -> Result<()> {
    let granted = control_access().context("Permission refresh is available on macOS only")?;
    stop_idle_agent(Request::RestartForPermissions {
        granted,
        version: VERSION.into(),
    })
}

fn stop_idle_agent(command: Request) -> Result<()> {
    let path = home_path()?.join("agent.lock");
    if !path.try_exists()? {
        return Ok(());
    }
    let lock = OpenOptions::new()
        .write(true)
        .open(home()?.join("agent.lock"))?;
    let stopped = || match fs2::FileExt::try_lock_exclusive(&lock) {
        Ok(()) => Ok(true),
        Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
            Ok(false)
        }
        Err(error) => Err(error),
    };
    if stopped()? {
        return Ok(());
    }
    let installer = matches!(command, Request::Quit);
    let reply = request(command);
    if stopped()? {
        return Ok(());
    }
    let status = if installer {
        reply.context("Close the previous Skyhand agent before updating")?
    } else {
        reply?
    };
    ensure!(
        !status.jobs.iter().any(|job| job.state == "running"),
        "Wait for Skyhand to finish the current task"
    );
    // A successful quit is the last response on the old socket. A UI poll
    // or login agent can already have started its replacement and taken the
    // lock. Never send a second quit to that new process.
    for attempt in 0..40 {
        thread::sleep(Duration::from_millis(50));
        if stopped()? {
            return Ok(());
        }
        if !installer
            && matches!(attempt, 2 | 39)
            && request(Request::Ping).is_ok_and(|r| !r.outdated())
        {
            return Ok(());
        }
    }
    bail!("Skyhand agent is still running")
}

/// The regular macOS bar is the lifetime owner of interactive control. Only
/// users who have configured autonomous work need a separate process.
pub fn start_for_app() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        ensure!(!APP_QUITTING.load(Ordering::Acquire), "Skyhand is closing");
        let db = Store::open()?;
        if !db.settings()?.login && db.schedules()?.is_empty() {
            return start_agent(true);
        }
    }
    start()
}

#[cfg(target_os = "macos")]
static APP_AGENT: Mutex<Option<Control>> = Mutex::new(None);
#[cfg(target_os = "macos")]
static APP_QUITTING: AtomicBool = AtomicBool::new(false);

/// Called once when the application quits, never when its bar loses focus.
/// Never signal an independent agent or launch a replacement on the way out.
pub fn stop_for_app() {
    #[cfg(target_os = "macos")]
    {
        APP_QUITTING.store(true, Ordering::Release);
        let Some(ctl) = APP_AGENT.lock().unwrap().clone() else {
            return;
        };
        ctl.shutdown();
        // Give the session time to reap local model children. A stalled
        // peer or a busy database must not keep the application open.
        for _ in 0..40 {
            if APP_AGENT.lock().unwrap().is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

pub fn start() -> Result<()> {
    start_agent(false)
}

fn start_agent(foreground: bool) -> Result<()> {
    if let Ok(status) = request(Request::Ping) {
        if !status.needs_restart()? {
            return Ok(());
        }
        quit_if_idle()?;
    }
    if foreground {
        thread::Builder::new()
            .name("Skyhand interactive agent".into())
            .spawn(|| {
                let _ = serve_agent(true);
            })?;
    } else {
        spawn_agent()?;
    }
    // A concurrent launcher may have won the profile lock. Use the
    // compatible owner in either case, without unlinking its socket.
    for _ in 0..60 {
        thread::sleep(Duration::from_millis(60));
        if request(Request::Ping).is_ok_and(|s| !s.outdated()) {
            return Ok(());
        }
    }
    bail!("Skyhand agent failed to start")
}

fn spawn_agent() -> Result<()> {
    let exe = std::env::current_exe()?;
    let daemon = exe.with_file_name(format!("skyhand-daemon{}", std::env::consts::EXE_SUFFIX));
    let binary = if exe.file_stem().is_some_and(|n| n == "skyhand") {
        daemon
    } else {
        exe
    };
    let mut child = Command::new(binary)
        .arg("__daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
#[derive(Clone, Default)]
struct Control {
    foreground: bool,
    closing: Arc<AtomicBool>,
    active: Arc<Mutex<Option<Active>>>,
    ui: Arc<Mutex<Option<Instant>>>,
    session: Controller,
    wake: Arc<(Mutex<bool>, Condvar)>,
    /// Lock `active` first when both are needed.
    hold: Arc<Mutex<Hold>>,
}
/// Why nothing may act at the moment, and since when.
#[derive(Clone, Copy, Default)]
enum Hold {
    #[default]
    No,
    Speaking(Instant),
    Paused(Instant),
}
impl Control {
    fn closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }
    fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        let mut active = self.active.lock().unwrap();
        if let Some(task) = active.as_mut() {
            task.change = None;
            task.retired = true;
            task.driver.interrupt(true);
        }
        self.session.microphone(false);
        self.session.stop();
        self.set_hold(&active, Hold::No);
    }
    fn held(&self) -> Hold {
        *self.hold.lock().unwrap()
    }
    /// Apply a hold to the running task, if there is one. Later tasks wait in
    /// the queue.
    fn set_hold(&self, active: &Option<Active>, hold: Hold) {
        *self.hold.lock().unwrap() = hold;
        if let Some(task) = active {
            task.driver.hold(!matches!(hold, Hold::No));
        }
        match hold {
            Hold::No => {
                self.session.release();
                self.wake();
            }
            Hold::Speaking(_) => self.session.hold(false),
            Hold::Paused(_) => self.session.hold(true),
        }
    }
    /// Nobody is left to end this hold, or has for a long time.
    fn abandoned(&self) -> bool {
        match self.held() {
            Hold::No => false,
            Hold::Speaking(since) => {
                // The app repeats the hold for each phrase, and none is longer
                // than half a minute.
                let limit = if ui_running(self) { 60 } else { 3 };
                since.elapsed() > Duration::from_secs(limit)
            }
            Hold::Paused(since) => since.elapsed() > PATIENCE,
        }
    }
    /// Start new work now instead of at the next check of the queue.
    fn wake(&self) {
        *self.wake.0.lock().unwrap() = true;
        self.wake.1.notify_one();
    }
    fn wait(&self, limit: Duration) {
        let ready = self.wake.0.lock().unwrap();
        let (mut ready, _) = self
            .wake
            .1
            .wait_timeout_while(ready, limit, |ready| !*ready)
            .unwrap();
        *ready = false;
    }
}
struct Active {
    id: i64,
    driver: Arbiter,
    /// The driver's generation when the task was put on hold.
    held: u64,
    change: Option<Change>,
    /// This cancellation has already been handled by the socket thread.
    retired: bool,
}
/// What the user changed while the task was running. It restarts with it.
enum Change {
    Mode(Mode),
    /// Nothing, but the user used the computer. Look at it again.
    Nothing,
}
impl Change {
    fn apply(self, task: &mut Task) {
        task.presentation = None;
        match self {
            Change::Mode(mode) => {
                task.mode = mode;
                task.fallback = task.fallback.map(|_| mode);
            }
            Change::Nothing => {
                if let Some(launch) = local_launch(task, None) {
                    *task = launch;
                }
                return;
            }
        }
        task.held = None;
    }
}
impl Active {
    fn change(&mut self, change: Change, session: &Controller) {
        self.change = Some(change);
        self.driver.interrupt(true);
        session.interrupt();
    }
}
fn ui_running(ctl: &Control) -> bool {
    ctl.ui
        .lock()
        .unwrap()
        .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
}
fn stop(db: &Store, ctl: &Control, active: &mut Option<Active>) -> Result<()> {
    cancel(db, ctl, active, true)
}
fn cancel(db: &Store, ctl: &Control, active: &mut Option<Active>, all: bool) -> Result<()> {
    let keep = !all
        && active
            .as_ref()
            .is_some_and(|a| db.get(a.id).is_ok_and(|r| r.task.unattended));
    if !keep && let Some(task) = active {
        task.change = None;
        task.driver.interrupt(true);
    }
    if !keep {
        ctl.session.stop();
    }
    ctl.set_hold(active, Hold::No);
    db.conn.execute("UPDATE tasks SET state='stopped' WHERE state IN ('queued','paused','running','approval','approved','restart','question')
        AND (?1 OR COALESCE(json_extract(data, '$.unattended'), 0) = 0)", [all])?;
    if !keep && let Some(task) = active {
        task.retired = true;
    }
    Ok(())
}
/// End a hold that began when the user started to talk. A pause stays.
fn release(ctl: &Control) {
    let active = ctl.active.lock().unwrap();
    if let Hold::Speaking(_) = ctl.held() {
        ctl.set_hold(&active, Hold::No);
    }
}
fn correctable(task: &Task) -> Result<()> {
    ensure!(
        task.brain != COMMANDS && task.active != COMMANDS,
        "Built-in commands run one step. Say or type the whole command again."
    );
    Ok(())
}
/// Reserve the exact revision and persist the user's intent before releasing
/// the old worker. If the process exits here, recovery sees the new read-only
/// question or correction, never the plan the user just interrupted.
fn follow_up(
    db: &Store,
    ctl: &Control,
    target: Target,
    text: String,
    side: bool,
    region: Option<Region>,
) -> Result<()> {
    ensure!(!db.locked()?, lock::EMERGENCY);
    ensure!(
        !text.trim().is_empty() && text.len() <= 2048 && !text.chars().any(char::is_control),
        "Invalid instruction"
    );
    let mut active = ctl.active.lock().unwrap();
    if let Some(task) = active.as_ref() {
        ensure!(
            task.id == target.id && !task.driver.stopped(),
            "Another task is running."
        );
        // An ordinary Release follows speech. A stale reply should leave the
        // task paused until the user has reviewed its current state.
        if matches!(ctl.held(), Hold::Speaking(_)) {
            ctl.set_hold(&active, Hold::Paused(Instant::now()));
        }
    }
    let record = target.current(db)?;
    correctable(&record.task)?;
    ensure!(can_follow(&record), "This task no longer accepts changes.");
    // A polite imperative can look like a side question. Do not append
    // this command to a plan, discard an approval, or ask a model to run it.
    ensure!(
        !skyhand_session::close_settings(&text),
        "Start a new request to close System Settings."
    );
    ensure!(
        active.is_some() == (record.state == "running"),
        "This task is no longer running."
    );
    let mut task = record.task;
    task.presentation = None;
    if let Some(region) = region {
        region.validate()?;
        if let Some(old) = task.region {
            let narrowed = old.select(region.x, region.y, region.width, region.height)?;
            ensure!(
                narrowed == region,
                "Keep the frame inside the original window"
            );
        }
        task.region = Some(region);
    }
    ensure!(
        task.in_flight.is_none(),
        "Check the action in progress before continuing."
    );
    let launch = if !side && matches!(record.state.as_str(), "running" | "paused") {
        local_launch(&task, Some(&text))
    } else {
        None
    };
    task.held = None;
    let mut next = "restart";
    if let Some(launch) = launch {
        task = launch;
    } else if side {
        task.query = Some(text);
        task.query_from_done = record.state == "done";
        task.answer = None;
        task.summary.clear();
    } else {
        let prefix = if task.question.take().is_some() {
            "\nUser answer: "
        } else {
            "\nUser correction: "
        };
        ensure!(
            task.goal.len() + prefix.len() + text.len() <= 8192,
            "This task has reached its text limit. Start a new task."
        );
        task.goal.push_str(prefix);
        task.goal.push_str(&text);
        if record.state == "paused" && task.answer.is_some() {
            // Editing a paused plan is not permission to continue it.
            next = "paused";
        } else {
            task.answer = None;
            task.summary.clear();
        }
    }
    let tx = db.conn.unchecked_transaction()?;
    ensure!(
        tx.execute(
            "UPDATE tasks SET data=?1,state=?2 WHERE id=?3 AND updated=?4 AND state=?5",
            (
                serde_json::to_string(&task)?,
                next,
                target.id,
                target.updated,
                record.state
            ),
        )? == 1,
        "This task changed. Review it before trying again."
    );
    if let Some(old) = active.as_mut() {
        old.driver.interrupt(true);
        old.retired = true;
        ctl.session.interrupt();
    }
    tx.commit()?;
    ctl.set_hold(&active, Hold::No);
    Ok(())
}
/// Called while the IPC thread holds the worker's active-task lock.
fn check_permission_restart(
    db: &Store,
    ctl: &Control,
    granted: [bool; 2],
    current: Option<[bool; 2]>,
) -> Result<()> {
    ensure!(
        current.is_some_and(|access| granted
            .into_iter()
            .zip(access)
            .any(|(ui, agent)| ui && !agent)),
        "The agent already sees the available permissions"
    );
    let activity = ctl.session.activity();
    ensure!(
        !activity.capture && !activity.playback && matches!(ctl.held(), Hold::No),
        "Wait for Skyhand to finish the current interaction"
    );
    // Check all work, including items not visible in the bounded status
    // list. Paused plans and pending user reviews are durable in SQLite.
    let pending: bool = db.conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE state IN ('queued','running','approved','restart'))",
        [],
        |row| row.get(0),
    )?;
    ensure!(!pending, "Wait for Skyhand to finish pending work");
    ensure!(!db.locked()? && !lock::halted(), lock::EMERGENCY);
    Ok(())
}

fn handle(db: &Store, ctl: &Control, req: Request) -> Result<Status> {
    let mut submitted = None;
    let source = match &req {
        Request::Start {
            mode,
            fallback,
            region,
            resume_window,
            ..
        } => {
            ensure!(
                fallback.is_none_or(|m| m <= *mode),
                "Fallback cannot increase permissions"
            );
            ensure!(
                resume_window
                    .is_none_or(|window| window != 0 && region.is_none_or(|r| r.window == window)),
                "Check the original window and send the request again."
            );
            (true, *region, 0, *resume_window)
        }
        Request::Submit { focus_ms, .. } => (false, None, *focus_ms, None),
        _ => (false, None, 0, None),
    };
    match req {
        Request::Ping => {}
        Request::Quit => {
            return Ok(Status {
                protocol: IPC_PROTOCOL,
                version: VERSION.into(),
                ..Default::default()
            });
        }
        Request::RestartForPermissions { granted, version } => {
            ensure!(version == VERSION, "The running agent version changed");
            let current = control_access();
            check_permission_restart(db, ctl, granted, current)?;
            return Ok(Status {
                protocol: IPC_PROTOCOL,
                version: VERSION.into(),
                control_access: current,
                ..Default::default()
            });
        }
        Request::Stop => stop(db, ctl, &mut ctl.active.lock().unwrap())?,
        Request::Exit => {
            ctl.session.microphone(false);
            cancel(db, ctl, &mut ctl.active.lock().unwrap(), false)?;
        }
        Request::Halt => {
            // Stop first. Saving the lock can fail, and stopping must not.
            ctl.session.microphone(false);
            let stopped = stop(db, ctl, &mut ctl.active.lock().unwrap());
            lock::halt(db)?;
            stopped?
        }
        Request::Unlock => lock::reactivate(db)?,
        Request::Listening(on) => {
            ensure!(!on || !db.locked()?, lock::EMERGENCY);
            ctl.session.microphone(on);
            if !on {
                release(ctl);
            }
        }
        Request::Hold => {
            let mut active = ctl.active.lock().unwrap();
            match ctl.held() {
                Hold::No => {
                    if let Some(task) = active.as_mut() {
                        task.held = task.driver.generation();
                    }
                    ctl.set_hold(&active, Hold::Speaking(Instant::now()));
                }
                // Still talking.
                Hold::Speaking(_) => ctl.set_hold(&active, Hold::Speaking(Instant::now())),
                // A pause outlasts whatever else the user says.
                Hold::Paused(_) => {}
            }
        }
        Request::Release => release(ctl),
        Request::Pause => {
            let mut active = ctl.active.lock().unwrap();
            if let Some(task) = active.as_mut() {
                if let Hold::No = ctl.held() {
                    task.held = task.driver.generation();
                }
            } else {
                // These would start, or go on, without another word.
                let waiting: bool = db.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks
                     WHERE state IN ('queued','approved','restart','paused')
                     AND (state NOT IN ('approved','paused') OR updated>(unixepoch('subsec')-86400)*1000))",
                    [],
                    |row| row.get(0),
                )?;
                if !waiting {
                    drop(active);
                    release(ctl);
                    bail!("Nothing is running")
                }
            }
            ctl.set_hold(&active, Hold::Paused(Instant::now()));
        }
        Request::Resume(target) => {
            ensure!(!db.locked()?, lock::EMERGENCY);
            let mut active = ctl.active.lock().unwrap();
            let mut r = target.current(db)?;
            ensure!(
                r.task.question.is_none() || r.state == "running" && r.task.query.is_some(),
                "Answer Skyhand's question first"
            );
            ensure!(
                r.task.held.is_none() && r.task.in_flight.is_none(),
                "Review this action in Activity."
            );
            if let Some(task) = active.as_mut() {
                ensure!(
                    r.state == "running" && task.id == target.id && !task.driver.stopped(),
                    "Task is no longer running"
                );
                // The user did something by hand meanwhile. Go on from there.
                if !matches!(ctl.held(), Hold::No)
                    && (task.driver.generation() != task.held
                        || r.task.active != COMMANDS && local_launch(&r.task, None).is_some())
                {
                    task.change(Change::Nothing, &ctl.session);
                }
            } else if r.state == "paused" {
                if let Some(launch) = local_launch(&r.task, None) {
                    r.task = launch;
                }
                r.task.answer = None;
                r.task.presentation = None;
                r.task.summary.clear();
                ensure!(db.conn.execute(
                    "UPDATE tasks SET state='restart',data=? WHERE id=? AND state='paused' AND updated=? AND updated>(unixepoch('subsec')-86400)*1000",
                    (serde_json::to_string(&r.task)?,target.id,target.updated),
                )?==1, "Review this task in the inbox.");
            } else {
                ensure!(r.state == "queued", "Task is no longer paused");
            }
            ctl.set_hold(&active, Hold::No);
        }
        Request::Switch(mode) => {
            let mut active = ctl.active.lock().unwrap();
            if let Some(task) = active.as_mut()
                && !task.driver.stopped()
            {
                // A model may have taken over in another mode since the start.
                let r = db.get(task.id)?;
                ensure!(r.task.query.is_none(), "The original task is paused");
                let now = [Some(r.task.mode), r.task.fallback];
                if r.state == "running" && now.iter().flatten().any(|m| *m != mode) {
                    task.change(Change::Mode(mode), &ctl.session);
                    ctl.set_hold(&active, Hold::No);
                }
            }
        }
        Request::Submit {
            goal,
            mode,
            commands,
            spoken,
            speech_ms,
            fallback,
            ..
        }
        | Request::Start {
            goal,
            mode,
            commands,
            spoken,
            speech_ms,
            fallback,
            ..
        } => {
            ensure!(!db.locked()?, lock::EMERGENCY);
            let (manual_resume, region, focus_ms, resume_window) = source;
            if mode == Mode::Control && skyhand_session::close_settings(&goal) {
                ensure!(
                    manual_resume && commands && region.is_none() && fallback.is_none(),
                    "Ask Skyhand directly to close the active System Settings window."
                );
                ensure!(
                    !matches!(ctl.held(), Hold::Paused(_)),
                    "Finish the paused interaction before closing System Settings."
                );
            }
            ensure!(
                region.is_none()
                    || mode != Mode::Control
                    || !goal.trim().eq_ignore_ascii_case(PDF_RULE),
                "The file rule cannot run inside a selected frame"
            );
            let task = Task {
                goal,
                mode,
                spoken,
                region,
                resume_window,
                manual_resume,
                timings: skyhand_core::Timings {
                    speech_ms,
                    focus_ms,
                    ..Default::default()
                },
                fallback,
                // Keep a local submission local even if preferences change
                // while it is waiting in the queue.
                brain: if commands {
                    COMMANDS.into()
                } else {
                    String::new()
                },
                ..Task::default()
            };
            let task = local_launch(&task, None).unwrap_or(task);
            submitted = Some(db.enqueue(&task)?);
            // The new task is what the user was saying.
            if spoken {
                release(ctl);
            }
            ctl.wake();
        }
        Request::Replace {
            target,
            command,
            speech_ms,
        } => {
            ensure!(!db.locked()?, lock::EMERGENCY);
            ensure!(
                command
                    .as_ref()
                    .is_none_or(|(goal, _)| !skyhand_session::close_settings(goal)),
                "Start a new request to close System Settings."
            );
            let mut active = ctl.active.lock().unwrap();
            if let Some(task) = active.as_mut() {
                ensure!(
                    task.id == target.id && !task.driver.stopped(),
                    "Another task is running."
                );
                ctl.set_hold(&active, Hold::Paused(Instant::now()));
            }
            let r = target.current(db)?;
            ensure!(
                !r.task.unattended
                    && matches!(r.state.as_str(), "running" | "paused" | "approval")
                    && (r.task.brain == COMMANDS || r.task.active == COMMANDS)
                    && r.task.in_flight.is_none()
                    && r.task.steps.is_empty(),
                "Review this command before replacing it."
            );
            let tx = db.conn.unchecked_transaction()?;
            ensure!(
                tx.execute(
                    "UPDATE tasks SET state='stopped' WHERE id=? AND updated=?",
                    (target.id, target.updated),
                )? == 1,
                "This command has changed."
            );
            if let Some((goal, mode)) = command {
                ensure!(
                    mode <= r.task.fallback.unwrap_or(r.task.mode),
                    "Start a new task to change modes."
                );
                submitted = Some(db.enqueue(&Task {
                    goal,
                    mode,
                    region: r.task.region,
                    resume_window: r.task.resume_window,
                    manual_resume: r.task.manual_resume,
                    brain: COMMANDS.into(),
                    spoken: true,
                    timings: skyhand_core::Timings {
                        speech_ms,
                        ..Default::default()
                    },
                    ..Default::default()
                })?);
            }
            tx.commit()?;
            if let Some(task) = active.as_mut() {
                task.retired = true;
                task.driver.interrupt(true);
                ctl.session.stop();
            }
            ctl.set_hold(&active, Hold::No);
        }
        Request::Compose(target) => {
            ensure!(!db.locked()?, lock::EMERGENCY);
            let mut active = ctl.active.lock().unwrap();
            let record = target.current(db)?;
            ensure!(can_follow(&record), "This task no longer accepts changes.");
            if let Some(task) = active.as_mut() {
                ensure!(
                    task.id == target.id && !task.driver.stopped(),
                    "Another task is running."
                );
                if matches!(ctl.held(), Hold::No) {
                    task.held = task.driver.generation();
                }
            }
            // next_task already requires an explicit Continue after a side
            // answer. Composing there must not hold up unrelated new commands.
            if record.state == "running" || record.state == "paused" && record.task.answer.is_none()
            {
                ctl.set_hold(&active, Hold::Paused(Instant::now()));
            }
        }
        Request::Interrupt { target, text } => follow_up(db, ctl, target, text, false, None)?,
        Request::Question { target, text } => follow_up(db, ctl, target, text, true, None)?,
        Request::Framed {
            target,
            text,
            side,
            region,
        } => follow_up(db, ctl, target, text, side, Some(region))?,
        Request::Review {
            id,
            approve,
            updated,
        } => {
            ensure!(!approve || !db.locked()?, lock::EMERGENCY);
            let Record {
                mut task, state, ..
            } = Target { id, updated }.current(db)?;
            ensure!(
                task.question.is_none() && task.query.is_none() && task.answer.is_none(),
                "Reply or choose Continue first"
            );
            if state == "approval" {
                let now = std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap_or_default()
                    .as_millis() as i64;
                let wait = now.saturating_sub(updated).max(0) as u64;
                task.timings.approval_ms = task.timings.approval_ms.saturating_add(wait);
            }
            let next = if approve { "approved" } else { "denied" };
            ensure!(
                db.conn.execute(
                    "UPDATE tasks SET state=?1,data=?4 WHERE id=?2 AND state IN ('approval','paused')
                 AND updated>(unixepoch('subsec')-86400)*1000 AND updated=?3",
                    (next, id, updated, serde_json::to_string(&task)?)
                )? == 1,
                "This request expired or was already resolved"
            );
            db.log(id, next)?;
            if state == "paused" {
                let active = ctl.active.lock().unwrap();
                if active.is_none() && matches!(ctl.held(), Hold::Paused(_)) {
                    ctl.set_hold(&active, Hold::No);
                }
            }
            ctl.wake();
        }
        Request::Schedule(goal, expression) => {
            db.schedule(&goal, &expression)?;
        }
        Request::Remove(id) => db.unschedule(id)?,
        Request::Status => {
            *ctl.ui.lock().unwrap() = Some(Instant::now());
        }
    }
    Ok(Status {
        protocol: IPC_PROTOCOL,
        submitted,
        jobs: db.list()?,
        schedules: db.schedules()?,
        error: None,
        version: VERSION.into(),
        phase: ctl.session.phase(),
        activity: ctl.session.activity(),
        locked: db.locked()?,
        control_access: control_access(),
    })
}
/// Keep the worker from claiming work between an idle check and exit. This
/// also covers the interval after a task is saved but before its runner ends.
fn exit_guard<'a>(
    ctl: &'a Control,
    request: &Request,
) -> Result<Option<std::sync::MutexGuard<'a, Option<Active>>>> {
    if !matches!(
        request,
        Request::Quit | Request::RestartForPermissions { .. }
    ) {
        return Ok(None);
    }
    ensure!(
        !ctl.foreground,
        "Quit the Skyhand app before restarting its interactive agent."
    );
    let active = ctl.active.lock().unwrap();
    ensure!(
        active.is_none(),
        "Wait for Skyhand to finish the current task"
    );
    Ok(Some(active))
}

fn incoming(mut stream: Stream, token: &str, db: &Store, ctl: &Control) -> Result<()> {
    let limit = ctl.foreground.then_some(Duration::from_millis(250));
    stream.set_read_timeout(Some(limit.unwrap_or(Duration::from_secs(1))))?;
    stream.set_write_timeout(Some(limit.unwrap_or(Duration::from_secs(3))))?;
    let mut line = String::new();
    BufReader::new((&stream).take(32768)).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "Incomplete or oversized request");
    let (key, message): (String, Message) = serde_json::from_str(&line)?;
    ensure!(key == token, "Invalid capability");
    let mut quit = None;
    let result = message.checked().and_then(|req| {
        ensure!(!ctl.closing(), "Skyhand is closing");
        quit = exit_guard(ctl, &req)?;
        handle(db, ctl, req)
    });
    let status = result.unwrap_or_else(|e| Status {
        error: Some(e.to_string()),
        ..Default::default()
    });
    stream.write_all(&serde_json::to_vec(&status)?)?;
    if !ctl.foreground && quit.is_some() && status.error.is_none() {
        std::process::exit(0)
    }
    Ok(())
}
fn recover(db: &Store) -> Result<()> {
    // Permission setup authorized one live handoff. A new process must not
    // deliver an unfinished request automatically, even if a window ID recurs.
    db.conn.execute(
        "UPDATE tasks SET state='failed', data=json_set(data, '$.summary', ?)
         WHERE state IN ('running','queued','restart','approved')
           AND json_extract(data, '$.resume_window') IS NOT NULL",
        ["Skyhand restarted during setup. Return to the original window and send the request again."],
    )?;
    db.conn
        .execute("UPDATE tasks SET state='restart' WHERE state='running'", [])?;
    expire(db)?;
    Ok(())
}
fn expire(db: &Store) -> Result<()> {
    let expired = db
        .conn
        .prepare(
            "SELECT id FROM tasks WHERE state IN ('approval','approved','paused','question')
         AND updated<=(unixepoch('subsec')-86400)*1000",
        )?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for id in expired {
        let r = db.get(id)?;
        let mut t = r.task;
        t.summary = if t.question.take().is_some() {
            "Question expired after 24 hours.".into()
        } else {
            format!(
                "Expired after 24 hours. Held {}",
                t.held.as_ref().map_or("action", |a| a.target.as_str())
            )
        };
        db.conn.execute(
            "UPDATE tasks SET data=?1,state='expired' WHERE id=?2 AND state IN ('approval','approved','paused','question')
             AND updated<=(unixepoch('subsec')-86400)*1000",
            (serde_json::to_string(&t)?,r.id)
        )?;
    }
    Ok(())
}
fn authorize_pdf_rule(prefs: &Settings, unattended: bool, idle: f64) -> Result<()> {
    ensure!(prefs.sort_pdfs, "The PDF rule is disabled in Settings");
    ensure!(!unattended || idle >= prefs.idle as f64, "Waiting for idle");
    Ok(())
}

fn execute(db: &Store, ctl: &Control, r: Record) -> Result<()> {
    let id = r.id;
    let mut session = skyhand_session::Session::default();
    session.task = r.task;
    session.settings = db.settings()?;
    session.id = Some(id);
    session.control = ctl.session.clone();
    // The named file rule also goes through this check, before it can
    // bypass the normal model and desktop observation loop.
    let attached = session
        .attach()
        .and_then(|_| session.verify_resume_window());
    {
        let mut active = ctl.active.lock().unwrap();
        if ctl.closing() {
            return Ok(());
        }
        if db.conn.execute(
            "UPDATE tasks SET state='running' WHERE id=? AND state=? AND updated=?
             AND (state NOT IN ('approved','paused') OR updated>(unixepoch('subsec')-86400)*1000)",
            (id, &r.state, r.updated),
        )? != 1
        {
            return Ok(());
        }
        attached?;
        *active = Some(Active {
            id,
            driver: session.driver.clone(),
            held: session.driver.generation(),
            change: None,
            retired: false,
        });
        // The user started to talk after the queue was checked.
        ctl.set_hold(&active, ctl.held());
    }
    // A disabled rule must never fall through to an unconstrained AI task.
    if session.task.goal.trim().eq_ignore_ascii_case(PDF_RULE) && session.task.mode == Mode::Control
    {
        if session.task.region.is_some() || session.task.query.is_some() {
            *ctl.active.lock().unwrap() = None;
            bail!("The file rule cannot run inside a frame or answer a question")
        }
        let unattended = session.task.unattended;
        let authorize = || {
            authorize_pdf_rule(
                &db.settings()?,
                unattended,
                skyhand_actuation::idle_seconds(),
            )
        };
        let result = authorize().and_then(|_| {
            files::sort(&session.driver, authorize, |step| {
                session.task.steps.push(step.clone());
                db.log(id, &step)?;
                db.checkpoint(id, &session.task, "running")
            })
        });
        session.task.active = "Named rule".into();
        session.task.summary = match result {
            Ok(n) => format!("Moved {n} PDFs without replacing any files."),
            Err(ref e) => e.to_string(),
        };
        let saved = db.checkpoint(
            id,
            &session.task,
            if session.driver.stopped() {
                "stopped"
            } else if result.is_ok() {
                "done"
            } else {
                "failed"
            },
        );
        *ctl.active.lock().unwrap() = None;
        return saved;
    }
    let result = session.resume(r.state == "approved");
    let mut active = ctl.active.lock().unwrap();
    if let Some(change) = active.take().and_then(|a| a.change) {
        change.apply(&mut session.task);
        session.task.summary.clear();
        db.conn.execute(
            "UPDATE tasks SET data=?,state='restart' WHERE id=? AND state='stopped'",
            (serde_json::to_string(&session.task)?, id),
        )?;
        ctl.wake();
        return Ok(());
    }
    drop(active);
    if session.state == "approval" && !ui_running(ctl) {
        notify(id, &session.task)
    }
    if session.state == "done"
        && skyhand_core::response::check(&session.task.summary).is_ok()
        && session.settings.voice
        && !session.task.spoken
        // Voice control would hear the result as a command.
        && !ctl.session.activity().microphone
        && session.report(Event::Speak).is_ok()
    {
        // Stop ends the playback too, by retiring this run.
        let spoken = skyhand_inference::speak(&session.task.summary, || {
            ctl.session.phase() != Phase::Speaking
        });
        let _ = session.report(Event::Finish);
        if let Err(e) = spoken {
            db.log(id, &format!("Audio unavailable · {e}"))?;
        }
    }
    if let Err(e) = result
        && db.get(id)?.state == "running"
    {
        // A failed final checkpoint must not strand a permanently running job.
        return Err(e);
    }
    Ok(())
}
#[cfg(target_os = "macos")]
fn notify(id: i64, task: &Task) {
    use objc2_foundation::{NSBundle, NSString};
    use objc2_user_notifications::{
        UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter,
    };
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let body = UNMutableNotificationContent::new();
    body.setTitle(&NSString::from_str(skyhand_core::PRODUCT));
    body.setBody(&NSString::from_str(&format!(
        "Approval required for task {id}. Review in Task inbox. {}",
        task.held.as_ref().map_or("", |a| a.target.as_str())
    )));
    let req = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&format!("held-{id}")),
        &body,
        None,
    );
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&req, None);
}
#[cfg(target_os = "linux")]
fn notify(id: i64, task: &Task) {
    let target = task.held.as_ref().map_or("", |a| a.target.as_str());
    let body = format!("Open Skyhand to review task {id}. {target}")
        .replace('&', "&amp;")
        .replace('<', "&lt;");
    // A missing notification service must not fail the held task.
    let _ = notify_rust::Notification::new()
        .appname(skyhand_core::PRODUCT)
        .summary("Approval required")
        .body(&body)
        .show();
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn notify(_: i64, _: &Task) {}
fn next_task(db: &Store, idle: f64, threshold: u64) -> Result<Option<Record>> {
    // The inbox is a bounded view. The worker must see older queued tasks too.
    let mut tasks = db.conn.prepare(
        "SELECT id FROM tasks WHERE state IN ('queued','approved','restart','paused')
         AND (state NOT IN ('approved','paused') OR updated>(unixepoch('subsec')-86400)*1000)
         ORDER BY state='paused',id",
    )?;
    for id in tasks.query_map([], |row| row.get(0))? {
        let r = db.get(id?)?;
        if r.task.unattended && idle < threshold as f64 {
            continue;
        }
        // A spoken task goes on when the user says so. They may be busy with
        // something else by the time the computer is idle.
        if r.state == "paused"
            && (r.task.held.is_some()
                || r.task.spoken
                || r.task.manual_resume
                || r.task.answer.is_some()
                || r.task.question.is_some()
                || idle < 4.)
        {
            continue;
        }
        return Ok(Some(r));
    }
    Ok(None)
}

fn worker(ctl: Control) -> Result<()> {
    let db = Store::open()?;
    while !ctl.closing() {
        let prefs = db.settings()?;
        #[cfg(not(test))]
        let idle = skyhand_actuation::idle_seconds();
        #[cfg(test)]
        let idle = 0.;
        let ready = match ctl.held() {
            Hold::No => next_task(&db, idle, prefs.idle)?,
            _ => None,
        };
        if let Some(r) = ready {
            let id = r.id;
            if let Err(e) = execute(&db, &ctl, r) {
                let mut r = db.get(id)?;
                if r.state != "running" {
                    continue;
                }
                r.task.summary = e.to_string();
                if let Err(error) = db.checkpoint(id, &r.task, "failed")
                    && db.get(id)?.state == "running"
                {
                    return Err(error);
                }
            }
        }
        ctl.wait(Duration::from_millis(350));
    }
    Ok(())
}
pub fn serve() -> Result<()> {
    // The app starts the agent from a macOS worker thread, where signals are
    // blocked, and the agent inherits that. It must still stop at logout.
    #[cfg(unix)]
    unsafe {
        let mut stop: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut stop);
        libc::sigaddset(&mut stop, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &stop, std::ptr::null_mut());
    }
    #[cfg(target_os = "macos")]
    skyhand_perception::background();
    serve_agent(false)
}

fn serve_agent(foreground: bool) -> Result<()> {
    let root = home()?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("agent.lock"))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("Agent already running")?;
    let db = Store::open()?;
    recover(&db)?;
    #[cfg(unix)]
    let (listener, secret) = {
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let path = root.join("agent.sock");
        if path.try_exists()? {
            ensure!(
                path.symlink_metadata()?.file_type().is_socket(),
                "Unexpected file at Skyhand socket path"
            );
            fs::remove_file(&path)?;
        }
        let listener = Listener::bind(&path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        (listener, String::new())
    };
    #[cfg(windows)]
    let (listener, secret) = {
        let listener = Listener::bind(("127.0.0.1", 0))?;
        let token = skyhand_mcp::token();
        fs::write(
            root.join("agent.endpoint"),
            serde_json::to_vec(&(listener.local_addr()?.port(), &token))?,
        )?;
        (listener, token)
    };
    let watchdog_db = Store::open()?;
    let ctl = Control {
        foreground,
        ..Default::default()
    };
    if foreground {
        listener.set_nonblocking(true)?;
        #[cfg(target_os = "macos")]
        {
            let mut owner = APP_AGENT.lock().unwrap();
            ensure!(!APP_QUITTING.load(Ordering::Acquire), "Skyhand is closing");
            *owner = Some(ctl.clone());
        }
    }
    let child = ctl.clone();
    let work = thread::spawn(move || worker(child));
    let watchdog = ctl.clone();
    let monitor = thread::spawn(move || {
        let db = watchdog_db;
        let mut last = Instant::now() - Duration::from_secs(5);
        let mut halted = false;
        while !watchdog.closing() {
            if work.is_finished() {
                if watchdog.foreground {
                    watchdog.shutdown();
                    break;
                }
                std::process::exit(1)
            }
            {
                let mut active = watchdog.active.lock().unwrap();
                let before = std::mem::replace(&mut halted, lock::halted());
                if (halted && !before)
                    || active
                        .as_ref()
                        .is_some_and(|a| a.driver.stopped() && a.change.is_none() && !a.retired)
                    || watchdog.abandoned()
                {
                    if halted {
                        watchdog.session.microphone(false);
                    }
                    let _ = stop(&db, &watchdog, &mut active);
                }
            }
            if last.elapsed() > Duration::from_secs(3) {
                let _ = db.tick_with_app(|| {
                    skyhand_perception::frontmost()
                        .map(|(_, name)| name)
                        .unwrap_or_default()
                });
                let _ = expire(&db);
                // Work that comes due during an emergency stop must not all
                // start at once when the user turns control back on.
                if db.locked().unwrap_or(true) {
                    let _ = stop(&db, &watchdog, &mut watchdog.active.lock().unwrap());
                }
                // The app is gone, and its microphone with it.
                if !ui_running(&watchdog) {
                    watchdog.session.microphone(false);
                }
                last = Instant::now();
            }
            thread::sleep(Duration::from_millis(40));
        }
        let _ = work.join();
    });
    if !foreground {
        for stream in listener.incoming() {
            incoming(stream?, &secret, &db, &ctl).ok();
        }
        return Ok(());
    }

    // Wake immediately for a new request. Bound idle waits so closing the
    // bar needs neither a synthetic IPC command nor a process signal.
    while !ctl.closing() && !monitor.is_finished() {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let mut socket = libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: the listener owns this fd throughout the call and
            // socket supplies exactly one writable pollfd.
            if unsafe { libc::poll(&mut socket, 1, 80) } == 0 {
                continue;
            }
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if stream.set_nonblocking(false).is_ok() && !ctl.closing() {
                    incoming(stream, &secret, &db, &ctl).ok();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                #[cfg(not(unix))]
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    drop(listener);
    ctl.shutdown();
    // Do not replay a partially executed command on the next visible launch.
    // Preserve scheduled definitions and durable questions/approvals.
    let _ = db.conn.execute(
        "UPDATE tasks SET state='stopped' WHERE state='running'
         OR (state IN ('queued','restart','approved') AND COALESCE(json_extract(data,'$.unattended'),0)=0)",
        [],
    );
    let _ = monitor.join();
    #[cfg(target_os = "macos")]
    {
        *APP_AGENT.lock().unwrap() = None;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn foreground_agent_is_owned_by_the_bar() {
        const FLAG: &str = "SKYHAND_TEST_FOREGROUND_HOME";
        let Some(profile) = std::env::var_os(FLAG) else {
            // Never change process-wide settings alongside parallel tests.
            let temp = tempfile::tempdir_in("/tmp").unwrap();
            let profile = temp.path().join("agent");
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::foreground_agent_is_owned_by_the_bar"])
                .env("SKYHAND_HOME", &profile)
                .env(FLAG, profile)
                .status()
                .unwrap();
            assert!(status.success());
            return;
        };
        assert_eq!(std::env::var_os("SKYHAND_HOME"), Some(profile));
        let db = Store::open().unwrap();
        let other = thread::spawn(start_for_app);
        start_for_app().unwrap();
        other.join().unwrap().unwrap();
        assert!(APP_AGENT.lock().unwrap().is_some());
        assert!(!request(Request::Status).unwrap().outdated());
        assert!(quit_if_idle().is_err());
        assert!(restart_for_permissions().is_err());
        assert!(
            request(Request::Listening(true))
                .unwrap()
                .activity
                .microphone
        );
        request(Request::Schedule("fixture".into(), "0 0 31 2 *".into())).unwrap();
        stop_for_app();
        assert!(APP_AGENT.lock().unwrap().is_none());
        assert!(request(Request::Ping).is_err());
        assert!(start_for_app().is_err());
        assert_eq!(db.schedules().unwrap().len(), 1);
        quit_if_idle().unwrap();
    }

    #[test]
    fn closing_the_bar_interrupts_input_and_releases_the_speech_hold() {
        let db = memory();
        let (ctl, driver, _) = running(&db, report());
        handle(&db, &ctl, Request::Listening(true)).unwrap();
        handle(&db, &ctl, Request::Hold).unwrap();
        ctl.shutdown();
        assert!(ctl.closing() && driver.stopped());
        assert!(!ctl.session.activity().microphone);
        assert!(matches!(ctl.held(), Hold::No));
    }

    #[test]
    fn permission_refresh_never_interrupts_the_worker_or_loses_the_idle_lock() {
        let db = memory();
        let (ctl, driver, id) = running(&db, report());
        let req = Request::RestartForPermissions {
            granted: [true, true],
            version: VERSION.into(),
        };
        db.conn
            .execute("UPDATE tasks SET state='done' WHERE id=?", [id])
            .unwrap();
        assert!(exit_guard(&ctl, &req).is_err());
        assert!(!driver.stopped());
        *ctl.active.lock().unwrap() = None;
        let guard = exit_guard(&ctl, &req).unwrap();
        assert!(guard.is_some());
        assert!(ctl.active.try_lock().is_err());
        drop(guard);
        assert!(ctl.active.try_lock().is_ok());
        assert!(exit_guard(&ctl, &Request::Status).unwrap().is_none());
    }

    #[test]
    fn permission_health_is_additive_and_survives_normal_status_replies() {
        let db = memory();
        let ctl = Control::default();
        for command in [
            Request::Status,
            Request::Listening(true),
            Request::Start {
                goal: "Open Chrome".into(),
                mode: Mode::Control,
                commands: true,
                spoken: true,
                speech_ms: 40,
                fallback: None,
                region: None,
                resume_window: None,
            },
        ] {
            let status = handle(&db, &ctl, command).unwrap();
            assert_eq!(status.control_access, control_access());
        }
        let mut status = handle(&db, &ctl, Request::Ping).unwrap();
        status.control_access = Some([true, false]);
        let mut encoded = serde_json::to_value(status).unwrap();
        assert_eq!(encoded["control_access"], serde_json::json!([true, false]));
        encoded.as_object_mut().unwrap().remove("control_access");
        let old: Status = serde_json::from_value(encoded).unwrap();
        assert_eq!(old.control_access, None);
        assert!(!old.outdated());
    }

    #[test]
    fn permission_refresh_allows_durable_reviews_and_idle_listening_only() {
        let db = memory();
        let ctl = Control::default();
        let refresh = || check_permission_restart(&db, &ctl, [true, true], Some([true, false]));
        assert!(check_permission_restart(&db, &ctl, [true, false], Some([true, false])).is_err());
        assert!(check_permission_restart(&db, &ctl, [false, true], Some([true, true])).is_err());
        assert!(check_permission_restart(&db, &ctl, [true, false], Some([false, true])).is_ok());
        assert!(check_permission_restart(&db, &ctl, [true, true], None).is_err());
        ctl.session.microphone(true);
        refresh().unwrap();
        let id = db.enqueue(&report()).unwrap();
        for state in [
            "queued", "running", "approved", "restart", "paused", "approval", "question", "done",
        ] {
            db.conn
                .execute("UPDATE tasks SET state=? WHERE id=?", (state, id))
                .unwrap();
            assert_eq!(
                refresh().is_ok(),
                matches!(state, "paused" | "approval" | "question" | "done"),
                "{state}"
            );
            assert_eq!(db.get(id).unwrap().state, state);
        }
        for hold in [Hold::Paused(Instant::now()), Hold::Speaking(Instant::now())] {
            ctl.set_hold(&None, hold);
            assert!(refresh().is_err());
        }
        ctl.set_hold(&None, Hold::No);
        for event in [Event::Observe, Event::Speak] {
            let run = ctl.session.begin();
            ctl.session.apply(run, event).unwrap();
            assert!(refresh().is_err());
            ctl.session.apply(run, Event::Finish).unwrap();
        }
        db.lock(true).unwrap();
        assert!(refresh().is_err());
        assert!(db.locked().unwrap());
        assert!(ctl.session.activity().microphone);
    }

    #[test]
    fn permission_refresh_checks_pending_work_outside_the_status_list() {
        let db = memory();
        let ctl = Control::default();
        let queued = db.enqueue(&report()).unwrap();
        for _ in 0..101 {
            let id = db.enqueue(&report()).unwrap();
            db.conn
                .execute("UPDATE tasks SET state='paused' WHERE id=?", [id])
                .unwrap();
        }
        assert!(!db.list().unwrap().iter().any(|r| r.id == queued));
        assert!(check_permission_restart(&db, &ctl, [true, true], Some([false, false])).is_err());
        assert_eq!(db.get(queued).unwrap().state, "queued");
    }

    #[test]
    fn legacy_agent_with_same_version_is_replaced_only_when_idle() {
        let db = memory();
        let ctl = Control::default();
        let status = handle(&db, &ctl, Request::Ping).unwrap();
        assert!(!status.outdated() && !status.needs_restart().unwrap());
        let mut old = serde_json::to_value(status).unwrap();
        old.as_object_mut().unwrap().remove("protocol");
        old.as_object_mut().unwrap().remove("submitted");
        let mut legacy: Status = serde_json::from_value(old).unwrap();
        assert_eq!(legacy.version, VERSION);
        assert!(legacy.outdated() && legacy.needs_restart().unwrap());
        legacy.protocol = 3;
        legacy.control_access = None;
        assert!(legacy.outdated() && legacy.needs_restart().unwrap());
        let (_, _, id) = running(&db, report());
        legacy.jobs.push(db.get(id).unwrap());
        assert!(legacy.outdated());
        assert!(
            legacy
                .needs_restart()
                .unwrap_err()
                .to_string()
                .contains("finish")
        );
        legacy.jobs.clear();
        legacy.protocol = IPC_PROTOCOL + 1;
        assert!(
            legacy.needs_restart().is_err(),
            "Do not downgrade another process"
        );
    }

    #[test]
    fn commands_fail_closed_across_protocols_but_stops_and_probes_survive() {
        let read = |line: &str| {
            let (key, msg): (String, Message) = serde_json::from_str(line).unwrap();
            assert_eq!(key, "fixture");
            msg.checked()
        };
        for req in [
            Request::Ping,
            Request::Status,
            Request::Quit,
            Request::Stop,
            Request::Halt,
        ] {
            let line = req.encode("fixture").unwrap();
            assert!(serde_json::from_str::<(String, Request)>(&line).is_ok());
            assert!(read(&line).is_ok());
        }
        for req in [
            Request::Unlock,
            Request::RestartForPermissions {
                granted: [true, true],
                version: VERSION.into(),
            },
            Request::Submit {
                goal: "Find Search".into(),
                mode: Mode::Guide,
                commands: true,
                spoken: false,
                focus_ms: 0,
                speech_ms: 0,
                fallback: None,
            },
            Request::Interrupt {
                target: Target { id: 2, updated: 3 },
                text: "Use the other button".into(),
            },
        ] {
            let line = req.encode("fixture").unwrap();
            assert!(serde_json::from_str::<(String, Request)>(&line).is_err());
            assert!(read(&line).is_ok());
            let bare = serde_json::to_string(&("fixture", &req)).unwrap();
            assert!(read(&bare).is_err());
            let future = serde_json::to_string(&("fixture", (IPC_PROTOCOL + 1, &req))).unwrap();
            assert!(read(&future).is_err());
        }
    }

    #[test]
    fn all_unattended_work_waits_for_idle_even_outside_the_inbox() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let first = db
            .enqueue(&Task {
                goal: PDF_RULE.to_owned(),
                unattended: true,
                mode: Mode::Control,
                ..Default::default()
            })
            .unwrap();
        let mut prefs = Settings::default();
        assert!(authorize_pdf_rule(&prefs, false, 120.).is_err());
        prefs.sort_pdfs = true;
        assert!(authorize_pdf_rule(&prefs, true, 1.).is_err());
        assert!(authorize_pdf_rule(&prefs, true, 120.).is_ok());
        assert!(next_task(&db, 1., prefs.idle).unwrap().is_none());
        for _ in 0..100 {
            db.enqueue(&Task {
                goal: "attended".into(),
                ..Default::default()
            })
            .unwrap();
        }
        assert_eq!(
            next_task(&db, 1., prefs.idle).unwrap().unwrap().id,
            first + 1
        );
        assert_eq!(next_task(&db, 120., prefs.idle).unwrap().unwrap().id, first);
    }

    #[test]
    fn old_notification_and_late_checkpoint_cannot_revive_a_stopped_task() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let ctl = Control::default();
        let t = Task {
            goal: "test".into(),
            ..Default::default()
        };
        let id = db.enqueue(&t).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='approval'", [])
            .unwrap();
        let first = db.get(id).unwrap().updated;
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        db.checkpoint(id, &t, "approval").unwrap();
        let current = db.get(id).unwrap().updated;
        assert!(current > first);
        let approve = |updated| {
            handle(
                &db,
                &ctl,
                Request::Review {
                    id,
                    approve: true,
                    updated,
                },
            )
        };
        assert!(approve(first).is_err());
        handle(&db, &ctl, Request::Stop).unwrap();
        assert!(approve(current).is_err());
        assert!(db.checkpoint(id, &t, "running").is_err());
        assert_eq!(db.get(id).unwrap().state, "stopped");
    }

    #[test]
    fn recover_expire_and_reject_replay() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let ctl = Control::default();
        let t = Task {
            goal: "task".into(),
            steps: vec!["step 1".into()],
            ..Default::default()
        };
        let id = db.enqueue(&t).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        recover(&db).unwrap();
        let r = db.get(id).unwrap();
        assert_eq!(r.state, "restart");
        assert_eq!(r.task.steps, t.steps);
        db.conn
            .execute("UPDATE tasks SET state='approval'", [])
            .unwrap();
        db.conn.execute("UPDATE tasks SET updated=0", []).unwrap();
        expire(&db).unwrap();
        assert_eq!(db.get(id).unwrap().state, "expired");
        assert!(
            handle(
                &db,
                &ctl,
                Request::Review {
                    id,
                    approve: true,
                    updated: db.get(id).unwrap().updated
                }
            )
            .is_err()
        );
        db.conn
            .execute("UPDATE tasks SET state='approval'", [])
            .unwrap();
        handle(
            &db,
            &ctl,
            Request::Review {
                id,
                approve: true,
                updated: db.get(id).unwrap().updated,
            },
        )
        .unwrap();
        assert!(
            handle(
                &db,
                &ctl,
                Request::Review {
                    id,
                    approve: true,
                    updated: db.get(id).unwrap().updated
                }
            )
            .is_err()
        );
    }

    #[test]
    fn an_emergency_stop_refuses_new_work_until_the_user_returns() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let ctl = Control::default();
        let submit = || Request::Submit {
            goal: "Open Safari".into(),
            mode: Mode::Control,
            commands: true,
            spoken: true,
            focus_ms: 0,
            speech_ms: 0,
            fallback: None,
        };
        let id = handle(&db, &ctl, submit()).unwrap().jobs[0].id;
        let status = handle(&db, &ctl, Request::Halt).unwrap();
        assert!(status.locked);
        assert_eq!(status.jobs[0].state, "stopped");
        assert!(handle(&db, &ctl, submit()).is_err());
        // An earlier approval cannot start it either.
        db.conn
            .execute("UPDATE tasks SET state='approval'", [])
            .unwrap();
        let review = |approve| Request::Review {
            id,
            approve,
            updated: db.get(id).unwrap().updated,
        };
        assert!(handle(&db, &ctl, review(true)).is_err());
        assert!(handle(&db, &ctl, review(false)).is_ok());
        assert!(!handle(&db, &ctl, Request::Unlock).unwrap().locked);
        assert!(handle(&db, &ctl, submit()).is_ok());
    }

    #[test]
    fn changing_the_mode_restarts_only_the_running_task() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let ctl = Control::default();
        // Nothing is running, so there is nothing to change.
        handle(&db, &ctl, Request::Switch(Mode::Guide)).unwrap();
        let id = db
            .enqueue(&Task {
                goal: "Turn on dark mode".into(),
                mode: Mode::Control,
                ..Default::default()
            })
            .unwrap();
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        let driver = Arbiter::default();
        *ctl.active.lock().unwrap() = Some(Active {
            id,
            driver: driver.clone(),
            held: 0,
            change: None,
            retired: false,
        });
        let run = ctl.session.begin();
        handle(&db, &ctl, Request::Switch(Mode::Control)).unwrap();
        assert!(!driver.stopped());
        let status = handle(&db, &ctl, Request::Switch(Mode::Guide)).unwrap();
        assert_eq!(status.phase, Phase::Interrupted);
        assert!(driver.stopped() && ctl.session.apply(run, Event::Act).is_err());
        let active = ctl.active.lock().unwrap();
        assert!(matches!(
            active.as_ref().unwrap().change,
            Some(Change::Mode(Mode::Guide))
        ));
    }

    #[test]
    fn a_task_that_a_model_takes_over_keeps_to_the_current_mode() {
        let db = memory();
        let task = Task {
            mode: Mode::Guide,
            fallback: Some(Mode::Control),
            ..report()
        };
        let (ctl, driver, id) = running(&db, task);
        // It points now, but a model would be allowed to click.
        handle(&db, &ctl, Request::Switch(Mode::Guide)).unwrap();
        assert!(driver.stopped());
        let change = ctl.active.lock().unwrap().take().unwrap().change.unwrap();
        let mut task = db.get(id).unwrap().task;
        change.apply(&mut task);
        assert_eq!((task.mode, task.fallback), (Mode::Guide, Some(Mode::Guide)));
        // A model took over since the start.
        let task = Task {
            mode: Mode::Control,
            ..report()
        };
        let (ctl, driver, _) = running(&db, task);
        handle(&db, &ctl, Request::Switch(Mode::Control)).unwrap();
        assert!(!driver.stopped());
        handle(&db, &ctl, Request::Switch(Mode::Ask)).unwrap();
        assert!(driver.stopped());
    }

    /// A control with one running task, and the driver that gives it input.
    fn running(db: &Store, task: Task) -> (Control, Arbiter, i64) {
        let id = db.enqueue(&task).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        let (ctl, driver) = (Control::default(), Arbiter::default());
        *ctl.active.lock().unwrap() = Some(Active {
            id,
            driver: driver.clone(),
            held: 0,
            change: None,
            retired: false,
        });
        ctl.session.begin();
        (ctl, driver, id)
    }
    fn memory() -> Store {
        Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap()
    }
    fn report() -> Task {
        Task {
            goal: "Send the report".into(),
            ..Default::default()
        }
    }
    fn stalled_launch() -> Task {
        Task {
            goal: "open google in any browser".into(),
            mode: Mode::Control,
            manual_resume: true,
            active: "codex".into(),
            model: "old".into(),
            fallback: Some(Mode::Control),
            ..Task::default()
        }
    }

    #[test]
    fn a_permission_handoff_is_bound_to_the_enqueued_window_and_never_replayed() {
        let db = memory();
        let ctl = Control::default();
        let start = |resume_window, region| Request::Start {
            goal: "Open Google News".into(),
            mode: Mode::Control,
            commands: false,
            spoken: true,
            speech_ms: 100,
            fallback: None,
            region,
            resume_window,
        };
        assert!(handle(&db, &ctl, start(Some(0), None)).is_err());
        assert!(handle(&db, &ctl, start(Some(9), Some(frame()))).is_err());
        let window = u64::MAX - 4;
        let mut interrupted = vec![];
        for state in ["queued", "running", "restart", "approved"] {
            let encoded = start(Some(window), None).encode("fixture").unwrap();
            let (_, message): (String, Message) = serde_json::from_str(&encoded).unwrap();
            let id = handle(&db, &ctl, message.checked().unwrap())
                .unwrap()
                .submitted
                .unwrap();
            let task = db.get(id).unwrap().task;
            assert_eq!(task.resume_window, Some(window));
            assert_eq!(task.brain, COMMANDS);
            db.conn
                .execute("UPDATE tasks SET state=? WHERE id=?", (state, id))
                .unwrap();
            interrupted.push(id);
        }
        let ordinary = handle(&db, &ctl, start(None, None))
            .unwrap()
            .submitted
            .unwrap();
        recover(&db).unwrap();
        for id in interrupted {
            let record = db.get(id).unwrap();
            assert_eq!(record.state, "failed");
            assert!(record.task.summary.contains("send the request again"));
        }
        assert_eq!(db.get(ordinary).unwrap().state, "queued");
        assert_eq!(next_task(&db, 0., 60).unwrap().unwrap().id, ordinary);
    }

    #[test]
    fn bar_launch_is_local_even_when_a_model_was_selected() {
        let db = memory();
        let ctl = Control::default();
        for spoken in [false, true] {
            let start = Request::Start {
                goal: stalled_launch().goal,
                mode: Mode::Control,
                commands: false,
                spoken,
                speech_ms: 42,
                fallback: None,
                region: None,
                resume_window: None,
            };
            let id = handle(&db, &ctl, start).unwrap().submitted.unwrap();
            let task = db.get(id).unwrap().task;
            assert_eq!(task.brain, COMMANDS);
            assert_eq!(task.timings.speech_ms, 42);
            assert_eq!(task.spoken, spoken);
            assert!(task.manual_resume && task.fallback.is_none());
        }
    }

    #[test]
    fn a_browser_correction_or_resuming_it_retires_the_stalled_provider() {
        for resume in [false, true] {
            let db = memory();
            let mut task = stalled_launch();
            let id = if resume {
                task.goal.push_str("\nUser correction: open chrkme");
                let id = db.enqueue(&task).unwrap();
                db.conn
                    .execute("UPDATE tasks SET state='paused'", [])
                    .unwrap();
                let target = Target::from(&db.get(id).unwrap());
                handle(&db, &Control::default(), Request::Resume(target)).unwrap();
                id
            } else {
                let (ctl, driver, id) = running(&db, task);
                let target = Target::from(&db.get(id).unwrap());
                let interrupt = || Request::Interrupt {
                    target,
                    text: "open chrkme".into(),
                };
                handle(&db, &ctl, interrupt()).unwrap();
                assert!(driver.stopped());
                assert!(handle(&db, &ctl, interrupt()).is_err());
                id
            };
            let record = db.get(id).unwrap();
            assert_eq!(record.state, "restart");
            let task = record.task;
            assert_eq!(task.goal, "Open Google in Google Chrome");
            assert_eq!(task.brain, COMMANDS);
            assert!(task.active.is_empty() && task.model.is_empty());
            assert!(task.fallback.is_none() && task.manual_resume);
        }
    }

    #[test]
    fn correction_cannot_replay_work_or_expand_its_authority() {
        let mut task = stalled_launch();
        let correction = Some("open chrkme");
        task.region = Some(frame());
        assert!(local_launch(&task, correction).is_none());
        task.region = None;
        task.mode = Mode::Ask;
        assert!(local_launch(&task, correction).is_none());
        task.mode = Mode::Control;
        task.unattended = true;
        assert!(local_launch(&task, correction).is_none());
        task.unattended = false;
        task.steps.push("Opened Google".into());
        assert!(local_launch(&task, correction).is_none());
    }

    fn frame() -> Region {
        Region::window(&skyhand_core::Observation {
            app: "Editor".into(),
            title: "Draft".into(),
            window: 7,
            width: 1280,
            height: 900,
            frame: Some(skyhand_core::WindowFrame {
                x: 20,
                y: 30,
                w: 800,
                h: 500,
                display: 1,
            }),
            ..Default::default()
        })
        .unwrap()
        .select(40, 80, 200, 100)
        .unwrap()
    }
    #[test]
    fn typed_and_spoken_questions_from_the_bar_are_interactive() {
        let db = memory();
        let ctl = Control::default();
        for spoken in [false, true] {
            let start = Request::Start {
                goal: "What does this say?".into(),
                mode: Mode::Ask,
                commands: false,
                spoken,
                speech_ms: 0,
                fallback: None,
                region: None,
                resume_window: None,
            };
            let id = handle(&db, &ctl, start).unwrap().submitted.unwrap();
            let record = db.get(id).unwrap();
            assert_eq!(record.task.spoken, spoken);
            assert!(record.task.manual_resume && record.task.can_reference_control());
            assert!(!record.task.can_present(&record.state));
            assert!(record.task.can_present("done"));
        }
    }

    #[test]
    fn bar_submission_validates_bounds_mode_and_manual_resume() {
        let db = memory();
        let ctl = Control::default();
        let start = |region, fallback| Request::Start {
            goal: "Show the report".into(),
            mode: Mode::Guide,
            commands: true,
            spoken: false,
            speech_ms: 123,
            fallback,
            region: Some(region),
            resume_window: None,
        };
        let mut invalid = frame();
        invalid.width = u32::MAX;
        assert!(handle(&db, &ctl, start(invalid, None)).is_err());
        assert!(handle(&db, &ctl, start(frame(), Some(Mode::Control))).is_err());
        let raw = start(frame(), Some(Mode::Guide)).encode("test").unwrap();
        let (_, message): (String, Message) = serde_json::from_str(&raw).unwrap();
        let id = handle(&db, &ctl, message.checked().unwrap())
            .unwrap()
            .submitted
            .unwrap();
        let task = db.get(id).unwrap().task;
        assert_eq!(task.region, Some(frame()));
        assert_eq!(task.fallback, Some(Mode::Guide));
        assert!(task.manual_resume && task.brain == COMMANDS);
        assert_eq!(task.timings.speech_ms, 123);
        db.conn
            .execute("UPDATE tasks SET state='paused'", [])
            .unwrap();
        assert!(next_task(&db, 3600., 60).unwrap().is_none());
        let target = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, Request::Resume(target)).unwrap();
        assert!(handle(&db, &ctl, Request::Resume(target)).is_err());
        let resumed = next_task(&db, 0., 60).unwrap().unwrap();
        assert_eq!(resumed.task.region, Some(frame()));
        assert_eq!(resumed.task.mode, Mode::Guide);
    }
    #[test]
    fn clarification_survives_recovery_and_only_accepts_a_current_answer_once() {
        let db = memory();
        let ctl = Control::default();
        let task = Task {
            mode: Mode::Guide,
            active: "local".into(),
            question: Some("Which report?".into()),
            region: Some(frame()),
            steps: vec!["Read Reports".into(), "Skyhand asked: Which report?".into()],
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='question'", [])
            .unwrap();
        recover(&db).unwrap();
        let r = db.get(id).unwrap();
        assert!(can_follow(&r));
        assert!(next_task(&db, 3600., 60).unwrap().is_none());
        let target = Target::from(&r);
        for req in [
            Request::Resume(target),
            Request::Review {
                id,
                approve: true,
                updated: target.updated,
            },
            Request::Question {
                target,
                text: "".into(),
            },
            Request::Interrupt {
                target,
                text: " ".into(),
            },
        ] {
            assert!(handle(&db, &ctl, req).is_err());
        }
        let answer = |target| Request::Interrupt {
            target,
            text: "The December draft".into(),
        };
        handle(&db, &ctl, answer(target)).unwrap();
        assert!(handle(&db, &ctl, answer(target)).is_err());
        let job = next_task(&db, 0., 60).unwrap().unwrap();
        assert_eq!(job.id, id);
        assert_eq!(job.task.region, task.region);
        assert_eq!(job.task.steps, task.steps);
        assert_eq!(job.task.mode, task.mode);
        assert_eq!(job.task.active, task.active);
        assert!(job.task.question.is_none() && job.task.held.is_none());
        assert!(job.task.goal.ends_with("User answer: The December draft"));
        assert!(job.task.prompt().contains("Which report?"));
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        db.checkpoint(id, &task, "question").unwrap();
        let target = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, Request::Stop).unwrap();
        assert!(handle(&db, &ctl, answer(target)).is_err());
        assert!(handle(&db, &ctl, answer((&db.get(id).unwrap()).into())).is_err());
        assert!(next_task(&db, 3600., 60).unwrap().is_none());
    }
    #[test]
    fn a_side_question_can_narrow_a_pending_clarification_but_never_widen_it() {
        let db = memory();
        let ctl = Control::default();
        let task = Task {
            mode: Mode::Control,
            question: Some("Which report?".into()),
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='question'", [])
            .unwrap();
        let framed = |target, region, side| Request::Framed {
            target,
            region,
            side,
            text: if side {
                "What is visible?"
            } else {
                "Use the draft"
            }
            .into(),
        };
        let target = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, framed(target, frame(), true)).unwrap();
        let mut job = db.get(id).unwrap().task;
        assert_eq!(job.region, Some(frame()));
        assert_eq!(job.question, task.question);
        assert_eq!(job.goal, task.goal);
        assert!(job.query.is_some());
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        job.query = None;
        job.answer = Some("There is a draft".into());
        db.checkpoint(id, &job, "question").unwrap();
        let target = Target::from(&db.get(id).unwrap());
        let mut widened = frame();
        widened.width += 1;
        assert!(handle(&db, &ctl, framed(target, widened, false)).is_err());
        let mut wrong = frame();
        wrong.window += 1;
        assert!(handle(&db, &ctl, framed(target, wrong, true)).is_err());
        let smaller = frame().select(45, 85, 140, 60).unwrap();
        handle(&db, &ctl, framed(target, smaller, false)).unwrap();
        let r = db.get(id).unwrap();
        assert_eq!(r.task.region, Some(smaller));
        assert_eq!(r.state, "restart");
        assert!(r.task.question.is_none() && r.task.answer.is_none());
        assert!(r.task.goal.ends_with("User answer: Use the draft"));
    }
    #[test]
    fn question_retires_the_running_plan_before_returning_and_stop_wins() {
        let db = memory();
        let task = Task {
            mode: Mode::Control,
            region: Some(frame()),
            ..report()
        };
        let (ctl, driver, id) = running(&db, task.clone());
        let target = Target::from(&db.get(id).unwrap());
        let ask = |target| Request::Question {
            target,
            text: "What changed?".into(),
        };
        handle(&db, &ctl, ask(target)).unwrap();
        assert!(driver.stopped());
        assert!(db.checkpoint(id, &task, "done").is_err());
        assert!(handle(&db, &ctl, ask(target)).is_err());
        let r = db.get(id).unwrap();
        assert_eq!(r.state, "restart");
        assert_eq!(r.task.query.as_deref(), Some("What changed?"));
        assert!(!r.task.query_from_done);
        assert_eq!(r.task.region, task.region);
        assert!(!can_follow(&r));
        handle(&db, &ctl, Request::Stop).unwrap();
        assert!(db.checkpoint(id, &r.task, "paused").is_err());
        assert!(next_task(&db, 3600., 60).unwrap().is_none());
        assert_eq!(db.get(id).unwrap().state, "stopped");
    }
    #[test]
    fn ask_instead_of_approving_never_replays_the_action() {
        let db = memory();
        let ctl = Control::default();
        let task = Task {
            mode: Mode::Control,
            held: Some(skyhand_core::safety::Approval {
                action: skyhand_core::Action::Click { id: 1 },
                target: "Send".into(),
                fingerprint: 2,
                pixels: false,
            }),
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='approval'", [])
            .unwrap();
        let ask = |target| Request::Question {
            target,
            text: "Who is receiving this?".into(),
        };
        let approve = |updated| Request::Review {
            id,
            approve: true,
            updated,
        };
        let target = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, ask(target)).unwrap();
        assert!(handle(&db, &ctl, approve(target.updated)).is_err());
        let mut answering = next_task(&db, 0., 60).unwrap().unwrap().task;
        assert!(answering.held.is_none() && answering.query.is_some());
        assert_eq!(answering.goal, task.goal);
        assert_eq!(answering.mode, Mode::Control);
        answering.query = None;
        answering.answer = Some("The team".into());
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        db.checkpoint(id, &answering, "paused").unwrap();
        let paused = Target::from(&db.get(id).unwrap());
        assert!(handle(&db, &ctl, approve(paused.updated)).is_err());
        handle(&db, &ctl, Request::Release).unwrap();
        handle(
            &db,
            &ctl,
            Request::Interrupt {
                target: paused,
                text: "Use the smaller list".into(),
            },
        )
        .unwrap();
        assert!(next_task(&db, 3600., 60).unwrap().is_none());
        assert!(handle(&db, &ctl, Request::Resume(paused)).is_err());
        let current = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, Request::Resume(current)).unwrap();
        let resumed = next_task(&db, 0., 60).unwrap().unwrap();
        assert!(resumed.task.held.is_none() && resumed.task.answer.is_none());
        assert_eq!(resumed.state, "restart");
        assert!(resumed.task.goal.ends_with("Use the smaller list"));
        db.conn
            .execute("UPDATE tasks SET state='done'", [])
            .unwrap();
        handle(&db, &ctl, ask((&db.get(id).unwrap()).into())).unwrap();
        assert!(db.get(id).unwrap().task.query_from_done);
    }

    #[test]
    fn talking_holds_input_until_the_words_are_known() {
        let db = memory();
        let (ctl, driver, id) = running(&db, report());
        let send = |req| handle(&db, &ctl, req).unwrap().phase;
        assert_eq!(send(Request::Hold), Phase::Interrupted);
        assert!(driver.held());
        // A cough. The task goes on as if nothing had happened.
        assert_eq!(send(Request::Release), Phase::Thinking);
        assert!(!driver.held() && !driver.stopped());
        // “Wait”. Other words after that do not let it go on.
        send(Request::Hold);
        assert_eq!(send(Request::Pause), Phase::Paused);
        send(Request::Hold);
        assert_eq!(send(Request::Release), Phase::Paused);
        assert!(driver.held());
        assert_eq!(
            send(Request::Resume((&db.get(id).unwrap()).into())),
            Phase::Thinking
        );
        assert!(!driver.held() && !driver.stopped());
        // “Stop” while on hold.
        send(Request::Hold);
        assert_eq!(send(Request::Stop), Phase::Stopped);
        assert!(!driver.held() && driver.stopped());
        assert!(matches!(ctl.held(), Hold::No));
    }

    #[test]
    fn continue_looks_again_after_the_user_took_over() {
        let db = memory();
        let (ctl, driver, id) = running(&db, report());
        for req in [Request::Hold, Request::Pause] {
            handle(&db, &ctl, req).unwrap();
        }
        // The user moves something by hand.
        driver.interrupt(false);
        handle(&db, &ctl, Request::Resume((&db.get(id).unwrap()).into())).unwrap();
        assert!(driver.stopped() && !driver.held());
        let change = ctl.active.lock().unwrap().take().unwrap().change.unwrap();
        let mut task = db.get(id).unwrap().task;
        let goal = task.goal.clone();
        change.apply(&mut task);
        assert_eq!(task.goal, goal);
    }

    #[test]
    fn a_correction_ends_the_hold_and_retires_the_old_plan() {
        let db = memory();
        let (ctl, driver, id) = running(&db, report());
        handle(&db, &ctl, Request::Hold).unwrap();
        handle(
            &db,
            &ctl,
            Request::Interrupt {
                target: Target::from(&db.get(id).unwrap()),
                text: "Use the other one".into(),
            },
        )
        .unwrap();
        assert!(driver.stopped() && !driver.held());
        assert!(matches!(ctl.held(), Hold::No));
        // While it waits for an approval, the correction replaces the request.
        *ctl.active.lock().unwrap() = None;
        let mut task = db.get(id).unwrap().task;
        assert_eq!(db.get(id).unwrap().state, "restart");
        assert!(task.goal.ends_with("Use the other one"));
        db.conn
            .execute("UPDATE tasks SET state='running' WHERE id=?", [id])
            .unwrap();
        task.held = Some(skyhand_core::safety::Approval {
            action: skyhand_core::Action::Click { id: 1 },
            target: "Send".into(),
            fingerprint: 1,
            pixels: false,
        });
        db.checkpoint(id, &task, "approval").unwrap();
        let old = db.get(id).unwrap().updated;
        handle(
            &db,
            &ctl,
            Request::Interrupt {
                target: Target::from(&db.get(id).unwrap()),
                text: "Don't send it".into(),
            },
        )
        .unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.state, "restart");
        assert!(record.task.goal.ends_with("Don't send it") && record.task.held.is_none());
        let approve = Request::Review {
            id,
            approve: true,
            updated: old,
        };
        assert!(handle(&db, &ctl, approve).is_err());
        // A built-in command has no model to understand a correction.
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        db.checkpoint(
            id,
            &Task {
                brain: COMMANDS.into(),
                ..task
            },
            "paused",
        )
        .unwrap();
        let refused = handle(
            &db,
            &ctl,
            Request::Interrupt {
                target: Target::from(&db.get(id).unwrap()),
                text: "No".into(),
            },
        );
        assert!(refused.err().unwrap().to_string().contains("whole command"));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_settings_close_cannot_change_a_plan_or_replace_a_side_question() {
        let db = memory();
        let ctl = Control::default();
        let id = db.enqueue(&report()).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='paused'", [])
            .unwrap();
        let target = Target::from(&db.get(id).unwrap());
        for request in [
            Request::Interrupt {
                target,
                text: "Close Settings".into(),
            },
            Request::Question {
                target,
                text: "Could you close System Settings?".into(),
            },
            Request::Framed {
                target,
                text: "Close the settings.".into(),
                region: frame(),
                side: false,
            },
        ] {
            assert!(handle(&db, &ctl, request).is_err());
            assert_eq!(target.current(&db).unwrap().state, "paused");
        }
        let text = "How do I close System Settings?";
        handle(
            &db,
            &ctl,
            Request::Question {
                target,
                text: text.into(),
            },
        )
        .unwrap();
        let original = db.get(id).unwrap();
        assert_eq!(original.task.goal, report().goal);
        assert_eq!(original.task.query.as_deref(), Some(text));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_fresh_settings_command_leaves_the_answered_task_paused() {
        for spoken in [false, true] {
            let db = memory();
            let ctl = Control::default();
            let answer = "I couldn’t answer that question.";
            let id = db
                .enqueue(&Task {
                    answer: Some(answer.into()),
                    summary: answer.into(),
                    mode: Mode::Control,
                    ..report()
                })
                .unwrap();
            db.conn
                .execute("UPDATE tasks SET state='paused'", [])
                .unwrap();
            let target = Target::from(&db.get(id).unwrap());
            let start = |commands, fallback, region| Request::Start {
                goal: "Close settings".into(),
                mode: Mode::Control,
                commands,
                spoken,
                speech_ms: 0,
                fallback,
                region,
                resume_window: None,
            };
            assert!(handle(&db, &ctl, start(false, None, None)).is_err());
            assert!(handle(&db, &ctl, start(true, Some(Mode::Control), None)).is_err());
            assert!(handle(&db, &ctl, start(true, None, Some(frame()))).is_err());
            handle(
                &db,
                &ctl,
                if spoken {
                    Request::Hold
                } else {
                    Request::Compose(target)
                },
            )
            .unwrap();
            let submitted = handle(&db, &ctl, start(true, None, None))
                .unwrap()
                .submitted
                .unwrap();
            assert!(matches!(ctl.held(), Hold::No));
            let command = next_task(&db, 3600., 60).unwrap().unwrap();
            assert_eq!(command.id, submitted);
            assert_ne!(command.id, id);
            assert_eq!(command.task.brain, COMMANDS);
            assert!(command.task.manual_resume && command.task.answer.is_none());
            assert_eq!(command.task.spoken, spoken);
            let original = target.current(&db).unwrap();
            assert_eq!(original.state, "paused");
            assert_eq!(original.task.answer.as_deref(), Some(answer));
            assert_eq!(original.task.goal, report().goal);

            // An explicit pause is different from an old answer.
            handle(&db, &ctl, Request::Pause).unwrap();
            assert!(handle(&db, &ctl, start(true, None, None)).is_err());
            assert!(matches!(ctl.held(), Hold::Paused(_)));
            assert_eq!(db.list().unwrap().len(), 2);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn closing_system_settings_cannot_replace_a_command() {
        let db = memory();
        let mut task = stalled_launch();
        task.active = COMMANDS.into();
        task.brain = COMMANDS.into();
        let (ctl, driver, id) = running(&db, task);
        let target = Target::from(&db.get(id).unwrap());
        for goal in ["Close Settings", "close the System Settings."] {
            let command = Request::Replace {
                target,
                command: Some((goal.into(), Mode::Control)),
                speech_ms: 10,
            };
            assert!(handle(&db, &ctl, command).is_err());
        }
        assert_eq!(db.get(id).unwrap().state, "running");
        assert_eq!(db.list().unwrap().len(), 1);
        assert!(!driver.stopped() && !driver.held());
        assert!(matches!(ctl.held(), Hold::No));
    }

    #[test]
    fn replacing_a_local_command_cannot_stop_other_tasks_or_replay() {
        let db = memory();
        let (ctl, driver, id) = running(
            &db,
            Task {
                mode: Mode::Control,
                brain: COMMANDS.into(),
                goal: "Open Mail".into(),
                ..Default::default()
            },
        );
        let queued = db.enqueue(&report()).unwrap();
        let target = Target::from(&db.get(id).unwrap());
        let replace = || {
            handle(
                &db,
                &ctl,
                Request::Replace {
                    target,
                    command: Some(("Open Safari".into(), Mode::Control)),
                    speech_ms: 123,
                },
            )
        };
        let new_id = replace().unwrap().submitted.unwrap();
        assert!(driver.stopped());
        assert!(ctl.active.lock().unwrap().as_ref().unwrap().retired);
        assert!(replace().is_err());
        let new = db.get(new_id).unwrap();
        assert_eq!(new.task.brain, COMMANDS);
        assert_eq!(new.task.timings.speech_ms, 123);
        assert_eq!(new.task.goal, "Open Safari");
        assert_eq!(db.get(queued).unwrap().state, "queued");
        assert_eq!(db.get(id).unwrap().state, "stopped");
        assert_eq!(db.list().unwrap().len(), 3);
    }
    #[test]
    fn named_rules_cannot_be_extended_into_model_tasks() {
        let db = memory();
        let id = db
            .enqueue(&Task {
                goal: PDF_RULE.into(),
                mode: Mode::Control,
                ..Default::default()
            })
            .unwrap();
        db.conn
            .execute("UPDATE tasks SET state='running' WHERE id=?", [id])
            .unwrap();
        let task = db.get(id).unwrap();
        assert!(!can_follow(&task));
        assert!(
            handle(
                &db,
                &Control::default(),
                Request::Interrupt {
                    target: (&task).into(),
                    text: "Use the other folder".into()
                }
            )
            .is_err()
        );
        assert_eq!(db.get(id).unwrap().updated, task.updated);
    }
    #[test]
    fn replay_or_wrong_target_cannot_redirect_an_active_task() {
        let db = memory();
        let (ctl, driver, id) = running(&db, report());
        let target = Target::from(&db.get(id).unwrap());
        let other = db.enqueue(&report()).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='paused' WHERE id=?", [other])
            .unwrap();
        let correct = |target| {
            handle(
                &db,
                &ctl,
                Request::Interrupt {
                    target,
                    text: "Use a shorter title".into(),
                },
            )
        };
        assert!(correct(Target::from(&db.get(other).unwrap())).is_err());
        assert!(!driver.stopped());
        let mut job = db.get(id).unwrap().task;
        job.steps.push("Entered the title".into());
        db.checkpoint(id, &job, "running").unwrap();
        assert!(correct(target).is_err());
        let target = Target::from(&db.get(id).unwrap());
        handle(&db, &ctl, Request::Compose(target)).unwrap();
        assert!(driver.held());
        correct(target).unwrap();
        assert!(driver.stopped() && !driver.held());
        assert!(correct(target).is_err());
        assert!(ctl.active.lock().unwrap().take().unwrap().retired);
        assert!(db.checkpoint(id, &job, "done").is_err());
        let job = db.get(id).unwrap().task;
        assert_eq!(job.steps, ["Entered the title"]);
        assert_eq!(job.mode, Mode::Ask);
        assert_eq!(job.goal.matches("User correction").count(), 1);
        assert_eq!(db.get(other).unwrap().state, "paused");
    }
    #[test]
    fn follow_up_discards_the_previous_presentation_before_restarting() {
        let db = memory();
        let ctl = Control::default();
        let bounds = frame();
        let obs = skyhand_core::Observation {
            app: "Editor".into(),
            window: bounds.window,
            frame: Some(bounds.frame),
            width: bounds.display_width,
            height: bounds.display_height,
            ..Default::default()
        };
        let mut task = Task {
            manual_resume: true,
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        task.summary = "Draft is open".into();
        task.presentation = skyhand_core::Presentation::new(&obs, &task.summary, &task.goal, None);
        db.checkpoint(id, &task, "done").unwrap();
        let completed = db.get(id).unwrap();
        assert!(completed.task.presentation.is_some());
        let question = Request::Question {
            target: (&completed).into(),
            text: "What about the other one?".into(),
        };
        handle(&db, &ctl, question).unwrap();
        let saved: String = db
            .conn
            .query_row("SELECT data FROM tasks WHERE id=?", [id], |r| r.get(0))
            .unwrap();
        let restarted: Task = serde_json::from_str(&saved).unwrap();
        assert!(restarted.presentation.is_none());
        assert!(restarted.query_from_done && restarted.summary.is_empty());
    }

    #[test]
    fn completed_and_paused_follow_ups_are_revision_bound_and_preserve_history() {
        let db = memory();
        let ctl = Control::default();
        let task = Task {
            mode: Mode::Guide,
            steps: vec!["Located the editor".into()],
            summary: "Previous result".into(),
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        let other = db.enqueue(&report()).unwrap();
        db.conn
            .execute("UPDATE tasks SET state='paused'", [])
            .unwrap();
        for state in ["paused", "done"] {
            db.conn
                .execute("UPDATE tasks SET state=? WHERE id=?", (state, id))
                .unwrap();
            let target = Target::from(&db.get(id).unwrap());
            let send = || {
                handle(
                    &db,
                    &ctl,
                    Request::Interrupt {
                        target,
                        text: "Point to the toolbar".into(),
                    },
                )
            };
            send().unwrap();
            assert!(send().is_err());
            let continued = db.get(id).unwrap();
            assert_eq!(continued.state, "restart");
            assert_eq!(continued.task.steps, task.steps);
            assert_eq!(continued.task.mode, Mode::Guide);
            assert!(continued.task.summary.is_empty());
            assert_eq!(db.get(other).unwrap().task.goal, report().goal);
        }
        db.conn
            .execute("UPDATE tasks SET state='done' WHERE id=?", [id])
            .unwrap();
        db.conn
            .execute("UPDATE tasks SET updated=0 WHERE id=?", [id])
            .unwrap();
        assert!(!can_follow(&db.get(id).unwrap()));
    }
    #[test]
    fn exit_preserves_schedules_and_emergency_stop_closes_the_mic() {
        let db = memory();
        let ctl = Control::default();
        let scheduled = db
            .enqueue(&Task {
                unattended: true,
                ..report()
            })
            .unwrap();
        let interactive = db.enqueue(&report()).unwrap();
        handle(&db, &ctl, Request::Listening(true)).unwrap();
        let exited = handle(&db, &ctl, Request::Exit).unwrap();
        assert!(!exited.activity.microphone);
        assert_eq!(db.get(interactive).unwrap().state, "stopped");
        assert_eq!(db.get(scheduled).unwrap().state, "queued");
        handle(&db, &ctl, Request::Listening(true)).unwrap();
        let halted = handle(&db, &ctl, Request::Halt).unwrap();
        assert!(
            !halted.activity.microphone && !halted.activity.playback && !halted.activity.capture
        );
        assert_eq!(db.get(scheduled).unwrap().state, "stopped");
        assert!(handle(&db, &ctl, Request::Listening(true)).is_err());
    }
    #[test]
    fn nothing_starts_during_a_hold() {
        let db = memory();
        let ctl = Control::default();
        let pause = || handle(&db, &ctl, Request::Pause);
        assert!(pause().err().unwrap().to_string().contains("Nothing"));
        assert!(matches!(ctl.held(), Hold::No));
        let task = Task {
            spoken: true,
            ..report()
        };
        let id = db.enqueue(&task).unwrap();
        pause().unwrap();
        assert!(matches!(ctl.held(), Hold::Paused(_)));
        handle(&db, &ctl, Request::Resume((&db.get(id).unwrap()).into())).unwrap();
        // The user took the mouse. Idle time alone does not bring it back.
        db.conn
            .execute("UPDATE tasks SET state='paused'", [])
            .unwrap();
        assert!(next_task(&db, 500., 60).unwrap().is_none());
        handle(&db, &ctl, Request::Resume((&db.get(id).unwrap()).into())).unwrap();
        assert_eq!(next_task(&db, 0., 60).unwrap().unwrap().id, id);
        // The app disappeared while the user was talking.
        handle(&db, &ctl, Request::Hold).unwrap();
        assert!(!ctl.abandoned());
        *ctl.hold.lock().unwrap() = Hold::Speaking(Instant::now() - Duration::from_secs(4));
        assert!(ctl.abandoned());
        *ctl.ui.lock().unwrap() = Some(Instant::now());
        assert!(!ctl.abandoned());
        // The end of a sentence got lost on the way.
        *ctl.hold.lock().unwrap() = Hold::Speaking(Instant::now() - Duration::from_secs(61));
        assert!(ctl.abandoned());
        handle(&db, &ctl, Request::Hold).unwrap();
        assert!(!ctl.abandoned());
        // Submitting what was said ends the hold.
        let submit = Request::Submit {
            goal: "Open Safari".into(),
            mode: Mode::Control,
            commands: true,
            spoken: true,
            focus_ms: 0,
            speech_ms: 0,
            fallback: None,
        };
        handle(&db, &ctl, submit).unwrap();
        assert!(matches!(ctl.held(), Hold::No));
    }

    #[test]
    fn new_work_wakes_the_worker() {
        let ctl = Control::default();
        let other = ctl.clone();
        let start = Instant::now();
        let waiting = thread::spawn(move || other.wait(Duration::from_secs(20)));
        ctl.wake();
        waiting.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
