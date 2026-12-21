use super::*;
#[derive(Default)]
pub(super) struct Chat {
    pub(super) submit_on_release: bool,
    pub(super) region: Option<skyhand_core::Region>,
    pub(super) selecting: bool,
    pub(super) selection: Option<gpui::AnyWindowHandle>,
    pub(super) frame_pending: Option<Target>,
    pub(super) thread: Option<i64>,
    pub(super) target: Option<Target>,
    pub(super) draft: String,
    pub(super) setup: Option<access::Setup>,
    pub(super) limit: Option<Mode>,
    pub(super) prompt: Option<Prompt>,
    pub(super) clarification: Option<String>,
}
#[derive(Clone, PartialEq)]
pub(super) enum Prompt {
    Control(String, bool),
    EnableControl,
    SettingUp,
    Schedule(String, String),
    Access(usize),
    Speech,
    Connect,
}

use skyhand_brains::commands::{Route, close_settings, implicit_click, route_with_model};

// A recognizer can return a confident caption or familiar closing phrase for
// silence. These aren't requests. Filter the entire phrase, never words in a
// request such as “type thank you”. Dictation bypasses this path.
pub(super) fn voice_noise(text: &str) -> bool {
    let (words, _) = skyhand_brains::commands::addressed(text.trim());
    words.starts_with(['[', '(', '*', '♪'])
        || !words.contains(char::is_alphanumeric)
        || matches!(
            words
                .trim_end_matches(['.', '!', '?', ','])
                .to_ascii_lowercase()
                .as_str(),
            "uh" | "um"
                | "hmm"
                | "mm"
                | "thank you"
                | "thanks"
                | "thanks for watching"
                | "thank you for watching"
        )
}

#[derive(Clone)]
pub(super) enum Event {
    Frame,
    RemoveFrame,
    AnswerFrame(Target, skyhand_core::Region),
    Confirm(Prompt),
    Dismiss,
    Resume(Target),
    Pause,
    EndLive,
    ResetMode,
    ClearDraft,
}

pub(super) fn recurrence(rule: &str) -> String {
    if let Some(time) = rule.strip_prefix("time:") {
        return format!("Every day at {time}");
    }
    let parts = rule.split_whitespace().collect::<Vec<_>>();
    if let [minute, hour, "*", "*", day] = parts.as_slice() {
        let when = match *day {
            "*" => "Every day",
            "1-5" => "Weekdays",
            "0,6" => "Weekends",
            "0" => "Sundays",
            "1" => "Mondays",
            "2" => "Tuesdays",
            "3" => "Wednesdays",
            "4" => "Thursdays",
            "5" => "Fridays",
            "6" => "Saturdays",
            _ => return rule.into(),
        };
        return format!("{when} at {hour:0>2}:{minute:0>2}");
    }
    rule.into()
}

impl Panel {
    pub(super) fn return_focus(&self, cx: &mut Context<Self>) {
        if !cx.is_test() {
            self.work(cx, || skyhand_perception::prepare(true), |_, _, _| {});
        }
    }
    pub(super) fn current(&self) -> Option<&Record> {
        // Interrupt live work immediately. Older questions and approvals
        // stay in Activity until the user explicitly returns to them.
        if let Some(live) = self
            .jobs
            .iter()
            .find(|r| !r.task.unattended && r.state == "running")
        {
            return Some(live);
        }
        let id = self.tracking.or(self.chat.thread)?;
        self.jobs.iter().find(|r| {
            r.id == id
                && !r.task.unattended
                && match r.state.as_str() {
                    "paused" | "approval" => {
                        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
                        r.updated > now.saturating_sub(RECENT).as_millis() as i64
                    }
                    "question" => can_follow(r),
                    _ => true,
                }
        })
    }
    pub(super) fn draft_changed(&mut self, cx: &mut Context<Self>) {
        let draft = self.task.read(cx).value();
        if draft == self.chat.draft {
            return;
        }
        let began = self.chat.draft.is_empty();
        self.clear_answer();
        self.cancel_setup();
        self.chat.submit_on_release = false;
        self.chat.draft = draft;
        self.chat.prompt = None;
        if self.chat.draft.is_empty() {
            self.chat.target = None;
        } else if began && !self.locked {
            self.status.clear();
            self.heard.clear();
            self.bind_reply(cx);
        }
        cx.notify();
    }
    pub(super) fn bind_reply(&mut self, cx: &mut Context<Self>) {
        if self.chat.target.is_some() {
            return;
        }
        if let Some(r) = self.current().filter(|r| {
            can_follow(r)
                || matches!(
                    r.state.as_str(),
                    "running" | "paused" | "approval" | "question"
                )
        }) {
            let target = r.into();
            if r.state == "running" && self.phase != Phase::Paused {
                self.send(
                    if can_follow(r) {
                        Request::Compose(target)
                    } else {
                        Request::Pause
                    },
                    cx,
                );
            }
            self.chat.target = Some(target);
        }
    }
    pub(super) fn continue_frame(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.chat.frame_pending else {
            return;
        };
        if self.chat.target != Some(target)
            || self.subject().map(Target::from) != Some(target)
            || self.page != Page::Tasks
        {
            self.chat.frame_pending = None;
            self.status = "The window request changed. Draw your frame again.".into();
        } else if self.phase == Phase::Paused {
            self.chat.frame_pending = None;
            let owner = cx.weak_entity();
            let main = self.main;
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, w, cx| {
                    let _ = owner.update(cx, |s, cx| {
                        if s.chat.target == Some(target)
                            && s.phase == Phase::Paused
                            && s.page == Page::Tasks
                            && !cx.is_test()
                        {
                            s.status.clear();
                            s.select_region(w, cx);
                        }
                    });
                });
            });
        }
    }
    pub(super) fn clear_draft(&mut self, cx: &mut Context<Self>) {
        self.chat.target = None;
        self.chat.draft.clear();
        self.chat.prompt = None;
        self.task.update(cx, |f, cx| f.set(String::new(), cx));
    }
    pub(super) fn need_access(&mut self, i: usize) {
        self.chat.prompt = Some(Prompt::Access(i));
        self.status = match i {
            1 => "Allow Accessibility so Skyhand can read controls in your window.",
            2 => "Allow Input Monitoring so Skyhand can pause when you take over.",
            3 => "Allow Microphone access to speak to Skyhand.",
            _ => "Allow Screen Recording to read this part of your screen.",
        }
        .into();
    }
    pub(super) fn chat_event(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Frame => {
                if self.locked {
                    self.status = EMERGENCY.into();
                    return;
                }
                if !self.scan.access[1] {
                    self.need_access(1);
                    return;
                }
                self.chat.prompt = None;
                self.bind_reply(cx);
                if self.jobs.iter().any(|r| r.state == "running") && self.phase != Phase::Paused {
                    self.chat.frame_pending = self.chat.target;
                    self.status = if self.chat.frame_pending.is_some() {
                        "Pausing to draw a frame…"
                    } else {
                        "Wait for the current action to finish."
                    }
                    .into();
                    return;
                }
                self.select_region(w, cx);
            }
            Event::AnswerFrame(target, region) => {
                if self.chat.target == Some(target)
                    && self.chat.region == Some(region)
                    && self.task.read(cx).value().is_empty()
                    && self.editing.is_none()
                    && self
                        .follow_record(target)
                        .is_some_and(|r| r.state == "question")
                {
                    if self.reply(
                        target,
                        "I mean the area inside the frame I just drew.".into(),
                        false,
                        cx,
                    ) {
                        self.chat.target = None;
                    }
                } else {
                    self.status =
                        "The question or frame changed. Review it before answering.".into();
                }
            }
            Event::RemoveFrame => {
                self.chat.region = None;
                if self.chat.draft.is_empty() {
                    self.chat.target = None;
                }
                self.chat.prompt = None;
            }
            Event::Dismiss => {
                let had_prompt = self.chat.prompt.is_some();
                self.cancel_setup();
                self.chat.prompt = None;
                self.chat.clarification = None;
                if !had_prompt && !self.busy && self.subject().is_none() {
                    self.chat.thread = None;
                    self.chat.target = None;
                }
                self.heard.clear();
            }
            Event::ClearDraft => self.clear_draft(cx),
            Event::Confirm(prompt) => {
                if self.locked || self.chat.prompt.as_ref() != Some(&prompt) {
                    return;
                }
                if matches!(prompt, Prompt::Control(..) | Prompt::EnableControl) {
                    self.confirm_control(prompt, cx);
                    return;
                }
                self.chat.prompt = None;
                if let Prompt::Schedule(goal, rule) = prompt {
                    self.ask(Request::Schedule(goal, rule), cx, |s, _| {
                        s.status = "Schedule added.".into()
                    });
                    self.clear_draft(cx);
                }
            }
            Event::Resume(target) => {
                if !self.locked
                    && self.task.read(cx).value().is_empty()
                    && self.editing.is_none()
                    && self.jobs.iter().any(|r| {
                        Target::from(r) == target
                            && (r.state == "paused"
                                || r.state == "running" && self.phase == Phase::Paused)
                            && r.task.held.is_none()
                            && (r.task.question.is_none()
                                || r.state == "running" && r.task.query.is_some())
                    })
                {
                    self.ask(Request::Resume(target), cx, move |s, _| {
                        s.tracking = Some(target.id);
                        s.chat.thread = Some(target.id);
                    });
                    self.compact(w, cx);
                } else {
                    self.status =
                        "Review the latest response and clear any draft before continuing.".into();
                }
            }
            Event::Pause => self.send(Request::Pause, cx),
            Event::EndLive => self.stop_live(),
            Event::ResetMode => self.chat.limit = None,
        }
    }
    pub(super) fn submit_bar(&mut self, cx: &mut Context<Self>) {
        if self.locked {
            self.status = EMERGENCY.into();
            return;
        }
        if self.chat.selecting {
            return;
        }
        if self.control.is_none() && self.mic.is_some() {
            self.status = "Finish dictating and review your draft first.".into();
            return;
        }
        if self.editing.is_some() {
            self.status = "Finish your reply in Activity first.".into();
            return;
        }
        self.draft_changed(cx);
        let text = self.chat.draft.trim().to_owned();
        if text.is_empty() {
            return;
        }
        if self.message(&text, false, self.chat.target, cx) {
            self.clear_draft(cx);
        }
    }

    pub(super) fn uncertain(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.subject().is_some_and(|r| r.state == "running") {
            self.heard = "Paused. Say “Continue”, “Stop”, or what to change.".into();
            self.send(Request::Pause, cx);
        } else {
            self.heard = format!("Not sure I heard “{text}”. Say it again.");
        }
    }

    /// A voice phrase is bound before transcription and a draft on its first edit.
    /// Never infer approval, resume, or a broader mode from a correction.
    pub(super) fn message(
        &mut self,
        text: &str,
        voice: bool,
        target: Option<Target>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.message_in_window(text, voice, target, None, cx)
    }

    pub(super) fn message_in_window(
        &mut self,
        text: &str,
        voice: bool,
        target: Option<Target>,
        resume_window: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.clear_answer();
        let mut route = route_with_model(text, self.chat.region.is_some(), self.ready());
        let meaning = spoken(text);
        match route {
            Route::Halt => {
                self.locked = true;
                self.send(Request::Halt, cx);
                self.cancel_local(cx);
                return true;
            }
            Route::Stop => {
                if voice {
                    self.cancel_requests();
                    self.cancel_setup();
                    self.end_experience();
                    self.cancel_selection(cx);
                    self.chat.prompt = None;
                    self.chat.clarification = None;
                    self.chat.thread = None;
                    self.chat.target = None;
                    self.dismiss_follow_up(cx);
                    self.tracking = None;
                    self.chat.frame_pending = None;
                    self.heard = "Stopped".into();
                    self.send(Request::Stop, cx);
                } else {
                    self.stop(cx);
                }
                return true;
            }
            Route::Pause => {
                if self.chat.setup.is_some() {
                    self.cancel_setup();
                    self.status = "Setup paused. Send your request when ready.".into();
                    return true;
                }
                if self.subject().is_some() || self.tracking.is_some() {
                    self.heard = "Paused. Say “Continue”, “Stop”, or what to change.".into();
                    self.send(Request::Pause, cx);
                } else {
                    self.heard = "Nothing is running".into();
                }
                return true;
            }
            _ => {}
        }
        if matches!(meaning, Spoken::Sleep) {
            self.end_listening(cx);
            self.heard.clear();
            return true;
        }
        if self.locked || self.chat.selecting {
            return false;
        }
        // A standalone setup window can remain open for minutes. An already
        // authorized browser launch needs no desktop input on macOS. Retire
        // only that empty setup and route the request through the usual gates.
        if cfg!(target_os = "macos")
            && self.checking_access_only()
            && self.control_allowed()
            && self.online
            && !self.busy
            && !self.pending
            && self.editing.is_none()
            && self.chat.region.is_none()
            && self.chat.clarification.is_none()
            && self.task.read(cx).value().is_empty()
            && target.is_none()
            && self.voice_target().is_none()
            && matches!(&route, Route::Run { mode: Mode::Control, commands: true, goal }
                if launch_action(goal).is_some())
        {
            self.cancel_setup();
        }
        // The microphone can hear macOS prompts and nearby conversation.
        // Only the explicit buttons below may grant or remember consent.
        if matches!(
            self.chat.prompt,
            Some(Prompt::SettingUp | Prompt::EnableControl | Prompt::Control(..))
        ) {
            return false;
        }
        if self.overlay_command(text, voice, cx) {
            if !voice {
                self.return_focus(cx);
            }
            return true;
        }
        if voice
            && (!self.task.read(cx).value().is_empty()
                || self.editing.is_some() && !self.follow.read(cx).value().is_empty())
        {
            self.status = "Send or clear your draft before speaking a reply.".into();
            return false;
        }
        if (voice && target != self.voice_target())
            || target.is_some_and(|t| !self.jobs.iter().any(|r| Target::from(r) == t))
            || self
                .subject()
                .is_some_and(|r| Some(Target::from(r)) != target)
        {
            self.heard = "Task changed. Review it in Activity and repeat your request.".into();
            self.status = self.heard.clone();
            if self.jobs.iter().any(|r| r.state == "running") {
                self.send(Request::Pause, cx);
            }
            return false;
        }
        match meaning {
            Spoken::Show => {
                self.page = Page::Tasks;
                self.open(cx);
                return true;
            }
            Spoken::Switch(mode) => {
                self.switch(mode, cx);
                self.heard = format!("{} mode", mode.name());
                return true;
            }
            _ => {}
        }
        self.chat.prompt = None;
        if matches!(route, Route::Resume) {
            self.resume(cx);
            return true;
        }
        if let Route::Schedule { mut goal, rule } = route {
            if self.chat.region.is_some()
                || self
                    .current()
                    .is_some_and(|r| goal.is_empty() && r.task.region.is_some())
            {
                self.status =
                    "A frame is temporary. Describe what should run each time without a frame."
                        .into();
                return false;
            }
            if goal.is_empty() {
                goal = self
                    .current()
                    .map(|r| r.task.goal.clone())
                    .unwrap_or_default();
            }
            if goal.is_empty() {
                self.status = "What would you like me to do on that schedule?".into();
                return false;
            }
            if self.chat.limit.is_some_and(|m| m != Mode::Control) {
                self.status = "Switch to Control mode before scheduling actions.".into();
                return false;
            }
            self.chat.prompt = Some(Prompt::Schedule(goal, rule));
            return false;
        }

        // A local clarification retains the original goal until the user answers,
        // dismisses it, or gives an independent instruction.
        if let Some(goal) = &self.chat.clarification {
            let answer = text.trim_end_matches(['.', '!']).to_ascii_lowercase();
            let first = answer.split([',', ' ']).next().unwrap_or("");
            let mode = match first {
                "feedback" | "advice" | "suggestions" | "explain" => Some(Mode::Ask),
                "show" | "guide" | "walkthrough" => Some(Mode::Guide),
                "both" | "changes" | "edit" | "make" | "apply" => Some(Mode::Control),
                _ if answer.starts_with("help making changes") => Some(Mode::Control),
                _ => None,
            };
            if let Some(mode) = mode {
                route = Route::Run {
                    mode,
                    commands: false,
                    goal: format!("{goal} — {text}"),
                };
            } else if matches!(route, Route::Run { .. }) {
                self.chat.clarification = None;
            }
        }
        let record = target.and_then(|t| self.jobs.iter().find(|r| Target::from(*r) == t));
        let explicit_follow =
            matches!(route, Route::FollowUp(_)) || matches!(meaning, Spoken::Correct(_));
        let question = skyhand_brains::commands::side_question(text);
        // A side answer leaves its plan paused. A separate command should
        // neither edit that plan nor give it permission to continue.
        let after_answer = self.editing.is_none()
            && self.chat.region.is_none()
            && record.is_some_and(|r| {
                r.state == "paused"
                    && r.task.answer.is_some()
                    && r.task.question.is_none()
                    && r.task.query.is_none()
                    && r.task.held.is_none()
                    && r.task.in_flight.is_none()
            });
        let independent_close = close_settings(text)
            && matches!(&route, Route::Run { goal, mode: Mode::Control, commands: true }
                if close_settings(goal));
        if independent_close {
            if self.chat.region.is_some() {
                self.status = "Remove the frame before closing System Settings.".into();
                return false;
            }
            if self.editing.is_some() || !after_answer && record.is_some_and(|r| r.state != "done")
            {
                self.status = "Finish the current request before closing System Settings.".into();
                self.heard.clone_from(&self.status);
                return false;
            }
        }
        let fresh = independent_close
            || after_answer
                && !explicit_follow
                && !question
                && matches!(
                    route,
                    Route::Run {
                        mode: Mode::Control,
                        ..
                    }
                );
        let (target, record) = if fresh {
            (None, None)
        } else {
            (target, record)
        };
        let waiting = record.is_some_and(|r| r.state == "question");
        if record.is_some_and(|r| r.state == "approval")
            && matches!(
                skyhand_brains::commands::addressed(text)
                    .0
                    .to_ascii_lowercase()
                    .trim_end_matches(['.', '!', '?']),
                "yes"
                    | "ok"
                    | "okay"
                    | "approve"
                    | "approve once"
                    | "allow"
                    | "allow it"
                    | "do it"
                    | "yes please"
                    | "confirm"
                    | "no"
                    | "deny"
            )
        {
            self.status = "Choose Approve once or Deny on screen.".into();
            return true;
        }
        let completed = record.is_some_and(|r| r.state == "done");
        let active = record.is_some_and(|r| !completed && can_follow(r));
        let launch_correction = record
            .filter(|_| !completed && self.chat.region.is_none() && !question)
            .and_then(|r| skyhand_session::local_launch(&r.task, Some(text)));
        if voice
            && active
            && !waiting
            && launch_correction.is_none()
            && (matches!(route, Route::Unclear(_))
                || matches!(
                    route,
                    Route::Run {
                        mode: Mode::Ask,
                        ..
                    }
                ) && !question)
        {
            // An ambiguous fragment should not silently change a running plan.
            self.uncertain(text, cx);
            return false;
        }
        if let Some(t) = target
            && self.follow_record(t).is_some()
            && (!completed || explicit_follow || question || self.editing.is_some())
        {
            return self.reply(t, text.to_owned(), question, cx);
        }
        if let Some(t) = target
            && !completed
            && (explicit_follow
                || self.phase == Phase::Paused
                || !voice
                || launch_correction.is_some())
        {
            if self.chat.region.is_some()
                || record.is_none_or(|r| r.task.brain != COMMANDS && r.task.active != COMMANDS)
            {
                self.status = "Stop the current request before starting a new one.".into();
                return false;
            }
            let cmd = launch_correction
                .map(|task| (task.goal, task.mode))
                .or_else(|| replacement(text));
            if cmd.as_ref().is_some_and(|(goal, _)| close_settings(goal)) {
                self.status =
                    "Finish this request first, then ask to close System Settings.".into();
                return false;
            }
            if cmd.is_none() && !explicit_follow {
                self.status = "This local command is paused. Continue it or stop it first.".into();
                return false;
            }
            self.replace_command(t, cmd, cx);
            return true;
        }
        let (goal, mode, commands) = match route {
            Route::Run {
                goal,
                mode,
                commands,
            } => (goal, mode, commands),
            Route::FollowUp(_) => {
                self.heard = "What should I use? Name the control or draw a frame.".into();
                self.status = self.heard.clone();
                return false;
            }
            Route::Unclear(question) => {
                if question == skyhand_brains::commands::HELP_CHOICE {
                    self.chat.clarification = Some(text.into());
                    self.chat.thread = None;
                    self.heard.clear();
                    self.status = question;
                    return true;
                }
                self.heard.clone_from(&question);
                self.status = question;
                return false;
            }
            _ => unreachable!(),
        };
        if self.chat.limit.is_some_and(|limit| mode > limit) {
            self.heard = format!(
                "Say “{} mode” first. This is {} mode.",
                mode.name(),
                self.mode.name()
            );
            self.status = self.heard.clone();
            return false;
        }
        if !commands && !self.ready() {
            self.chat.prompt = Some(Prompt::Connect);
            self.heard = "Choose a model in Connections for this request.".into();
            self.status = self.heard.clone();
            return false;
        }
        if self.pending {
            self.status = "Waiting for Skyhand to start. Try again in a moment.".into();
            return false;
        }
        if !self.online {
            self.heard = "Background agent is connecting. Try again shortly.".into();
            self.status = self.heard.clone();
            return false;
        }
        let direct = commands && mode == Mode::Control && launch_action(&goal).is_some();
        let closing_settings = close_settings(&goal);
        if closing_settings && mode == Mode::Control && !independent_close {
            self.status = "Ask directly to close System Settings.".into();
            return false;
        }
        if fresh && after_answer {
            self.chat.thread = None;
            self.chat.target = None;
        }
        if direct && self.chat.region.is_some() {
            self.status = "Remove the frame to open a browser outside it.".into();
            return false;
        }
        if mode == Mode::Control {
            if !self.prefs_loaded {
                self.status = "Waiting for saved permissions. Try again in a moment.".into();
                return false;
            }
            if !self.control_allowed() {
                self.chat.prompt = Some(Prompt::Control(text.into(), voice));
                return false;
            }
            // A direct browser launch has no focused field to inspect.
            // Only macOS has a separate, input-free browser handoff.
            #[cfg(not(target_os = "macos"))]
            if direct && !self.scan.access[2] {
                self.need_access(2);
                return false;
            }
            if !direct
                && (!self.scan.access[1] || !self.scan.access[2] || !self.agent_access.ready())
            {
                self.begin_setup(Some((text.to_owned(), voice)), cx);
                return false;
            }
        } else if !self.scan.access[1] {
            self.need_access(1);
            return false;
        }
        let fallback =
            (commands && !direct && !closing_settings && self.ready() && !implicit_click(&goal))
                .then_some(mode);
        self.chat.clarification = None;
        self.heard = goal.clone();
        let region = self.chat.region.take();
        self.chat.thread = None;
        let req = Request::Start {
            goal,
            resume_window,
            mode,
            commands,
            spoken: voice,
            speech_ms: if voice { self.speech_ms } else { 0 },
            fallback,
            region,
        };
        self.stage.expanded = false;
        self.pending = !cx.is_test();
        self.ask(req, cx, |s, res| {
            s.tracking = res.submitted;
            s.chat.thread = res.submitted;
            s.status.clear();
        });
        true
    }
    pub(super) fn reply(
        &mut self,
        target: Target,
        text: String,
        side: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.locked || self.follow_record(target).is_none() {
            self.status = "Task changed. Review it in Activity before trying again.".into();
            return false;
        }
        if text.trim().is_empty() || text.len() > 2048 || text.chars().any(char::is_control) {
            self.status = "Enter a follow-up of up to 2048 bytes.".into();
            return false;
        }
        self.experience.preview = None;
        self.clear_answer();
        self.stage.expanded = false;
        self.heard = text.clone();
        self.dismiss_follow_up(cx);
        let req = if let Some(region) = self.chat.region.take() {
            Request::Framed {
                target,
                text,
                region,
                side,
            }
        } else if side {
            Request::Question { target, text }
        } else {
            Request::Interrupt { target, text }
        };
        self.ask(req, cx, move |s, _| {
            s.tracking = Some(target.id);
            s.chat.thread = Some(target.id);
            s.status.clear();
        });
        true
    }
}
