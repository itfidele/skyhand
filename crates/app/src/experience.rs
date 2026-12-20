//! Optional interactive controls. Background jobs never inherit a live grant.
use super::*;
use crate::ui::{Theme, col, line};
use skyhand_brains::live::{Grant, Input, Session};
use skyhand_core::annotation::{self, Command};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Experience {
    enabled: bool,
    shortcut_ready: bool,
    pub(super) preview: Option<String>,
    previewing: bool,
    active: Option<Sharing>,
    /// A running microphone can gain or lose its sink without reopening it.
    sink: Arc<Mutex<Option<Input>>>,
    last_live: String,
}
struct Sharing {
    grant: Grant,
    start: Instant,
    session: Option<Session>,
    target: String,
    generation: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}
impl Drop for Sharing {
    fn drop(&mut self) {
        self.generation.store(false, Ordering::Release);
    }
}

fn meter(status: &skyhand_brains::live::Status) -> String {
    format!(
        "{} s · {} frames · {:.1} s audio · {} tokens reported · est. ${:.4}",
        status.elapsed.as_secs(),
        status.frames,
        status.samples as f64 / 16000.,
        status.tokens,
        status.estimated
    )
}

pub(super) fn timings(task: &Job) -> String {
    let t = &task.timings;
    let mut parts = vec![format!("Active {} ms", task.elapsed_ms)];
    if let Some(first) = t.first_step_ms {
        parts.push(format!("First step {first} ms"));
    }
    for (name, ms) in [
        ("Focus", t.focus_ms),
        ("Speech", t.speech_ms),
        ("Observe", t.observation_ms),
        ("Model", task.latency_ms.iter().sum()),
        ("Pointer", t.overlay_ms),
        ("Pacing", t.pacing_ms),
        ("Render wait", t.render_wait_ms),
        ("Review", t.approval_ms),
    ] {
        if ms > 0 {
            parts.push(format!("{name} {ms} ms"));
        }
    }
    parts.join(" · ")
}

impl Panel {
    pub(super) fn begin_experience(&mut self, cx: &mut Context<Self>) {
        self.experience.enabled = true;
        // Use Off until the persisted choice arrives.
        let events = shortcuts::listen(3);
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |s, cx| s.shortcut(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn shortcut(&mut self, event: shortcuts::Event, cx: &mut Context<Self>) {
        use shortcuts::Event::*;
        let active = self.chat.thread.is_some()
            || self.chat.selecting
            || self.chat.region.is_some()
            || self.chat.prompt.is_some()
            || self.chat.clarification.is_some()
            || !self.task.read(cx).value().is_empty()
            || self.stage.expanded
            || self.mic.is_some()
            || self.tracking.is_some()
            || self.editing.is_some()
            || self.pending
            || self.experience.active.is_some()
            || self.jobs.iter().any(|r| {
                !r.task.unattended
                    && matches!(
                        r.state.as_str(),
                        "running" | "approved" | "queued" | "restart"
                    )
            })
            || self.experience.enabled
                && matches!(event, Toggle | Exit)
                && skyhand_overlay::active();
        match event {
            Ready | Unavailable => self.experience.shortcut_ready = event == Ready,
            Exit if active => {
                self.exit_session(cx);
                let main = self.main;
                if !cx.is_test() {
                    cx.defer(move |cx| {
                        let _ = main.update(cx, |_, w, _| w.minimize_window());
                    });
                }
            }
            Toggle if self.chat.selecting => return,
            Toggle if self.page == Page::Tasks && self.stage.expanded && self.compact_allowed() => {
                self.stage.expanded = false;
                if self.chat.draft.is_empty() {
                    self.chat.target = None;
                }
                self.return_focus(cx);
            }
            Toggle => {
                self.page = Page::Tasks;
                self.open(cx);
            }
            Exit => return,
        }
        cx.notify();
    }
    pub(super) fn refresh_experience(&mut self) {
        if self.experience.enabled {
            shortcuts::set(self.prefs.shortcut);
        }
        if self
            .experience
            .active
            .as_ref()
            .is_some_and(|a| self.locked || !a.grant.valid(&self.prefs))
        {
            self.stop_live();
        }
    }
    pub(super) fn end_experience(&mut self) {
        self.experience.preview = None;
        self.clear_answer();
        self.stop_live();
        if self.experience.enabled {
            let _ = skyhand_overlay::control(Command::Exit);
        }
    }
    pub(super) fn end_voice_stream(&mut self) {
        if self
            .experience
            .active
            .as_ref()
            .is_some_and(|a| a.grant.audio)
        {
            self.stop_live();
        }
    }
    pub(super) fn voice_stream(&self) -> voice::Stream {
        let sink = self.experience.sink.clone();
        Some(Box::new(move |samples| {
            if let Ok(guard) = sink.try_lock()
                && let Some(input) = guard.as_ref()
            {
                input.audio(samples);
            }
        }))
    }
    pub(super) fn stop_live(&mut self) {
        *self.experience.sink.lock().unwrap() = None;
        if let Some(active) = self.experience.active.take()
            && let Some(session) = &active.session
        {
            session.input.close();
            self.experience.last_live = meter(&session.status());
        }
    }
    /// Process a completed local command before sending a new job to a model.
    pub(super) fn overlay_command(
        &mut self,
        text: &str,
        spoken: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.locked {
            return false;
        }
        let text = skyhand_brains::commands::addressed(text.trim()).0;
        let lower = text.to_ascii_lowercase();
        if matches!(
            lower.trim_end_matches('.'),
            "hide answer" | "dismiss answer" | "clear answer"
        ) {
            self.clear_answer();
            self.stage.expanded = false;
            self.heard.clear();
            cx.notify();
            return true;
        }
        let result = if matches!(
            lower.trim_end_matches('.'),
            "end live" | "stop live" | "end live guide"
        ) {
            self.stop_live();
            Ok("Live sharing ended")
        } else if let Some(question) = lower.strip_prefix("ask live")
            && (question.is_empty() || question.starts_with([' ', ',', '.', ':', '?', '!']))
        {
            let words =
                text[text.len() - question.len()..].trim_start_matches([' ', ',', '.', ':']);
            self.experience
                .active
                .as_ref()
                .and_then(|a| a.session.as_ref().map(|s| (a, s)))
                .ok_or_else(|| anyhow::anyhow!("Start Gemini Live in Settings first"))
                .and_then(|(a, s)| {
                    if spoken && a.grant.audio {
                        Ok(())
                    } else {
                        s.input.ask(words)
                    }
                })
                .map(|_| "Asked Live")
        } else if let Some(cmd) = annotation::parse(text) {
            if !self.experience.enabled || !skyhand_overlay::active() {
                return false;
            }
            skyhand_overlay::control(cmd).map(|_| "Guide updated")
        } else {
            return false;
        };
        self.status = result.map(str::to_owned).unwrap_or_else(|e| e.to_string());
        self.heard = self.status.clone();
        cx.notify();
        true
    }
    /// Preflight a partial control name in memory. No screenshots, model requests,
    /// highlights or other effects. Final commands always resolve their own target.
    pub(super) fn preview_words(&mut self, text: &str, cx: &mut Context<Self>) {
        self.experience.preview = None;
        if cx.is_test() || self.experience.previewing || self.locked || !self.scan.access[1] {
            return;
        }
        let Some(name) = preview_name(text) else {
            return;
        };
        self.experience.previewing = true;
        let current = text.to_string();
        let policy = self.prefs.policy.clone();
        let original = policy.clone();
        let probe = cx.background_executor().spawn(async move {
            let mut obs = skyhand_perception::observe(false, &policy).ok()?;
            if obs.secure || obs.partial {
                return None;
            }
            obs.sanitize();
            let job = Job {
                goal: format!("Find {name}"),
                mode: Mode::Guide,
                ..Default::default()
            };
            let action = skyhand_brains::commands::next(&job, &obs).ok()?;
            if !matches!(action, skyhand_core::Action::Point { .. })
                || skyhand_perception::front_window().ok() != Some(obs.window)
            {
                return None;
            }
            Some(format!("Found {name} · listening…"))
        });
        cx.spawn(async move |this, cx| {
            let preview = probe.await;
            let _ = this.update(cx, |s, cx| {
                s.experience.previewing = false;
                if !s.locked
                    && s.prefs.policy.deny == original.deny
                    && s.prefs.policy.allow == original.allow
                    && s.control.as_ref().and_then(|e| e.words.as_ref()) == Some(&current)
                {
                    s.experience.preview = preview;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn live_status(&self) -> Option<String> {
        let a = self.experience.active.as_ref()?;
        let Some(session) = &a.session else {
            let seconds = 3u64.saturating_sub(a.start.elapsed().as_secs());
            return Some(if a.grant.desktop {
                format!("Desktop in {seconds}s")
            } else if a.grant.screen {
                format!("Select window · {seconds}s")
            } else {
                "Connecting…".into()
            });
        };
        let status = session.status();
        if !status.ready {
            return Some("Connecting Live…".into());
        }
        let mic = if a.grant.audio && self.control.is_some() {
            " + mic"
        } else {
            ""
        };
        let target = if a.paused.load(Ordering::Acquire) {
            "Screen paused"
        } else {
            &a.target
        };
        Some(format!("Live · {target}{mic} · ${:.3}", status.estimated))
    }
    pub(super) fn live_text(&self) -> String {
        self.experience
            .preview
            .clone()
            .or_else(|| {
                self.experience
                    .active
                    .as_ref()?
                    .session
                    .as_ref()
                    .map(|s| s.status().caption)
            })
            .unwrap_or_default()
    }
    pub(super) fn live_answer(&self, t: Theme) -> Div {
        let Some(session) = self
            .experience
            .active
            .as_ref()
            .and_then(|a| a.session.as_ref())
        else {
            return div();
        };
        let answer = session.status().caption;
        if answer.is_empty() {
            div()
        } else {
            t.group("Gemini Live", [line().child(t.small(answer))])
        }
    }

    fn start_live(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            !self.locked && self.online,
            "Connect to the unlocked background agent first"
        );
        let grant = Grant::new(&self.prefs)?;
        anyhow::ensure!(
            self.scan.brains.iter().any(|b| b.id == "gemini"),
            "Save your Gemini API key in Connections"
        );
        anyhow::ensure!(
            !grant.screen || self.scan.access[0] && self.scan.access[1],
            "Allow Accessibility and screen capture in Permissions"
        );
        anyhow::ensure!(
            !grant.audio || self.scan.speech,
            "Install voice input in Settings first"
        );
        let generation = Arc::new(AtomicBool::new(true));
        self.experience.active = Some(Sharing {
            grant: grant.clone(),
            start: Instant::now(),
            generation: generation.clone(),
            session: None,
            target: String::new(),
            paused: Default::default(),
        });
        self.status.clear();
        self.compact(window, cx);
        let suspended = grant.screen;
        let policy = self.prefs.policy.clone();
        cx.spawn(async move |this, cx| {
            if suspended {
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
            if !generation.load(Ordering::Acquire) {
                return;
            }
            let worker_generation = generation.clone();
            let selected = cx
                .background_executor()
                .spawn(async move {
                    if !worker_generation.load(Ordering::Acquire) {
                        anyhow::bail!("Live cancelled");
                    }
                    if !suspended {
                        return Ok((Scope::Audio, "Voice".to_string()));
                    }
                    #[cfg(target_os = "macos")]
                    if grant.desktop {
                        return Ok((
                            Scope::Desktop(skyhand_perception::Desktop::select(&policy)?),
                            "Desktop".to_string(),
                        ));
                    }
                    let obs = skyhand_perception::observe(false, &policy)?;
                    anyhow::ensure!(
                        !obs.secure
                            && !obs.partial
                            && obs.window != 0
                            && !obs.elements.iter().any(|e| e.secure),
                        "Choose a window that can be verified completely"
                    );
                    Ok((Scope::Window(obs.window), obs.app))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !generation.load(Ordering::Acquire) {
                    return;
                }
                if let Err(e) = selected.and_then(|(window, app)| s.connect_live(window, app)) {
                    s.stop_live();
                    s.status = e.to_string();
                    s.open(cx);
                }
                cx.notify();
            });
            while generation.load(Ordering::Acquire) {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                if this
                    .update(cx, |s, cx| {
                        if !generation.load(Ordering::Acquire) {
                            return;
                        }
                        if let Some(a) = &s.experience.active
                            && let Some(session) = &a.session
                            && (session.input.closed() || !s.online || s.locked)
                        {
                            s.status = session.status().error.unwrap_or_else(|| {
                                "Live ended. Check the selected window and permissions.".into()
                            });
                            s.stop_live();
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }
    fn connect_live(&mut self, window: Scope, app: String) -> Result<()> {
        let a = self
            .experience
            .active
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Live cancelled"))?;
        anyhow::ensure!(
            a.grant.valid(&self.prefs) && !self.locked && self.online,
            "Live access changed"
        );
        let grant = a.grant.clone();
        let session = Session::start(grant.clone())?;
        let input = session.input.clone();
        let generation = a.generation.clone();
        let paused = a.paused.clone();
        let error_stop = input.clone();
        std::thread::Builder::new()
            .name("live-window".into())
            .spawn(move || {
                if share_window(input, grant, window, generation, paused).is_err() {
                    error_stop.close();
                }
            })?;
        if a.grant.audio {
            *self.experience.sink.lock().unwrap() = Some(session.input.clone());
        }
        a.target = app.chars().take(16).collect();
        a.session = Some(session);
        Ok(())
    }

    pub(super) fn experience_settings(&self, t: Theme, cx: &mut Context<Self>) -> Div {
        let p = &self.prefs;
        let shortcut = shortcuts::LABELS
            .into_iter()
            .enumerate()
            .map(|(i, name)| (name.into(), p.shortcut == i as u8));
        let pace = [0, 250, 750];
        let active = self.experience.active.is_some();
        let hint = if self.experience.shortcut_ready {
            "Press again to fold the typing bar. Press Escape twice to stop and hide Skyhand. Keys also reach the active app."
        } else {
            "Global shortcuts unavailable. Check Input Monitoring."
        };
        let note = if let Some(s) = self
            .experience
            .active
            .as_ref()
            .and_then(|a| a.session.as_ref())
        {
            meter(&s.status())
        } else if !self.experience.last_live.is_empty() {
            self.experience.last_live.clone()
        } else {
            "Pin Gemini in Connections. Live guidance uses your API budget. Paid usage may apply."
                .to_string()
        };
        let keys = t.segments("toggle", cx, shortcut, |s: &mut Panel, i, _, cx| {
            s.prefs.shortcut = i as u8;
            s.persist(cx);
            cx.notify();
        });
        let profile = t.segments(
            "profile",
            cx,
            [("Standard".into(), !p.fast), ("Fast".into(), p.fast)],
            |s: &mut Panel, i, _, cx| {
                s.prefs.fast = i == 1;
                s.persist(cx);
                cx.notify();
            },
        );
        let delays = t.segments(
            "pace",
            cx,
            pace.map(|ms| (format!("{ms} ms").into(), p.pace_ms == ms)),
            move |s: &mut Panel, i, _, cx| {
                s.prefs.pace_ms = pace[i];
                s.persist(cx);
                cx.notify();
            },
        );
        let switch = |id, name, on, update: fn(&mut Panel)| {
            t.switch(id, name, on)
                .on_click(cx.listener(move |s, _, _, cx| {
                    update(s);
                    s.persist(cx);
                    cx.notify();
                }))
        };
        let paid = switch("paid-fast", "OpenAI Fast mode", p.openai_fast, |s| {
            s.prefs.openai_fast = !s.prefs.openai_fast;
        });
        #[cfg(target_os = "macos")]
        let pointer = switch(
            "move-pointer",
            "Move the system pointer",
            p.move_pointer,
            |s| {
                s.prefs.move_pointer = !s.prefs.move_pointer;
            },
        );
        let screen = switch("live-window", "Share one window", p.live_screen, |s| {
            s.prefs.live_screen = !s.prefs.live_screen;
            s.prefs.live_desktop = false;
        });
        #[cfg(target_os = "macos")]
        let desktop = switch(
            "live-desktop",
            "Include other windows",
            p.live_desktop,
            |s| {
                if s.prefs.live_screen {
                    s.prefs.live_desktop = !s.prefs.live_desktop;
                } else {
                    s.status = "Turn on Share screen first.".into();
                }
            },
        );
        let audio = switch("live-audio", "Share voice audio", p.live_audio, |s| {
            s.prefs.live_audio = !s.prefs.live_audio;
        });
        let start = t
            .button("start-live", if active { "End Live" } else { "Start Live" })
            .on_click(cx.listener(|s, _, window, cx| {
                if s.experience.active.is_some() {
                    s.stop_live();
                } else if let Err(e) = s.start_live(window, cx) {
                    s.status = e.to_string();
                }
                cx.notify();
            }));
        let interactive = [
            t.setting("Command bar shortcut", hint),
            line().child(keys),
            t.setting("Execution profile", "Fast reuses model connections and checks for screen changes more often.").child(profile),
            t.setting("OpenAI Fast mode", "Request faster responses at up to 2× the standard rate for interactive GPT-5.4 mini tasks with OpenAI pinned.").child(paid),
            #[cfg(target_os = "macos")]
            t.setting("Move the system pointer", "Use the selected cursor speed when a verified click needs mouse input.").child(pointer),
            t.setting("Pause between steps", "The first action starts right away.").child(delays),
        ];
        let sharing = [
            t.setting("Share screen", "Send verified images up to once a second. Switch to your target within three seconds of starting.").child(screen),
            #[cfg(target_os = "macos")]
            t.setting("Include other windows", "Share verified windows on the main display that are open at launch. Requires macOS 14.2 or later.").child(desktop),
            t.setting("Share voice audio", "Send microphone audio while voice control is on, including background sound. Dictation stays local.").child(audio),
            t.setting("Live guidance", note).child(start),
            line().child(t.small("Google may use free-tier inputs to improve its products. Live gives advice. Local voice commands can still act in Control. Say or type “Ask Live …” for guidance. Stop ends sharing.").min_w_0().flex_1()),
        ];
        col()
            .child(t.group("Computer control", interactive))
            .child(t.group("Gemini Live · read-only guidance", sharing))
            .child(self.live_answer(t))
    }
}
fn preview_name(text: &str) -> Option<String> {
    let clean = text.trim().trim_end_matches(['.', ',', '?']);
    let lower = clean.to_ascii_lowercase();
    let suffix = ["find ", "click ", "focus ", "point to "]
        .iter()
        .find_map(|p| lower.strip_prefix(p))?;
    (3..=80)
        .contains(&suffix.len())
        .then(|| clean[clean.len() - suffix.len()..].to_string())
}

/// No frame queue. Recheck the selected windows before
/// capture and before handing a frame to the transport. Never follow focus.
enum Scope {
    Audio,
    Window(u64),
    #[cfg(target_os = "macos")]
    Desktop(skyhand_perception::Desktop),
}
fn share_window(
    input: Input,
    grant: Grant,
    scope: Scope,
    generation: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) -> Result<()> {
    let db = Store::open()?;
    let mut next = Instant::now();
    while generation.load(Ordering::Acquire) && !input.closed() {
        let settings = db.settings()?;
        anyhow::ensure!(!db.locked()? && grant.valid(&settings), "Access changed");
        if grant.screen {
            // Typing into Skyhand puts the app itself in front. Suspend
            // images until we can re-verify the original selection.
            let Ok(window) = skyhand_perception::front_window() else {
                paused.store(true, Ordering::Release);
                input.clear_frame();
                std::thread::sleep(Duration::from_millis(125));
                continue;
            };
            let permitted = match &scope {
                Scope::Audio => false,
                Scope::Window(selected) => *selected == window,
                #[cfg(target_os = "macos")]
                Scope::Desktop(desktop) => desktop.contains(window),
            };
            anyhow::ensure!(permitted, "Window changed");
            paused.store(false, Ordering::Release);
            if Instant::now() >= next {
                let obs = match &scope {
                    #[cfg(target_os = "macos")]
                    Scope::Desktop(desktop) => desktop.observe(&settings.policy)?,
                    _ => skyhand_perception::observe(true, &settings.policy)?,
                };
                anyhow::ensure!(
                    generation.load(Ordering::Acquire)
                        && !db.locked()?
                        && grant.valid(&db.settings()?)
                        && skyhand_perception::front_window()? == window,
                    "Access or window changed"
                );
                input.frame(window, obs)?;
                next = Instant::now() + Duration::from_secs(1);
            }
        }
        std::thread::sleep(Duration::from_millis(125));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn pending(p: &mut Panel) -> Arc<AtomicBool> {
        p.prefs.pinned = "gemini".into();
        p.prefs.local_only = false;
        p.prefs.consent = vec!["gemini".into()];
        p.prefs.live_screen = true;
        let generation = Arc::new(AtomicBool::new(true));
        p.experience.active = Some(Sharing {
            grant: Grant::new(&p.prefs).unwrap(),
            start: Instant::now(),
            generation: generation.clone(),
            session: None,
            target: String::new(),
            paused: Default::default(),
        });
        assert!(p.live_status().unwrap().contains("Select window"));
        generation
    }

    #[test]
    fn old_preferences_never_enable_new_paid_or_sharing_options() {
        let prefs: Settings =
            serde_json::from_str(r#"{"pinned":"gemini","consent":["gemini"]}"#).unwrap();
        assert!(!prefs.live_audio && !prefs.live_screen && !prefs.live_desktop);
        assert!(!prefs.fast && !prefs.openai_fast && !prefs.move_pointer);
        assert_eq!(prefs.pace_ms, 0);
        assert!(Grant::new(&prefs).is_err());
    }

    #[test]
    fn preflight_only_resolves_control_names() {
        assert_eq!(preview_name("Point to Search."), Some("Search".into()));
        assert_eq!(preview_name("click Library"), Some("Library".into()));
        for text in [
            "type example",
            "click X",
            "press enter",
            "delete",
            "send",
            "",
        ] {
            assert!(preview_name(text).is_none());
        }
    }

    #[gpui::test]
    fn losing_permission_or_indicator_cancels_pending_selection(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |p, cx| {
            let first = pending(p);
            p.prefs.local_only = true;
            p.persist(cx);
            assert!(!first.load(Ordering::Acquire) && p.live_status().is_none());
            let second = pending(p);
            p.indicator_hidden(cx);
            assert!(!second.load(Ordering::Acquire) && p.live_status().is_none());
            let third = pending(p);
            p.locked = true;
            p.refresh_experience();
            assert!(!third.load(Ordering::Acquire) && p.live_status().is_none());
        });
    }

    #[gpui::test]
    fn live_questions_never_fall_through_to_desktop_actions(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |p, cx| {
            p.mode = Mode::Control;
            for spoken in [true, false] {
                assert!(p.overlay_command("Ask Live click Send", spoken, cx));
                assert!(p.overlay_command("Computer, ask Live, click Send", spoken, cx));
                assert!(!p.overlay_command("Ask Liverpool", spoken, cx));
                assert!(p.status.contains("Start Gemini Live"));
            }
            let generation = pending(p);
            assert!(p.overlay_command("Stop Live.", true, cx));
            assert!(!generation.load(Ordering::Acquire));
            assert!(p.sent.borrow().is_empty());
        });
    }

    #[gpui::test]
    fn shortcut_pauses_the_active_request_once_and_preserves_the_draft(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |p, cx| {
            p.chat.thread = Some(23);
            p.jobs = vec![Record {
                id: 23,
                updated: 32,
                state: "running".into(),
                task: Job {
                    manual_resume: true,
                    ..Default::default()
                },
            }];
            p.shortcut(shortcuts::Event::Toggle, cx);
            assert!(p.stage.expanded);
            assert_eq!(
                *p.sent.borrow(),
                ["Compose(Target { id: 23, updated: 32 })"]
            );
            p.task.update(cx, |f, cx| f.set("What changed?".into(), cx));
            p.draft_changed(cx);
            p.shortcut(shortcuts::Event::Toggle, cx);
            assert!(p.is_badge());
            p.shortcut(shortcuts::Event::Toggle, cx);
            assert_eq!(p.task.read(cx).value(), "What changed?");
            assert_eq!(p.chat.target, Some(Target::from(&p.jobs[0])));
            assert_eq!(p.sent.borrow().len(), 1);
        });
    }

    #[gpui::test]
    fn double_escape_closes_live_and_voice_without_stopping_schedules(cx: &mut TestAppContext) {
        let (panel, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        panel.update(cx, |p, cx| {
            p.shortcut(shortcuts::Event::Exit, cx);
            assert!(p.sent.borrow().is_empty());
            for state in ["approval", "paused", "question"] {
                p.jobs = vec![Record {
                    id: 3,
                    state: state.into(),
                    updated: 42,
                    task: Job::default(),
                }];
                p.shortcut(shortcuts::Event::Exit, cx);
                assert!(p.sent.borrow().is_empty());
            }
            let generation = pending(p);
            let mic = Arc::new(AtomicBool::new(false));
            p.mic = Some(mic.clone());
            p.chat.thread = Some(7);
            p.shortcut(shortcuts::Event::Exit, cx);
            assert!(!generation.load(Ordering::Acquire));
            assert!(mic.load(Ordering::Acquire));
            assert!(p.chat.thread.is_none() && p.live_status().is_none() && p.mic.is_none());
            assert_eq!(*p.sent.borrow(), ["Exit", "Listening(false)"]);
        });
    }
}
