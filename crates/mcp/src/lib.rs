//! Both model-driven and external tool calls enter the same session.
pub mod protocol;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use protocol::{Tools, text};
use serde_json::{Value, json};
use skyhand_brains::Brain;
use skyhand_core::{Action, Mode, Observation, Policy, Task};
use std::time::{Duration, Instant};

pub struct Session {
    pub task: Task,
    pub policy: Policy,
    pub local_only: bool,
    pub consent: Vec<String>,
    pub speed: f32,
    last: Option<Observation>,
    started: Instant,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            task: Task::default(),
            policy: Policy::default(),
            local_only: false,
            consent: vec![],
            speed: 1.,
            last: None,
            started: Instant::now(),
        }
    }
}
impl Session {
    fn read(&mut self, pixels: bool) -> Result<&Observation> {
        let mut obs = skyhand_perception::observe(pixels, &self.policy)?;
        ensure!(
            !obs.secure && self.policy.allows(&obs.app, &obs.title),
            "Protected window or field"
        );
        obs.sanitize();
        Ok(self.last.insert(obs))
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
    fn execute(&mut self, action: Action) -> Result<String> {
        action.validate()?;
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
                let target = self
                    .last
                    .as_ref()
                    .context("Read ui_tree first")?
                    .element(*id)?;
                let (x, y) = target.center();
                skyhand_overlay::show(x, y, caption, self.speed)?;
                if self.task.mode == Mode::Point {
                    self.task.summary = caption.clone();
                }
                format!("Highlighted {id}")
            }
            Action::Done { summary } => {
                self.task.summary = summary.clone();
                summary.clone()
            }
            _ => bail!("Input disabled in POINT mode"),
        };
        self.task.steps.push(outcome.clone());
        Ok(outcome)
    }
    fn direct(&mut self, provider: &dyn Brain) -> Result<()> {
        while self.task.summary.is_empty() {
            ensure!(
                self.started.elapsed().as_secs() < 900
                    && self.task.steps.len() < 60
                    && self.task.cost < 1.0,
                "Task budget reached"
            );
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
                let start = Instant::now();
                let reply = provider.next(&prompt, self.last.as_ref().context("No screen")?)?;
                self.task
                    .latency_ms
                    .push(start.elapsed().as_millis() as u64);
                self.task.tokens += reply.tokens;
                self.task.cost += reply.cost_usd;
                ensure!(self.task.cost <= 1., "API budget exceeded");
                match Action::parse(&reply.text) {
                    Ok(a) => break a,
                    Err(e) if retries >= 2 => return Err(e),
                    Err(_) => {
                        retries += 1;
                        prompt.push_str("\nInvalid output. Use one valid action object only.")
                    }
                }
            };
            self.execute(action)?;
        }
        Ok(())
    }
    pub fn run(&mut self) -> Result<String> {
        ensure!(
            !self.task.goal.trim().is_empty() && self.task.goal.len() <= 8192,
            "Enter a task"
        );
        let provider = skyhand_brains::discover(self.local_only)
            .into_iter()
            .find(|p| self.task.brain.is_empty() || self.task.brain == p.id)
            .context("No matching brain available")?;
        ensure!(
            provider.local || self.consent.contains(&provider.id),
            "Allow {} to see the active window first",
            provider.id
        );
        self.task.active = provider.id.clone();
        self.task.model = provider.model.clone();
        self.direct(&provider)?;
        Ok(self.task.summary.clone())
    }
}
impl Tools for Session {
    fn call(&mut self, name: &str, mut args: Value) -> Result<Value> {
        match name {
            "task_status" => Ok(text(serde_json::to_string(&self.task)?)),
            "run_task" => {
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
    use skyhand_brains::Reply;
    use skyhand_core::Element;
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
        Session {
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
    fn valid_answer() {
        let mut s = fixture();
        s.direct(&Fake(r#"{"action":"done","summary":"Dark is selected"}"#))
            .unwrap();
        assert_eq!(s.task.summary, "Dark is selected");
    }
}
