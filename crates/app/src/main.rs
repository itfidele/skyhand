#![cfg_attr(windows, windows_subsystem = "windows")]
mod field;
mod native;
mod views;
use anyhow::Result;
use field::Field;
use gpui::{
    AnyWindowHandle, App, AssetSource, Bounds, ClickEvent, Context, Div, ElementId, Entity,
    Focusable, FontWeight, KeyDownEvent, SharedString, Stateful, Svg, TitlebarOptions, WeakEntity,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point,
    prelude::*, px, rgb, size, svg,
};
use skyhand_core::{
    COMMANDS, Mode, PRODUCT, Task as Job,
    store::{Record, Settings, Store},
};
use skyhand_daemon::{Request, Status, request};
use skyhand_mcp::ordered;
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Start,
    Permissions,
    Brains,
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
}
impl Scan {
    fn run(prefs: &Settings, discover: bool) -> Self {
        let (screen, ax) = skyhand_perception::permissions();
        let (mic, notes) = native::extra_status();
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
        .map(|p| Choice {
            id: p.id,
            model: p.model,
            local: p.local,
        })
        .collect();
        Self {
            brains,
            access: [
                screen,
                ax,
                skyhand_actuation::monitoring_permission(),
                mic,
                notes,
            ],
            speech: skyhand_inference::ready(),
        }
    }
}
struct Panel {
    page: Page,
    mode: Mode,
    task: Entity<Field>,
    key: Entity<Field>,
    filter: Entity<Field>,
    prefs: Settings,
    scan: Scan,
    status: String,
    jobs: Vec<Record>,
    mic: Option<Arc<AtomicBool>>,
    busy: bool,
    cancelled: Arc<AtomicBool>,
    checking: bool,
    scan_id: u64,
    tray: Option<native::Tray>,
    main: AnyWindowHandle,
    pill: bool,
    api: String,
    cron: Entity<Field>,
    schedules: Vec<(i64, String, String)>,
    pending: bool,
    online: bool,
    notified: std::collections::HashSet<(i64, i64)>,
    tracking: Option<i64>,
    persist_seq: Arc<std::sync::atomic::AtomicU64>,
}
#[derive(Clone)]
enum Cmd {
    Visit(Page),
    Permission(usize),
    Refresh,
    Finish,
    Choose(Mode),
    Submit,
    Stop,
    Mic,
    Voice,
    Download,
    Local,
    Share(String),
    Pin(String),
    Api(String),
    SaveKey,
    Speed,
    Idle,
    SaveFilter,
    Example(&'static str),
    Compact,
    Review(i64, bool),
    Open,
    Login,
    Schedule,
    Remove(i64),
    Builtin,
    Router,
    Spend,
    Sort,
}
impl Panel {
    fn init(main: AnyWindowHandle, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            main,
            page: Page::Start,
            mode: Mode::Point,
            task: cx.new(|cx| Field::new("What would you like help with?", false, cx)),
            key: cx.new(|cx| Field::new("Paste an API key", true, cx)),
            filter: cx.new(|cx| Field::new("Apps to block, separated by commas", false, cx)),
            prefs: Settings::default(),
            scan: Scan {
                access: [false; 5],
                brains: vec![],
                speech: false,
            },
            status: "Opening your workspace…".into(),
            jobs: vec![],
            mic: None,
            busy: false,
            cancelled: Default::default(),
            checking: true,
            scan_id: 0,
            tray: None,
            pill: false,
            api: "openai".into(),
            cron: cx.new(|cx| Field::new("0 8 * * 1-5", false, cx)),
            schedules: vec![],
            pending: false,
            online: false,
            notified: Default::default(),
            tracking: None,
            persist_seq: Default::default(),
        };
        if cx.is_test() {
            panel.checking = false;
            return panel;
        }
        panel.tray = native::install().ok();
        panel.work(
            cx,
            || {
                let db = Store::open()?;
                Ok((db.settings()?, db.list()?))
            },
            |s, (prefs, jobs), cx| {
                s.filter
                    .update(cx, |f, cx| f.set(prefs.policy.deny.join(", "), cx));
                s.page = if prefs.setup {
                    Page::Tasks
                } else {
                    Page::Permissions
                };
                s.prefs = prefs;
                s.jobs = jobs;
                s.status.clear();
                s.refresh(cx);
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
                                    s.page = Page::Inbox;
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
            loop {
                let status = cx
                    .background_executor()
                    .spawn(async move {
                        if let Ok(r) = request(Request::Status)
                            && !r.outdated()
                        {
                            return Ok(r);
                        }
                        skyhand_daemon::start()?;
                        request(Request::Status)
                    })
                    .await;
                if this
                    .update(cx, |s, cx| match status {
                        Ok(reply) => {
                            s.online = true;
                            s.sync(reply, cx)
                        }
                        Err(e) => {
                            s.online = false;
                            s.status = e.to_string();
                            cx.notify()
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
            }
        })
        .detach();
        panel
    }
    fn sync(&mut self, status: Status, cx: &mut Context<Self>) {
        for r in &status.jobs {
            if r.state == "approval"
                && let Some(held) = &r.task.held
                && self.notified.insert((r.id, r.updated))
            {
                let id = r.id;
                let stamp = r.updated;
                let detail = format!("{:?} · {}", held.action, held.target);
                self.work(
                    cx,
                    move || native::approve_notification(id, stamp, &detail),
                    |_, _, _| {},
                );
            }
        }
        let running = status.jobs.iter().any(|r| r.state == "running");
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
        if let Some(result) = done {
            self.tracking = None;
            self.page = Page::Inbox;
            self.status.clear();
            // Leave the marker and its target visible. Clicking the floating
            // bar opens the inbox when the user is ready to return.
            if result.state != "done" || result.task.mode != Mode::Point {
                self.open(cx);
            }
        }
        self.jobs = status.jobs;
        self.schedules = status.schedules;
        cx.notify()
    }
    fn send(&self, req: Request, cx: &mut Context<Self>) {
        self.work(cx, move || request(req), |s, res, cx| s.sync(res, cx));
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
        cx.spawn(async move |this, cx| {
            let result = work.await;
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
        let prefs = self.prefs.clone();
        self.scan_id += 1;
        let id = self.scan_id;
        // Optional providers are discovered when the user opens Brains.
        let discover = self.page == Page::Brains || prefs.pinned != COMMANDS;
        self.work(
            cx,
            move || Ok(Scan::run(&prefs, discover)),
            move |s, scan, _| {
                if s.scan_id == id {
                    s.scan = scan;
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
    fn provider_label(&self) -> String {
        if self.using_commands() {
            "Built-in commands".into()
        } else {
            self.scan
                .brains
                .first()
                .map(Choice::label)
                .unwrap_or_else(|| "Model unavailable".into())
        }
    }
    fn persist(&self, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        let revision = self.persist_seq.clone();
        let seq = revision.fetch_add(1, Ordering::SeqCst) + 1;
        self.work(
            cx,
            move || {
                let db = Store::open()?;
                let tx = db.conn.unchecked_transaction()?;
                tx.execute("UPDATE settings SET id=id", [])?;
                if revision.load(Ordering::SeqCst) == seq {
                    db.save_settings(&prefs)?;
                }
                tx.commit()?;
                Ok(())
            },
            |_, _, _| {},
        );
    }
    fn open(&mut self, cx: &mut Context<Self>) {
        self.pill = false;
        let main = self.main;
        cx.defer(move |cx| {
            cx.activate(true);
            let _ = main.update(cx, |_, window, _| window.activate_window());
        });
        cx.notify()
    }
    fn compact(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pill {
            return;
        }
        self.pill = true;
        let owner = cx.weak_entity();
        let mut bounds = Bounds::centered(None, size(px(546.), px(60.)), cx);
        bounds.origin.y = px(58.);
        let options = WindowOptions {
            kind: WindowKind::Floating,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            focus: false,
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            is_resizable: false,
            app_owns_titlebar_drag: true,
            ..Default::default()
        };
        cx.open_window(options, move |_, cx| {
            cx.new(|cx| {
                if let Some(entity) = owner.upgrade() {
                    cx.observe(&entity, |_, _, cx| cx.notify()).detach();
                }
                views::Pill(owner)
            })
        })
        .detach_and_log_err(cx);
        window.minimize_window();
    }
    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stop) = self.mic.take() {
            stop.store(true, Ordering::SeqCst)
        }
        self.cancelled.store(true, Ordering::SeqCst);
        self.status = "Stop requested".into();
        self.pending = false;
        self.send(Request::Stop, cx);
        cx.notify()
    }
    fn launch(&mut self, job: Job, id: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if job.goal.trim().is_empty() {
            self.status = "Enter a task first.".into();
            return;
        }
        if !self.scan.access[1] || (job.mode == Mode::Act && !self.scan.access[2]) {
            self.page = Page::Permissions;
            self.status = "Enable Accessibility and, for ACT, Input Monitoring.".into();
            return;
        }
        let commands = job.brain == COMMANDS || self.using_commands();
        match self.scan.brains.first() {
            _ if commands => {}
            None => {
                self.page = Page::Brains;
                self.status = "Select Built-in commands or choose an available model.".into();
                return;
            }
            Some(b) if !b.local && !self.prefs.consent.contains(&b.id) => {
                self.page = Page::Brains;
                self.status = format!("Review screen access for {} before you start.", b.label());
                return;
            }
            _ => {}
        }
        if !self.online {
            self.status = "Background agent is connecting. Try again shortly.".into();
            return;
        }
        let updated = self
            .jobs
            .iter()
            .find(|j| Some(j.id) == id)
            .map_or(0, |j| j.updated);
        self.pending = true;
        self.busy = true;
        self.cancelled = Default::default();
        let cancelled = self.cancelled.clone();
        self.status = "Switch to your target window…".into();
        self.compact(window, cx);
        let work = cx
            .background_executor()
            .scheduler_executor()
            .spawn_dedicated(move |ex| async move {
                ex.timer(Duration::from_secs(3)).await;
                anyhow::ensure!(!cancelled.load(Ordering::SeqCst), "Stopped");
                request(match id {
                    Some(id) => Request::Review {
                        id,
                        approve: true,
                        updated,
                    },
                    None => Request::Submit {
                        goal: job.goal,
                        mode: job.mode,
                        commands,
                    },
                })
            });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.pending = false;
                s.busy = false;
                match result {
                    Ok(res) => {
                        s.tracking = id.or_else(|| res.jobs.iter().map(|r| r.id).max());
                        s.status.clear();
                        s.sync(res, cx);
                    }
                    Err(e) => {
                        s.status = e.to_string();
                        s.open(cx);
                    }
                }
            });
        })
        .detach();
    }
    fn command(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        self.status.clear();
        match cmd {
            Cmd::Visit(page) => {
                self.page = page;
                if page == Page::Brains && !cx.is_test() {
                    self.refresh(cx);
                }
            }
            Cmd::Permission(i) => self.work(
                cx,
                move || native::permission(i),
                |s, _, _| s.status = "Check again after changing permissions.".into(),
            ),
            Cmd::Refresh => self.refresh(cx),
            Cmd::Choose(m) => self.mode = m,
            Cmd::Example(t) => {
                self.task.update(cx, |f, cx| f.set(t.into(), cx));
                window.focus(&self.task.focus_handle(cx), cx);
            }
            Cmd::Finish => {
                self.prefs.setup = true;
                self.persist(cx);
                self.page = Page::Tasks;
            }
            Cmd::Submit => self.launch(
                Job {
                    goal: self.task.read(cx).value(),
                    mode: self.mode,
                    ..Default::default()
                },
                None,
                window,
                cx,
            ),
            Cmd::Stop => self.stop(cx),
            Cmd::Mic => {
                if let Some(stop) = self.mic.take() {
                    stop.store(true, Ordering::SeqCst);
                    self.status = "Transcribing…".into();
                } else if !self.scan.speech {
                    self.page = Page::Settings;
                    self.status = "Install the local voice model first.".into();
                } else {
                    let stop = Arc::new(AtomicBool::new(false));
                    self.mic = Some(stop.clone());
                    let work = cx
                        .background_executor()
                        .scheduler_executor()
                        .spawn_dedicated(move |_| async move { skyhand_inference::listen(stop) });
                    cx.spawn(async move |this, cx| {
                        let result = work.await;
                        let _ = this.update(cx, |s, cx| {
                            s.mic = None;
                            match result {
                                Ok(t) => {
                                    if s.busy {
                                        s.send(Request::Interrupt(t.clone()), cx);
                                    }
                                    s.page = Page::Tasks;
                                    s.task.update(cx, |f, cx| f.set(t, cx));
                                    s.status = "Review your voice task, then press Enter.".into();
                                }
                                Err(e) => s.status = e.to_string(),
                            }
                            s.open(cx);
                        });
                    })
                    .detach();
                }
            }
            Cmd::Download if !self.prefs.local_only => {
                self.status = "Downloading the speech model…".into();
                self.work(cx, skyhand_inference::download, |s, _, cx| {
                    s.status = "Speech recognition is ready.".into();
                    s.refresh(cx);
                });
            }
            Cmd::Download => self.status = "Local-only mode blocks model downloads.".into(),
            Cmd::Voice => {
                self.prefs.voice = !self.prefs.voice;
                self.persist(cx);
            }
            Cmd::Local => {
                self.prefs.local_only = !self.prefs.local_only;
                self.scan.brains.clear();
                self.persist(cx);
                self.refresh(cx);
            }
            Cmd::Share(id) => {
                toggle(&mut self.prefs.consent, id);
                self.persist(cx);
            }
            Cmd::Pin(id) => {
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
            Cmd::Speed => {
                self.prefs.speed = match self.prefs.speed {
                    1. => 1.5,
                    1.5 => 2.,
                    2. => 0.5,
                    _ => 1.,
                };
                self.persist(cx);
            }
            Cmd::Idle => {
                self.prefs.idle = match self.prefs.idle {
                    60 => 120,
                    120 => 300,
                    300 => 30,
                    _ => 60,
                };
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
            Cmd::Compact => self.compact(window, cx),
            Cmd::Open => self.open(cx),
            Cmd::Review(id, true) => {
                if let Some(r) = self.jobs.iter().find(|j| j.id == id) {
                    self.launch(r.task.clone(), Some(id), window, cx)
                }
            }
            Cmd::Review(id, false) => self.send(
                Request::Review {
                    id,
                    approve: false,
                    updated: self
                        .jobs
                        .iter()
                        .find(|j| j.id == id)
                        .map_or(0, |j| j.updated),
                },
                cx,
            ),
            Cmd::Schedule => {
                let goal = self.task.read(cx).value();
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
            Cmd::Spend => {
                self.prefs.spend = match self.prefs.spend {
                    1. => 2.,
                    2. => 5.,
                    5. => 0.25,
                    _ => 1.,
                };
                self.persist(cx);
            }
            Cmd::Builtin => {
                if self.prefs.local_only {
                    self.status = "Downloads are disabled in local-only mode.".into();
                } else {
                    self.status = "Preparing local model…".into();
                    self.work(cx, skyhand_inference::builtin::download, |s, _, cx| {
                        s.status = "Local model downloaded.".into();
                        s.refresh(cx);
                    });
                }
            }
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
        Some("__overlay") => return skyhand_overlay::serve(),
        Some("__daemon") => return skyhand_daemon::serve(),
        _ => {}
    }
    gpui_platform::application().with_assets(Art).run(|cx| {
        field::bind(cx);
        let bounds = Bounds::centered(None, size(px(930.), px(676.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(815.), px(590.))),
            app_id: Some(skyhand_core::APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some(PRODUCT.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(20.), px(20.))),
            }),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            let panel = cx.new(|cx| Panel::init(window.window_handle(), cx));
            let weak = panel.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                // Without a tray there would be no way back, nor a way to quit.
                if weak.upgrade().is_none_or(|p| p.read(cx).tray.is_none()) {
                    cx.quit();
                    return true;
                }
                window.minimize_window();
                false
            });
            panel
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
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
    fn first_run_offers_tasks_without_a_provider(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.page = Page::Permissions;
            assert_eq!(p.prefs.pinned, COMMANDS);
            assert!(p.using_commands());
            assert_eq!(p.mode, Mode::Point);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("New task  →").is_some());
    }
    #[gpui::test]
    fn pointing_leaves_the_target_visible(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.pill = true;
            p.tracking = Some(7);
            p.sync(
                Status {
                    jobs: vec![Record {
                        id: 7,
                        state: "done".into(),
                        updated: 1,
                        task: Job {
                            mode: Mode::Point,
                            ..Default::default()
                        },
                    }],
                    ..Default::default()
                },
                cx,
            );
            assert!(p.pill && p.page == Page::Inbox);
            assert!(p.tracking.is_none() && !p.busy);
        });
    }
    #[gpui::test]
    fn pill_mode_switch(cx: &mut TestAppContext) {
        let (p, _) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, _| p.pill = true);
        let (_, cx) = cx.add_window_view(|_, _| views::Pill(p.downgrade()));
        click(cx, "ACT");
        p.update(cx, |p, _| assert_eq!(p.mode, Mode::Act));
        click(cx, "POINT");
        p.update(cx, |p, _| assert_eq!(p.mode, Mode::Point));
    }
    #[gpui::test]
    fn brain_picker(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Brains");
        p.update(cx, |p, _| assert!(p.page == Page::Brains));
        assert!(cx.debug_bounds("Detect again").is_some());
    }
    #[gpui::test]
    fn inbox(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        click(cx, "Task inbox");
        click(cx, "Start a task");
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
}
