#![cfg_attr(windows, windows_subsystem = "windows")]
mod access;
mod answer;
mod badge;
mod bar;
mod chat;
mod downloads;
mod experience;
mod field;
mod native;
mod position;
mod selection;
mod shortcuts;
mod ui;
mod views;
use anyhow::Result;
use field::Field;
use gpui::{
    Action, AnyWindowHandle, App, AssetSource, Bounds, ClickEvent, Context, Div, Entity,
    FocusHandle, Focusable, FontWeight, Global, KeyBinding, KeyDownEvent, Menu, MenuItem,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, OsAction, PathPromptOptions, Pixels,
    Role, ScrollHandle, SharedString, SystemMenuType, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowDecorations, WindowKind,
    WindowOptions, actions, div, point, prelude::*, px, size,
};
use skyhand_brains::commands::{Spoken, complete, launch_action, replacement, spoken};
use skyhand_core::{
    COMMANDS, Mode, PRODUCT, Task as Job,
    store::{Record, Settings, Store},
};
use skyhand_daemon::{Request, Status, Target, can_follow, request};
use skyhand_inference::voice::{self, Voice, Words};
use skyhand_session::{lock::EMERGENCY, ordered, state::Phase};
use skyhand_skills::{Skill, servers, servers::Server};
use std::{
    borrow::Cow,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

actions!(
    skyhand,
    [
        About,
        Preferences,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        NewTask,
        CloseWindow,
        StartTask,
        StopTask,
        FloatingBar,
        Dictate,
        VoiceControl,
        ShowInbox,
        ShowSchedules,
        ShowBrains,
        ShowPermissions,
        ShowSkills,
        Minimize,
        Zoom,
        Website,
        FocusNext,
        FocusPrevious
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    More,
    Permissions,
    Brains,
    Skills,
    Tasks,
    Settings,
    Inbox,
    Schedules,
}
#[derive(Clone)]
struct Choice {
    id: String,
    model: String,
    local: bool,
}
impl From<skyhand_brains::Provider> for Choice {
    fn from(provider: skyhand_brains::Provider) -> Self {
        Self {
            id: provider.id,
            model: provider.model,
            local: provider.local,
        }
    }
}
impl Choice {
    fn label(&self) -> String {
        match self.id.as_str() {
            "codex" => "Codex".into(),
            "claude" => "Claude".into(),
            "openai" => "OpenAI".into(),
            s => s.to_string(),
        }
    }
}
struct Scan {
    brains: Vec<Choice>,
    access: [bool; 5],
    speech: bool,
    microphones: Vec<String>,
    skills: Vec<Skill>,
    servers: Vec<Server>,
}
impl Scan {
    fn run(prefs: &Settings, discover: bool, skills: bool) -> Self {
        let brains = ordered(
            if discover {
                skyhand_brains::discover(prefs.local_only)
            } else {
                Vec::new()
            },
            &prefs.order,
            &prefs.pinned,
            |p| &p.id,
        )
        .into_iter()
        .map(Choice::from)
        .collect();
        // Read the grants after potentially slow provider discovery.
        let (mic, notes) = native::extra_status();
        let (screen, ax) = skyhand_perception::permissions();
        Self {
            brains,
            access: [
                screen,
                ax,
                skyhand_actuation::monitoring_permission(),
                mic,
                notes,
            ],
            speech: voice::ready(),
            microphones: if mic || !cfg!(target_os = "macos") {
                voice::microphones()
            } else {
                Vec::new()
            },
            skills: if skills {
                skyhand_skills::find()
            } else {
                vec![]
            },
            servers: if skills { servers::find() } else { vec![] },
        }
    }
}
/// Voice control, while it is on.
struct Ear {
    /// Delivers what the microphone picks up. Dropping it ends that.
    _events: gpui::Task<()>,
    /// The engine is loaded and the microphone is on.
    ready: bool,
    /// What the user is saying right now.
    words: Option<String>,
}
/// How long a task that waits can be what the user talks about.
const RECENT: Duration = Duration::from_secs(600);

fn reviewable(record: &Record) -> bool {
    let task = &record.task;
    task.held.is_some()
        && task.in_flight.is_none()
        && task.question.is_none()
        && task.query.is_none()
        && !task.query_from_done
        && task.answer.is_none()
        && std::time::UNIX_EPOCH.elapsed().is_ok_and(|now| {
            // Match the daemon's 24-hour review deadline.
            record.updated > now.saturating_sub(Duration::from_secs(86400)).as_millis() as i64
        })
}

/// A takeover before dispatch leaves an unsent action paused. Continue
/// cannot authorize it. Show its exact review again without changing the
/// stored state, approval, or revision checked by the daemon.
fn show_paused_reviews(jobs: &mut [Record]) {
    for record in jobs {
        if record.state == "paused" && reviewable(record) {
            record.state = "approval".into();
        }
    }
}

/// Requests for the agent, in the order in which the user made them.
type Outbox = mpsc::Sender<(
    Request,
    Arc<AtomicBool>,
    async_channel::Sender<Result<Status>>,
)>;

// Launch Services and its equivalents can open these destinations even
// when the front app has no windows. The session still enforces policy.
fn direct_launch(req: &Request) -> bool {
    match req {
        // The local command verifies and focuses the named Settings app.
        // Don't activate some unrelated window behind the bar first.
        Request::Start {
            goal,
            commands: true,
            mode: Mode::Control,
            region: None,
            resume_window: None,
            fallback: None,
            ..
        } if skyhand_brains::commands::close_settings(goal) => true,
        Request::Start {
            goal,
            commands: true,
            mode: Mode::Control,
            region: None,
            ..
        }
        | Request::Replace {
            command: Some((goal, Mode::Control)),
            ..
        }
        | Request::Interrupt { text: goal, .. } => launch_action(goal).is_some(),
        _ => false,
    }
}

/// A stop can arrive while the previous app is regaining focus. Invalidate
/// requests still in transit before letting the daemon begin any new work.
fn dispatch(req: Request, cancelled: &AtomicBool) -> Result<Status> {
    let focus = matches!(
        req,
        Request::Start { .. }
            | Request::Review { approve: true, .. }
            | Request::Resume(_)
            | Request::Framed { .. }
            | Request::Question { .. }
            | Request::Interrupt { .. }
            | Request::Replace {
                command: Some(_),
                ..
            }
    );
    if focus {
        anyhow::ensure!(!cancelled.load(Ordering::SeqCst), "Cancelled");
        if !direct_launch(&req) {
            skyhand_perception::prepare(true)?;
            if let Request::Start {
                resume_window: Some(window),
                ..
            } = &req
            {
                anyhow::ensure!(
                    skyhand_perception::front_window()? == *window,
                    "The window changed. Return to your app and send your request again."
                );
            }
        }
        anyhow::ensure!(!cancelled.load(Ordering::SeqCst), "Cancelled");
    }
    request(req)
}

struct Panel {
    stage: badge::Stage,
    chat: chat::Chat,
    schedule_goal: Entity<Field>,
    experience: experience::Experience,
    page: Page,
    mode: Mode,
    /// A separate draft can never accidentally be submitted as a new task.
    follow: Entity<Field>,
    editing: Option<Target>,
    /// Bind utterances before transcription, including overlapping phrases.
    utterances: std::collections::VecDeque<(Option<Target>, Instant)>,
    speech_ms: u64,
    /// What the session is doing, reported by the agent.
    phase: Phase,
    /// An emergency stop is on.
    locked: bool,
    task: Entity<Field>,
    key: Entity<Field>,
    filter: Entity<Field>,
    prefs: Settings,
    prefs_loaded: bool,
    scan: Scan,
    agent_access: access::AgentAccess,
    download: Option<downloads::Download>,
    status: String,
    jobs: Vec<Record>,
    /// Set to true to stop dictation or voice control, whichever is running.
    mic: Option<Arc<AtomicBool>>,
    control: Option<Ear>,
    resume_voice: bool,
    /// The last voice command or its result, for the floating bar.
    heard: String,
    outbox: Outbox,
    poll_now: async_channel::Sender<()>,
    cancelled: Arc<AtomicBool>,
    #[cfg(test)]
    sent: std::cell::RefCell<Vec<String>>,
    busy: bool,

    /// Ignore command replies from before Stop, Exit or the emergency lock.
    epoch: u64,
    checking: bool,
    scan_id: u64,
    tray: Option<native::Tray>,
    main: AnyWindowHandle,

    api: String,
    cron: Entity<Field>,
    /// Where to get a skill, and an MCP server.
    skill: Entity<Field>,
    server: Entity<Field>,
    schedules: Vec<(i64, String, String)>,
    pending: bool,
    online: bool,
    // The first agent report establishes which approvals are already in Activity.
    notified: Option<std::collections::HashSet<(i64, i64)>>,
    tracking: Option<i64>,
    persist_seq: Arc<std::sync::atomic::AtomicU64>,
    /// The task open beside the inbox list.
    choice: Option<i64>,
    list: FocusHandle,
    focus: FocusHandle,
    /// Page, task list and task detail.
    scrolls: [ScrollHandle; 3],
    /// A scrollbar being dragged: its area, the starting pointer and content
    /// positions, and how far the content moves for each pixel.
    grab: Option<(usize, Pixels, Pixels, f32)>,
}
#[derive(Clone)]
enum Cmd {
    Visit(Page),
    Permission(usize),
    SetupControl,
    ReconnectControl,
    ForgetControl,
    Refresh,
    Chat(chat::Event),
    Submit,
    Compose(Target),
    ReviewDraft,
    FollowUp,
    Discard,
    Stop,
    Exit,
    Unlock,
    Mic,
    Control,
    Voice,
    Microphone(String),
    Sensitivity(f32),
    Download,
    CancelDownload,
    Local,
    Share(String),
    Pin(String),
    Api(String),
    SaveKey,
    Speed(f32),
    Idle(u64),
    SaveFilter,
    Example(&'static str),
    Compact,
    Expand,
    Review(Target, bool),

    Login,
    Schedule,
    Remove(i64),
    Builtin,
    Router,
    Spend(f64),
    Sort,
    /// Turn one skill on or off, or all of them.
    Skill(String),
    Skills(bool),
    AddSkill,
    SkillFolder,
    RemoveSkill(String),
    Server(String),
    AddServer,
    RemoveServer(String),
}
impl Panel {
    fn in_window(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_visibility(window, |s, visibility, _, cx| {
            if !visibility.is_visible() {
                s.indicator_hidden(cx);
            } else {
                s.stage.hidden = false;
                s.restore_voice(cx);
            }
        })
        .detach();
        let mut panel = Self::init(window.window_handle(), cx);
        panel.stage.hidden = !window.is_visible();
        panel
    }

    fn init(main: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        let (outbox, requests) =
            mpsc::channel::<(Request, Arc<AtomicBool>, async_channel::Sender<_>)>();
        let (poll_now, wake) = async_channel::bounded(1);
        let mut panel = Self {
            stage: Default::default(),
            chat: Default::default(),
            schedule_goal: cx.new(|cx| Field::new("What should run automatically?", false, cx)),
            experience: Default::default(),
            main,
            page: Page::Tasks,
            mode: Mode::default(),
            follow: cx.new(|cx| Field::new("What should change?", false, cx)),
            editing: None,
            utterances: Default::default(),
            speech_ms: 0,

            phase: Phase::default(),
            locked: false,
            task: cx.new(Field::prompt),
            key: cx.new(|cx| Field::new("Paste an API key", true, cx)),
            filter: cx.new(|cx| Field::new("Apps to block, separated by commas", false, cx)),
            prefs: Settings::default(),
            prefs_loaded: cx.is_test(),
            download: None,
            agent_access: Default::default(),
            scan: Scan {
                access: [false; 5],
                brains: vec![],
                speech: false,
                microphones: vec![],
                skills: vec![],
                servers: vec![],
            },
            status: "Opening…".into(),
            jobs: vec![],
            mic: None,
            control: None,
            resume_voice: false,
            heard: String::new(),
            outbox,
            poll_now,
            cancelled: Default::default(),
            #[cfg(test)]
            sent: Default::default(),
            busy: false,

            epoch: 0,
            checking: true,
            scan_id: 0,
            tray: None,

            api: "openai".into(),
            cron: cx.new(|cx| Field::new("0 8 * * 1-5", false, cx)),
            skill: cx.new(|cx| Field::new("GitHub link or owner/repo", false, cx)),
            server: cx.new(|cx| Field::new("https://… or npx -y package", false, cx)),
            schedules: vec![],
            pending: false,
            online: false,
            notified: Default::default(),
            tracking: None,
            persist_seq: Default::default(),
            choice: None,
            list: cx.focus_handle(),
            focus: cx.focus_handle(),
            scrolls: Default::default(),
            grab: None,
        };
        cx.observe(&panel.task, |s, _, cx| s.draft_changed(cx))
            .detach();
        if cx.is_test() {
            panel.agent_access.report(Some([true, true]));
            panel.status.clear();
            panel.checking = false;
            return panel;
        }
        panel.begin_experience(cx);
        std::thread::spawn(move || {
            for (req, cancelled, reply) in requests {
                let _ = reply.try_send(dispatch(req, &cancelled));
            }
        });
        cx.on_app_quit(|s, _| {
            if s.voice_left_on() && native::microphone_allowed() {
                // Consumed by the next visible UI only. No audio, command,
                // live connection or running job is stored here.
                let _ = Store::remember_voice_for_reopen();
            }
            s.download = None;
            s.clear_answer();
            s.end_experience();
            s.end_voice_stream();
            if let Some(stop) = s.mic.take() {
                stop.store(true, Ordering::SeqCst);
            }
            skyhand_daemon::stop_for_app();
            voice::finish();
            async {}
        })
        .detach();
        panel.tray = native::install().ok();
        panel.work(
            cx,
            || {
                let db = Store::open()?;
                let prefs = db.app_settings()?;
                let resume = db.take_voice_for_reopen().unwrap_or(false);
                // A restored listener loads its own engine. Racing a second
                // copy through GPU initialization slows down a cold launch.
                if !resume {
                    std::thread::spawn(voice::prepare);
                }
                // A slow connection scan must not look like missing access
                // or a missing speech download on the first command.
                let (screen, ax) = skyhand_perception::permissions();
                let access = [
                    screen,
                    ax,
                    skyhand_actuation::monitoring_permission(),
                    native::microphone_allowed(),
                    false,
                ];
                // The first voice request can arrive while the full provider
                // scan is probing local servers. This pin only checks files.
                let builtin = if matches!(prefs.pinned.as_str(), "" | "builtin") {
                    skyhand_brains::discover_for_task(true, "builtin")
                        .into_iter()
                        .next()
                } else {
                    None
                };
                Ok((prefs, db.list(), access, voice::ready(), resume, builtin))
            },
            |s, (prefs, jobs, access, speech, resume, builtin), cx| {
                s.filter
                    .update(cx, |f, cx| f.set(prefs.policy.deny.join(", "), cx));
                s.prefs = prefs;
                s.scan.access = access;
                s.scan.speech = speech;
                if let Some(provider) = builtin
                    && s.scan.brains.is_empty()
                {
                    s.scan.brains.push(provider.into());
                }
                s.resume_voice = resume && !s.locked && s.epoch == 0;
                s.prefs_loaded = true;
                s.refresh_experience();
                // A live status may have already arrived while reading the
                // profile. Do not replace it with an older history snapshot.
                if s.status == "Opening…" {
                    s.status.clear();
                }
                if s.notified.is_none() {
                    match jobs {
                        Ok(mut jobs) => {
                            show_paused_reviews(&mut jobs);
                            s.jobs = jobs;
                        }
                        Err(error) => s.status = error.to_string(),
                    }
                }
                s.refresh(cx);
                if std::env::args().nth(1).as_deref() == Some("--setup-control") {
                    s.offer_control(cx);
                }
                s.restore_voice(cx);
            },
        );
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                if this
                    .update(cx, |s, cx| {
                        if let Some(action) = s.tray.as_ref().and_then(|t| t.poll()) {
                            match action.as_str() {
                                "quit" => cx.quit(),
                                "open" => s.open(cx),
                                "inbox" => {
                                    s.show_inbox();
                                    s.open(cx)
                                }
                                "stop" => s.stop(cx),
                                _ => {
                                    let parts: Vec<_> = action.split(':').collect();
                                    if let [choice, id, stamp] = parts.as_slice()
                                        && let (Ok(id), Ok(updated)) =
                                            (id.parse::<i64>(), stamp.parse::<i64>())
                                        && s.jobs.iter().any(|r| {
                                            r.id == id
                                                && r.updated == updated
                                                && r.state == "approval"
                                                && reviewable(r)
                                        })
                                    {
                                        s.send(
                                            Request::Review {
                                                id,
                                                updated,
                                                approve: *choice == "approve",
                                            },
                                            cx,
                                        );
                                    }
                                }
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let mut repair = false;
            loop {
                let status = cx
                    .background_executor()
                    .spawn(async move {
                        if repair {
                            // An agent may have become busy, or gained access,
                            // since the last poll. Its next report is decisive.
                            let _ = skyhand_daemon::restart_for_permissions();
                        }
                        if let Ok(r) = request(Request::Status)
                            && !r.outdated()
                        {
                            return Ok(r);
                        }
                        skyhand_daemon::start_for_app()?;
                        let status = request(Request::Status)?;
                        anyhow::ensure!(
                            !status.outdated(),
                            "Waiting for the updated Skyhand agent."
                        );
                        Ok(status)
                    })
                    .await;
                let poll = this.update(cx, |s, cx| {
                    if repair {
                        s.agent_access.finished_refresh();
                    }
                    match status {
                        Ok(reply) => {
                            s.online = true;
                            s.sync(reply, cx)
                        }
                        Err(e) => {
                            s.online = false;
                            s.status = e.to_string();
                            cx.notify()
                        }
                    }
                    (s.busy || s.tracking.is_some(), s.refresh_agent_if_needed())
                });
                let Ok((busy, next_repair)) = poll else { break };
                repair = next_repair;
                if repair {
                    continue;
                }
                // A new command shouldn't wait for the remainder of an idle
                // poll. Coalesce wakeups and keep only one status request in flight.
                let timer = cx
                    .background_executor()
                    .timer(Duration::from_millis(if busy { 100 } else { 650 }));
                wait_for_status(&wake, timer).await;
            }
        })
        .detach();
        panel
    }
    fn new_approvals(&mut self, jobs: &[Record]) -> Vec<(i64, i64, String)> {
        let first_report = self.notified.is_none();
        let seen = self.notified.get_or_insert_default();
        let mut new = Vec::new();
        for r in jobs {
            if r.state == "approval"
                && let Some(held) = &r.task.held
                && seen.insert((r.id, r.updated))
                && !self.locked
                && (!first_report || self.tracking == Some(r.id))
            {
                new.push((r.id, r.updated, views::approval_detail(held)));
            }
        }
        new
    }
    fn sync(&mut self, mut status: Status, cx: &mut Context<Self>) {
        show_paused_reviews(&mut status.jobs);
        self.agent_access.report(status.control_access);
        if status.locked && !self.locked {
            self.locked = true;
            self.cancel_local(cx);
        }
        self.refresh_experience();
        for (id, stamp, detail) in self.new_approvals(&status.jobs) {
            if !cx.is_test() {
                self.work(
                    cx,
                    move || native::approve_notification(id, stamp, &detail),
                    |_, _, _| {},
                );
            }
        }
        self.phase = status.phase;
        // The agent shows the microphone in its state. Correct it after a
        // change here, or after the agent restarts.
        self.restore_voice(cx);
        let listening = self.mic.is_some();
        if !self.locked && status.activity.microphone != listening {
            self.send(Request::Listening(listening), cx);
        }
        let running = status.jobs.iter().any(|r| r.state == "running");
        // If we opened while an interactive command was already running,
        // keep its next question or approval attached to that same command.
        if !self.locked
            && self.tracking.is_none()
            && !self.pending
            && self.editing.is_none()
            && let Some(live) = status
                .jobs
                .iter()
                .find(|r| !r.task.unattended && r.state == "running")
        {
            self.chat.thread = Some(live.id);
        }
        let done = self.tracking.and_then(|id| {
            status.jobs.iter().find(|r| {
                r.id == id
                    && !matches!(
                        r.state.as_str(),
                        "running" | "queued" | "approved" | "restart"
                    )
            })
        });
        self.busy = running || self.pending;
        let mut finished = None;
        if let Some(result) = done
            && self.editing.is_none()
        {
            self.tracking = None;
            finished = Some(Target::from(result));
            self.chat.thread = Some(result.id);
            self.choice = Some(result.id);
            if self.control.is_some() {
                self.heard = match (&result.task.held, result.state.as_str()) {
                    (Some(held), "approval") => views::approval_prompt(held),
                    _ => views::summary(&result.task).to_owned(),
                };
            }
        }
        self.jobs = status.jobs;
        self.continue_frame(cx);
        self.reconcile_answer(finished, cx);
        self.schedules = status.schedules;
        // Keep the open task in place when newer ones arrive, so that nothing
        // moves under the pointer on its way to a button.
        self.choice = self.picked().map(|i| self.jobs[i].id);
        cx.notify()
    }
    /// Open the inbox at the first task that needs an answer.
    fn show_inbox(&mut self) {
        self.clear_answer();
        self.page = Page::Inbox;
        self.choice = None;
        self.choice = self.picked().map(|i| self.jobs[i].id);
    }
    fn send(&self, req: Request, cx: &mut Context<Self>) {
        self.ask(req, cx, |_, _| {});
    }
    /// Send a request after all earlier ones. `done` runs once it succeeded.
    fn ask(
        &self,
        req: Request,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &Status) + 'static,
    ) {
        // Tests must not reach the agent of an installed Skyhand.
        #[cfg(test)]
        if cx.is_test() {
            return self.sent.borrow_mut().push(format!("{req:?}"));
        }
        let (tx, reply) = async_channel::bounded(1);
        let epoch = self.epoch;
        let starting = matches!(req, Request::Start { .. });
        let _ = self.outbox.send((req, self.cancelled.clone(), tx));
        let reply = async move {
            Ok(reply
                .recv()
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Agent disconnected"))))
        };
        self.after(reply, cx, move |s, result, cx| {
            if s.epoch != epoch {
                return;
            }
            if starting {
                s.pending = false;
            }
            match result {
                Ok(status) => {
                    done(s, &status);
                    if starting || s.tracking.is_some() {
                        let _ = s.poll_now.try_send(());
                    }
                    s.sync(status, cx);
                }
                Err(e) => {
                    s.status = e.to_string();
                    s.chat.frame_pending = None;
                }
            }
        });
    }
    fn work<T: Send + Sync + 'static>(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        let work = cx
            .background_executor()
            .scheduler_executor()
            .spawn_dedicated(move |_| async move { job() });
        self.after(work, cx, done);
    }
    fn after<T: 'static>(
        &self,
        result: impl Future<Output = Result<T>> + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(v) => done(s, v, cx),
                    Err(e) => {
                        s.status = e.to_string();
                        s.checking = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        let mut prefs = self.prefs.clone();
        self.scan_id += 1;
        let id = self.scan_id;
        // Optional providers are discovered when the user opens Brains.
        let discover = self.page == Page::Brains || prefs.pinned != COMMANDS;
        // Automatic discovery on launch must not touch credentials without consent.
        if self.page != Page::Brains && prefs.consent.is_empty() {
            prefs.local_only = true;
        }
        let skills = self.page == Page::Skills;
        self.work(
            cx,
            move || Ok(Scan::run(&prefs, discover, skills)),
            move |s, scan, _| {
                if s.scan_id == id {
                    s.scan = scan;
                    if matches!(s.chat.prompt,Some(chat::Prompt::Access(i)) if s.scan.access[i])
                        || matches!(s.chat.prompt, Some(chat::Prompt::Speech)) && s.scan.speech
                    {
                        s.chat.prompt = None;
                        s.status = "Access granted. Try your request again.".into();
                    }
                    s.checking = false;
                }
            },
        );
    }
    fn using_commands(&self) -> bool {
        self.prefs.pinned == COMMANDS
            || (self.prefs.pinned.is_empty()
                && !self
                    .scan
                    .brains
                    .iter()
                    .any(|p| p.local || self.prefs.consent.contains(&p.id)))
    }
    /// Whether a model is set up and may see the screen.
    fn ready(&self) -> bool {
        !self.using_commands()
            && self.scan.brains.iter().any(|b| {
                (self.prefs.pinned.is_empty() || self.prefs.pinned == b.id)
                    && (b.local || (!self.prefs.local_only && self.prefs.consent.contains(&b.id)))
            })
    }
    fn persist(&mut self, cx: &mut Context<Self>) {
        self.refresh_experience();
        // Tests must not change the settings of an installed Skyhand.
        if cx.is_test() || !self.prefs_loaded {
            return;
        }
        let prefs = self.prefs.clone();
        let revision = self.persist_seq.clone();
        let seq = revision.fetch_add(1, Ordering::SeqCst) + 1;
        self.work(
            cx,
            move || {
                let db = Store::open()?;
                let tx = db.conn.unchecked_transaction()?;
                tx.execute("UPDATE settings SET id=id WHERE id=1", [])?;
                if revision.load(Ordering::SeqCst) == seq {
                    db.save_preferences(&prefs)?;
                }
                tx.commit()?;
                Ok(())
            },
            |_, _, _| {},
        );
    }
    fn open(&mut self, cx: &mut Context<Self>) {
        let main = self.main;
        self.clear_answer();
        if self.page == Page::Tasks {
            self.begin_typing(cx);
        }
        let focus = (self.page == Page::Tasks).then(|| self.task.focus_handle(cx));
        cx.defer(move |cx| {
            cx.activate(true);
            let _ = main.update(cx, |_, window, cx| {
                window.activate_window();
                if let Some(handle) = focus {
                    window.focus(&handle, cx);
                }
            });
        });
        cx.notify()
    }
    /// The indicator lives on the bar during a task and otherwise on the
    /// main window. Losing that window ends sharing, even during setup.
    fn indicator_hidden(&mut self, cx: &mut Context<Self>) {
        self.stage.hidden = true;
        self.cancel_setup();
        self.clear_answer();
        if self.mic.is_some() {
            let resume = self.voice_left_on();
            self.end_listening(cx);
            self.resume_voice = resume;
            self.status = if resume {
                String::new()
            } else {
                "Microphone off.".into()
            };
        }
        if self.live_status().is_some() {
            self.stop_live();
            self.status = "Live sharing ended because its indicator was hidden.".into();
            cx.notify();
        }
    }
    fn compact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page = Page::Tasks;
        self.clear_answer();
        self.stage.expanded = false;
        if self.chat.draft.is_empty()
            && self.chat.region.is_none()
            && self.chat.frame_pending.is_none()
        {
            self.chat.target = None;
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn cancel_requests(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cancelled.store(true, Ordering::SeqCst);
        self.cancelled = Default::default();
        self.pending = false;
    }
    fn cancel_local(&mut self, cx: &mut Context<Self>) {
        self.clear_answer();
        self.stage.expanded = false;
        self.cancel_requests();
        self.cancel_selection(cx);
        self.chat = Default::default();
        self.mode = Mode::default();
        self.task.update(cx, |f, cx| f.set(String::new(), cx));
        self.tracking = None;
        self.busy = false;
        self.heard.clear();
        self.end_experience();
        self.end_listening(cx);
        self.dismiss_follow_up(cx);
        cx.notify()
    }
    fn stop(&mut self, cx: &mut Context<Self>) {
        // Queue cancellation before releasing a speech hold.
        self.send(Request::Stop, cx);
        self.cancel_local(cx);
        self.status = "Stop requested".into();
    }
    fn exit_session(&mut self, cx: &mut Context<Self>) {
        self.send(Request::Exit, cx);
        self.cancel_local(cx);
        self.page = Page::Tasks;
        self.status.clear();
        cx.notify()
    }
    /// Permission mode belongs to the user, independently of how they speak
    /// or type. End capture without changing the task's authority.
    fn end_listening(&mut self, cx: &mut Context<Self>) {
        self.resume_voice = false;
        self.end_voice_stream();
        self.experience.preview = None;
        self.utterances.clear();
        self.control = None;
        if let Some(stop) = self.mic.take() {
            stop.store(true, Ordering::SeqCst);
            // Nobody is left to finish a sentence that holds the task.
            self.send(Request::Listening(false), cx);
        }
    }
    /// Change what Skyhand may do, including a task that already runs.
    fn switch(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.chat.limit = Some(mode);
        self.chat.prompt = None;
        if (self.busy || self.tracking.is_some())
            && (mode != Mode::Control || self.control_allowed())
        {
            self.send(Request::Switch(mode), cx);
        }
    }
    // Dictation and Live sharing are never restored. Voice control uses a
    // new recording with an empty utterance queue once the bar is visible.
    fn voice_left_on(&self) -> bool {
        !self.locked
            && self.live_status().is_none()
            && (self.resume_voice || self.control.is_some() && self.mic.is_some())
    }
    fn take_voice_resume(&mut self) -> bool {
        if self.locked || self.prefs_loaded && (!self.scan.access[3] || !self.scan.speech) {
            self.resume_voice = false;
        }
        // Launching with --setup-control can briefly show a permission
        // check even if both grants are present. Wait for that check to
        // finish. Never reopen the microphone to answer a pending request.
        if !self.resume_voice
            || self.stage.hidden
            || !self.prefs_loaded
            || !self.online
            || self.chat.selecting
            || self.checking_access_only()
        {
            return false;
        }
        self.resume_voice = false;
        self.mic.is_none()
            && self.control.is_none()
            && self.live_status().is_none()
            && self.page == Page::Tasks
            && self.chat.prompt.is_none()
            && self.editing.is_none()
    }
    fn restore_voice(&mut self, cx: &mut Context<Self>) {
        if !self.take_voice_resume() || cx.is_test() || !native::microphone_allowed() {
            return;
        }
        self.heard.clear();
        self.listen(cx);
        let _ = self.poll_now.try_send(());
        cx.notify();
    }
    /// Turn voice control on or off.
    fn toggle_control(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.resume_voice = false;
        if self.mic.is_some() {
            self.end_listening(cx);
            return;
        }
        if self.locked {
            self.status = EMERGENCY.into();
            return;
        }
        if !self.prefs_loaded {
            self.status = "Opening…".into();
            return;
        }
        if !self.scan.speech {
            self.chat.prompt = Some(chat::Prompt::Speech);
            self.status = "Enable on-device speech recognition.".into();
            return;
        }
        if cfg!(target_os = "macos") && !cx.is_test() {
            self.scan.access[3] = native::microphone_allowed();
        }
        if cfg!(target_os = "macos") && !self.scan.access[3] {
            self.need_access(3);
            return;
        }
        self.chat.prompt = None;
        self.heard.clear();
        self.listen(cx);
        self.send(Request::Listening(true), cx);
        self.compact(window, cx);
        self.return_focus(cx);
    }
    /// Open the microphone for voice control. If it is open already, start
    /// again with the current settings.
    fn listen(&mut self, cx: &mut Context<Self>) {
        self.utterances.clear();
        let stream = self.voice_stream();
        let (stop, heard) = self.record(cx, move |stop, options, hear| {
            voice::control_stream(stop, options, complete, hear, stream)
        });
        if let Some(old) = self.mic.replace(stop.clone()) {
            old.store(true, Ordering::SeqCst);
        }
        let events = cx.spawn(async move |this, cx| {
            while let Ok(event) = heard.recv().await {
                if this
                    .update(cx, |s, cx| {
                        if s.owns_recording(&stop) {
                            s.hear(event, cx)
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| {
                if s.owns_recording(&stop) {
                    s.end_listening(cx)
                }
            });
        });
        self.control = Some(Ear {
            _events: events,
            ready: false,
            words: None,
        });
    }
    fn owns_recording(&self, flag: &Arc<AtomicBool>) -> bool {
        !self.locked
            && self
                .mic
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, flag))
    }
    /// Run `job` with the microphone. It sends what it hears through the
    /// channel, which closes at the end, and stops when the flag is set.
    fn record(
        &self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&AtomicBool, &voice::Options, &mut dyn FnMut(Voice)) -> Result<()>
        + Send
        + 'static,
    ) -> (Arc<AtomicBool>, async_channel::Receiver<Result<Voice>>) {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, heard) = async_channel::unbounded();
        let options = voice::Options {
            microphone: self.prefs.microphone.clone(),
            sensitivity: self.prefs.sensitivity,
        };
        let flag = stop.clone();
        // An audio stream has to stay on the thread that opened it. Tests do
        // without a microphone.
        if !cx.is_test() {
            std::thread::spawn(move || {
                let result = job(&flag, &options, &mut |event| {
                    let _ = tx.try_send(Ok(event));
                });
                if let Err(error) = result {
                    let _ = tx.try_send(Err(error));
                }
            });
        }
        (stop, heard)
    }
    /// Save a change to the microphone settings and use it right away.
    fn retune(&mut self, cx: &mut Context<Self>) {
        self.persist(cx);
        if self.control.is_some() {
            if !cx.is_test() && !native::microphone_allowed() {
                self.scan.access[3] = false;
                self.end_listening(cx);
                self.status = "Microphone off. Check Microphone in Permissions.".into();
                return;
            }
            self.listen(cx);
            // Whatever the user was saying is lost with the old recording.
            self.send(Request::Release, cx);
        }
    }
    /// Put dictated words in the task field as they are recognized.
    fn dictated(&mut self, event: Result<Voice>, cx: &mut Context<Self>) {
        match event {
            Ok(Voice::Ready) => self.status = "Listening…".into(),
            Ok(Voice::Partial(text)) => self.fill_draft(text, cx),
            Ok(Voice::Phrase { words, .. }) if !words.text.is_empty() => {
                self.fill_draft(words.text, cx);
                self.status = "Review your draft, then press Enter.".into();
            }
            Ok(_) => {}
            Err(error) => self.status = error.to_string(),
        }
        cx.notify();
    }
    fn accept_draft(
        &mut self,
        recording: &Arc<AtomicBool>,
        target: Option<Target>,
        event: Result<Voice>,
        cx: &mut Context<Self>,
    ) {
        if self.owns_recording(recording) && self.editing == target {
            self.dictated(event, cx);
        }
    }
    fn fill_draft(&mut self, text: String, cx: &mut Context<Self>) {
        let draft = if self.editing.is_some() {
            &self.follow
        } else {
            self.page = Page::Tasks;
            &self.task
        };
        draft.update(cx, |f, cx| f.set(text, cx));
    }
    /// Follow what the microphone picks up.
    fn hear(&mut self, event: Result<Voice>, cx: &mut Context<Self>) {
        let Some(ear) = &mut self.control else {
            return;
        };
        match event {
            Ok(Voice::Ready) => ear.ready = true,
            Ok(Voice::Speech) => {
                ear.words = Some(String::new());
                self.clear_answer();
                self.utterances
                    .push_back((self.voice_target(), Instant::now()));
                // Nothing may act until it is clear what the user wants.
                self.send(Request::Hold, cx);
            }
            Ok(Voice::Partial(text)) => {
                ear.words = Some(text.clone());
                self.preview_words(&text, cx);
            }
            Ok(Voice::Phrase { words, more }) => {
                self.experience.preview = None;
                ear.words = more.then(String::new);
                if !words.text.is_empty() {
                    self.obey(&words, cx);
                } else {
                    self.utterances.pop_front();
                }
                // This ends a hold but not a pause. See `Request::Release`.
                if self.control.is_some() {
                    let next = if more {
                        Request::Hold
                    } else {
                        Request::Release
                    };
                    self.send(next, cx);
                }
            }
            Err(error) => {
                self.end_listening(cx);
                self.status = error.to_string();
                self.open(cx);
            }
        }
        cx.notify();
    }
    /// Only this command can be paused, resumed or answered from the bar.
    fn subject(&self) -> Option<&Record> {
        self.current().filter(|r| {
            matches!(
                r.state.as_str(),
                "running" | "paused" | "approval" | "question"
            )
        })
    }
    fn voice_target(&self) -> Option<Target> {
        self.editing.or_else(|| {
            self.current()
                .filter(|r| {
                    matches!(
                        r.state.as_str(),
                        "running" | "question" | "approval" | "paused"
                    ) || can_follow(r)
                })
                .map(Target::from)
        })
    }
    fn follow_record(&self, target: Target) -> Option<&Record> {
        self.jobs
            .iter()
            .find(|r| Target::from(*r) == target && can_follow(r))
    }
    fn obey(&mut self, words: &Words, cx: &mut Context<Self>) {
        let text = words.text.trim();
        let (target, start) = self
            .utterances
            .pop_front()
            .unwrap_or_else(|| (self.voice_target(), Instant::now()));
        if chat::voice_noise(text) {
            return;
        }
        self.status.clear();
        self.speech_ms = start.elapsed().as_millis() as u64;
        if (!words.sure || text.len() > 2048 || text.chars().any(char::is_control))
            && !matches!(spoken(text), Spoken::Stop | Spoken::Halt | Spoken::Wait)
        {
            self.uncertain(text, cx);
            self.stage.expanded = true;
            return;
        }
        if !self.message(text, true, target, cx) && !self.heard.is_empty() {
            self.stage.expanded = true;
        }
    }
    /// Go on with a task that waits for the user.
    fn resume(&mut self, cx: &mut Context<Self>) {
        self.heard = match self.subject() {
            // Only a click approves an action.
            Some(Record { state, task, .. }) if state == "approval" => task
                .held
                .as_ref()
                .map_or_else(String::new, views::approval_prompt),
            Some(r) if r.state == "question" => r.task.question.clone().unwrap_or_default(),
            Some(r) => {
                let (id, goal, target) = (r.id, r.task.goal.clone(), Target::from(r));
                self.stage.expanded = false;
                self.ask(Request::Resume(target), cx, move |s, _| {
                    s.tracking = Some(id)
                });
                goal
            }
            None => "Nothing to continue".into(),
        };
    }
    fn replace_command(
        &mut self,
        target: Target,
        command: Option<(String, Mode)>,
        cx: &mut Context<Self>,
    ) {
        let command = command.filter(|(_, mode)| {
            self.chat.limit.is_none_or(|limit| *mode <= limit)
                && (*mode != Mode::Control || self.control_allowed())
        });
        self.heard = match &command {
            Some((goal, _)) => goal.clone(),
            None => "Say the whole command in the selected mode, such as “Click Search”.".into(),
        };
        self.tracking = None;
        self.stage.expanded = command.is_none();
        self.ask(
            Request::Replace {
                target,
                command,
                speech_ms: self.speech_ms,
            },
            cx,
            |s, reply| s.tracking = reply.submitted,
        );
    }
    fn dismiss_follow_up(&mut self, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.follow
                .update(cx, |field, cx| field.set(String::new(), cx));
        }
    }
    fn follow_up(&mut self, target: Target, text: String, cx: &mut Context<Self>) {
        let side = skyhand_brains::commands::side_question(&text);
        self.reply(target, text, side, cx);
    }
    /// Add skills from a folder or from GitHub, and turn them on.
    fn install(&mut self, source: String, cx: &mut Context<Self>) {
        self.status = "Adding skills…".into();
        let local_only = self.prefs.local_only;
        self.work(
            cx,
            move || skyhand_skills::install(&source, local_only),
            |s, added, cx| {
                s.status = match (added.skills.len(), added.kept.len()) {
                    (0, _) => "You already have these skills. Remove one to add it again.".into(),
                    (1, 0) => "Added 1 skill.".into(),
                    (n, 0) => format!("Added {n} skills."),
                    (n, kept) => {
                        format!("Added {n}. You already had {kept}, which stay as they were.")
                    }
                };
                s.prefs.skills.extend(added.skills);
                s.persist(cx);
                s.skill.update(cx, |f, cx| f.set(String::new(), cx));
                s.refresh(cx);
            },
        );
        cx.notify();
    }
    fn command(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        // Decide before dismissing any inline result, which may be the only
        // reason the bar is open.
        let cmd = if matches!(cmd, Cmd::Compact) && self.is_badge() {
            Cmd::Expand
        } else {
            cmd
        };
        if !matches!(cmd, Cmd::Refresh) {
            self.clear_answer();
            self.status.clear();
        }
        match cmd {
            Cmd::Expand => {
                self.begin_typing(cx);
                window.focus(&self.task.focus_handle(cx), cx);
            }
            Cmd::Visit(page) => {
                self.cancel_setup();
                if page == Page::Tasks {
                    self.stage.expanded = true;
                }
                if page == Page::Inbox {
                    self.show_inbox()
                }
                self.page = page;
                if page == Page::Tasks
                    && matches!(self.chat.prompt, Some(chat::Prompt::Connect))
                    && self.ready()
                {
                    self.chat.prompt = None;
                }
                let target = match page {
                    Page::Tasks => self.task.focus_handle(cx),
                    Page::Inbox => self.list.clone(),
                    _ => self.focus.clone(),
                };
                self.scrolls[0].set_offset(Default::default());
                window.focus(&target, cx);
                if matches!(
                    page,
                    Page::Brains | Page::Settings | Page::Skills | Page::Permissions
                ) && !cx.is_test()
                {
                    self.refresh(cx);
                }
            }
            Cmd::SetupControl => self.offer_control(cx),
            Cmd::ReconnectControl => self.agent_access.retry(),
            Cmd::ForgetControl => self.forget_control(cx),
            Cmd::Permission(i) => {
                self.work(cx, move || native::permission(i), |s, _, cx| s.refresh(cx))
            }
            Cmd::Refresh => self.refresh(cx),
            Cmd::Chat(event) => self.chat_event(event, window, cx),
            // An old unlocked status poll must never undo a newer emergency.
            Cmd::Unlock => self.ask(Request::Unlock, cx, |s, reply| s.locked = reply.locked),
            Cmd::Example(t) => {
                self.schedule_goal.update(cx, |f, cx| f.set(t.into(), cx));
                window.focus(&self.schedule_goal.focus_handle(cx), cx);
            }
            Cmd::Submit => self.submit_bar(cx),
            Cmd::Compose(target) => {
                if self.locked || self.follow_record(target).is_none() {
                    self.status = "This request changed. Review it in Activity.".into();
                } else if self.editing.is_some_and(|old| old.id != target.id) {
                    self.status = "Finish or discard the current follow-up first.".into();
                } else {
                    self.editing = Some(target);
                    self.send(Request::Compose(target), cx);
                    window.focus(&self.follow.focus_handle(cx), cx);
                }
            }
            Cmd::ReviewDraft => {
                if let Some(target) = self.editing {
                    self.choice = Some(target.id);
                    self.page = Page::Inbox;
                    self.open(cx);
                }
            }
            Cmd::FollowUp => {
                if let Some(target) = self.editing {
                    let text = self.follow.read(cx).value();
                    if self.locked {
                        self.status = EMERGENCY.into();
                    } else if self.control.is_none() && self.mic.is_some() {
                        self.status = "Finish dictating and review your draft first.".into();
                    } else if self.overlay_command(&text, false, cx) {
                        self.dismiss_follow_up(cx);
                    } else {
                        self.follow_up(target, text, cx);
                        if self.editing.is_none() && !cx.is_test() {
                            self.compact(window, cx);
                        }
                    }
                }
            }
            Cmd::Discard => {
                if self.control.is_none() && self.mic.is_some() {
                    self.end_listening(cx);
                }
                self.dismiss_follow_up(cx);
                if self.phase == Phase::Paused {
                    self.status = "Paused. Choose Continue when ready.".into();
                }
            }
            Cmd::Exit => {
                self.exit_session(cx);
                self.page = Page::Tasks;
                if !cx.is_test() {
                    window.minimize_window();
                }
            }
            Cmd::Stop => self.stop(cx),

            Cmd::Mic | Cmd::Control
                if self.mic.is_none() && (self.stage.hidden || self.chat.selecting) =>
            {
                self.resume_voice = false;
                self.status = "Open the Skyhand bar to turn on the microphone.".into();
            }
            Cmd::Control => self.toggle_control(window, cx),
            Cmd::Mic if self.control.is_some() => self.toggle_control(window, cx),
            Cmd::Mic if self.locked => self.status = EMERGENCY.into(),
            Cmd::Mic => {
                self.resume_voice = false;
                if let Some(stop) = &self.mic {
                    stop.store(true, Ordering::SeqCst);
                    self.status = "Transcribing…".into();
                } else if !self.prefs_loaded {
                    self.status = "Opening…".into();
                } else if !self.scan.speech {
                    self.chat.prompt = Some(chat::Prompt::Speech);
                    self.status = "Enable on-device speech recognition.".into();
                } else if !cx.is_test() && !native::microphone_allowed() {
                    self.need_access(3);
                } else {
                    self.stage.expanded = true;
                    let (stop, heard) = self.record(cx, |stop, options, hear| {
                        voice::dictate(stop, options, hear)
                    });
                    let target = self.editing;
                    self.mic = Some(stop.clone());
                    self.send(Request::Listening(true), cx);
                    cx.spawn(async move |this, cx| {
                        while let Ok(event) = heard.recv().await {
                            if this
                                .update(cx, |s, cx| {
                                    s.accept_draft(&stop, target, event, cx);
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        let _ = this.update(cx, |s, cx| {
                            // The user may have turned on voice control since.
                            if s.owns_recording(&stop) {
                                s.end_listening(cx);
                                if target == s.editing && target.is_none() {
                                    s.open(cx);
                                }
                            }
                        });
                    })
                    .detach();
                }
            }
            Cmd::Download => self.start_download(downloads::Kind::Speech, cx),
            Cmd::CancelDownload => self.cancel_download(),
            Cmd::Voice => {
                self.prefs.voice = !self.prefs.voice;
                self.persist(cx);
            }
            Cmd::Microphone(name) => {
                self.prefs.microphone = name;
                self.retune(cx);
            }
            Cmd::Sensitivity(v) => {
                self.prefs.sensitivity = v;
                self.retune(cx);
            }
            Cmd::Local => {
                self.prefs.local_only = !self.prefs.local_only;
                if self.prefs.local_only {
                    self.cancel_download();
                }
                self.scan.brains.clear();
                self.persist(cx);
                self.refresh(cx);
            }
            Cmd::Share(id) => {
                toggle(&mut self.prefs.consent, id);
                self.persist(cx);
            }
            Cmd::Pin(id) => {
                if matches!(self.chat.prompt, Some(chat::Prompt::Connect)) {
                    self.chat.prompt = None;
                    self.heard.clear();
                    self.status = "Model selected. You can send your request now.".into();
                }
                self.prefs.pinned = if self.prefs.pinned == id {
                    String::new()
                } else {
                    id
                };
                self.persist(cx);
                self.refresh(cx);
            }
            Cmd::Api(id) => {
                self.api = id;
                self.key.update(cx, |v, cx| v.set(String::new(), cx));
            }
            Cmd::SaveKey => {
                let id = self.api.clone();
                let key = self.key.read(cx).value();
                self.key.update(cx, |v, cx| v.set(String::new(), cx));
                if key.is_empty() {
                    self.status = "Paste a key before saving.".into()
                } else {
                    self.work(
                        cx,
                        move || skyhand_brains::set_api_key(&id, &key),
                        |s, _, cx| {
                            s.status = "Key saved in the system credential store.".into();
                            s.refresh(cx);
                        },
                    );
                }
            }
            Cmd::Speed(v) => {
                self.prefs.speed = v;
                self.persist(cx);
            }
            Cmd::Idle(v) => {
                self.prefs.idle = v;
                self.persist(cx);
            }
            Cmd::SaveFilter => {
                self.prefs.policy.deny = self
                    .filter
                    .read(cx)
                    .value()
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                self.persist(cx);
                self.status = "Blocked apps saved.".into();
            }
            Cmd::Compact => {
                self.compact(window, cx);
                if self.is_badge() {
                    self.return_focus(cx);
                }
            }
            Cmd::Review(target, approve) => {
                if approve && (self.editing.is_some() || !self.task.read(cx).value().is_empty()) {
                    self.status = "Send or clear your reply first.".into();
                } else if !self.locked
                    && self.jobs.iter().any(|j| {
                        Target::from(j) == target && j.state == "approval" && reviewable(j)
                    })
                {
                    self.ask(
                        Request::Review {
                            id: target.id,
                            updated: target.updated,
                            approve,
                        },
                        cx,
                        move |s, _| {
                            s.chat.thread = Some(target.id);
                            s.tracking = approve.then_some(target.id);
                        },
                    );
                    if approve {
                        self.compact(window, cx);
                    }
                } else {
                    self.status = "The requested action changed. Review it again.".into();
                }
            }
            Cmd::Schedule => {
                let goal = self.schedule_goal.read(cx).value();
                let mut rule = self.cron.read(cx).value();
                if rule.trim().is_empty() {
                    rule = "0 8 * * 1-5".into();
                }
                self.send(Request::Schedule(goal, rule), cx);
            }
            Cmd::Remove(id) => self.send(Request::Remove(id), cx),
            Cmd::Login => {
                let enabled = !self.prefs.login;
                self.work(
                    cx,
                    move || skyhand_daemon::login::install(enabled),
                    move |s, _, cx| {
                        s.prefs.login = enabled;
                        s.persist(cx);
                    },
                );
            }
            Cmd::Router => {
                self.prefs.router = !self.prefs.router;
                self.persist(cx);
            }
            Cmd::Sort => {
                self.prefs.sort_pdfs = !self.prefs.sort_pdfs;
                self.persist(cx);
            }
            Cmd::Spend(v) => {
                self.prefs.spend = v;
                self.persist(cx);
            }
            Cmd::Skill(id) => {
                toggle(&mut self.prefs.skills, id);
                self.persist(cx);
            }
            Cmd::Skills(on) => {
                self.prefs.skills = if on {
                    self.scan.skills.iter().map(Skill::id).collect()
                } else {
                    vec![]
                };
                self.persist(cx);
            }
            Cmd::AddSkill => {
                let source = self.skill.read(cx).value();
                if source.trim().is_empty() {
                    self.status = "Enter a GitHub link first.".into();
                } else {
                    self.install(source, cx);
                }
            }
            Cmd::SkillFolder => {
                let folder = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Add".into()),
                });
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = folder.await
                        && let Some(path) = paths.first()
                    {
                        let source = path.display().to_string();
                        let _ = this.update(cx, |s, cx| s.install(source, cx));
                    }
                })
                .detach();
            }
            Cmd::RemoveSkill(id) => {
                self.prefs.skills.retain(|on| *on != id);
                self.persist(cx);
                self.work(
                    cx,
                    move || skyhand_skills::remove(&id),
                    |s, _, cx| s.refresh(cx),
                );
            }
            Cmd::Server(id) => {
                toggle(&mut self.prefs.servers, id);
                self.persist(cx);
            }
            Cmd::AddServer => {
                let text = self.server.read(cx).value();
                self.work(
                    cx,
                    move || servers::add(&text),
                    |s, server, cx| {
                        s.status = format!("Added {}.", server.name);
                        s.prefs.servers.push(server.id());
                        s.persist(cx);
                        s.server.update(cx, |f, cx| f.set(String::new(), cx));
                        s.refresh(cx);
                    },
                );
            }
            Cmd::RemoveServer(id) => {
                self.prefs.servers.retain(|on| *on != id);
                self.persist(cx);
                self.work(cx, move || servers::remove(&id), |s, _, cx| s.refresh(cx));
            }
            Cmd::Builtin => self.start_download(downloads::Kind::Language, cx),
        }
        cx.notify()
    }
}
fn toggle(order: &mut Vec<String>, id: String) {
    if order.contains(&id) {
        order.retain(|i| *i != id)
    } else {
        order.push(id)
    }
}

struct Art;
impl AssetSource for Art {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == "badge.svg" {
            return Ok(Some(Cow::Borrowed(include_bytes!("badge.svg"))));
        }
        Ok(views::icon(path).map(|body|Cow::Owned(format!(r#"<svg width="24" height="24" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" fill="none" stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#).into_bytes())))
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("skyhand-app {}", skyhand_core::VERSION);
            return Ok(());
        }
        Some("--bundle-id") => {
            println!("{}", skyhand_core::APP_ID);
            return Ok(());
        }
        Some("__overlay") => return skyhand_overlay::serve(),
        Some("__daemon") => return skyhand_daemon::serve(),
        _ => {}
    }
    let app = gpui_platform::application().with_assets(Art);
    // Clicking the Dock icon brings back a window that was closed.
    app.on_reopen(|cx| with_panel(cx, |s, _, cx| s.open(cx)));
    app.run(|cx| {
        field::bind(cx);
        commands(cx);
        cx.open_window(window_options(cx), front)
            .detach_and_log_err(cx);
    });
    Ok(())
}

async fn wait_for_status(wake: &async_channel::Receiver<()>, timer: impl Future<Output = ()>) {
    let mut tick = std::pin::pin!(timer);
    let mut command = std::pin::pin!(wake.recv());
    std::future::poll_fn(|cx| {
        if command.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(());
        }
        tick.as_mut().poll(cx)
    })
    .await
}

/// The main window's content, for commands that come from outside it.
struct Front(WeakEntity<Panel>);
impl Global for Front {}

fn with_panel(
    cx: &mut App,
    f: impl FnOnce(&mut Panel, &mut Window, &mut Context<Panel>) + 'static,
) {
    let Some(panel) = cx.try_global::<Front>().and_then(|f| f.0.upgrade()) else {
        return;
    };
    // A shortcut arrives while its window is being updated, and a click on the
    // Dock icon arrives outside any update. Its own task suits both.
    cx.spawn(async move |cx| {
        cx.update(|cx| {
            let main = panel.read(cx).main;
            let _ = main.update(cx, |_, window, cx| {
                panel.update(cx, |s, cx| f(s, window, cx))
            });
        })
    })
    .detach();
}

fn on<A: Action>(
    cx: &mut App,
    f: impl Fn(&mut Panel, &mut Window, &mut Context<Panel>) + Copy + 'static,
) {
    cx.on_action(move |_: &A, cx| with_panel(cx, f));
}

/// Register a command that brings the window forward at a page.
fn visits<A: Action>(cx: &mut App, page: Page) {
    on::<A>(cx, move |s, w, cx| {
        s.command(Cmd::Visit(page), w, cx);
        s.open(cx);
    });
}

/// Shortcuts for every system, and the menu bar on the Mac.
fn commands(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    on::<Hide>(cx, |s, _, cx| {
        s.indicator_hidden(cx);
        cx.hide();
    });
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &About, _| native::about());
    cx.on_action(|_: &Website, cx| cx.open_url(env!("CARGO_PKG_REPOSITORY")));
    visits::<NewTask>(cx, Page::Tasks);
    visits::<ShowInbox>(cx, Page::Inbox);
    visits::<ShowSchedules>(cx, Page::Schedules);
    visits::<ShowBrains>(cx, Page::Brains);
    visits::<ShowPermissions>(cx, Page::Permissions);
    visits::<ShowSkills>(cx, Page::Skills);
    visits::<Preferences>(cx, Page::Settings);
    on::<CloseWindow>(cx, |s, w, cx| {
        s.indicator_hidden(cx);
        if put_away(s.tray.is_some(), w, cx) {
            w.remove_window()
        }
    });
    on::<StartTask>(cx, |s, w, cx| {
        // Elsewhere the task text is out of sight.
        if s.page == Page::Tasks && !s.is_badge() {
            s.command(Cmd::Submit, w, cx)
        }
    });
    on::<StopTask>(cx, |s, w, cx| s.command(Cmd::Stop, w, cx));
    on::<FloatingBar>(cx, |s, w, cx| s.command(Cmd::Compact, w, cx));
    on::<Dictate>(cx, |s, w, cx| s.command(Cmd::Mic, w, cx));
    on::<VoiceControl>(cx, |s, w, cx| s.command(Cmd::Control, w, cx));
    on::<Minimize>(cx, |s, w, cx| {
        s.indicator_hidden(cx);
        w.minimize_window();
    });
    on::<Zoom>(cx, |_, w, _| w.zoom_window());
    on::<FocusNext>(cx, |_, w, cx| w.focus_next(cx));
    on::<FocusPrevious>(cx, |_, w, cx| w.focus_prev(cx));
    cx.bind_keys([
        KeyBinding::new(ui::chord!("n"), NewTask, None),
        KeyBinding::new(ui::chord!("w"), CloseWindow, None),
        KeyBinding::new(ui::chord!("q"), Quit, None),
        KeyBinding::new(ui::chord!(","), Preferences, None),
        KeyBinding::new(ui::chord!("enter"), StartTask, None),
        KeyBinding::new(ui::chord!("."), StopTask, None),
        KeyBinding::new(ui::chord!("shift-f"), FloatingBar, None),
        KeyBinding::new(ui::chord!("shift-d"), Dictate, None),
        KeyBinding::new(ui::chord!("shift-v"), VoiceControl, None),
        KeyBinding::new(ui::chord!("1"), NewTask, None),
        KeyBinding::new(ui::chord!("2"), ShowInbox, None),
        KeyBinding::new(ui::chord!("3"), ShowSchedules, None),
        KeyBinding::new(ui::chord!("4"), ShowBrains, None),
        KeyBinding::new(ui::chord!("5"), ShowPermissions, None),
        KeyBinding::new(ui::chord!("6"), ShowSkills, None),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
    ]);
    if !cfg!(target_os = "macos") {
        return;
    }
    cx.bind_keys([
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.set_menus([
        Menu::new(PRODUCT).items([
            MenuItem::action("About Skyhand", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", Preferences),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Skyhand", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Skyhand", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Show Skyhand", NewTask),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", field::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", field::CutText, OsAction::Cut),
            MenuItem::os_action("Copy", field::CopyText, OsAction::Copy),
            MenuItem::os_action("Paste", field::Insert, OsAction::Paste),
            MenuItem::os_action("Select All", field::All, OsAction::SelectAll),
        ]),
        Menu::new("Skyhand Controls").items([
            MenuItem::action("Send", StartTask),
            MenuItem::action("Stop", StopTask),
            MenuItem::separator(),
            MenuItem::action("Voice Control", VoiceControl),
            MenuItem::action("Dictate", Dictate),
            MenuItem::action("Toggle Typing Bar", FloatingBar),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
        Menu::new("Help").items([MenuItem::action("Skyhand on GitHub", Website)]),
    ]);
    native::finish_menus();
}

fn window_options(cx: &App) -> WindowOptions {
    let mut bounds = Bounds::centered(None, size(px(badge::WIDTH), px(badge::HEIGHT)), cx);
    if let Some(display) = cx.primary_display() {
        bounds.origin.y = display.visible_bounds().origin.y;
    }
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(skyhand_core::APP_ID.into()),
        kind: WindowKind::Floating,
        focus: false,
        titlebar: None,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        is_resizable: false,
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}

/// Hide the window but keep the app available. Returns true when the window
/// should close for good.
fn put_away(tray: bool, window: &mut Window, cx: &mut App) -> bool {
    // Without a tray there would be no way back, nor a way to quit.
    if !tray {
        cx.quit();
        return true;
    }
    if cfg!(target_os = "macos") {
        cx.hide()
    } else {
        window.minimize_window()
    }
    false
}

/// Fill the main window.
fn front(window: &mut Window, cx: &mut App) -> Entity<Panel> {
    let panel = cx.new(|cx| {
        cx.observe_window_appearance(window, |_, w, cx| ui::Theme::sync(w, cx))
            .detach();
        cx.observe_window_activation(window, |s: &mut Panel, w, cx| {
            ui::Theme::sync(w, cx);
            if !w.is_window_active()
                && s.page == Page::Tasks
                && s.stage.expanded
                && s.chat.draft.is_empty()
                && !s.chat.selecting
                && s.compact_allowed()
            {
                s.compact(w, cx);
            }
            // The user may be back from the system's privacy settings.
            if (s.page == Page::Permissions
                || matches!(s.chat.prompt, Some(chat::Prompt::Access(_))))
                && w.is_window_active()
                && !cx.is_test()
            {
                s.refresh(cx);
            }
        })
        .detach();
        Panel::in_window(window, cx)
    });
    cx.set_global(Front(panel.downgrade()));
    ui::Theme::sync(window, cx);
    window.focus(&panel.read(cx).focus.clone(), cx);
    let weak = panel.downgrade();
    window.on_window_should_close(cx, move |window, cx| {
        let tray = weak
            .update(cx, |s, cx| {
                s.indicator_hidden(cx);
                s.tray.is_some()
            })
            .unwrap_or(false);
        put_away(tray, window, cx)
    });
    panel
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    fn press_enter(cx: &mut VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
    }
    fn click(cx: &mut VisualTestContext, name: &'static str) {
        cx.run_until_parked();
        let pos = cx
            .debug_bounds(name)
            .unwrap_or_else(|| panic!("Missing {name}"))
            .center();
        cx.simulate_click(pos, Modifiers::default());
        cx.run_until_parked();
    }
    #[gpui::test]
    fn profile_speed_and_media_options_are_independent(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        cx.simulate_resize(size(px(970.), px(2400.)));
        p.update(cx, |p, cx| {
            p.page = Page::Settings;
            cx.notify();
        });
        click(cx, "Fast");
        click(cx, "250 ms");
        click(cx, "Ctrl+Shift+J");
        p.update(cx, |p, _| {
            assert!(p.prefs.fast && !p.prefs.openai_fast);
            assert_eq!(p.prefs.shortcut, 2);
            assert_eq!(p.prefs.pace_ms, 250);
            assert!(!p.prefs.move_pointer && !p.prefs.live_screen && !p.prefs.live_audio);
        });
        click(cx, "Share one window");
        p.update(cx, |p, _| {
            assert!(p.prefs.live_screen && !p.prefs.live_audio && !p.prefs.live_desktop);
            assert!(p.live_status().is_none());
        });
        #[cfg(target_os = "macos")]
        click(cx, "Include other windows");
        click(cx, "Share one window");
        click(cx, "Share voice audio");
        click(cx, "Start Live");
        p.update(cx, |p, _| {
            assert!(p.prefs.live_audio && !p.prefs.live_screen && !p.prefs.live_desktop);
            assert!(p.live_status().is_none() && p.mic.is_none());
            assert!(p.status.contains("unlocked background agent"));
        });
    }
    #[gpui::test]
    fn first_run_shows_only_a_symbol_and_microphone_until_opened(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        cx.simulate_resize(size(px(badge::WIDTH), px(badge::HEIGHT)));
        cx.run_until_parked();
        for name in ["Ask Skyhand", "Skyhand", "Microphone"] {
            let bounds = cx.debug_bounds(name).unwrap();
            assert!(
                bounds.left() >= px(0.)
                    && bounds.right() <= px(badge::WIDTH)
                    && bounds.bottom() <= px(badge::HEIGHT)
            );
        }
        for name in ["Draw frame", "More", "Stop", "Send", "Activity", "Settings"] {
            assert!(cx.debug_bounds(name).is_none());
        }
        click(cx, "Ask Skyhand");
        cx.simulate_resize(size(px(bar::WIDTH), px(bar::HEIGHT)));
        cx.run_until_parked();
        p.update(cx, |p, _| {
            assert!(p.page == Page::Tasks && p.using_commands());
            assert_eq!(p.chat.limit, None);
        });
        for name in ["Microphone", "Draw frame", "More"] {
            let bounds = cx.debug_bounds(name).unwrap();
            assert!(
                bounds.left() >= px(0.)
                    && bounds.right() <= px(bar::WIDTH)
                    && bounds.bottom() <= px(bar::HEIGHT)
            );
        }
        for hidden in [
            "Activity",
            "Schedules",
            "Settings",
            "Brains",
            "Connections",
            "Guide",
            "Control",
            "Send",
        ] {
            assert!(cx.debug_bounds(hidden).is_none());
        }
    }
    #[gpui::test]
    fn badge_shows_listening_and_stops_the_right_operation(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        cx.simulate_resize(size(px(badge::WIDTH), px(badge::HEIGHT)));
        p.update(cx, |p, cx| {
            listening(p);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Listening").is_some());
        assert!(cx.debug_bounds("More").is_none());
        click(cx, "Turn off microphone");
        p.update(cx, |p, cx| {
            assert_eq!(*p.sent.borrow(), ["Listening(false)"]);
            listening(p);
            p.tracking = Some(7);
            p.phase = Phase::Thinking;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Thinking").is_some());
        let stop = cx.debug_bounds("Stop").unwrap();
        assert!(stop.right() <= px(badge::WIDTH) && stop.bottom() <= px(badge::HEIGHT));
        click(cx, "Stop");
        p.update(cx, |p, _| {
            assert!(p.mic.is_none() && p.tracking.is_none());
            assert_eq!(
                *p.sent.borrow(),
                ["Listening(false)", "Stop", "Listening(false)"]
            );
        });
    }

    #[gpui::test]
    fn collapse_preserves_the_draft_and_has_no_hidden_submit(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        cx.simulate_input("Find Save");
        click(cx, "Collapse");
        assert!(cx.debug_bounds("Draft").is_some());
        assert!(cx.debug_bounds("Send").is_none());
        press_enter(cx);
        assert!(cx.debug_bounds("Send").is_some());
        p.update(cx, |p, cx| {
            assert_eq!(p.task.read(cx).value(), "Find Save");
            assert!(p.sent.borrow().is_empty());
        });
    }

    #[gpui::test]
    fn pointing_leaves_the_target_visible(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.tracking = Some(7);
            p.sync(
                Status {
                    jobs: vec![Record {
                        id: 7,
                        state: "done".into(),
                        updated: 1,
                        task: Job {
                            mode: Mode::Guide,
                            ..Default::default()
                        },
                    }],
                    ..Default::default()
                },
                cx,
            );
            assert!(p.page == Page::Tasks && p.chat.thread == Some(7));
            assert!(p.tracking.is_none() && !p.busy);
        });
    }
    /// Turn on voice control without a microphone.
    fn listening(p: &mut Panel) {
        p.mic = Some(Default::default());
        p.control = Some(Ear {
            _events: gpui::Task::ready(()),
            ready: true,
            words: None,
        });
        p.mode = Mode::Control;
        p.prefs.remember_control = true;
        p.scan.access = [true; 5];
    }
    #[gpui::test]
    fn voice_resumes_once_after_reopening_with_access_and_a_visible_bar(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(Panel::in_window);
        panel.update(cx, |p, _| {
            listening(p);
            p.scan.speech = true;
            p.online = true;
            assert!(p.voice_left_on());
        });
        cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
        panel.update(cx, |p, cx| {
            assert!(p.mic.is_none() && p.control.is_none() && p.voice_left_on());
            // The Dock event can precede the platform's visible notification.
            p.begin_typing(cx);
            assert!(p.stage.hidden);
            assert!(!p.take_voice_resume());
            p.online = false;
        });
        cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
        panel.update(cx, |p, _| {
            assert!(!p.stage.hidden);
            assert!(!p.take_voice_resume());
            p.online = true;
            assert!(p.take_voice_resume());
            assert!(!p.take_voice_resume());
            assert_eq!(*p.sent.borrow(), ["Listening(false)"]);
            assert!(p.control_allowed());
        });
    }

    #[gpui::test]
    fn a_hidden_frame_picker_keeps_the_microphone_off_until_the_bar_is_back(
        cx: &mut TestAppContext,
    ) {
        let (panel, cx) = cx.add_window_view(Panel::in_window);
        let mic = panel.update(cx, |p, _| {
            listening(p);
            p.scan.speech = true;
            p.online = true;
            p.chat.selecting = true;
            p.mic.clone().unwrap()
        });
        cx.simulate_visibility_change(gpui::WindowVisibility::Hidden);
        assert!(mic.load(Ordering::SeqCst));
        cx.simulate_visibility_change(gpui::WindowVisibility::Visible);
        panel.update(cx, |p, _| {
            assert!(p.mic.is_none() && p.control.is_none());
            assert!(!p.take_voice_resume());
            p.chat.selecting = false;
            assert!(p.take_voice_resume());
            assert_eq!(*p.sent.borrow(), ["Listening(false)"]);
        });
    }

    #[gpui::test]
    fn voice_restore_waits_for_startup_checks_but_never_replays_a_request(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(Panel::in_window);
        panel.update(cx, |p, cx| {
            p.prefs_loaded = false;
            p.resume_voice = true;
            p.online = true;
            assert!(!p.take_voice_resume());
            p.prefs_loaded = true;
            p.prefs.remember_control = true;
            p.scan.access = [true; 5];
            p.scan.speech = true;
            p.offer_control(cx);
            assert!(p.checking_access_only());
            assert!(!p.take_voice_resume());
            assert!(p.voice_left_on());
            assert!(p.mic.is_none() && p.sent.borrow().is_empty());
            // A successful check dismisses the prompt without cancellation.
            p.chat.setup = None;
            p.chat.prompt = None;
            assert!(p.take_voice_resume());
            assert!(!p.take_voice_resume());

            p.resume_voice = true;
            p.begin_setup(Some(("Open Calculator".into(), true)), cx);
            assert!(!p.take_voice_resume());
            assert!(!p.voice_left_on());
            p.cancel_setup();
            assert!(!p.take_voice_resume());
            assert!(p.mic.is_none() && p.sent.borrow().is_empty());
        });
    }

    #[gpui::test]
    fn a_failed_or_revoked_microphone_does_not_restart_on_reconnect(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(Panel::in_window);
        panel.update(cx, |p, cx| {
            listening(p);
            p.scan.speech = true;
            p.hear(Err(anyhow::anyhow!("Disconnected")), cx);
            assert!(p.mic.is_none() && !p.voice_left_on());
            assert_eq!(p.status, "Disconnected");
            assert_eq!(*p.sent.borrow(), ["Listening(false)"]);

            p.resume_voice = true;
            p.online = false;
            p.scan.access[3] = false;
            assert!(!p.take_voice_resume());
            p.online = true;
            p.scan.access[3] = true;
            assert!(!p.take_voice_resume());
        });
    }

    #[gpui::test]
    fn dictation_stop_lock_or_missing_access_never_reopen_a_microphone(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |p, cx| {
            p.online = true;
            p.scan.speech = true;
            p.mic = Some(Default::default());
            assert!(!p.voice_left_on());
            p.end_listening(cx);
            listening(p);
            p.end_listening(cx);
            assert!(!p.voice_left_on());
            for case in 0..4 {
                p.resume_voice = true;
                match case {
                    0 => p.locked = true,
                    1 => p.scan.access[3] = false,
                    2 => p.scan.speech = false,
                    _ => p.end_listening(cx),
                }
                assert!(!p.take_voice_resume());
                p.locked = false;
                p.scan.access[3] = true;
                p.scan.speech = true;
                assert!(!p.take_voice_resume());
            }
            assert!(p.control_allowed());
        });
    }
    fn sure(text: &str) -> Words {
        Words {
            text: text.into(),
            sure: true,
        }
    }
    /// Say one phrase and return what the agent was asked to do.
    fn say(p: &mut Panel, text: &str, cx: &mut Context<Panel>) -> Vec<String> {
        p.sent.borrow_mut().clear();
        p.hear(Ok(Voice::Speech), cx);
        let words = sure(text);
        p.hear(Ok(Voice::Phrase { words, more: false }), cx);
        p.sent.borrow_mut().drain(..).collect()
    }
    fn record(id: i64, state: &str, task: Job) -> Record {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
        Record {
            id,
            state: state.into(),
            updated: now,
            task,
        }
    }
    fn paused_review() -> Record {
        record(
            8,
            "paused",
            Job {
                held: Some(skyhand_core::safety::Approval {
                    action: skyhand_core::Action::WebSearch {
                        query: "Example".into(),
                    },
                    target: "Web search · Example".into(),
                    fingerprint: 19,
                    pixels: false,
                }),
                ..Default::default()
            },
        )
    }
    #[test]
    fn paused_reviews_exclude_replies_expired_and_in_flight_actions() {
        for case in 0..8 {
            let mut job = paused_review();
            match case {
                0 => job.task.held = None,
                1 => job.task.question = Some("Which one?".into()),
                2 => job.task.query = Some("Why?".into()),
                3 => job.task.answer = Some("An answer".into()),
                4 => job.task.in_flight = Some("Search".into()),
                5 => job.updated -= 86_400_000,
                6 => job.task.query_from_done = true,
                _ => job.state = "expired".into(),
            }
            let state = job.state.clone();
            show_paused_reviews(std::slice::from_mut(&mut job));
            assert_eq!(job.state, state, "case {case}");
        }
    }
    #[gpui::test]
    fn paused_review_requires_a_fresh_click_on_the_exact_action(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        let job = paused_review();
        let target = Target::from(&job);
        panel.update_in(cx, |p, w, cx| {
            p.tracking = Some(job.id);
            p.sync(
                Status {
                    jobs: vec![job.clone()],
                    ..Default::default()
                },
                cx,
            );
            assert_eq!(p.current().unwrap().state, "approval");
            assert_eq!(p.jobs[0].task.held, job.task.held);
            assert_eq!(Target::from(&p.jobs[0]), target);
            p.resume(cx);
            let stale = Target {
                updated: target.updated - 1,
                ..target
            };
            p.command(Cmd::Review(stale, true), w, cx);
            assert!(p.sent.borrow().is_empty());
            p.status.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Continue").is_none());
        assert!(cx.debug_bounds("Deny").is_some());
        click(cx, "Approve once");
        panel.update(cx, |p, _| {
            assert_eq!(
                *p.sent.borrow(),
                [format!(
                    "Review {{ id: 8, approve: true, updated: {} }}",
                    target.updated
                )]
            );
        });
    }
    #[test]
    fn a_command_wakes_an_idle_status_poll_without_a_second_timer() {
        let (send, receive) = async_channel::bounded(1);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        let mut poll = std::pin::pin!(wait_for_status(&receive, std::future::pending()));
        assert!(poll.as_mut().poll(&mut context).is_pending());
        send.try_send(()).unwrap();
        assert!(send.try_send(()).is_err());
        assert!(poll.as_mut().poll(&mut context).is_ready());
        assert!(receive.is_empty());
        let mut idle = std::pin::pin!(wait_for_status(&receive, std::future::ready(())));
        assert!(idle.as_mut().poll(&mut context).is_ready());
    }
    #[gpui::test]
    fn saved_requests_never_capture_the_first_command(cx: &mut TestAppContext) {
        for state in ["paused", "approval", "question", "done"] {
            for voice in [false, true] {
                let (p, view) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
                p.update(view, |p, cx| {
                    let task = Job {
                        goal: "Earlier request".into(),
                        question: (state == "question").then(|| "Which one?".into()),
                        answer: (state == "paused").then(|| "An earlier answer".into()),
                        ..Default::default()
                    };
                    p.sync(
                        Status {
                            jobs: vec![record(7, state, task)],
                            control_access: Some([true, true]),
                            ..Default::default()
                        },
                        cx,
                    );
                    assert!(p.current().is_none() && p.voice_target().is_none() && p.is_badge());
                    accessible(p);
                    p.prefs.remember_control = true;
                    let sent = if voice {
                        listening(p);
                        assert_eq!(say(p, "Continue", cx), ["Hold", "Release"]);
                        say(p, "Open Chrome", cx)
                    } else {
                        p.task.update(cx, |f, cx| f.set("Open Chrome".into(), cx));
                        p.submit_bar(cx);
                        p.sent.borrow_mut().drain(..).collect()
                    };
                    assert_eq!(
                        sent.iter().filter(|s| s.starts_with("Start")).count(),
                        1,
                        "{state} {sent:?}"
                    );
                    assert!(
                        sent.iter()
                            .all(|s| s == "Hold" || s == "Release" || s.starts_with("Start"))
                    );
                    assert_eq!(p.jobs[0].state, state);
                });
            }
        }
    }

    #[gpui::test]
    fn only_new_approvals_notify_after_opening(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, _| {
            let mut jobs = [record(
                7,
                "approval",
                Job {
                    held: Some(skyhand_core::safety::Approval {
                        action: skyhand_core::Action::Click { id: 1 },
                        target: "Send".into(),
                        fingerprint: 1,
                        pixels: false,
                    }),
                    ..Default::default()
                },
            )];
            assert!(p.new_approvals(&jobs).is_empty());
            assert!(p.new_approvals(&jobs).is_empty());
            jobs[0].updated += 1;
            assert_eq!(p.new_approvals(&jobs).len(), 1);
            assert!(p.new_approvals(&jobs).is_empty());
        });
    }

    #[gpui::test]
    fn live_work_keeps_its_follow_ups_and_an_answer_allows_a_fresh_command(
        cx: &mut TestAppContext,
    ) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            accessible(p);
            for state in ["running", "question", "paused"] {
                let task = Job {
                    question: (state == "question").then(|| "Which title?".into()),
                    answer: (state == "paused").then(|| "The first title.".into()),
                    ..Default::default()
                };
                p.sync(
                    Status {
                        jobs: vec![record(9, state, task), record(5, "paused", Job::default())],
                        control_access: Some([true, true]),
                        ..Default::default()
                    },
                    cx,
                );
                assert_eq!(p.subject().unwrap().id, 9);
            }
            listening(p);
            for (text, kind) in [
                ("Computer, what did you do?", "Question"),
                ("No, the other one.", "Interrupt"),
                ("Continue", "Resume"),
            ] {
                let sent = say(p, text, cx);
                assert!(
                    sent[1].starts_with(kind) && sent[1].contains("id: 9,"),
                    "{sent:?}"
                );
            }
            let sent = say(p, "Open Chrome", cx);
            assert!(sent[1].starts_with("Start"), "{sent:?}");
            assert!(p.current().is_none() && p.control.is_some());
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn close_settings_starts_fresh_after_a_side_answer(cx: &mut TestAppContext) {
        for voice in [true, false] {
            let (p, view) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
            p.update(view, |p, cx| {
                accessible(p);
                listening(p);
                p.phase = Phase::Paused;
                let old = record(
                    7,
                    "paused",
                    Job {
                        active: "builtin".into(),
                        goal: "Earlier request".into(),
                        answer: Some("I couldn’t answer that question.".into()),
                        ..Default::default()
                    },
                );
                p.chat.thread = Some(old.id);
                p.jobs = vec![old];
                let sent = if voice {
                    say(p, "Close the settings.", cx)
                } else {
                    p.task
                        .update(cx, |f, cx| f.set("Close settings.".into(), cx));
                    p.submit_bar(cx);
                    p.sent.borrow_mut().drain(..).collect()
                };
                let starts = sent
                    .iter()
                    .filter(|s| s.starts_with("Start"))
                    .collect::<Vec<_>>();
                assert_eq!(starts.len(), 1, "{sent:?}");
                assert!(
                    starts[0].contains("commands: true") && starts[0].contains("fallback: None")
                );
                assert!(
                    sent.iter()
                        .all(|s| s == "Hold" || s == "Release" || s.starts_with("Start"))
                );
                assert!(p.current().is_none());
                p.chat.thread = Some(8);
                for state in ["queued", "approval", "done"] {
                    p.jobs.truncate(1);
                    p.jobs.push(record(8, state, Job::default()));
                    assert_eq!(p.current().unwrap().id, 8);
                }
                assert_eq!(p.jobs[0].task.goal, "Earlier request");
                p.jobs[0].updated += 1;
                assert!(p.subject().is_none());
                assert_eq!(p.current().unwrap().id, 8);
            });
        }
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn close_settings_never_overrides_an_active_request_or_a_question(cx: &mut TestAppContext) {
        let (p, view) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(view, |p, cx| {
            accessible(p);
            listening(p);
            p.chat.thread = Some(7);
            for state in ["running", "paused", "approval", "question"] {
                p.jobs = vec![record(
                    7,
                    state,
                    Job {
                        active: "builtin".into(),
                        question: (state == "question").then(|| "Which file?".into()),
                        ..Default::default()
                    },
                )];
                assert_eq!(say(p, "Close Settings.", cx), ["Hold", "Release"]);
                assert_eq!(p.chat.thread, Some(7));
            }
            p.jobs[0].state = "paused".into();
            p.jobs[0].task.question = None;
            p.jobs[0].task.answer = Some("An earlier answer".into());
            let sent = say(p, "How do I close Settings?", cx);
            assert!(sent[1].starts_with("Question"), "{sent:?}");
            assert_eq!(p.chat.thread, Some(7));
        });
    }
    #[gpui::test]
    fn talking_holds_the_task_and_words_decide(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            // The hold does not wait for words, and sounds without any end it.
            p.hear(Ok(Voice::Speech), cx);
            assert_eq!(*p.sent.borrow(), ["Hold"]);
            p.hear(Ok(Voice::Partial("Use the".into())), cx);
            let words = p.control.as_ref().unwrap().words.as_deref();
            assert_eq!(words, Some("Use the"));
            assert_eq!(say(p, "", cx), ["Hold", "Release"]);
            assert!(p.heard.is_empty());
            // Someone who goes on talking keeps the hold.
            p.sent.borrow_mut().clear();
            let words = sure("Hmm.");
            p.hear(Ok(Voice::Phrase { words, more: true }), cx);
            assert_eq!(*p.sent.borrow(), ["Hold"]);

            // A model understands corrections, whatever their form.
            let task = Job {
                goal: "Send the report".into(),
                ..Default::default()
            };
            p.jobs = vec![record(7, "running", task.clone())];
            for words in [
                "Use the other one.",
                "Click Save.",
                "Be quick.",
                "Computer, be quick.",
                "Rearrange the headings.",
            ] {
                let sent = say(p, words, cx);
                assert!(sent[1].starts_with("Interrupt {"), "{words}: {sent:?}");
                assert_eq!(sent.len(), 3);
            }
            assert_eq!(say(p, "Wait.", cx), ["Hold", "Pause", "Release"]);
            // Nobody knows what this means, so nothing goes on by itself.
            assert_eq!(say(p, "Lovely weather.", cx), ["Hold", "Pause", "Release"]);
            assert!(p.heard.contains("“Continue”"));
            assert!(say(p, "Continue.", cx)[1].starts_with("Resume(Target { id: 7,"));
            assert_eq!(p.heard, "Send the report");
            assert_eq!(say(p, "Never mind.", cx), ["Hold", "Stop", "Release"]);

            // An approval can be corrected by voice, but not given.
            p.chat.thread = Some(7);
            p.jobs[0].state = "approval".into();
            p.jobs[0].task.held = Some(skyhand_core::safety::Approval {
                action: skyhand_core::Action::Click { id: 1 },
                target: "Send".into(),
                fingerprint: 1,
                pixels: false,
            });
            assert_eq!(say(p, "Continue.", cx), ["Hold", "Release"]);
            assert!(p.heard.starts_with("Select to approve"), "{}", p.heard);
            assert_eq!(say(p, "Computer, yes.", cx), ["Hold", "Release"]);
            assert!(p.status.contains("on screen"));
            assert!(say(p, "No, the other one.", cx)[1].starts_with("Interrupt {"));
            // Words today are not about a request from this morning.
            p.jobs[0].updated -= 3_600_000;
            assert_eq!(say(p, "No, the other one.", cx), ["Hold", "Release"]);
            assert!(p.heard.contains("Name the control"), "{}", p.heard);
        });
    }
    #[gpui::test]
    fn a_guess_never_acts_but_can_stop(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            let mut guess = |text: &str, p: &mut Panel| {
                p.sent.borrow_mut().clear();
                let words = Words {
                    text: text.into(),
                    sure: false,
                };
                p.hear(Ok(Voice::Phrase { words, more: false }), cx);
                p.sent.borrow_mut().drain(..).collect::<Vec<_>>()
            };
            assert_eq!(guess("Go back.", p), ["Release"]);
            assert_eq!(p.heard, "Not sure I heard “Go back.”. Say it again.");
            assert_eq!(guess("Stop.", p), ["Stop", "Release"]);
            // A running task waits, because this may have been about it.
            p.jobs = vec![record(7, "running", Job::default())];
            assert_eq!(guess("Go back.", p), ["Pause", "Release"]);
        });
    }
    #[gpui::test]
    fn built_in_commands_are_replaced_instead_of_corrected(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            let task = Job {
                goal: "Open Mail".into(),
                brain: COMMANDS.into(),
                ..Default::default()
            };
            p.jobs = vec![record(7, "running", task)];
            let sent = say(p, "No, open Safari instead.", cx);
            assert!(sent[1].starts_with("Replace { target: Target { id: 7,"));
            assert!(sent[1].contains("open Safari"));
            assert_eq!(sent.len(), 3);
            assert!(say(p, "Use the other one.", cx)[1].contains("command: None"));
            assert!(p.heard.contains("whole command"), "{}", p.heard);
            // The next command waits its turn, but not behind a pause.
            let sent = say(p, "Scroll down.", cx);
            assert!(sent[1].starts_with("Start"), "{sent:?}");
            p.phase = Phase::Paused;
            let sent = say(p, "Scroll down.", cx);
            assert!(
                sent[1].starts_with("Replace {") && sent[1].contains("Scroll down"),
                "{sent:?}"
            );
            // With nothing to correct, this is just conversation.
            p.jobs.clear();
            assert_eq!(say(p, "No, I think so too.", cx), ["Hold", "Release"]);
            assert!(p.heard.contains("Name the control"), "{}", p.heard);
        });
    }
    #[gpui::test]
    fn opening_news_needs_no_focused_field_or_model(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            p.prefs.pinned = "codex".into();
            p.prefs.consent = vec!["codex".into()];
            p.scan.brains = vec![Choice {
                id: "codex".into(),
                model: String::new(),
                local: false,
            }];
            p.scan.access[1] = false;
            p.scan.access[2] = false;
            #[cfg(not(target_os = "macos"))]
            {
                let sent = say(p, "Open Google News.", cx);
                assert!(!sent.iter().any(|s| s.starts_with("Start")));
                assert!(matches!(p.chat.prompt, Some(chat::Prompt::Access(2))));
                p.chat.prompt = None;
                p.scan.access[2] = true;
            }
            for phrase in [
                "Open Google News.",
                "Open Google in any browser",
                "Open Chrome",
            ] {
                let sent = say(p, phrase, cx);
                assert!(
                    sent[1].starts_with("Start")
                        && sent[1].contains("commands: true")
                        && sent[1].contains("fallback: None"),
                    "{sent:?}"
                );
            }
            let task = Job {
                goal: "Open Google in any browser".into(),
                mode: Mode::Control,
                manual_resume: true,
                brain: COMMANDS.into(),
                ..Default::default()
            };
            p.jobs = vec![record(7, "running", task)];
            let sent = say(p, "open chrkme", cx);
            assert!(
                sent[1].starts_with("Replace") && sent[1].contains("Open Google in Google Chrome"),
                "{sent:?}"
            );
            p.jobs.clear();
            p.prefs.remember_control = false;
            let sent = say(p, "Open Google News.", cx);
            assert!(!sent.iter().any(|s| s.starts_with("Start")));
            assert!(matches!(p.chat.prompt, Some(chat::Prompt::Control(..))));
        });
    }
    #[test]
    fn skip_focus_only_for_a_complete_launch() {
        let replace = |text: &str, mode| Request::Replace {
            target: Target { id: 8, updated: 3 },
            command: Some((text.into(), mode)),
            speech_ms: 0,
        };
        assert!(direct_launch(&replace("Open Chrome", Mode::Control)));
        assert!(direct_launch(&replace("open google news", Mode::Control)));
        assert!(!direct_launch(&replace(
            "Open Chrome and type hello",
            Mode::Control
        )));
        assert!(!direct_launch(&replace("Open Chrome", Mode::Guide)));
    }
    #[gpui::test]
    fn voice_and_text_send_the_same_natural_requests_without_a_wake_word(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            accessible(p);
            listening(p);
            p.mode = Mode::Ask;
            for (phrase, local) in [
                ("Search Facebook.", true),
                ("Search for Facebook.", true),
                ("Type in the field and search for Google News.", false),
                ("Rearrange these columns.", false),
                ("Computer, search for news.", true),
            ] {
                let sent = say(p, phrase, cx);
                assert_eq!(sent.len(), 3, "{sent:?}");
                let start = &sent[1];
                assert!(
                    start.starts_with("Start")
                        && start.contains("mode: Control")
                        && start.contains(&format!("commands: {local}"))
                        && start.contains("spoken: true"),
                    "{start}"
                );
                p.task.update(cx, |f, cx| f.set(phrase.into(), cx));
                p.submit_bar(cx);
                let typed = p.sent.borrow_mut().pop().unwrap();
                assert_eq!(
                    start.split(", spoken:").next(),
                    typed.split(", spoken:").next()
                );
            }
            for noise in ["[music]", "(keyboard)", "Thanks for watching.", "Hmm.", "♪"] {
                assert_eq!(say(p, noise, cx), ["Hold", "Release"]);
            }
            let literal = say(p, "Type “thank you”.", cx);
            assert!(literal[1].contains("commands: true"));
            p.chat.thread = Some(17);
            p.jobs = vec![record(17, "done", Job::default())];
            let follow = say(p, "What did you find?", cx);
            assert!(
                follow[1].starts_with("Question { target: Target { id: 17,"),
                "{follow:?}"
            );
        });
    }
    #[gpui::test]
    fn field_instructions_without_a_model_never_become_literal_typing(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            let sent = say(p, "Type in the field and search for Google News.", cx);
            assert_eq!(sent, ["Hold", "Release"]);
            assert!(matches!(p.chat.prompt, Some(chat::Prompt::Connect)));
        });
    }
    #[gpui::test]
    fn voice_hands_a_command_to_the_chosen_model_if_needed(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.online = true;
            let two = "Open Calculator.";
            assert!(say(p, two, cx)[1].contains("fallback: None"));
            p.prefs.pinned = "codex".into();
            p.scan.brains = vec![Choice {
                id: "codex".into(),
                model: String::new(),
                local: false,
            }];
            // It may not see the screen yet.
            assert!(say(p, two, cx)[1].contains("fallback: None"));
            p.prefs.consent = vec!["codex".into()];
            let sent = say(p, two, cx);
            assert!(sent[1].contains("commands: true"), "{sent:?}");
            assert!(sent[1].contains("fallback: Some(Control)"), "{sent:?}");
            // A model gets no more than the user allows at the moment.
            p.mode = Mode::Guide;
            let sent = say(p, "Find Save.", cx);
            assert!(sent[1].contains("fallback: Some(Guide)"), "{sent:?}");
            assert!(say(p, "Computer, plan my week.", cx)[1].contains("commands: false"));
            let sent = say(p, "Lovely weather.", cx);
            assert!(sent[1].contains("mode: Ask") && sent[1].contains("commands: false"));
        });
    }
    #[gpui::test]
    fn skills_and_servers_are_turned_on_by_hand(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        let skill = |name: &str, source| Skill {
            name: name.into(),
            description: "é".repeat(200),
            dir: name.into(),
            source,
        };
        p.update(cx, |p, _| {
            p.scan.skills = vec![skill("notes", PRODUCT), skill("pdf", "Claude")];
            let setup = serde_json::json!({"mcpServers": {"files": {"command": "npx"}}});
            p.scan.servers = servers::parse("Claude", &setup);
        });
        cx.simulate_resize(size(px(900.), px(1400.)));
        click(cx, "More");
        click(cx, "Extensions");
        p.update(cx, |p, _| {
            assert!(p.page == Page::Skills);
            assert!(p.prefs.skills.is_empty() && p.prefs.servers.is_empty());
        });
        click(cx, "pdf");
        click(cx, "files");
        p.update(cx, |p, _| {
            assert_eq!(p.prefs.skills, ["pdf"]);
            assert_eq!(p.prefs.servers, ["Claude/files"]);
        });
        click(cx, "Use all skills");
        p.update(cx, |p, _| assert_eq!(p.prefs.skills, ["notes", "pdf"]));
        click(cx, "Use all skills");
        p.update(cx, |p, _| assert!(p.prefs.skills.is_empty()));
        click(cx, "Add skill");
        p.update(cx, |p, _| assert!(p.status.contains("GitHub link")));
        click(cx, "Choose a model");
        p.update(cx, |p, _| assert!(p.page == Page::Brains));
    }
    #[gpui::test]
    fn a_paused_task_offers_to_continue(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        p.update(cx, |p, cx| {
            p.phase = Phase::Paused;
            p.jobs = vec![record(7, "running", Job::default())];
            cx.notify();
        });

        click(cx, "Continue");
        p.update(cx, |p, cx| {
            assert!(p.sent.borrow()[0].starts_with("Resume(Target { id: 7,"));
            p.phase = Phase::Idle;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Continue").is_none());
        assert!(cx.debug_bounds("Stop").is_some());
        click(cx, "Ask Skyhand");
        assert!(cx.debug_bounds("Pause").is_some());
    }
    #[gpui::test]
    fn microphone_settings_apply_at_once(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        let first = p.update(cx, |p, cx| {
            listening(p);
            p.page = Page::Settings;
            p.scan.microphones = vec!["Desk".into()];
            cx.notify();
            p.mic.clone().unwrap()
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("System default").is_some());
        p.update_in(cx, |p, w, cx| {
            p.prefs.microphone = "Headset".into();
            p.command(Cmd::Sensitivity(0.3), w, cx);
            assert_eq!(p.prefs.sensitivity, 0.3);
            // The old recording ends and a new one is getting ready.
            assert!(first.load(Ordering::SeqCst));
            assert!(!p.mic.as_ref().unwrap().load(Ordering::SeqCst));
            assert!(!p.control.as_ref().unwrap().ready);
        });
        cx.run_until_parked();
        let missing = "Headset (not connected, using the system default)";
        assert!(cx.debug_bounds(missing).is_some());
        click(cx, "Desk");
        p.update(cx, |p, _| assert_eq!(p.prefs.microphone, "Desk"));
    }
    #[gpui::test]
    fn dictation_never_interrupts_and_cancellation_discards_late_words(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.busy = true;
            p.jobs = vec![record(2, "running", Job::default())];
            let first = Arc::new(AtomicBool::new(false));
            p.mic = Some(first.clone());
            let phrase = |text| {
                Ok(Voice::Phrase {
                    words: sure(text),
                    more: false,
                })
            };
            p.accept_draft(&first, None, phrase("Draft only"), cx);
            assert_eq!(p.task.read(cx).value(), "Draft only");
            assert!(p.sent.borrow().is_empty());
            p.stop(cx);
            assert!(first.load(Ordering::SeqCst));
            p.mic = Some(Default::default());
            p.accept_draft(&first, None, phrase("Late words"), cx);
            assert_eq!(p.task.read(cx).value(), "");
            assert_eq!(*p.sent.borrow(), ["Stop", "Listening(false)"]);
        });
    }
    #[gpui::test]
    fn enabling_voice_preserves_mode_and_lock_stops_recording(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            p.mode = Mode::Guide;
            p.busy = true;
            p.scan.speech = true;
            p.scan.access = [true; 5];
            p.jobs = vec![record(
                3,
                "running",
                Job {
                    mode: Mode::Guide,
                    ..Default::default()
                },
            )];
            p.command(Cmd::Control, w, cx);
            let recording = p.mic.clone().unwrap();
            assert_eq!(p.mode, Mode::Guide);
            assert_eq!(*p.sent.borrow(), ["Listening(true)"]);
            p.sync(
                Status {
                    locked: true,
                    ..Default::default()
                },
                cx,
            );
            assert!(recording.load(Ordering::SeqCst));
            assert!(p.control.is_none() && p.mic.is_none());
            p.command(Cmd::Mic, w, cx);
            assert!(p.mic.is_none() && p.locked);
        });
    }
    #[gpui::test]
    fn spoken_target_cannot_move_to_a_new_task_or_revision(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.jobs = vec![record(5, "running", Job::default())];
            for change_id in [false, true] {
                p.sent.borrow_mut().clear();
                p.hear(Ok(Voice::Speech), cx);
                if change_id {
                    p.jobs[0].id += 1;
                } else {
                    p.jobs[0].updated += 1;
                }
                p.hear(
                    Ok(Voice::Phrase {
                        words: sure("Use the second one."),
                        more: false,
                    }),
                    cx,
                );
                assert_eq!(*p.sent.borrow(), ["Hold", "Pause", "Release"]);
            }
        });
    }
    #[gpui::test]
    fn floating_follow_up_keeps_voice_task_and_never_approves(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.chat.thread = Some(7);
            p.jobs = vec![record(
                7,
                "running",
                Job {
                    goal: "Write a note".into(),
                    mode: Mode::Guide,
                    ..Default::default()
                },
            )];
            assert!(say(p, "Use the first title.", cx)[1].contains("Target { id: 7,"));
            p.jobs[0].updated += 1;
            p.jobs[0].state = "approval".into();
            p.sent.borrow_mut().clear();
        });
        p.update_in(cx, |p, w, cx| {
            w.focus(&p.task.focus_handle(cx), cx);
            cx.notify();
        });
        cx.simulate_resize(size(px(620.), px(340.)));
        cx.simulate_input("Change the title to Monday");
        press_enter(cx);
        p.update(cx, |p, _| {
            let sent = p.sent.borrow();
            let target = Target::from(&p.jobs[0]);
            assert_eq!(sent.len(), 1, "{sent:?}");
            assert_eq!(
                sent[0],
                format!("Interrupt {{ target: {target:?}, text: \"Change the title to Monday\" }}")
            );
            assert!(p.editing.is_none() && p.mic.is_some());
        });
        click(cx, "More");
        cx.simulate_resize(size(px(620.), px(400.)));
        click(cx, "Stop and hide");
        p.update(cx, |p, _| {
            assert!(p.mic.is_none() && p.control.is_none());
            assert!(p.sent.borrow().iter().any(|s| s == "Exit"));
        });
    }
    #[gpui::test]
    fn inbox_requires_review_when_the_follow_up_target_changes(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.jobs = vec![record(
                5,
                "done",
                Job {
                    goal: "A recently completed task".into(),
                    ..Default::default()
                },
            )];
            p.show_inbox();
            cx.notify();
        });
        cx.simulate_resize(size(px(980.), px(700.)));
        click(cx, "Follow up");
        cx.simulate_input("Try a different font");
        p.update(cx, |p, cx| {
            p.jobs[0].updated += 1;
            cx.notify();
        });
        press_enter(cx);
        p.update(cx, |p, _| assert_eq!(p.sent.borrow().len(), 1));
        click(cx, "Use latest");
        click(cx, "Update");
        p.update(cx, |p, _| {
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 3, "{sent:?}");
            assert!(sent[2].starts_with("Interrupt {") && sent[2].contains("Try a different font"));
        });
    }
    #[gpui::test]
    fn dictation_fills_the_task_while_the_user_speaks(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.dictated(Ok(Voice::Ready), cx);
            assert_eq!(p.status, "Listening…");
            p.dictated(Ok(Voice::Partial("Write".into())), cx);
            assert_eq!(p.task.read(cx).value(), "Write");
            let words = sure("Write a note.");
            p.dictated(Ok(Voice::Phrase { words, more: false }), cx);
            assert_eq!(p.task.read(cx).value(), "Write a note.");
            assert!(p.status.contains("press Enter") && p.sent.borrow().is_empty());
        });
    }
    #[gpui::test]
    fn voice_results_stay_in_the_floating_bar(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        let record = |state: &str, task: Job| Status {
            jobs: vec![Record {
                id: 7,
                state: state.into(),
                updated: 1,
                task,
            }],
            ..Default::default()
        };
        p.update(cx, |p, cx| {
            listening(p);
            p.tracking = Some(7);
            let task = Job {
                mode: Mode::Control,
                summary: "Open Safari".into(),
                ..Default::default()
            };
            // The same result without voice control would open the window.
            p.sync(record("done", task), cx);
            assert!(p.page == Page::Tasks && p.tracking.is_none());
            assert_eq!(p.heard, "Open Safari");
            // A common recognition artifact does not replace the previous answer.
            assert_eq!(say(p, "Thank you.", cx), ["Hold", "Release"]);
            assert_eq!(p.heard, "Open Safari");
            // A request for a model needs one to be set up.
            p.obey(&sure("Computer, plan my week."), cx);
            assert!(p.heard.starts_with("Choose a model"), "{}", p.heard);
            assert!(p.tracking.is_none() && p.control.is_some());
            assert_eq!(say(p, "Stop listening.", cx), ["Hold", "Listening(false)"]);
            assert!(p.control.is_none() && p.mic.is_none() && p.page == Page::Tasks);
            // Ending voice input preserves the chosen mode.
            assert_eq!(p.mode, Mode::Control);
        });
    }
    #[gpui::test]
    fn voice_cannot_do_more_than_the_mode_allows(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            listening(p);
            p.obey(&sure("Just show me how."), cx);
            assert_eq!((p.mode, p.heard.as_str()), (Mode::Guide, "Guide mode"));
            p.obey(&sure("Click Save."), cx);
            assert!(p.heard.contains("Say “Control mode” first"), "{}", p.heard);
            p.obey(&sure("Find Save."), cx);
            // Allowed here, so it got as far as the missing agent.
            assert!(p.heard.contains("agent is connecting"), "{}", p.heard);
            p.obey(&sure("Ask mode."), cx);
            p.obey(&sure("Find Save."), cx);
            assert!(p.heard.contains("Say “Guide mode” first"), "{}", p.heard);
        });
    }
    #[gpui::test]
    fn an_emergency_stop_waits_for_a_click(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            p.page = Page::Tasks;
            listening(p);
            p.obey(&sure("Emergency stop."), cx);
            assert!(p.locked);
            assert!(p.mic.is_none() && p.control.is_none());
            p.scan.speech = true;
            p.scan.access = [true; 5];
            p.command(Cmd::Control, w, cx);
            assert!(p.mic.is_none() && p.status == EMERGENCY);
            p.task.update(cx, |f, cx| f.set("Open Safari".into(), cx));
            p.command(Cmd::Submit, w, cx);
            assert!(!p.busy && p.status == EMERGENCY);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Turn back on").is_some());
        p.update(cx, |p, cx| {
            p.sync(Status::default(), cx);
            assert!(p.locked, "A stale status reply cannot clear emergency stop");
        });
        click(cx, "Turn back on");
        p.update(cx, |p, _| {
            assert_eq!(p.sent.borrow().last().unwrap(), "Unlock");
            assert!(p.locked, "Wait for the daemon to confirm the unlock");
        });
    }
    #[gpui::test]
    fn a_mode_change_invalidates_pending_authority(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.chat.prompt = Some(chat::Prompt::Control("Click Save".into(), false));
            p.switch(Mode::Ask, cx);
            assert!(p.chat.prompt.is_none());
            assert_eq!(p.chat.limit, Some(Mode::Ask));
        });
    }
    #[gpui::test]
    fn voice_control_explains_what_is_missing(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            p.command(Cmd::Control, w, cx);
            assert!(
                p.page == Page::Tasks
                    && p.control.is_none()
                    && matches!(p.chat.prompt, Some(chat::Prompt::Speech))
            );
            p.scan.speech = true;
            p.command(Cmd::Control, w, cx);
            if cfg!(target_os = "macos") {
                assert!(p.page == Page::Tasks && p.mic.is_none());
                assert!(p.status.contains("Microphone"));
            } else {
                assert!(p.mic.is_some());
            }
        });
    }
    #[gpui::test]
    fn mode_limits_are_optional_and_can_be_reset(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        for mode in [Mode::Control, Mode::Guide, Mode::Ask] {
            p.update(cx, |p, cx| {
                p.obey(&sure(&format!("{} mode", mode.name())), cx);
                assert_eq!(p.chat.limit, Some(mode));
                cx.notify();
            });
            let label = match mode {
                Mode::Control => "Control mode",
                Mode::Guide => "Guide mode",
                Mode::Ask => "Ask mode",
            };
            click(cx, label);
            p.update(cx, |p, _| assert!(p.chat.limit.is_none()));
        }
    }
    #[gpui::test]
    fn brain_picker(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        click(cx, "More");
        click(cx, "Connections");
        p.update(cx, |p, _| assert!(p.page == Page::Brains));
        assert!(cx.debug_bounds("Detect again").is_some());
    }
    #[gpui::test]
    fn menu_commands_reach_the_window(cx: &mut TestAppContext) {
        cx.update(commands);
        let (p, cx) = cx.add_window_view(|w, cx| {
            let panel = Panel::init(w.window_handle(), cx);
            let weak = cx.weak_entity();
            cx.set_global(Front(weak));
            panel
        });
        cx.simulate_keystrokes(ui::chord!("3"));
        p.update(cx, |p, _| assert!(p.page == Page::Schedules));
        cx.dispatch_action(Preferences);
        p.update(cx, |p, _| assert!(p.page == Page::Settings));
        // A new task is ready for typing, and Enter starts it.
        cx.simulate_keystrokes(ui::chord!("n"));
        cx.simulate_input("Find Save");
        press_enter(cx);
        p.update(cx, |p, cx| {
            assert_eq!(p.task.read(cx).value(), "Find Save");
            assert!(p.page == Page::Tasks && !p.status.is_empty());
        });
    }
    #[gpui::test]
    fn the_open_task_stays_put_and_return_never_approves(cx: &mut TestAppContext) {
        let record = |id, state: &str| Record {
            id,
            state: state.into(),
            updated: id,
            task: Job::default(),
        };
        let status = |jobs| Status {
            jobs,
            ..Default::default()
        };
        cx.update(commands);
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        p.update(cx, |p, cx| {
            p.sync(status(vec![record(2, "done"), record(1, "approval")]), cx)
        });
        click(cx, "More");
        click(cx, "Activity");
        p.update(cx, |p, cx| {
            assert_eq!(p.choice, Some(1));
            let jobs = vec![
                record(3, "approval"),
                record(2, "done"),
                record(1, "approval"),
            ];
            p.sync(status(jobs), cx);
            assert_eq!(p.choice, Some(1));
            p.status = "untouched".into();
        });
        press_enter(cx);
        p.update(cx, |p, _| {
            assert_eq!(p.status, "untouched");
            assert!(p.page == Page::Inbox && !p.busy);
        });
        cx.simulate_keystrokes("up");
        p.update(cx, |p, _| assert_eq!(p.choice, Some(2)));
    }
    #[gpui::test]
    fn inbox(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        click(cx, "More");
        click(cx, "Activity");
        click(cx, "Ask Skyhand");
        p.update(cx, |p, _| assert!(p.page == Page::Tasks));
    }
    #[gpui::test]
    fn held_task_commands(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.page = Page::Inbox;
            p.jobs.push(Record {
                id: 1,
                task: Job {
                    goal: "send".into(),
                    ..Job::default()
                },
                state: "approval".into(),
                updated: 0,
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Approve once").is_some());
        assert!(cx.debug_bounds("Deny").is_some());
        p.update(cx, |p, cx| {
            p.jobs[0].state = "denied".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Approve once").is_none());
    }
    fn accessible(p: &mut Panel) {
        p.online = true;
        p.scan.access = [true; 5];
        p.prefs.pinned.clear();
        p.scan.brains = vec![Choice {
            id: "local".into(),
            model: "test".into(),
            local: true,
        }];
    }
    fn sample_region() -> skyhand_core::Region {
        skyhand_core::Region::window(&skyhand_core::Observation {
            width: 1280,
            height: 720,
            window: 5,
            frame: Some(skyhand_core::WindowFrame {
                x: 10,
                y: 10,
                w: 900,
                h: 550,
                display: 1,
            }),
            ..Default::default()
        })
        .unwrap()
        .select(30, 30, 110, 50)
        .unwrap()
    }
    #[gpui::test]
    fn control_waits_for_preferences_and_dismissal_does_not_grant_access(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            accessible(p);
            p.prefs_loaded = false;
            assert!(!p.message("Click Grid", false, None, cx));
            p.offer_control(cx);
            assert!(p.chat.prompt.is_none() && p.sent.borrow().is_empty());
            p.prefs_loaded = true;
            p.offer_control(cx);
            cx.notify();
        });
        cx.simulate_resize(size(px(bar::WIDTH), px(360.)));
        cx.run_until_parked();
        assert!(cx.debug_bounds("Only this session").is_none());
        assert!(cx.debug_bounds("Allow & remember").is_some());
        click(cx, "Not now");
        p.update(cx, |p, cx| {
            assert!(p.chat.prompt.is_none() && !p.control_allowed());
            p.confirm_control(chat::Prompt::EnableControl, cx);
            assert!(!p.control_allowed() && p.sent.borrow().is_empty());
        });
    }
    #[gpui::test]
    fn saved_control_covers_typed_and_spoken_requests_in_a_new_panel(cx: &mut TestAppContext) {
        let (panel, view) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        let saved = panel.update(view, |p, cx| {
            accessible(p);
            p.offer_control(cx);
            p.confirm_control(chat::Prompt::EnableControl, cx);
            p.prefs.clone()
        });
        for voice in [false, true] {
            let (fresh, view) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
            fresh.update(view, |p, cx| {
                accessible(p);
                p.prefs = saved.clone();
                assert!(p.message("Click Grid", voice, None, cx));
                assert!(p.chat.prompt.is_none());
                assert_eq!(p.sent.borrow().len(), 1);
            });
        }
    }
    #[gpui::test]
    fn frame_and_control_consent_are_bound_to_the_draft(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            accessible(p);
            p.chat.region = Some(sample_region());
            w.focus(&p.task.focus_handle(cx), cx);
            cx.notify();
        });
        cx.simulate_resize(size(px(bar::WIDTH), px(360.)));
        cx.simulate_input("Click this");
        press_enter(cx);
        p.update(cx, |p, _| {
            assert!(p.sent.borrow().is_empty());
            assert!(matches!(
                p.chat.prompt,
                Some(chat::Prompt::Control(_, false))
            ));
        });
        click(cx, "Allow & remember");
        p.update(cx, |p, cx| {
            assert!(p.control_allowed() && p.chat.region.is_none());
            assert!(p.task.read(cx).value().is_empty());
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 1);
            for fragment in [
                "Start {",
                "mode: Control",
                "commands: true",
                "fallback: None",
                "region: Some(Region",
                "width: 110",
            ] {
                assert!(sent[0].contains(fragment), "{sent:?}");
            }
        });
        click(cx, "Ask Skyhand");
        cx.simulate_input("Find Save");
        click(cx, "Send");
        p.update(cx, |p, cx| {
            let last = p.sent.borrow().last().unwrap().clone();
            assert!(
                last.contains("mode: Guide")
                    && last.contains("region: None")
                    && last.contains("fallback: Some(Guide)")
            );
            p.exit_session(cx);
            assert!(p.control_allowed());
        });
    }
    #[gpui::test]
    fn changed_request_cannot_take_old_consent(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            accessible(p);
            p.task.update(cx, |f, cx| f.set("Click Grid".into(), cx));
            p.submit_bar(cx);
            let prompt = p.chat.prompt.clone().unwrap();
            p.task.update(cx, |f, cx| f.set("Click Preview".into(), cx));
            p.chat_event(chat::Event::Confirm(prompt), w, cx);
            assert!(!p.control_allowed() && p.sent.borrow().is_empty());
        });
    }
    #[gpui::test]
    fn automatic_only_uses_permitted_models_and_limits_local_fallback(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            accessible(p);
            p.scan.brains.insert(
                0,
                Choice {
                    id: "cloud".into(),
                    model: "unknown".into(),
                    local: false,
                },
            );
            assert!(p.ready());
            p.scan.brains.pop();
            assert!(!p.ready());
            assert!(!p.message("Explain my spreadsheet", false, None, cx));
            assert!(matches!(p.chat.prompt, Some(chat::Prompt::Connect)));
            assert!(p.sent.borrow().is_empty());
            p.prefs.consent.push("cloud".into());
            assert!(p.ready());
            p.prefs.local_only = true;
            assert!(!p.ready());
            p.prefs.pinned = COMMANDS.into();
            p.prefs.local_only = false;
            assert!(!p.ready());
            assert!(p.message("What can I click?", false, None, cx));
            assert!(
                p.sent.borrow()[0].contains("mode: Ask")
                    && p.sent.borrow()[0].contains("fallback: None")
            );
        });
    }
    #[gpui::test]
    fn typed_questions_hold_current_revision_before_answering(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        p.update_in(cx, |p, w, cx| {
            p.chat.thread = Some(57);
            p.jobs = vec![record(
                57,
                "running",
                Job {
                    goal: "Update the note".into(),
                    mode: Mode::Control,
                    ..Default::default()
                },
            )];
            p.busy = true;
            w.focus(&p.task.focus_handle(cx), cx);
            cx.notify();
        });
        cx.simulate_input("What have");
        cx.simulate_input(" you done?");
        p.update(cx, |p, _| {
            assert_eq!(
                *p.sent.borrow(),
                [format!("Compose({:?})", Target::from(&p.jobs[0]))]
            );
        });
        press_enter(cx);
        p.update(cx, |p, cx| {
            assert_eq!(p.sent.borrow().len(), 2);
            assert!(p.sent.borrow()[1].starts_with("Question { target: Target { id: 57,"));
            p.jobs[0].state = "paused".into();
            p.jobs[0].task.answer = Some("I opened your note.".into());
            p.jobs[0].updated += 1;
            p.busy = false;
            cx.notify();
        });
        click(cx, "Continue");
        p.update(cx, |p, _| {
            assert_eq!(
                p.sent.borrow()[2],
                format!("Resume({:?})", Target::from(&p.jobs[0]))
            )
        });
    }
    #[gpui::test]
    fn replying_to_a_clarification_supports_frames_and_follow_up_questions(
        cx: &mut TestAppContext,
    ) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.chat.thread = Some(8);
            p.jobs = vec![record(
                8,
                "question",
                Job {
                    question: Some("Which option?".into()),
                    mode: Mode::Control,
                    ..Default::default()
                },
            )];
            listening(p);
            let sent = say(p, "Computer, what do these options mean", cx);
            assert!(
                sent[1].starts_with("Question { target: Target { id: 8,"),
                "{sent:?}"
            );
            p.sent.borrow_mut().clear();
            p.chat.region = Some(sample_region());
            p.task
                .update(cx, |f, cx| f.set("The one in this frame".into(), cx));
            p.submit_bar(cx);
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert!(
                sent[0].starts_with("Framed { target: Target { id: 8")
                    && sent[0].contains("side: false")
            );
            assert!(p.chat.region.is_none());
        });
    }
    #[gpui::test]
    fn stale_inline_reply_stays_a_draft_and_never_approves(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            p.chat.thread = Some(5);
            p.jobs = vec![record(5, "approval", Job::default())];
            let old = Target::from(&p.jobs[0]);
            p.task
                .update(cx, |f, cx| f.set("Use the second button".into(), cx));
            p.draft_changed(cx);
            p.jobs[0].updated += 1;
            p.submit_bar(cx);
            assert!(!p.task.read(cx).value().is_empty() && p.status.contains("changed"));
            p.clear_draft(cx);
            p.command(Cmd::Review(old, true), w, cx);
            assert!(p.sent.borrow().is_empty());
            p.task.update(cx, |f, cx| f.set("Continue".into(), cx));
            p.submit_bar(cx);
            assert!(p.sent.borrow().is_empty());
        });
    }
    #[gpui::test]
    fn vague_request_keeps_the_original_goal_and_waits_for_a_choice(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        p.update_in(cx, |p, w, cx| {
            accessible(p);
            w.focus(&p.task.focus_handle(cx), cx);
        });
        cx.simulate_input("Help me redesign this website");
        press_enter(cx);
        p.update(cx, |p, cx| {
            assert!(p.sent.borrow().is_empty());
            assert!(p.task.read(cx).value().is_empty());
            assert_eq!(
                p.chat.clarification.as_deref(),
                Some("Help me redesign this website")
            );
        });
        cx.simulate_input("Both, make the layout simpler");
        press_enter(cx);
        click(cx, "Allow & remember");
        p.update(cx, |p, _| {
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert!(
                sent[0].contains("Help me redesign this website")
                    && sent[0].contains("make the layout simpler")
                    && sent[0].contains("mode: Control")
            );
        });
    }
    #[gpui::test]
    fn a_recurring_request_waits_for_a_click_and_never_runs_immediately(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Ask Skyhand");
        p.update_in(cx, |p, w, cx| {
            accessible(p);
            w.focus(&p.task.focus_handle(cx), cx);
        });
        cx.simulate_input("Open Calculator every Monday at 9 AM");
        press_enter(cx);
        p.update(cx, |p, _| {
            assert!(p.sent.borrow().is_empty() && p.page == Page::Tasks);
            assert_eq!(chat::recurrence("0 9 * * 1"), "Mondays at 09:00");
        });
        click(cx, "Add schedule");
        p.update(cx, |p, _| {
            assert_eq!(
                *p.sent.borrow(),
                [r#"Schedule("Open Calculator", "0 9 * * 1")"#]
            )
        });
    }

    #[gpui::test]
    fn use_frame_answers_only_the_exact_pending_question(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.chat.thread = Some(16);
            p.jobs = vec![record(
                16,
                "question",
                Job {
                    question: Some("Which button?".into()),
                    ..Default::default()
                },
            )];
            p.chat.target = Some(Target::from(&p.jobs[0]));
            p.chat.region = Some(sample_region());
            cx.notify();
        });
        click(cx, "Use frame as answer");
        p.update(cx, |p, cx| {
            assert!(p.chat.target.is_none() && p.chat.region.is_none());
            assert_eq!(p.sent.borrow().len(), 1);
            let first = p.sent.borrow()[0].clone();
            assert!(
                first.starts_with("Framed { target: Target { id: 16,")
                    && first.contains("side: false")
            );
            p.jobs[0].state = "approval".into();
            p.jobs[0].task.question = None;
            p.jobs[0].updated += 1;
            p.chat.region = Some(sample_region());
            p.chat.target = Some(Target::from(&p.jobs[0]));
            p.sent.borrow_mut().clear();
            p.task.update(cx, |f, cx| f.set("Yes".into(), cx));
            p.submit_bar(cx);
            assert!(p.sent.borrow().is_empty() && p.status.contains("on screen"));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("Use frame as answer").is_none());
    }
    #[gpui::test]
    fn stopping_cancels_a_request_before_it_can_take_focus(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            let flag = p.cancelled.clone();
            p.stop(cx);
            assert!(flag.load(Ordering::SeqCst));
            assert!(!p.cancelled.load(Ordering::SeqCst));
            let error = dispatch(Request::Resume(Target { id: 8, updated: 4 }), &flag)
                .err()
                .unwrap();
            assert_eq!(error.to_string(), "Cancelled");
        });
    }
}
