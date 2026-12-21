//! User consent and OS grants are separate. A pending command lives only in
//! this panel and can be continued once, in its original window.
use super::*;
use chat::Prompt;

const SETUP_TIMEOUT: Duration = Duration::from_secs(300);
const GRANT_HINT_AFTER: Duration = Duration::from_secs(45);

/// macOS can cache privacy decisions separately in the panel and the
/// background process. An OS grant in one is not evidence for the other.
#[derive(Default)]
pub(super) struct AgentAccess {
    reported: Option<[bool; 2]>,
    attempted: bool,
    refreshing: bool,
}

impl AgentAccess {
    pub(super) fn report(&mut self, permissions: Option<[bool; 2]>) {
        self.reported = permissions;
        if permissions == Some([true, true]) {
            self.attempted = false;
        }
    }
    pub(super) fn ready(&self) -> bool {
        !self.refreshing
            && self
                .reported
                .map_or(!cfg!(target_os = "macos"), |access| access == [true, true])
    }
    pub(super) fn blocked(&self) -> bool {
        !self.ready() && self.attempted && !self.refreshing
    }
    pub(super) fn blocked_for(&self, row: usize) -> bool {
        matches!(row, 1 | 2)
            && self.blocked()
            && self.reported.is_none_or(|access| !access[row - 1])
    }
    pub(super) fn retry(&mut self) {
        if !self.refreshing {
            self.attempted = false;
        }
    }
    fn begin_refresh(&mut self, ui_ready: bool) -> bool {
        if !ui_ready {
            self.retry();
            return false;
        }
        if self.ready() || self.attempted || self.refreshing {
            return false;
        }
        self.attempted = true;
        self.refreshing = true;
        true
    }
    pub(super) fn finished_refresh(&mut self) {
        self.refreshing = false;
    }
}

struct Pending {
    text: String,
    voice: bool,
    microphone: Option<Arc<AtomicBool>>,
    region: Option<skyhand_core::Region>,
    limit: Option<Mode>,
    clarification: Option<String>,
    target: Option<Target>,
}

impl Pending {
    // A newly started recording cannot inherit the previous microphone's
    // request, even if it starts before the next permission poll.
    fn current(&self, panel: &Panel, cx: &Context<Panel>) -> bool {
        let draft = panel.task.read(cx).value();
        self.region == panel.chat.region
            && self.limit == panel.chat.limit
            && self.clarification == panel.chat.clarification
            && self.target == panel.voice_target()
            && if self.voice {
                panel.control.is_some()
                    && draft.is_empty()
                    && self
                        .microphone
                        .as_ref()
                        .zip(panel.mic.as_ref())
                        .is_some_and(|(original, active)| {
                            Arc::ptr_eq(original, active) && !active.load(Ordering::Acquire)
                        })
            } else {
                draft.trim() == self.text
            }
    }
}

pub(super) struct Setup {
    token: Arc<()>,
    request: Option<Pending>,
    deadline: Instant,
    asked: Option<(usize, Instant)>,
    can_resume: bool,
}

fn missing(access: &[bool; 5]) -> Option<usize> {
    [1, 2].into_iter().find(|i| !access[*i])
}

impl Panel {
    // The status loop owns restarts so no second automatic launcher can
    // race the first. The daemon rechecks the workload just before exit.
    pub(super) fn refresh_agent_if_needed(&mut self) -> bool {
        if !self.online
            || self.locked
            || self.busy
            || self.pending
            || self.tracking.is_some()
            || !self.control_allowed()
            || !self.utterances.is_empty()
            || self.live_status().is_some()
            || self.chat.selecting
        {
            return false;
        }
        self.agent_access
            .begin_refresh(missing(&self.scan.access).is_none())
    }

    pub(super) fn control_allowed(&self) -> bool {
        self.prefs_loaded && self.prefs.remember_control
    }

    pub(super) fn offer_control(&mut self, cx: &mut Context<Self>) {
        if !self.prefs_loaded {
            self.status = "Waiting for saved permissions. Try again in a moment.".into();
            return;
        }
        if self.locked || self.subject().is_some() || self.pending || self.busy {
            self.status = "Finish the current request before changing control access.".into();
            return;
        }
        self.clear_answer();
        self.page = Page::Tasks;
        self.stage.expanded = true;
        self.status.clear();
        if self.prefs.remember_control {
            self.begin_setup(None, cx);
        } else {
            self.chat.prompt = Some(Prompt::EnableControl);
        }
    }

    pub(super) fn forget_control(&mut self, cx: &mut Context<Self>) {
        self.cancel_setup();
        self.prefs.remember_control = false;
        if self.subject().is_some() || self.tracking.is_some() || self.pending {
            self.exit_session(cx);
        }
        if !cx.is_test() && Store::save_control_choice(false).is_err() {
            self.status =
                "Control is off for now. Skyhand couldn't save the change for next time.".into();
            return;
        }
        self.status = "Skyhand will ask next time you request control.".into();
    }

    pub(super) fn confirm_control(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        if !self.prefs_loaded || self.locked || self.chat.prompt.as_ref() != Some(&prompt) {
            return;
        }
        let command = match prompt {
            Prompt::Control(text, voice) => Some((text, voice)),
            Prompt::EnableControl => None,
            _ => return,
        };
        self.chat.prompt = None;
        if self.subject().is_some()
            || self.pending
            || self.editing.is_some()
            || command.as_ref().is_some_and(|(text, voice)| {
                if *voice {
                    !self.task.read(cx).value().is_empty()
                } else {
                    self.task.read(cx).value().trim() != text
                }
            })
        {
            self.status = "The request changed. Please review it and send again.".into();
            return;
        }
        // The OS prompt may immediately relaunch us. Commit the choice
        // before opening Settings or handing a command to the agent.
        if !cx.is_test() && Store::save_control_choice(true).is_err() {
            self.status =
                "Skyhand couldn't save your permission. Control is still off. Please try again."
                    .into();
            return;
        }
        self.prefs.remember_control = true;
        if let Some((text, voice)) = command {
            if self.message(&text, voice, self.voice_target(), cx) && !voice {
                self.clear_draft(cx);
            }
        } else {
            self.begin_setup(None, cx);
        }
    }

    pub(super) fn checking_access_only(&self) -> bool {
        self.chat.prompt == Some(Prompt::SettingUp)
            && self
                .chat
                .setup
                .as_ref()
                .is_some_and(|s| s.request.is_none())
    }

    pub(super) fn cancel_setup(&mut self) {
        if self.checking_access_only() {
            self.resume_voice = false;
        }
        self.chat.setup = None;
        if matches!(self.chat.prompt, Some(Prompt::SettingUp)) {
            self.chat.prompt = None;
        }
    }

    pub(super) fn setup_status(&self) -> (&'static str, String, Option<usize>) {
        let Some(setup) = &self.chat.setup else {
            return ("Checking access…", String::new(), None);
        };
        let step = missing(&self.scan.access);
        if step.is_none() && (!self.agent_access.ready() || !self.online) {
            return if self.agent_access.blocked() {
                (
                    "Control hasn’t connected",
                    "Reconnect when Skyhand is idle. If macOS asks you to restart the app, reopen it.".into(),
                    None,
                )
            } else {
                (
                    "Connecting computer control…",
                    "Skyhand is checking that its background agent can use your permissions."
                        .into(),
                    None,
                )
            };
        }
        let title = match step {
            Some(1) => "Allow Accessibility",
            Some(2) => "Allow Input Monitoring",
            _ => "Computer control is ready",
        };
        let name = if skyhand_core::APP_ID == "com.nexttek.skyhand.preview" {
            "Skyhand Preview"
        } else {
            skyhand_core::PRODUCT
        };
        let body = if step.is_none() {
            if setup.request.is_some() {
                "Return to the original window. If it closed, cancel and ask again.".into()
            } else {
                "Skyhand can now click and type when you ask.".into()
            }
        } else if cfg!(target_os = "macos") {
            if setup
                .asked
                .is_some_and(|(index, hint_at)| Some(index) == step && Instant::now() >= hint_at)
            {
                format!(
                    "If {name} is already on, quit and reopen it. After an update, you may need to remove the old entry here and add the current app."
                )
            } else if setup.request.is_some() {
                format!("Turn on {name} in System Settings, then return to the original window.")
            } else {
                format!("Turn on {name} in System Settings. Skyhand checks access automatically.")
            }
        } else {
            "Enable access for Skyhand. It will check again automatically.".into()
        };
        (title, body, step)
    }

    pub(super) fn begin_setup(&mut self, command: Option<(String, bool)>, cx: &mut Context<Self>) {
        let token = Arc::new(());
        let request = command.map(|(text, voice)| Pending {
            text,
            voice,
            microphone: self.mic.clone(),
            region: self.chat.region,
            limit: self.chat.limit,
            clarification: self.chat.clarification.clone(),
            target: self.voice_target(),
        });
        #[cfg(target_os = "macos")]
        let target = if request.is_some() && !cx.is_test() {
            skyhand_perception::permission_target()
        } else {
            None
        };
        #[cfg(target_os = "macos")]
        let can_resume = target.is_some() || cx.is_test();
        #[cfg(not(target_os = "macos"))]
        let can_resume = cx.is_test();
        self.status.clear();
        self.chat.prompt = Some(Prompt::SettingUp);
        self.chat.setup = Some(Setup {
            token: token.clone(),
            request,
            deadline: Instant::now() + SETUP_TIMEOUT,
            asked: None,
            can_resume,
        });
        if cx.is_test() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                #[cfg(target_os = "macos")]
                let window = target.clone();
                let (ax, monitor, key) = cx
                    .background_executor()
                    .spawn(async move {
                        #[cfg(target_os = "macos")]
                        let ax = skyhand_perception::accessibility_permission();
                        #[cfg(not(target_os = "macos"))]
                        let ax = skyhand_perception::permissions().1;
                        let monitor = skyhand_actuation::monitoring_permission();
                        #[cfg(target_os = "macos")]
                        let key = window
                            .filter(|_| ax && monitor)
                            .and_then(|w| w.current_key());
                        #[cfg(not(target_os = "macos"))]
                        let key = None;
                        (ax, monitor, key)
                    })
                    .await;
                if !this
                    .update(cx, |s, cx| s.check_setup(&token, ax, monitor, key, cx))
                    .unwrap_or(false)
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
            }
        })
        .detach();
    }

    fn check_setup(
        &mut self,
        token: &Arc<()>,
        ax: bool,
        monitor: bool,
        key: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(setup) = self
            .chat
            .setup
            .as_ref()
            .filter(|s| Arc::ptr_eq(token, &s.token))
        else {
            return false;
        };
        if self.page != Page::Tasks
            || self.locked
            || self.stage.hidden
            || !self.control_allowed()
            || self.chat.prompt != Some(Prompt::SettingUp)
            || self.subject().is_some()
            || self.editing.is_some()
            || self.pending
            || self.chat.selecting
        {
            self.cancel_setup();
            cx.notify();
            return false;
        }
        if Instant::now() >= setup.deadline {
            let waiting = setup.request.is_some();
            self.cancel_setup();
            self.heard.clear();
            self.status = if waiting {
                "The five-minute wait ended. Nothing ran. Check Permissions in More and ask again."
            } else {
                "Setup timed out. Check Permissions in More when you’re ready."
            }
            .into();
            cx.notify();
            return false;
        }
        if setup.request.as_ref().is_some_and(|p| !p.current(self, cx)) {
            self.cancel_setup();
            if self.status.is_empty() {
                self.status = "The request changed during setup. Review it and ask again.".into();
            }
            cx.notify();
            return false;
        }
        self.scan.access[1] = ax;
        self.scan.access[2] = monitor;
        cx.notify();
        if let Some(index) = missing(&self.scan.access) {
            let setup = self.chat.setup.as_mut().unwrap();
            if setup.asked.is_none_or(|(asked, _)| asked != index) {
                setup.asked = Some((index, Instant::now() + GRANT_HINT_AFTER));
                if let Err(e) = native::request_permission(index) {
                    self.status = e.to_string();
                }
            }
            return true;
        }
        if !self.online || !self.agent_access.ready() || !self.utterances.is_empty() {
            return true;
        }
        let key = key.filter(|k| setup.can_resume && *k != 0);
        if setup.request.is_some() && setup.can_resume && key.is_none() {
            return true;
        }
        // Retire the token before submitting. A late poll or a changed draft
        // can neither grant access nor duplicate the action.
        let setup = self.chat.setup.take().unwrap();
        self.chat.prompt = None;
        self.status.clear();
        let Some(request) = setup.request else {
            self.stage.expanded = !self.chat.draft.is_empty();
            self.heard.clear();
            return false;
        };
        if key.is_none() {
            self.status = "Control is ready. Return to your app and send the request again.".into();
            return false;
        }
        if self.message_in_window(&request.text, request.voice, request.target, key, cx)
            && !request.voice
        {
            self.clear_draft(cx);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn reconnect_only_marks_the_missing_agent_grant() {
        let mut agent = AgentAccess::default();
        agent.report(Some([true, false]));
        assert!(agent.begin_refresh(true));
        assert!(!agent.blocked_for(2));
        agent.finished_refresh();
        assert_eq!(
            [0, 1, 2, 3, 4].map(|i| agent.blocked_for(i)),
            [false, false, true, false, false]
        );
        agent.retry();
        assert!(agent.begin_refresh(true));
        agent.finished_refresh();
        agent.report(Some([true, true]));
        assert!(agent.ready());
        agent.report(None);
        assert_eq!(agent.ready(), !cfg!(target_os = "macos"));
    }

    #[gpui::test]
    fn granted_ui_waits_for_the_agent_and_resumes_once(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.online = true;
            p.scan.access = [true; 5];
            p.prefs.remember_control = true;
            p.agent_access.report(Some([true, false]));
            p.task.update(cx, |f, cx| f.set("Click Grid".into(), cx));
            p.submit_bar(cx);
            let token = p.chat.setup.as_ref().unwrap().token.clone();
            assert!(p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.sent.borrow().is_empty());
            assert_eq!(p.chat.setup.as_ref().unwrap().asked, None);
            p.busy = true;
            assert!(!p.refresh_agent_if_needed());
            p.busy = false;
            assert!(p.refresh_agent_if_needed());
            assert!(!p.refresh_agent_if_needed());
            assert!(p.check_setup(&token, true, true, Some(704), cx));
            p.agent_access.finished_refresh();
            p.agent_access.report(Some([true, false]));
            assert!(p.agent_access.blocked());
            assert!(!p.refresh_agent_if_needed());
            assert!(p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.sent.borrow().is_empty());
            p.agent_access.report(Some([true, true]));
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert_eq!(p.sent.borrow().len(), 1);
            assert!(p.sent.borrow()[0].contains("Click Grid"));
            assert!(p.sent.borrow()[0].contains("resume_window: Some(704)"));
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn close_settings_stays_local_and_needs_both_processes_ready(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.online = true;
            p.prefs.remember_control = true;
            p.prefs.pinned = "builtin".into();
            p.scan.brains = vec![Choice {
                id: "builtin".into(),
                model: "local".into(),
                local: true,
            }];
            p.scan.access = [true; 5];
            p.agent_access.report(Some([true, false]));
            assert!(!p.message("Close the settings", true, None, cx));
            assert!(p.sent.borrow().is_empty());
            p.cancel_setup();
            p.agent_access.report(Some([true, true]));
            assert!(p.message("Close settings", true, None, cx));
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert!(
                sent[0].contains("commands: true") && sent[0].contains("fallback: None"),
                "{sent:?}"
            );
        });
    }

    fn queue(p: &mut Panel, cx: &mut Context<Panel>) -> Arc<()> {
        p.online = true;
        p.task.update(cx, |f, cx| f.set("Click Grid".into(), cx));
        p.submit_bar(cx);
        let prompt = p.chat.prompt.clone().unwrap();
        assert!(matches!(prompt, Prompt::Control(_, false)));
        p.confirm_control(prompt, cx);
        assert!(p.prefs.remember_control && p.sent.borrow().is_empty());
        p.chat.setup.as_ref().unwrap().token.clone()
    }

    #[gpui::test]
    fn an_expired_setup_cannot_act_on_a_late_grant(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            let token = queue(p, cx);
            p.chat.setup.as_mut().unwrap().deadline = Instant::now();
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.status.contains("Nothing ran"));
            assert!(p.chat.prompt.is_none() && p.chat.setup.is_none());
            assert!(p.control_allowed() && p.sent.borrow().is_empty());
            assert_eq!(p.task.read(cx).value(), "Click Grid");
            p.submit_bar(cx);
            let retry = p.chat.setup.as_ref().unwrap().token.clone();
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.sent.borrow().is_empty());
            assert!(!p.check_setup(&retry, true, true, Some(706), cx));
            assert_eq!(p.sent.borrow().len(), 1);
            assert!(p.sent.borrow()[0].contains("resume_window: Some(706)"));
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn stale_entry_hint_tracks_the_current_mac_permission(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            let token = queue(p, cx);
            assert!(p.check_setup(&token, false, false, None, cx));
            p.chat.setup.as_mut().unwrap().asked = Some((1, Instant::now()));
            assert!(p.setup_status().1.contains("old entry"));
            assert!(p.check_setup(&token, true, false, None, cx));
            assert_eq!(p.setup_status().2, Some(2));
            assert!(!p.setup_status().1.contains("old entry"));
        });
    }

    #[gpui::test]
    fn dismissing_standalone_setup_disarms_voice_restore(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update_in(cx, |p, w, cx| {
            p.prefs.remember_control = true;
            p.resume_voice = true;
            p.offer_control(cx);
            assert!(p.checking_access_only());
            p.chat_event(chat::Event::Dismiss, w, cx);
            assert!(!p.resume_voice && !p.checking_access_only());
            assert!(p.chat.setup.is_none() && p.chat.prompt.is_none());
            assert!(p.control_allowed());
        });
    }

    #[cfg(target_os = "macos")]
    #[gpui::test]
    fn standalone_setup_allows_only_an_authorized_input_free_launch(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            let launch = "Search YouTube for NASA Mars helicopter in Chrome";
            p.online = true;
            p.offer_control(cx);
            assert!(!p.message(launch, true, None, cx));
            assert!(!p.control_allowed());
            p.confirm_control(Prompt::EnableControl, cx);
            let token = p.chat.setup.as_ref().unwrap().token.clone();
            for words in ["yes", "Click Grid", "Open Calculator", "Press Return"] {
                assert!(!p.message(words, true, None, cx));
                assert!(p.checking_access_only());
            }
            assert!(p.sent.borrow().is_empty());
            assert!(p.message(launch, true, None, cx));
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.chat.setup.is_none() && p.chat.prompt.is_none());
            let sent = p.sent.borrow();
            assert_eq!(sent.len(), 1);
            assert!(sent[0].contains(launch));
            assert!(sent[0].contains("commands: true") && sent[0].contains("fallback: None"));
        });
    }

    #[gpui::test]
    fn control_grants_resume_once_in_the_original_window(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            let token = queue(p, cx);
            assert!(p.check_setup(&token, false, false, None, cx));
            assert_eq!(p.setup_status().2, Some(1));
            assert!(p.check_setup(&token, true, false, None, cx));
            assert_eq!(p.setup_status().2, Some(2));
            assert!(p.check_setup(&token, true, true, None, cx));
            assert!(p.check_setup(&token, true, true, Some(0), cx));
            assert!(p.sent.borrow().is_empty());
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert_eq!(p.sent.borrow().len(), 1);
            assert!(p.sent.borrow()[0].contains("Click Grid"));
            assert!(p.sent.borrow()[0].contains("resume_window: Some(704)"));
            assert!(p.task.read(cx).value().is_empty());
            assert!(p.chat.prompt.is_none());
        });
    }

    #[gpui::test]
    fn stop_edit_or_dismiss_retire_the_pending_permission_request(cx: &mut TestAppContext) {
        for change in 0..5 {
            let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
            p.update_in(cx, |p, w, cx| {
                let token = queue(p, cx);
                match change {
                    0 => p.stop(cx),
                    1 => p.task.update(cx, |f, cx| f.set("Click Preview".into(), cx)),
                    2 => p.chat_event(chat::Event::Dismiss, w, cx),
                    3 => p.forget_control(cx),
                    _ => p.locked = true,
                }
                assert!(!p.check_setup(&token, true, true, Some(704), cx));
                assert!(!p.sent.borrow().iter().any(|r| r.starts_with("Start")));
            });
        }
    }

    #[gpui::test]
    fn saving_control_is_explicit_reversible_and_independent_of_the_session(
        cx: &mut TestAppContext,
    ) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.online = true;
            p.scan.access = [true; 5];
            p.offer_control(cx);
            let prompt = p.chat.prompt.clone().unwrap();
            assert!(!p.message("yes", true, None, cx));
            assert!(!p.control_allowed());
            p.confirm_control(prompt, cx);
            p.cancel_local(cx);
            assert!(p.control_allowed());
            assert!(p.message("Click Grid", false, None, cx));
            assert!(p.chat.prompt.is_none());
            p.forget_control(cx);
            assert!(!p.control_allowed());
            assert!(!p.message("Click Grid", false, None, cx));
            assert!(matches!(p.chat.prompt, Some(Prompt::Control(..))));
        });
    }

    #[gpui::test]
    fn a_new_microphone_cannot_resume_an_old_command(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.online = true;
            p.prefs.remember_control = true;
            p.listen(cx);
            assert!(!p.message("Click Grid", true, None, cx));
            let token = p.chat.setup.as_ref().unwrap().token.clone();
            p.listen(cx);
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert!(p.sent.borrow().is_empty());
            assert!(p.chat.setup.is_none());
        });
    }

    #[gpui::test]
    fn voice_waits_for_the_same_window_without_accepting_ambient_commands(cx: &mut TestAppContext) {
        let (p, cx) = cx.add_window_view(|w, cx| Panel::init(w.window_handle(), cx));
        p.update(cx, |p, cx| {
            p.online = true;
            p.mic = Some(Default::default());
            p.control = Some(Ear {
                _events: gpui::Task::ready(()),
                ready: true,
                words: None,
            });
            p.prefs.remember_control = true;
            p.scan.access[1] = true;
            assert!(!p.message("Click Grid", true, None, cx));
            let token = p.chat.setup.as_ref().unwrap().token.clone();
            assert!(!p.checking_access_only());
            assert!(!p.message("Open Safari", true, None, cx));
            assert!(!p.message("Click Preview", true, None, cx));
            assert!(p.check_setup(&token, true, false, None, cx));
            assert!(p.sent.borrow().is_empty());
            assert!(!p.check_setup(&token, true, true, Some(704), cx));
            assert_eq!(p.sent.borrow().len(), 1);
            assert!(p.sent.borrow()[0].contains("Click Grid"));
            assert!(p.sent.borrow()[0].contains("resume_window: Some(704)"));
            assert!(p.sent.borrow()[0].contains("spoken: true"));
        });
    }
}
