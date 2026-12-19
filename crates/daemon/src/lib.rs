//! The socket owns queue mutations. Only the worker executes model steps.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use skyhand_core::{
    Mode, Task, VERSION,
    safety::Arbiter,
    store::{Record, Settings, Store, home, home_path},
};
use skyhand_session::{
    lock,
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
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
mod files;
pub mod login;
pub const PDF_RULE: &str = "Move PDFs from Downloads to ~/Documents/PDFs";
#[derive(Serialize, Deserialize, Debug)]
pub enum Request {
    Ping,
    /// End the agent so that a newer version can replace it. Refused mid-task.
    Quit,
    Status,
    Submit {
        goal: String,
        mode: Mode,
        #[serde(default)]
        commands: bool,
        #[serde(default)]
        spoken: bool,
    },
    Review {
        id: i64,
        approve: bool,
        updated: i64,
    },
    Stop,
    /// Stop, and refuse new work until `Unlock`.
    Halt,
    /// The user turned control back on after an emergency stop.
    Unlock,
    Interrupt(String),
    /// Continue the running task in another mode.
    Switch(Mode),
    /// Whether the app has the microphone on.
    Listening(bool),
    Schedule(String, String),
    Remove(i64),
}
#[derive(Default, Serialize, Deserialize)]
pub struct Status {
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
}
impl Status {
    /// An update replaces the files, but the agent keeps running the old code.
    /// Let it finish its current task first.
    pub fn outdated(&self) -> bool {
        self.version != VERSION && !self.jobs.iter().any(|job| job.state == "running")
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
    writeln!(stream, "{}", serde_json::to_string(&(key, req))?)?;
    let reply: Status = serde_json::from_reader(stream.take(16 * 1024 * 1024))?;
    if let Some(e) = reply.error {
        bail!("{e}")
    }
    Ok(reply)
}

/// Installer probe. Never starts a worker, stops a task, or creates a profile.
/// A leftover socket or endpoint alone is not evidence of a running agent.
pub fn quit_if_idle() -> Result<()> {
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
    let reply = request(Request::Quit);
    if stopped()? {
        return Ok(());
    }
    let status = reply.context("Close the previous Skyhand agent before updating")?;
    ensure!(
        !status.jobs.iter().any(|job| job.state == "running"),
        "Wait for Skyhand to finish the current task"
    );
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(50));
        if stopped()? {
            return Ok(());
        }
    }
    bail!("Skyhand agent is still running")
}

pub fn start() -> Result<()> {
    if let Ok(status) = request(Request::Ping) {
        if !status.outdated() {
            return Ok(());
        }
        quit_if_idle()?;
    }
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
    for _ in 0..60 {
        thread::sleep(Duration::from_millis(60));
        if request(Request::Ping).is_ok_and(|s| s.version == VERSION) {
            return Ok(());
        }
    }
    bail!("Background agent failed to start")
}
#[derive(Clone, Default)]
struct Control {
    active: Arc<Mutex<Option<Active>>>,
    ui: Arc<Mutex<Option<Instant>>>,
    session: Controller,
    wake: Arc<(Mutex<bool>, Condvar)>,
}
impl Control {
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
    mode: Mode,
    change: Option<Change>,
}
/// What the user changed while the task was running. It restarts with it.
enum Change {
    Correction(String),
    Mode(Mode),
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
fn stop(db: &Store, active: &mut Option<Active>, session: &Controller) -> Result<()> {
    if let Some(task) = active {
        task.change = None;
        task.driver.interrupt(true);
    }
    session.stop();
    db.conn.execute("UPDATE tasks SET state='stopped' WHERE state IN ('queued','paused','running','approval','approved','restart')",[])?;
    Ok(())
}
fn handle(db: &Store, ctl: &Control, req: Request) -> Result<Status> {
    match req {
        Request::Ping => {}
        Request::Quit => {
            return Ok(Status {
                version: VERSION.into(),
                ..Default::default()
            });
        }
        Request::Stop => stop(db, &mut ctl.active.lock().unwrap(), &ctl.session)?,
        Request::Halt => {
            // Stop first. Saving the lock can fail, and stopping must not.
            let stopped = stop(db, &mut ctl.active.lock().unwrap(), &ctl.session);
            lock::halt(db)?;
            stopped?
        }
        Request::Unlock => lock::reactivate(db)?,
        Request::Listening(on) => ctl.session.microphone(on),
        Request::Switch(mode) => {
            let mut active = ctl.active.lock().unwrap();
            if let Some(task) = active.as_mut()
                && task.mode != mode
                && !task.driver.stopped()
                && db.get(task.id)?.state == "running"
            {
                task.change(Change::Mode(mode), &ctl.session);
            }
        }
        Request::Submit {
            goal,
            mode,
            commands,
            spoken,
        } => {
            ensure!(!db.locked()?, lock::EMERGENCY);
            db.enqueue(&Task {
                goal,
                mode,
                spoken,
                // Keep a local submission local even if preferences change
                // while it is waiting in the queue.
                brain: if commands {
                    skyhand_core::COMMANDS.into()
                } else {
                    String::new()
                },
                ..Task::default()
            })?;
            ctl.wake();
        }
        Request::Interrupt(text) => {
            ensure!(
                !text.is_empty() && text.len() <= 2048,
                "Invalid instruction"
            );
            let mut active = ctl.active.lock().unwrap();
            let task = active.as_mut().context("No active task")?;
            ensure!(
                !task.driver.stopped() && db.get(task.id)?.state == "running",
                "Task is no longer running"
            );
            task.change(Change::Correction(text), &ctl.session);
        }
        Request::Review {
            id,
            approve,
            updated,
        } => {
            ensure!(!approve || !db.locked()?, lock::EMERGENCY);
            let next = if approve { "approved" } else { "denied" };
            ensure!(
                db.conn.execute(
                    "UPDATE tasks SET state=?1 WHERE id=?2 AND state IN ('approval','paused')
                 AND updated>(unixepoch('subsec')-86400)*1000 AND updated=?3",
                    (next, id, updated)
                )? == 1,
                "This request expired or was already resolved"
            );
            db.log(id, next)?;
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
        jobs: db.list()?,
        schedules: db.schedules()?,
        error: None,
        version: VERSION.into(),
        phase: ctl.session.phase(),
        activity: ctl.session.activity(),
        locked: db.locked()?,
    })
}
fn incoming(mut stream: Stream, token: &str, db: &Store, ctl: &Control) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(32768)).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "Incomplete or oversized request");
    let (key, req): (String, Request) = serde_json::from_str(&line)?;
    ensure!(key == token, "Invalid capability");
    // Keep the worker from claiming queued work between the idle check and
    // exit. A rejected request must leave the active task untouched.
    let quit = matches!(req, Request::Quit).then(|| ctl.active.lock().unwrap());
    let result = if quit.as_deref().is_some_and(Option::is_some) {
        Err(anyhow::anyhow!(
            "Wait for Skyhand to finish the current task"
        ))
    } else {
        handle(db, ctl, req)
    };
    let status = result.unwrap_or_else(|e| Status {
        error: Some(e.to_string()),
        ..Default::default()
    });
    stream.write_all(&serde_json::to_vec(&status)?)?;
    if quit.is_some() && status.error.is_none() {
        std::process::exit(0)
    }
    Ok(())
}
fn recover(db: &Store) -> Result<()> {
    db.conn
        .execute("UPDATE tasks SET state='restart' WHERE state='running'", [])?;
    expire(db)?;
    Ok(())
}
fn expire(db: &Store) -> Result<()> {
    let expired = db
        .conn
        .prepare(
            "SELECT id FROM tasks WHERE state IN ('approval','approved','paused')
         AND updated<=(unixepoch('subsec')-86400)*1000",
        )?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for id in expired {
        let r = db.get(id)?;
        let mut t = r.task;
        t.summary = format!(
            "Expired after 24 hours. Held {}",
            t.held.as_ref().map_or("action", |a| a.target.as_str())
        );
        db.conn.execute(
            "UPDATE tasks SET data=?1,state='expired' WHERE id=?2 AND state IN ('approval','approved','paused')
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
    let attached = session.attach();
    {
        let mut active = ctl.active.lock().unwrap();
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
            mode: session.task.mode,
            change: None,
        });
    }
    // A disabled rule must never fall through to an unconstrained AI task.
    if session.task.goal.trim().eq_ignore_ascii_case(PDF_RULE) && session.task.mode == Mode::Control
    {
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
        match change {
            Change::Correction(text) => session
                .task
                .goal
                .push_str(&format!("\nUser correction: {text}")),
            Change::Mode(mode) => session.task.mode = mode,
        }
        session.task.held = None;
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
        && session.settings.voice
        && !session.task.spoken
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
        if r.state == "paused" && (r.task.held.is_some() || idle < 4.) {
            continue;
        }
        return Ok(Some(r));
    }
    Ok(None)
}

fn worker(ctl: Control) -> Result<()> {
    let db = Store::open()?;
    loop {
        let prefs = db.settings()?;
        let idle = skyhand_actuation::idle_seconds();
        let ready = next_task(&db, idle, prefs.idle)?;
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
    let ctl = Control::default();
    let child = ctl.clone();
    let work = thread::spawn(move || worker(child));
    let watchdog = ctl.clone();
    thread::spawn(move || {
        let db = watchdog_db;
        let mut last = Instant::now() - Duration::from_secs(5);
        let mut halted = false;
        loop {
            if work.is_finished() {
                std::process::exit(1)
            }
            {
                let mut active = watchdog.active.lock().unwrap();
                let before = std::mem::replace(&mut halted, lock::halted());
                if (halted && !before)
                    || active
                        .as_ref()
                        .is_some_and(|a| a.driver.stopped() && a.change.is_none())
                {
                    let _ = stop(&db, &mut active, &watchdog.session);
                }
            }
            if last.elapsed() > Duration::from_secs(3) {
                let app = skyhand_perception::frontmost()
                    .map(|(_, name)| name)
                    .unwrap_or_default();
                let _ = db.tick(&app);
                let _ = expire(&db);
                // Work that comes due during an emergency stop must not all
                // start at once when the user turns control back on.
                if db.locked().unwrap_or(true) {
                    let _ = stop(&db, &mut watchdog.active.lock().unwrap(), &watchdog.session);
                }
                // The app is gone, and its microphone with it.
                if !ui_running(&watchdog) {
                    watchdog.session.microphone(false);
                }
                last = Instant::now();
            }
            thread::sleep(Duration::from_millis(40));
        }
    });
    for stream in listener.incoming() {
        incoming(stream?, &secret, &db, &ctl).ok();
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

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
            mode: Mode::Control,
            change: None,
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
