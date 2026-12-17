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
    Mode, PRODUCT, Task as Job,
    store::{Record, Settings, Store},
};
use skyhand_mcp::{Session, ordered};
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
    fn run(prefs: &Settings) -> Self {
        let (screen, ax) = skyhand_perception::permissions();
        let (mic, notes) = native::extra_status();
        let brains = ordered(
            skyhand_brains::discover(prefs.local_only),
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
    tray: Option<native::Tray>,
    main: AnyWindowHandle,
    pill: bool,
    api: String,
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
            tray: None,
            pill: false,
            api: "openai".into(),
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
                                "stop" => s.stop(cx),
                                _ => {}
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
        panel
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
        self.work(
            cx,
            move || Ok(Scan::run(&prefs)),
            move |s, scan, _| {
                s.scan = scan;
                s.checking = false;
            },
        );
    }
    fn persist(&self, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        self.work(
            cx,
            move || Store::open()?.save_settings(&prefs),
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
        self.work(
            cx,
            || {
                if let Ok(control) = skyhand_mcp::monitor() {
                    control.interrupt(true);
                }
                Ok(())
            },
            |_, _, _| {},
        );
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
        match self.scan.brains.first() {
            None => {
                self.page = Page::Brains;
                self.status = "Connect a brain to begin.".into();
                return;
            }
            Some(b) if !b.local && !self.prefs.consent.contains(&b.id) => {
                self.page = Page::Brains;
                self.status = format!("Review screen access for {} before you start.", b.label());
                return;
            }
            _ => {}
        }
        self.busy = true;
        self.cancelled = Default::default();
        let cancelled = self.cancelled.clone();
        self.status = "Switch to your target window…".into();
        self.compact(window, cx);
        let prefs = self.prefs.clone();
        let work = cx
            .background_executor()
            .scheduler_executor()
            .spawn_dedicated(move |ex| async move {
                ex.timer(Duration::from_secs(3)).await;
                let db = Store::open()?;
                anyhow::ensure!(!cancelled.load(Ordering::SeqCst), "Stopped");
                let task_id = match id {
                    Some(id) => id,
                    None => db.enqueue(&job)?,
                };
                let mut session = Session::default();
                session.task = job;
                session.settings = prefs;
                session.id = Some(task_id);
                db.save(task_id, &session.task, "running")?;
                let result = session.resume(id.is_some());
                if let Err(e) = result
                    && session.state == "running"
                {
                    session.task.summary = e.to_string();
                    db.save(task_id, &session.task, "failed")?;
                }
                if session.settings.voice && session.state == "done" {
                    skyhand_inference::speak(&session.task.summary)?;
                }
                db.list()
            });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.busy = false;
                match result {
                    Ok(jobs) => {
                        s.jobs = jobs;
                        s.status.clear();
                        s.page = Page::Inbox;
                    }
                    Err(e) => s.status = e.to_string(),
                }
                s.open(cx);
            });
        })
        .detach();
    }
    fn command(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        self.status.clear();
        match cmd {
            Cmd::Visit(page) => self.page = page,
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
            Cmd::Review(id, false) => self.work(
                cx,
                move || {
                    let db = Store::open()?;
                    db.save(id, &db.get(id)?.task, "denied")?;
                    db.list()
                },
                |s, jobs, _| s.jobs = jobs,
            ),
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
    if std::env::args().nth(1).as_deref() == Some("__overlay") {
        return skyhand_overlay::serve();
    }
    gpui_platform::application().with_assets(Art).run(|cx| {
        field::bind(cx);
        let bounds = Bounds::centered(None, size(px(930.), px(676.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(815.), px(590.))),
            titlebar: Some(TitlebarOptions {
                title: Some(PRODUCT.into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(20.), px(20.))),
            }),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            window.on_window_should_close(cx, |window, _| {
                window.minimize_window();
                false
            });
            cx.new(|cx| Panel::init(window.window_handle(), cx))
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
