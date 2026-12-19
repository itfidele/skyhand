//! Both model-driven and external tool calls enter the same session. It reports
//! each step to a shared `Controller`, which refuses work that was cancelled.
pub mod lock;
pub mod state;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use skyhand_actuation::Partial;
use skyhand_brains::{Brain, Provider, Reply};
use skyhand_core::{
    Action, COMMANDS, Mode, Observation, Task,
    safety::{Arbiter, Decision, Held},
    store::{Settings, Store},
};
use skyhand_mcp::{Tools, text};
use state::{Controller, Event};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

pub struct Session {
    pub task: Task,
    pub settings: Settings,
    pub id: Option<i64>,
    pub driver: Arbiter,
    pub state: String,
    pub control: Controller,
    /// The number of the current run in `control`.
    run: u64,
    last: Option<Observation>,
    started: Instant,
    generation: u64,
    hosting: bool,
    approved: bool,
    observations: usize,
    attached: bool,
    grounder: Option<Provider>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            task: Task::default(),
            settings: Default::default(),
            id: None,
            driver: Arbiter::default(),
            state: "running".into(),
            control: Controller::default(),
            run: 0,
            last: None,
            started: Instant::now(),
            generation: 0,
            hosting: false,
            approved: false,
            observations: 0,
            attached: false,
            grounder: None,
        }
    }
}
pub fn ordered<T>(
    mut items: Vec<T>,
    order: &[String],
    pin: &str,
    id: impl Fn(&T) -> &str,
) -> Vec<T> {
    items.sort_by_key(|p| {
        (
            id(p) != pin,
            order.iter().position(|s| s == id(p)).unwrap_or(usize::MAX),
        )
    });
    items
}
impl Session {
    pub fn attach(&mut self) -> Result<()> {
        if self.attached {
            return Ok(());
        }
        ensure!(!Store::open()?.locked()?, lock::EMERGENCY);
        self.driver = match lock::monitor() {
            Ok(driver) => driver,
            // Ask and Guide cannot send input. Keep the software Stop control
            // working even if the global shortcut cannot be registered.
            Err(_) if self.task.mode != Mode::Control => self.driver.clone(),
            Err(error) => return Err(error),
        };
        self.attached = true;
        self.driver.fresh();
        self.generation = self.driver.generation();
        Ok(())
    }
    fn budget(&self) -> Result<()> {
        ensure!(
            self.task.elapsed_ms + (self.started.elapsed().as_millis() as u64) < 900000
                && self.task.steps.len() < 60
                && self.observations < 200
                && self.task.cost <= self.settings.spend,
            "Task budget reached"
        );
        ensure!(!self.driver.halted(), lock::EMERGENCY);
        ensure!(!self.driver.stopped(), "Stopped");
        Ok(())
    }
    fn enter(&self, event: Event) -> Result<()> {
        self.control.apply(self.run, event).map(|_| ())
    }
    /// Report something that the caller does for this task, such as speaking.
    pub fn report(&self, event: Event) -> Result<()> {
        self.enter(event)
    }
    fn require_current_permissions(&mut self) -> Result<()> {
        // The daemon can outlive its UI. Re-check the persisted privacy and
        // spending limits before sending another observation or dispatching input.
        if self.id.is_some() {
            let latest = Store::open()?.settings()?;
            self.validate_permissions(&latest)?;
        }
        Ok(())
    }
    fn validate_permissions(&mut self, latest: &Settings) -> Result<()> {
        if (latest.local_only && !self.settings.local_only)
            || self
                .settings
                .consent
                .iter()
                .any(|id| !latest.consent.contains(id))
            || self.settings.policy.allow != latest.policy.allow
            || self.settings.policy.deny != latest.policy.deny
            || latest.spend < self.settings.spend
            || (self.task.unattended && latest.idle > self.settings.idle)
        {
            self.state = "failed".into();
            bail!("Access or budget settings changed. Review them and start a new task.");
        }
        Ok(())
    }
    fn save(&mut self) -> Result<()> {
        self.task.elapsed_ms += self.started.elapsed().as_millis() as u64;
        self.started = Instant::now();
        if let Some(id) = self.id {
            Store::open()?.checkpoint(id, &self.task, &self.state)?;
        }
        Ok(())
    }
    fn log(&mut self, event: String) -> Result<()> {
        if let Some(id) = self.id {
            Store::open()?.log(id, &event)?;
        }
        self.task.events.push(event);
        // Publish an approval or pause exactly once, at the end of run().
        // Otherwise a fast user review can race a second, stale checkpoint.
        if self.state == "running" {
            self.save()?;
        }
        Ok(())
    }
    fn read(&mut self, pixels: bool) -> Result<&Observation> {
        self.driver.wait()?;
        self.budget()?;
        ensure!(self.state == "running", "Session is paused");
        self.enter(Event::Observe)?;
        let result = self.look(pixels);
        if self.state == "running" {
            self.enter(Event::Think)?;
        }
        result?;
        self.last.as_ref().context("No observation")
    }
    fn look(&mut self, pixels: bool) -> Result<()> {
        self.observations += 1;
        let generation = self.driver.generation();
        if self.task.mode == Mode::Control
            && (generation != self.generation || !self.driver.quiet(650))
        {
            self.state = "paused".into();
            bail!("Paused for another driver")
        }
        // A new or resumed task starts in the app behind Skyhand. Later reads
        // leave Skyhand in front if the user opened it.
        if !skyhand_perception::prepare(self.observations == 1)? {
            self.require_current_permissions()?;
            self.generation = generation;
            self.last = Some(Observation::desktop());
            return Ok(());
        }
        let mut obs = skyhand_perception::observe(pixels, &self.settings.policy)?;
        self.require_current_permissions()?;
        ensure!(
            !obs.secure && self.settings.policy.allows(&obs.app, &obs.title),
            "Protected window or field"
        );
        obs.sanitize();
        self.generation = generation;
        self.last = Some(obs);
        Ok(())
    }
    fn wait(&mut self) -> Result<()> {
        let pixels = self.last.as_ref().is_some_and(|o| !o.png.is_empty());
        let before = self.last.as_ref().map(|o| o.fingerprint);
        let mut previous = before;
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(90));
            let now = Some(self.read(pixels)?.fingerprint);
            if now != before && now == previous {
                break;
            }
            previous = now
        }
        Ok(())
    }
    /// Whether the user wrote the search in the task. Screen content cannot
    /// make a model send other words to a search engine without approval.
    fn requested(&self, action: &Action) -> bool {
        matches!(action, Action::WebSearch { query }
            if self.task.goal.to_lowercase().contains(&query.trim().to_lowercase()))
    }
    /// Whether the user asked for exactly this step in a built-in command. Only
    /// tasks from the app count. An MCP client's words are not the user's.
    fn commanded(&self, action: &Action, obs: &Observation) -> bool {
        self.id.is_some()
            && self.task.active == COMMANDS
            && match action {
                Action::Click { id } => self.settings.policy.named(*id, obs),
                Action::Key { key } => skyhand_brains::commands::harmless(key),
                _ => false,
            }
    }
    fn mutate(&mut self, action: &Action) -> Result<String> {
        ensure!(
            self.task.mode == Mode::Control,
            "Input is off in {} mode",
            self.task.mode.name()
        );
        // Tests run side by side and never reach the desktop. They must not
        // compete for the lock of an installed Skyhand.
        #[cfg(not(test))]
        let _guard = self.driver.lock()?;
        if let Err(error) = self.driver.check(self.generation) {
            if error.is::<Held>() {
                return Err(error);
            }
            self.state = "paused".into();
            bail!("Another driver took control");
        }
        let obs = self.last.as_ref().context("Read ui_tree before acting")?;
        let decision = self
            .settings
            .policy
            .authorize(action, obs, self.task.mode)?;
        if let Decision::Ask(request) = decision
            && !self.requested(action)
            && !self.commanded(action, obs)
            && (!self.approved || self.task.held.as_ref() != Some(&request))
        {
            self.enter(Event::AskApproval)?;
            self.task.held = Some(request);
            self.state = "approval".into();
            self.log("Waiting for approval".into())?;
            bail!("Approval required")
        }
        let approval = (self.approved, self.task.held.take());
        self.approved = false;
        let step = match action {
            Action::Click { id } => {
                let el = obs.element(*id)?;
                let (x, y) = el.center();
                skyhand_overlay::show(x, y, &el.label, self.settings.speed)?;
                format!("Click {} in {}", el.label, obs.app)
            }
            Action::TypeText { text } => {
                format!("Enter {} characters in {}", text.chars().count(), obs.app)
            }
            Action::OpenApp { name } => format!("Open {name}"),
            Action::Key { key } => format!("Press {key} in {}", obs.app),
            Action::Scroll { dy } => {
                format!(
                    "Scroll {} in {}",
                    if *dy > 0 { "down" } else { "up" },
                    obs.app
                )
            }
            Action::WebSearch { query } => format!("Search the web for {query}"),
            _ => format!("{action:?} in {}", obs.app),
        };
        let generation = self.generation;
        self.budget()?;
        self.require_current_permissions()?;
        self.enter(Event::Act)?;
        self.task.in_flight = Some(step.clone());
        self.save()?;
        let obs = self.last.as_ref().context("Read the screen")?;
        let driver = self.driver.clone();
        let check = || driver.check(generation);
        let idle = || {
            ensure!(
                !self.task.unattended
                    || skyhand_actuation::idle_seconds() >= self.settings.idle as f64,
                "Waiting for idle"
            );
            Ok(())
        };
        let result = skyhand_actuation::perform_guarded(action, obs, &check, &idle);
        self.task.in_flight = None;
        if let Err(e) = result {
            if e.is::<Held>() {
                // Nothing was sent. The caller reads the screen and tries
                // again, with the same approval.
                (self.approved, self.task.held) = approval;
                self.enter(Event::Think)?;
                self.save()?;
                return Err(e);
            }
            let partial = e.is::<Partial>();
            if driver.stopped() {
                self.state = "stopped".into()
            } else if partial && self.task.active == COMMANDS {
                // Starting the command again would type the same text twice.
                self.state = "failed".into()
            } else if driver.check(generation).is_err() || e.to_string() == "Waiting for idle" {
                self.state = "paused".into()
            } else {
                // A model may try another way. Let it decide first.
                self.enter(Event::Think)?;
            }
            if partial {
                // A model sees this when it plans the rest.
                self.task.steps.push(format!("{step}. {e}"));
            }
            self.log(format!("Interrupted {step} · {e}"))?;
            return Err(e);
        }
        self.task.steps.push(step.clone());
        self.log(step.clone())?;
        // A one-step command needs no further observation. An app opened by
        // the command may already have taken focus.
        if self.task.active != COMMANDS {
            self.wait()?;
        }
        Ok(step)
    }
    fn execute(&mut self, action: Action) -> Result<String> {
        self.budget()?;
        action.validate()?;
        ensure!(self.state == "running", "Task is on hold");
        let outcome = match &action {
            Action::Screenshot {} => {
                self.read(true)?;
                "Captured marked controls".to_owned()
            }
            Action::WaitForChange {} => {
                self.wait()?;
                "Refreshed".into()
            }
            Action::Point { id, caption } => {
                ensure!(
                    self.task.mode != Mode::Ask,
                    "Highlighting is off in Ask mode"
                );
                let target = self
                    .last
                    .as_ref()
                    .context("Read ui_tree first")?
                    .element(*id)?;
                let (x, y) = target.center();
                skyhand_overlay::show(x, y, caption, self.settings.speed)?;
                if self.task.mode == Mode::Guide {
                    self.task.summary = caption.clone();
                }
                format!("Highlighted {id}")
            }
            Action::Done { summary } => {
                self.task.summary = summary.clone();
                summary.clone()
            }
            _ => return self.mutate(&action),
        };
        self.task.steps.push(outcome.clone());
        self.log(outcome.clone())?;
        Ok(outcome)
    }
    /// Wait for a model without giving up control. Stop returns at once, and a
    /// late reply is dropped with its channel.
    fn consult(&self, brain: impl Brain + 'static, prompt: String) -> Result<Reply> {
        let obs = self.last.clone().context("No screen")?;
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("model".into())
            .spawn(move || {
                let _ = tx.send(brain.next(&prompt, &obs));
            })?;
        loop {
            let reply = rx.recv_timeout(Duration::from_millis(40));
            self.budget()?;
            match reply {
                Ok(reply) => return reply,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("The model stopped without an answer")
                }
            }
        }
    }
    fn direct(&mut self, provider: &(impl Brain + Clone + 'static)) -> Result<()> {
        while self.task.summary.is_empty() {
            self.budget()?;
            if self.last.is_none() {
                self.read(false)?;
            }
            if self
                .last
                .as_ref()
                .is_some_and(|o| o.elements.is_empty() && o.png.is_empty())
            {
                self.read(true)?;
            }
            let mut prompt = self.task.prompt();
            let mut retries = 0;
            let action = loop {
                self.budget()?;
                self.require_current_permissions()?;
                let start = Instant::now();
                let reply = self.consult(provider.clone(), prompt.clone())?;
                self.task
                    .latency_ms
                    .push(start.elapsed().as_millis() as u64);
                self.task.tokens += reply.tokens;
                self.task.cost += reply.cost_usd;
                ensure!(self.task.cost <= self.settings.spend, "API budget exceeded");
                match Action::parse(&reply.text) {
                    Ok(a) => break a,
                    Err(e) if retries >= 2 => return Err(e),
                    Err(_) => {
                        retries += 1;
                        prompt.push_str("\nInvalid output. Use one valid action object only.")
                    }
                }
            };
            if let Action::Click { id } | Action::Point { id, .. } = &action
                && let Some(local) = &self.grounder
                && local.id != self.task.active
            {
                let question = format!(
                    "{} Verify which control to target for {:?}. Respond only with a point action JSON containing id and caption.",
                    skyhand_core::GUARD,
                    self.task.goal
                );
                let start = Instant::now();
                if let Ok(answer) = self.consult(local.clone(), question) {
                    self.task.tokens += answer.tokens;
                    self.task
                        .latency_ms
                        .push(start.elapsed().as_millis() as u64);
                    if let Ok(Action::Point { id: other, .. }) = Action::parse(&answer.text)
                        && id != &other
                    {
                        self.task.replans += 1;
                        ensure!(self.task.replans <= 3, "Grounding disagreement");
                        self.task.steps.push(format!("Control {id} disputed by local model (suggested {other}). Re-evaluate the target."));
                        self.last = None;
                        continue;
                    }
                }
            }
            if let Err(err) = self.execute(action) {
                if err.is::<Held>() {
                    self.last = None;
                    continue;
                }
                if self.state != "running"
                    || self.task.replans >= 3
                    || self.task.mode != Mode::Control
                {
                    return Err(err);
                }
                self.task.replans += 1;
                self.task.steps.push(format!("Replan after {err}"));
                self.last = None;
            }
        }
        Ok(())
    }
    fn host(&mut self, p: &Provider) -> Result<()> {
        self.require_current_permissions()?;
        let listener = skyhand_mcp::listener(0)?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}/mcp", listener.local_addr()?);
        let token = skyhand_mcp::token();
        let prompt = format!(
            "Task: {:?}. {} mode. Completed steps {:?}. Use only these MCP tools, do not call run_task. First read ui_tree. If its app is Desktop, no window is open, so start with open_app or web_search. In Ask mode only read the screen and answer. In Guide mode use point, never act. In Control mode refresh ui_tree to verify after changes. Finish with one short summary.",
            self.task.goal,
            self.task.mode.name(),
            self.task.steps
        );
        self.hosting = true;
        let start = Instant::now();
        let n = self.observations;
        let result = p.host(&prompt, &url, &token, &mut || {
            self.budget()?;
            ensure!(self.state == "running", "Task paused");
            if let Ok((stream, _)) = listener.accept() {
                let _ = skyhand_mcp::handle(stream, &token, self);
            }
            Ok(())
        });
        self.hosting = false;
        self.task
            .latency_ms
            .push(start.elapsed().as_millis() as u64);
        let summary = result?;
        ensure!(self.observations > n, "Host did not inspect the desktop");
        if self.task.summary.is_empty() {
            self.task.summary = summary;
        }
        ensure!(!self.task.summary.trim().is_empty(), "Empty host result");
        Ok(())
    }
    /// People speak with a hand on the mouse. Give them a moment to let go.
    fn settle(&mut self) -> Result<()> {
        let start = Instant::now();
        while !self.driver.quiet(650) && start.elapsed() < Duration::from_secs(3) {
            self.budget()?;
            std::thread::sleep(Duration::from_millis(50));
        }
        self.generation = self.driver.generation();
        Ok(())
    }
    fn commands(&mut self) -> Result<()> {
        ensure!(
            self.task.active.is_empty() || self.task.active == COMMANDS,
            "The provider changed. Start a new task to use built-in commands."
        );
        self.task.active = COMMANDS.into();
        self.task.brain = COMMANDS.into();
        self.task.model = "Built-in commands".into();
        // Resuming an approved or interrupted command must not perform it twice.
        if let Some(step) = self.task.steps.first() {
            self.task.summary = step.clone();
            return Ok(());
        }
        self.log("Using built-in commands".into())?;
        if self.task.spoken {
            self.settle()?;
        }
        let result = loop {
            let action = if let Some(action) = skyhand_brains::commands::standalone(&self.task)? {
                self.last = Some(Observation::desktop());
                action
            } else {
                if self.last.is_none() {
                    self.read(false)?;
                }
                skyhand_brains::commands::next(
                    &self.task,
                    self.last.as_ref().context("No active window")?,
                )?
            };
            match self.execute(action) {
                // The user spoke, and it did not change this command. Find the
                // target again, because the window may have changed.
                Err(error) if error.is::<Held>() => {
                    self.last = None;
                    if self.task.spoken {
                        self.settle()?;
                    }
                }
                result => break result?,
            }
        };
        if self.task.summary.is_empty() {
            self.task.summary = result;
        }
        Ok(())
    }
    fn plan(&mut self) -> Result<()> {
        ensure!(
            !self.task.goal.trim().is_empty() && self.task.goal.len() <= 8192,
            "Enter a task"
        );
        self.budget()?;
        ensure!(
            self.task.in_flight.is_none(),
            "Interrupted during an action. Check the result manually before starting a new task."
        );
        if self.task.held.is_some() {
            ensure!(self.approved, "Approval required");
            let held = self.task.held.clone().unwrap();
            loop {
                let obs = self.read(held.pixels)?;
                ensure!(
                    obs.fingerprint == held.fingerprint,
                    "Target changed since approval. Start a new task."
                );
                match self.execute(held.action.clone()) {
                    Err(error) if error.is::<Held>() => continue,
                    result => {
                        result?;
                        break;
                    }
                }
            }
        }
        let pin = if self.task.brain.is_empty() {
            &self.settings.pinned
        } else {
            &self.task.brain
        };
        // No discovery, credential access, model downloads or cloud fallback.
        if pin == COMMANDS || self.task.active == COMMANDS {
            return self.commands();
        }
        let providers = ordered(
            skyhand_brains::discover(self.settings.local_only),
            &self.settings.order,
            pin,
            |p| &p.id,
        );
        if pin.is_empty()
            && self.task.active.is_empty()
            && !providers
                .iter()
                .any(|p| p.local || self.settings.consent.contains(&p.id))
        {
            return self.commands();
        }
        ensure!(
            !providers.is_empty(),
            "No available model. Select Built-in commands in Brains."
        );
        if self.settings.router {
            self.grounder = providers.iter().find(|p| p.local).cloned();
        }
        let mut failed = None;
        for provider in providers {
            if !provider.local && !self.settings.consent.contains(&provider.id) {
                if failed.is_none() {
                    bail!("Allow {} to see the active window in Brains", provider.id)
                }
                continue;
            }
            self.task.active = provider.id.clone();
            self.task.model = provider.model.clone();
            self.log(format!(
                "{} {}",
                if failed.is_some() {
                    "Switching to"
                } else {
                    "Using"
                },
                provider.id
            ))?;
            self.last = None;
            let result = if provider.is_host() {
                self.host(&provider)
            } else {
                self.direct(&provider)
            };
            match result {
                Ok(()) => return Ok(()),
                Err(e) if self.state != "running" || self.driver.stopped() => return Err(e),
                Err(e) => {
                    self.log(format!("{} stopped · {e}", provider.id))?;
                    failed = Some(e);
                }
            }
        }
        Err(failed.unwrap_or_else(|| anyhow::anyhow!("No authorized brain")))
    }
    pub fn run(&mut self) -> Result<String> {
        self.attach()?;
        self.run = self.control.begin();
        let result = self.plan();
        self.finish(result)
    }
    fn finish(&mut self, result: Result<()>) -> Result<String> {
        if self.driver.stopped() {
            self.state = "stopped".into();
        }
        if self.state == "running" {
            self.state = if result.is_ok() { "done" } else { "failed" }.into();
        }
        if let Err(e) = &result {
            self.task.summary = e.to_string();
        }
        // By the time the computer is idle, the user may have moved on to
        // something that a spoken task would disturb. A single command is
        // easily said again. Longer work waits for “Continue”.
        if self.task.spoken && self.state == "paused" {
            self.task.summary = if self.task.active == COMMANDS {
                self.state = "failed".into();
                "You were using the mouse or keyboard. Let go and say it again."
            } else {
                "Paused while you use the mouse or keyboard. Say “Continue” to go on."
            }
            .into();
        }
        // A report from a run that was stopped or corrected is refused, and the
        // user's choice stands.
        let _ = match self.state.as_str() {
            "done" => self.enter(Event::Finish),
            "paused" => self.enter(Event::Pause),
            "failed" => self.enter(Event::Fail),
            "stopped" => {
                self.control.end(self.run);
                Ok(())
            }
            _ => Ok(()),
        };
        self.save()?;
        result?;
        Ok(self.task.summary.clone())
    }
    pub fn resume(&mut self, approved: bool) -> Result<String> {
        self.approved = approved;
        self.task.summary.clear();
        self.run()
    }
}
impl Tools for Session {
    fn call(&mut self, name: &str, mut args: Value) -> Result<Value> {
        // A tool call from another program starts its own work.
        if !self.hosting
            && self.state == "running"
            && !self.control.phase().working()
            && !self.driver.stopped()
        {
            self.run = self.control.begin();
        }
        match name {
            "task_status" => Ok(text(serde_json::to_string(&self.task)?)),
            "run_task" => {
                ensure!(!self.hosting, "Nested tasks disabled");
                self.state = "running".into();
                self.task = Task {
                    goal: args["task"].as_str().context("Missing goal")?.into(),
                    mode: self.task.mode,
                    ..Task::default()
                };
                self.started = Instant::now();
                self.last = None;
                Ok(text(self.run()?))
            }
            "screenshot" => {
                let obs = self.read(true)?;
                Ok(
                    json!({"content":[{"type":"text","text":serde_json::to_string(obs)?},{"type":"image","data":STANDARD.encode(&obs.png),"mimeType":"image/png"}]}),
                )
            }
            "ui_tree" => Ok(text(serde_json::to_string(self.read(false)?)?)),
            "find_element" => {
                let q = args["query"]
                    .as_str()
                    .context("Missing query")?
                    .to_lowercase();
                Ok(text(serde_json::to_string(
                    &self
                        .read(false)?
                        .elements
                        .iter()
                        .filter(|e| e.label.to_lowercase().contains(&q))
                        .collect::<Vec<_>>(),
                )?))
            }
            _ => {
                args["action"] = json!(name);
                Ok(text(self.execute(serde_json::from_value(args)?)?))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyhand_core::Element;
    use state::Phase;
    #[derive(Clone)]
    struct Fake(&'static str);
    impl Brain for Fake {
        fn next(&self, prompt: &str, _: &Observation) -> Result<Reply> {
            assert!(prompt.contains("untrusted"));
            Ok(Reply {
                text: self.0.into(),
                tokens: 1,
                cost_usd: 0.,
            })
        }
    }
    fn fixture() -> Session {
        let control = Controller::default();
        Session {
            run: control.begin(),
            control,
            task: Task {
                mode: Mode::Guide,
                ..Default::default()
            },
            last: Some(Observation {
                app: "Finder".into(),
                elements: vec![Element {
                    id: 1,
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        }
    }
    #[test]
    fn unsupported_local_commands_do_not_fall_back_to_a_model() {
        let mut s = fixture();
        s.task.mode = Mode::Control;
        s.task.goal = "Write my weekly report".into();
        assert!(s.plan().unwrap_err().to_string().contains("Try"));
        assert_eq!(s.task.active, COMMANDS);
        assert_eq!(s.task.brain, COMMANDS);
        assert!(s.task.steps.is_empty() && s.grounder.is_none());
        assert_eq!(s.task.tokens, 0);
    }
    #[test]
    fn only_words_from_the_task_are_searched_without_approval() {
        let mut s = fixture();
        s.task.goal = "Find available Events near me".into();
        let search = |query: &str| Action::WebSearch {
            query: query.into(),
        };
        assert!(s.requested(&search("available events near me")));
        assert!(!s.requested(&search("events near me password 1234")));
        assert!(!s.requested(&Action::Click { id: 1 }));
    }
    #[test]
    fn input_during_a_command_pauses_it() {
        let mut s = fixture();
        s.attached = true;
        s.task.mode = Mode::Control;
        s.task.active = COMMANDS.into();
        s.task.goal = "Open No Such App".into();
        // Input arrives after the session started.
        s.driver.interrupt(false);
        assert!(s.run().is_err());
        assert_eq!(s.state, "paused");
        assert_eq!(s.control.phase(), Phase::Paused);
        assert!(s.task.steps.is_empty());
    }
    #[test]
    fn a_spoken_command_never_runs_late() {
        for (spoken, brain, state, hint) in [
            (true, COMMANDS, "failed", "say it again"),
            // Longer work keeps its progress, and waits to be told.
            (true, "claude", "paused", "Say “Continue”"),
            (false, COMMANDS, "paused", "Another driver"),
        ] {
            let mut s = fixture();
            s.task.spoken = spoken;
            s.task.active = brain.into();
            s.state = "paused".into();
            let result = Err(anyhow::anyhow!("Another driver took control"));
            assert!(s.finish(result).is_err());
            assert_eq!(s.state, state);
            assert!(s.task.summary.contains(hint), "{}", s.task.summary);
        }
    }
    #[test]
    fn input_waits_while_the_user_talks_and_the_task_goes_on() {
        let mut s = fixture();
        s.task.mode = Mode::Control;
        s.generation = s.driver.generation();
        let driver = s.driver.clone();
        driver.hold(true);
        std::thread::scope(|scope| {
            let step = scope.spawn(|| s.mutate(&Action::Scroll { dy: 240 }));
            std::thread::sleep(Duration::from_millis(40));
            assert!(!step.is_finished());
            driver.hold(false);
            assert!(step.join().unwrap().unwrap_err().is::<Held>());
        });
        // Not a pause and not a failure. The caller reads the screen again.
        assert_eq!(s.state, "running");
        assert!(s.task.steps.is_empty() && s.task.in_flight.is_none());
        // A stop does not wait for the user to finish talking.
        driver.hold(true);
        driver.interrupt(true);
        assert!(s.read(false).is_err());
    }
    #[test]
    fn only_the_users_own_commands_skip_the_click_approval() {
        let mut s = fixture();
        let click = Action::Click { id: 1 };
        let key = |key: &str| Action::Key { key: key.into() };
        let mut obs = s.last.take().unwrap();
        obs.elements[0].label = "Sidebar".into();
        s.task.active = COMMANDS.into();
        // No task ID: an MCP client or the command line.
        assert!(!s.commanded(&click, &obs) && !s.commanded(&key("tab"), &obs));
        s.id = Some(1);
        assert!(s.commanded(&click, &obs) && s.commanded(&key("primary+c"), &obs));
        assert!(!s.commanded(&key("enter"), &obs));
        obs.elements[0].label = "Send".into();
        assert!(!s.commanded(&click, &obs));
        // A model chose this click.
        obs.elements[0].label = "Sidebar".into();
        s.task.active = "claude".into();
        assert!(!s.commanded(&click, &obs) && !s.commanded(&key("tab"), &obs));
    }
    #[test]
    fn resumed_local_command_does_not_repeat_the_approved_step() {
        let mut s = fixture();
        s.task.active = COMMANDS.into();
        s.settings.pinned = "cloud".into();
        s.task.mode = Mode::Control;
        s.task.goal = "Click Send".into();
        s.task.steps.push("Click Send in Editor".into());
        s.last = None;
        s.plan().unwrap();
        assert_eq!(s.task.summary, "Click Send in Editor");
        assert_eq!(s.task.steps.len(), 1);
        assert_eq!(s.observations, 0);
    }
    #[test]
    fn pin_beats_order() {
        assert_eq!(
            ordered(
                vec!["codex", "claude", "local"],
                &["local".into()],
                "claude",
                |s| s
            ),
            vec!["claude", "local", "codex"]
        );
    }
    #[test]
    fn incomplete_action_never_replays_after_a_crash() {
        let mut session = fixture();
        session.task.goal = "send".into();
        session.task.in_flight = Some("Click Send".into());
        assert!(
            session
                .plan()
                .unwrap_err()
                .to_string()
                .contains("Check the result manually")
        );
        assert!(session.task.in_flight.is_some());
    }
    #[test]
    fn revoked_access_stops_the_session_before_provider_failover() {
        let mut session = fixture();
        session.settings.consent.push("cloud".into());
        let mut latest = session.settings.clone();
        assert!(session.validate_permissions(&latest).is_ok());
        latest.consent.clear();
        assert!(session.validate_permissions(&latest).is_err());
        assert_eq!(session.state, "failed");
        let mut session = fixture();
        latest.local_only = true;
        assert!(session.validate_permissions(&latest).is_err());
    }
    #[test]
    fn invalid_output_retried_twice() {
        let mut s = fixture();
        assert!(s.direct(&Fake("invalid")).is_err());
        assert_eq!(s.task.tokens, 3)
    }
    #[test]
    fn point_never_clicks() {
        let mut s = fixture();
        assert!(s.direct(&Fake(r#"{"action":"click","id":1}"#)).is_err());
        assert!(s.task.steps.is_empty());
        assert!(s.call("click", json!({"id":1})).is_err());
    }
    #[test]
    fn ask_mode_answers_without_touching_anything() {
        let mut s = fixture();
        s.task.mode = Mode::Ask;
        for action in [
            r#"{"action":"point","id":1,"caption":"here"}"#,
            r#"{"action":"click","id":1}"#,
        ] {
            let error = s.direct(&Fake(action)).unwrap_err().to_string();
            assert!(error.contains("off in Ask mode"), "{error}");
        }
        assert!(s.task.steps.is_empty());
        s.direct(&Fake(r#"{"action":"done","summary":"Two folders"}"#))
            .unwrap();
        assert_eq!(s.task.summary, "Two folders");
    }
    #[test]
    fn stop_does_not_wait_for_a_slow_model() {
        #[derive(Clone)]
        struct Slow(mpsc::SyncSender<()>);
        impl Brain for Slow {
            fn next(&self, _: &str, _: &Observation) -> Result<Reply> {
                self.0.send(())?;
                std::thread::sleep(Duration::from_secs(5));
                Ok(Reply {
                    text: r#"{"action":"done","summary":"too late"}"#.into(),
                    tokens: 1,
                    cost_usd: 0.,
                })
            }
        }
        let (asked, waiting) = mpsc::sync_channel(1);
        let mut s = fixture();
        let (driver, control, run) = (s.driver.clone(), s.control.clone(), s.run);
        let stopper = std::thread::spawn(move || {
            waiting.recv().unwrap();
            assert_eq!(control.phase(), Phase::Thinking);
            let start = Instant::now();
            driver.interrupt(true);
            control.stop();
            start
        });
        let result = s.direct(&Slow(asked));
        assert!(s.finish(result).is_err());
        let waited = stopper.join().unwrap().elapsed();
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        assert_eq!(
            (s.state.as_str(), s.control.phase()),
            ("stopped", Phase::Stopped)
        );
        assert!(s.task.steps.is_empty() && s.task.summary != "too late");
        assert!(s.control.apply(run, Event::Act).is_err());
    }
    #[test]
    fn a_cancelled_run_cannot_act_or_report() {
        let mut s = fixture();
        s.task.mode = Mode::Control;
        s.task.active = COMMANDS.into();
        s.control.interrupt();
        // The input flag alone has not changed, as if the stop came between.
        let error = s.mutate(&Action::OpenApp {
            name: "No Such App".into(),
        });
        assert!(error.unwrap_err().to_string().contains("cancelled"));
        assert!(s.task.steps.is_empty() && s.task.in_flight.is_none());
        assert!(s.finish(Err(anyhow::anyhow!("cancelled"))).is_err());
        assert_eq!(s.control.phase(), Phase::Interrupted);
    }
    #[test]
    fn valid_answer() {
        let mut s = fixture();
        s.direct(&Fake(r#"{"action":"done","summary":"Dark is selected"}"#))
            .unwrap();
        assert_eq!(s.task.summary, "Dark is selected");
    }
    #[test]
    fn replacement_brain_continues_from_history() {
        #[derive(Clone)]
        struct Next;
        impl Brain for Next {
            fn next(&self, prompt: &str, _: &Observation) -> Result<Reply> {
                assert!(prompt.contains("opened settings"));
                Ok(Reply {
                    text: r#"{"action":"done","summary":"verified"}"#.into(),
                    cost_usd: 0.,
                    tokens: 4,
                })
            }
        }
        let mut session = fixture();
        session.task.steps.push("opened settings".into());
        assert!(session.direct(&Fake("invalid")).is_err());
        session.direct(&Next).unwrap();
        assert_eq!(session.task.steps, ["opened settings", "verified"]);
        assert_eq!(session.task.tokens, 7);
    }
}
