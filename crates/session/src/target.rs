//! Verify the destination of desktop input independently of model output.
use super::*;
use skyhand_core::{Element, WindowFrame};

/// A text field identified by a click or by a unique, observed focus. The
/// accessible label can contain the current value, so keep this in memory only.
#[derive(Clone)]
pub(super) struct Field {
    window: u64,
    frame: Option<WindowFrame>,
    control: Option<u64>,
    element: Element,
}

impl Field {
    fn selected(obs: &Observation, id: u32) -> Option<Self> {
        let element = obs.element(id).ok()?;
        (obs.window != 0
            && !obs.secure
            && matches!(
                element.role.as_str(),
                "AXTextField" | "AXSearchField" | "AXTextArea" | "AXComboBox"
            ))
        .then(|| Self {
            window: obs.window,
            frame: obs.frame,
            control: if element.focused {
                obs.focused_control
            } else {
                None
            },
            element: element.clone(),
        })
    }

    fn focused(obs: &Observation) -> Option<Self> {
        let mut focus = obs.elements.iter().filter(|el| el.focused);
        let id = focus.next()?.id;
        if focus.next().is_some() {
            return None;
        }
        Self::selected(obs, id)
    }

    /// Focus may briefly disappear while the app redraws. The original
    /// control must remain identifiable throughout. Never pick a new one.
    fn ready(&self, obs: &Observation) -> Result<bool> {
        ensure!(
            !obs.secure && obs.window == self.window && obs.frame == self.frame,
            "The window changed before typing. Check the intended field again."
        );
        let mut current = obs.element(self.element.id)?.clone();
        let focused = current.focused;
        current.focused = self.element.focused;
        ensure!(
            current == self.element,
            "The text field changed. Select the intended field again."
        );
        if !focused || obs.elements.iter().filter(|el| el.focused).count() != 1 {
            return Ok(false);
        }
        // macOS can publish AXFocused before the native responder is stable.
        // The writer requires both pieces of evidence from the same read.
        #[cfg(target_os = "macos")]
        if obs.focused_control.is_none() {
            return Ok(false);
        }
        ensure!(
            self.control.is_none() || self.control == obs.focused_control,
            "The focused control changed. Select the intended field again."
        );
        Ok(true)
    }
}

impl Session {
    /// The model may say "Chrome" while the OS and app policy use "Google
    /// Chrome". Check both names for exclusions before using the canonical
    /// name in the policy decision, activation, and subsequent observations.
    pub(super) fn canonicalize_launch(&self, action: &mut Action) -> Result<()> {
        if let Action::OpenApp { name } = action
            && let Some(browser) = skyhand_core::Browser::parse(name)
        {
            ensure!(
                self.settings.policy.allows(browser.name(), name),
                "App is blocked"
            );
            *name = browser.name().to_owned();
        }
        Ok(())
    }

    /// Only successful desktop actions can change the destination. An explicit
    /// app switch replaces the old one. A web search opens the system browser.
    pub(super) fn record_target(&mut self, action: &Action) {
        if self.task.active == COMMANDS {
            return;
        }
        self.clicked_field = match action {
            Action::Click { id } => self.last.as_ref().and_then(|obs| Field::selected(obs, *id)),
            _ => None,
        };
        match action {
            Action::OpenApp { name } => self.task.expected_app = Some(name.clone()),
            Action::WebSearch { .. } => self.task.expected_app = None,
            _ => {}
        }
    }

    fn at_expected_app(&self) -> bool {
        self.task.query.is_some()
            || self.task.mode != Mode::Control
            || self.task.expected_app.as_ref().is_none_or(|name| {
                self.last.as_ref().is_some_and(|obs| {
                    obs.window != 0 && skyhand_actuation::matches_app(name, &obs.app)
                })
            })
    }

    pub(super) fn check_expected_app(&mut self) -> Result<()> {
        if !self.at_expected_app() {
            self.last = None;
            self.state = "paused".into();
            bail!("Bring the requested app to the front and continue.");
        }
        Ok(())
    }

    /// The OS can acknowledge activation before the new window is readable.
    /// Withhold mismatched observations from the model during that interval.
    pub(super) fn look_for_target(&mut self, pixels: bool) -> Result<()> {
        let start = Instant::now();
        loop {
            self.look(pixels)?;
            if self.at_expected_app() || start.elapsed() >= Duration::from_millis(1500) {
                return self.check_expected_app();
            }
            self.last = None;
            std::thread::sleep(Duration::from_millis(100));
            self.driver.wait()?;
            self.budget()?;
            if self.mouse_takeover() {
                self.wait_for_mouse(MOUSE_IDLE_MS)?;
                self.enter(Event::Observe)?;
            }
        }
    }

    /// Re-read just before typing. If a clicked field is still acquiring focus,
    /// give it a short, bounded chance to settle without issuing any input.
    pub(super) fn check_typing_target(&mut self) -> Result<()> {
        let obs = self.last.as_ref().context("Read ui_tree before typing")?;
        let mut field = self
            .clicked_field
            .clone()
            .or_else(|| Field::focused(obs))
            .context("Click the intended editable field, then read the controls again.")?;
        if field.ready(obs)? {
            field.control = obs.focused_control;
        }
        for attempt in 0..6 {
            if attempt != 0 {
                std::thread::sleep(Duration::from_millis(80));
            }
            if field.ready(self.read(false)?)? {
                return Ok(());
            }
        }
        bail!("Focus the intended text field alone, then read the controls again.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser() -> Observation {
        Observation {
            window: 12,
            app: if cfg!(target_os = "macos") {
                "Google Chrome"
            } else {
                "chrome"
            }
            .into(),
            elements: vec![Element {
                id: 1,
                role: "AXSearchField".into(),
                label: "Search".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn session() -> Session {
        Session {
            task: Task {
                mode: Mode::Control,
                active: "test-model".into(),
                ..Task::default()
            },
            last: Some(browser()),
            ..Session::default()
        }
    }

    #[test]
    fn browser_aliases_use_the_same_policy_and_activation_name() {
        let mut s = session();
        for (alias, canonical) in [
            ("Chrome", "Google Chrome"),
            ("mozilla firefox", "Firefox"),
            ("Edge", "Microsoft Edge"),
            ("Brave", "Brave Browser"),
        ] {
            s.settings.policy.allow = vec![canonical.into()];
            s.settings.policy.deny.clear();
            let action = || Action::OpenApp { name: alias.into() };
            let mut launch = action();
            s.canonicalize_launch(&mut launch).unwrap();
            assert_eq!(
                launch,
                Action::OpenApp {
                    name: canonical.into()
                }
            );
            for denied in [alias, canonical] {
                s.settings.policy.deny = vec![denied.into()];
                assert!(s.canonicalize_launch(&mut action()).is_err());
            }
        }
    }

    #[test]
    fn uncertain_launch_cannot_replay_after_a_mouse_handoff() {
        for active in [COMMANDS, "test-model"] {
            let mut s = session();
            s.task.active = active.into();
            s.task.manual_resume = true;
            s.run = s.control.begin();
            s.enter(Event::Act).unwrap();
            s.driver.mouse_input();
            let error = anyhow::anyhow!(Partial).context("Launch interrupted");
            s.input_failed(s.generation, "Open Google News", &error)
                .unwrap();
            assert_eq!(s.state, "failed");
            assert_eq!(s.task.summary, "Launch interrupted");
            assert_eq!(s.task.steps.len(), 1);
            assert!(s.task.steps[0].contains("Launch interrupted"));
        }
    }

    #[test]
    fn explicit_app_switches_replace_the_destination_and_accept_browser_aliases() {
        let mut s = session();
        for name in ["Chrome", "Google Chrome"] {
            s.record_target(&Action::OpenApp { name: name.into() });
            s.check_expected_app().unwrap();
        }
        s.record_target(&Action::OpenApp {
            name: "Firefox".into(),
        });
        assert!(!s.at_expected_app());
        s.last.as_mut().unwrap().app = "Firefox".into();
        s.check_expected_app().unwrap();
        s.record_target(&Action::Click { id: 1 });
        assert_eq!(s.task.expected_app.as_deref(), Some("Firefox"));
        s.record_target(&Action::WebSearch {
            query: "weather".into(),
        });
        assert!(s.task.expected_app.is_none() && s.clicked_field.is_none());
    }

    #[test]
    fn resumed_plan_never_types_or_clicks_in_a_different_app() {
        let mut s = session();
        s.record_target(&Action::OpenApp {
            name: "Firefox".into(),
        });
        let saved = serde_json::to_string(&s.task).unwrap();
        for action in [
            Action::TypeText {
                text: "test".into(),
            },
            Action::Click { id: 1 },
            Action::Key {
                key: "enter".into(),
            },
        ] {
            let mut s = session();
            s.task = serde_json::from_str(&saved).unwrap();
            let err = s.mutate(&action).unwrap_err();
            assert!(err.to_string().contains("requested app"));
            assert_eq!(s.state, "paused");
            assert!(s.last.is_none() && s.task.in_flight.is_none() && s.task.steps.is_empty());
        }
    }

    #[test]
    fn focus_may_settle_only_on_the_original_editable_field() {
        let mut s = session();
        assert!(Field::focused(s.last.as_ref().unwrap()).is_none());
        assert!(s.check_typing_target().is_err());
        assert_eq!(s.observations, 0);
        s.record_target(&Action::Click { id: 1 });
        let field = s.clicked_field.unwrap();
        let mut obs = browser();
        assert!(!field.ready(&obs).unwrap());
        obs.elements.push(Element {
            id: 2,
            role: "AXTextField".into(),
            focused: true,
            ..Default::default()
        });
        assert!(!field.ready(&obs).unwrap());
        obs.elements[0].focused = true;
        assert!(!field.ready(&obs).unwrap());
        assert!(Field::focused(&obs).is_none());
        obs.elements[1].focused = false;
        #[cfg(target_os = "macos")]
        assert!(!field.ready(&obs).unwrap());
        obs.focused_control = Some(100);
        assert!(field.ready(&obs).unwrap());
        obs.elements[0].secure = true;
        assert!(field.ready(&obs).is_err() && Field::focused(&obs).is_none());
    }

    #[test]
    fn a_replaced_field_cannot_inherit_the_last_focus() {
        let mut obs = browser();
        obs.elements[0].focused = true;
        obs.focused_control = Some(100);
        let field = Field::focused(&obs).unwrap();
        obs.focused_control = Some(101);
        assert!(field.ready(&obs).is_err());
        obs.focused_control = Some(100);
        obs.window += 1;
        assert!(field.ready(&obs).is_err());
        obs.window -= 1;
        obs.elements[0].label = "Message".into();
        assert!(field.ready(&obs).is_err());
        obs.elements[0].role = "AXButton".into();
        assert!(Field::focused(&obs).is_none());
    }
}
