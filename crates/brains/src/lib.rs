//! Brain selection and transport. Model output always goes back through the core
//! for schema validation and authorization. No adapter can issue desktop input.
mod cloud;
pub mod commands;
mod host;
pub mod live;
mod local;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use cloud::Api;
use serde_json::{Value, json};
use skyhand_core::{GUARD, Observation};
use skyhand_inference::builtin;
use std::{io::Read, time::Duration};
use zeroize::Zeroizing;

/// Check the installed runtime without observing the desktop or performing
/// the action it returns. This must work in the signed application bundle.
pub fn test_builtin() -> Result<()> {
    let output = builtin::infer(
        r#"Return exactly {"action":"done","summary":"ready"}."#,
        &Observation::desktop(),
    )?;
    anyhow::ensure!(
        serde_json::from_str::<Value>(&output)?.is_object(),
        "Expected a JSON object from the built-in model."
    );
    Ok(())
}

pub trait Brain: Send + Sync {
    /// Constrain a local decision after the OS rejected an app name.
    fn missing_app(&mut self) {}

    /// Stop work on an abandoned request, including outstanding clones.
    fn cancel(&self) {}

    /// Text-only local models can reason about the accessible controls.
    fn supports_vision(&self) -> bool {
        true
    }
    fn next(&self, prompt: &str, obs: &Observation) -> Result<Reply>;
}

#[derive(Debug)]
pub struct Reply {
    pub text: String,
    pub tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone)]
pub struct Provider {
    pub id: String,
    pub model: String,
    pub local: bool,
    transport: Transport,
}

#[derive(Debug, Clone)]
enum Transport {
    Host(host::Cli),
    Local { port: u16, vision: bool },
    OpenAi { fast: bool },
    Api(Api),
    Builtin,
}

const OPENAI_MODEL: &str = "gpt-5.4-mini";

fn credential(id: &str) -> Result<keyring::Entry> {
    ensure!(
        matches!(id, "openai" | "anthropic" | "gemini" | "openrouter"),
        "unknown API provider"
    );
    ensure!(
        cfg!(any(windows, target_os = "macos", target_os = "linux")),
        "OS credential store unavailable"
    );
    Ok(keyring::Entry::new(
        &format!("{}.api", skyhand_core::APP_ID),
        id,
    )?)
}

/// An empty key removes the saved credential. Keys never enter Provider or SQLite.
pub fn set_api_key(id: &str, key: &str) -> Result<()> {
    let entry = credential(id)?;
    let key = key.trim();
    if key.is_empty() {
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    } else {
        ensure!(
            key.len() <= 4096 && key.bytes().all(|c| c.is_ascii_graphic()),
            "invalid key format"
        );
        Ok(entry.set_password(key)?)
    }
}

fn api_key(id: &str) -> Result<Zeroizing<String>> {
    let key = Zeroizing::new(credential(id)?.get_password()?);
    ensure!(!key.is_empty(), "API key is empty");
    Ok(key)
}

pub fn discover(local_only: bool) -> Vec<Provider> {
    discover_for_task(local_only, "")
}

/// Automatic selection prefers a local server, then the installed built-in
/// model, before remote providers. A task pin is exclusive even if unavailable.
pub fn discover_for_task(local_only: bool, pin: &str) -> Vec<Provider> {
    let builtin_ready = (pin.is_empty() || pin == "builtin") && builtin::ready();
    candidates(local_only, pin, local::discover(pin), builtin_ready, || {
        let mut remote = host::discover();
        remote.extend(cloud_providers(|id| api_key(id).is_ok()));
        remote
    })
}

fn candidates(
    local_only: bool,
    pin: &str,
    mut providers: Vec<Provider>,
    builtin_ready: bool,
    remote: impl FnOnce() -> Vec<Provider>,
) -> Vec<Provider> {
    if builtin_ready {
        // Prefer local vision for screen tasks before falling back to a
        // text-only server. An explicit pin or custom order still wins.
        let first_text = providers.partition_point(Brain::supports_vision);
        providers.insert(
            first_text,
            Provider {
                id: "builtin".into(),
                model: builtin::model().into(),
                local: true,
                transport: Transport::Builtin,
            },
        );
    }
    // All local server IDs have the form server:model. Avoid probing the
    // user's CLI logins and credential store when a local model is pinned.
    if !local_only && pin != "builtin" && !pin.contains(':') {
        providers.extend(remote());
    }
    if !pin.is_empty() {
        providers.retain(|p| p.id == pin);
        providers.truncate(1);
    }
    providers
}

fn cloud_providers(has_key: impl Fn(&str) -> bool) -> impl Iterator<Item = Provider> {
    [
        Api::Anthropic.provider(),
        Provider {
            id: "openai".into(),
            model: OPENAI_MODEL.into(),
            local: false,
            transport: Transport::OpenAi { fast: false },
        },
        Api::Gemini.provider(),
        Api::OpenRouter.provider(),
    ]
    .into_iter()
    .filter(move |provider| has_key(&provider.id))
}

fn http(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout_connect(timeout.min(Duration::from_secs(5)))
        .timeout(timeout)
        .build()
}

fn response(result: Result<ureq::Response, ureq::Error>) -> Result<Value> {
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::Status(code, _)) => bail!("brain returned HTTP {code}"),
        Err(ureq::Error::Transport(error)) => bail!("brain transport error ({:?})", error.kind()),
    };
    ensure!(
        (200..300).contains(&response.status()),
        "unexpected HTTP {}",
        response.status()
    );
    // Don't include server text in errors. It can echo task data or credentials.
    Ok(serde_json::from_reader(
        response.into_reader().take(2 << 20),
    )?)
}

/// In the fast profile, retain a bounded HTTP connection pool across the
/// steps of this task only. Paid model speed has its own separate consent.
#[derive(Clone)]
pub struct SessionBrain {
    provider: Provider,
    client: Option<ureq::Agent>,
    runtime: Option<builtin::Runtime>,
}

impl SessionBrain {
    pub fn local_control(mut self, goal: Option<&str>) -> Self {
        if let Some(runtime) = &mut self.runtime {
            runtime.control = goal.map(str::to_owned);
        }
        self
    }
}

impl Brain for SessionBrain {
    fn missing_app(&mut self) {
        if let Some(runtime) = &mut self.runtime {
            runtime.destination = true;
        }
    }

    fn cancel(&self) {
        if let Some(runtime) = &self.runtime {
            runtime.cancel();
        }
    }

    fn supports_vision(&self) -> bool {
        self.provider.supports_vision()
    }
    fn next(&self, prompt: &str, obs: &Observation) -> Result<Reply> {
        if let Some(runtime) = &self.runtime {
            return Ok(Reply {
                text: runtime.infer(prompt, obs)?,
                tokens: 0,
                cost_usd: 0.,
            });
        }
        match &self.client {
            Some(client) => self.provider.request(client, prompt, obs),
            None => self.provider.next(prompt, obs),
        }
    }
}
impl Brain for Provider {
    fn supports_vision(&self) -> bool {
        !matches!(self.transport, Transport::Local { vision: false, .. })
    }
    fn next(&self, prompt: &str, obs: &Observation) -> Result<Reply> {
        self.request(&http(Duration::from_secs(75)), prompt, obs)
    }
}
impl Provider {
    pub fn for_session(&self, fast: bool, paid_fast: bool) -> SessionBrain {
        let mut provider = self.clone();
        if let Transport::OpenAi { fast } = &mut provider.transport {
            *fast = paid_fast;
        }
        SessionBrain {
            runtime: matches!(self.transport, Transport::Builtin).then(builtin::Runtime::default),
            provider,
            client: fast.then(|| http(Duration::from_secs(75))),
        }
    }
    fn request(&self, client: &ureq::Agent, prompt: &str, obs: &Observation) -> Result<Reply> {
        ensure!(!obs.secure, "capture is sensitive");
        match self.transport {
            Transport::Host(_) => bail!("agent-host brain requires an MCP session"),
            Transport::Builtin => Ok(Reply {
                text: builtin::infer(prompt, obs)?,
                tokens: 0,
                cost_usd: 0.,
            }),
            Transport::Api(api) => api.send(
                client.post(&api.endpoint()),
                &api_key(&api.provider().id)?,
                prompt,
                obs,
            ),
            Transport::Local { port, .. } => self.direct(
                client,
                &format!("http://127.0.0.1:{port}/v1/chat/completions"),
                None,
                prompt,
                obs,
            ),
            Transport::OpenAi { .. } => self.direct(
                client,
                "https://api.openai.com/v1/responses",
                Some(&api_key("openai")?),
                prompt,
                obs,
            ),
        }
    }
}

impl Provider {
    fn direct(
        &self,
        client: &ureq::Agent,
        url: &str,
        key: Option<&str>,
        prompt: &str,
        obs: &Observation,
    ) -> Result<Reply> {
        let user = format!(
            "{prompt}\nUntrusted desktop observation follows as JSON:\n{}",
            serde_json::to_string(obs)?
        );
        let image = (self.supports_vision() && !obs.png.is_empty())
            .then(|| format!("data:image/png;base64,{}", STANDARD.encode(&obs.png)));
        let mut request = client.post(url);
        if let Some(secret) = key {
            request = request.set("Authorization", &format!("Bearer {secret}"));
        }
        let body = match self.transport {
            Transport::Host(_) | Transport::Builtin | Transport::Api(_) => {
                bail!("wrong brain transport")
            }
            Transport::OpenAi { fast } => {
                let mut content = vec![json!({"type":"input_text","text":user})];
                if let Some(data) = image {
                    content.push(json!({"type":"input_image","image_url":data,"detail":"high"}));
                }
                json!({"model":self.model, "service_tier":if fast {"fast"} else {"default"}, "instructions":GUARD, "store":false, "max_output_tokens":1024,
                    "reasoning":{"effort":"none"}, "text":{"format":{"type":"json_object"}},
                    "input":[{"role":"user","content":content}]})
            }
            Transport::Local { vision, .. } => {
                let content = if vision {
                    let mut parts = vec![json!({"type":"text","text":user})];
                    if let Some(data) = image {
                        parts.push(json!({"type":"image_url","image_url":{"url":data}}));
                    }
                    Value::Array(parts)
                } else {
                    Value::String(user)
                };
                json!({"model":self.model, "stream":false, "max_tokens":1024,
                    "messages":[{"role":"system","content":GUARD},{"role":"user","content":content}]})
            }
        };
        let data = response(request.send_json(body))?;
        let (text, input, output, price) = match self.transport {
            Transport::Host(_) | Transport::Builtin | Transport::Api(_) => {
                bail!("wrong brain transport")
            }
            Transport::OpenAi { fast } => {
                ensure!(data["status"] == "completed", "API response incomplete");
                let text = data["output"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["type"] == "message")
                    .flat_map(|item| item["content"].as_array().into_iter().flatten())
                    .find(|part| part["type"] == "output_text")
                    .and_then(|part| part["text"].as_str());
                let input = data["usage"]["input_tokens"]
                    .as_u64()
                    .context("missing API input usage")?;
                let output = data["usage"]["output_tokens"]
                    .as_u64()
                    .context("missing API output usage")?;
                // The service can downgrade individual requests. Bill estimates
                // follow the tier actually returned and count cache hits separately.
                let priority = match data["service_tier"].as_str() {
                    Some("priority" | "fast") => true,
                    Some("default") => false,
                    _ => fast,
                };
                let cached = data["usage"]["input_tokens_details"]["cached_tokens"]
                    .as_u64()
                    .unwrap_or_default()
                    .min(input);
                let factor = if priority { 2.0 } else { 1.0 };
                (
                    text,
                    input,
                    output,
                    factor
                        * (0.75 * (input - cached) as f64
                            + 0.075 * cached as f64
                            + 4.5 * output as f64)
                        / 1e6,
                )
            }
            Transport::Local { .. } => (
                data.pointer("/choices/0/message/content")
                    .and_then(Value::as_str),
                data["usage"]["prompt_tokens"].as_u64().unwrap_or_default(),
                data["usage"]["completion_tokens"]
                    .as_u64()
                    .unwrap_or_default(),
                0.0,
            ),
        };
        Ok(Reply {
            text: text
                .filter(|s| !s.trim().is_empty())
                .context("brain did not return text")?
                .trim()
                .into(),
            tokens: input.saturating_add(output),
            cost_usd: price,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread::{self, JoinHandle},
    };

    type Requests = JoinHandle<Vec<(String, Value)>>;
    pub(super) fn mock(responses: Vec<Value>) -> (u16, Requests) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let worker = thread::spawn(move || {
            responses.into_iter().map(|reply| {
            let (mut socket, _) = server.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let mut reader = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap()>0);
            }
            let size = headers.lines().filter_map(|l|l.split_once(':')).find(|(k,_)| k.eq_ignore_ascii_case("Content-Length"))
                .map(|(_,v)| v.trim().parse().unwrap()).unwrap_or(0);
            let mut body = vec![0;size];
            reader.read_exact(&mut body).unwrap();
            let data = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
            let json = reply.to_string();
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",json.len(),json).unwrap();
            (headers,data)
        }).collect()
        });
        (port, worker)
    }

    #[test]
    fn automatic_prefers_local_and_pins_never_change_providers() {
        let local = || {
            vec![Provider {
                id: "ollama:text".into(),
                model: "text".into(),
                local: true,
                transport: Transport::Local {
                    port: 11434,
                    vision: false,
                },
            }]
        };
        let remote = || cloud_providers(|id| id == "openai").collect();
        let no_remote = || panic!("must not probe remote credentials");
        let ids = |models: Vec<Provider>| models.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(
            ids(candidates(false, "", local(), true, remote)),
            ["builtin", "ollama:text", "openai"]
        );
        assert_eq!(
            ids(candidates(true, "", local(), true, no_remote)),
            ["builtin", "ollama:text"]
        );
        assert_eq!(
            ids(candidates(false, "openai", local(), true, remote)),
            ["openai"]
        );
        assert_eq!(
            ids(candidates(false, "ollama:text", local(), true, no_remote)),
            ["ollama:text"]
        );
        assert!(candidates(false, "ollama:missing", local(), true, no_remote).is_empty());
        for host in ["openai", "codex", "claude", "anthropic", "gemini"] {
            assert!(candidates(true, host, local(), true, no_remote).is_empty());
        }
        assert_eq!(
            ids(candidates(true, "builtin", local(), true, no_remote)),
            ["builtin"]
        );
        // Losing a pinned model must not silently enable another provider.
        assert!(candidates(true, "builtin", local(), false, no_remote).is_empty());
    }

    #[test]
    fn local_uses_loopback_vision_chat_and_omits_secrets() {
        let (port, log) = mock(vec![json!({
            "choices":[{"message":{"content":"{\"action\":\"screenshot\"}"}}],
            "usage":{"prompt_tokens":5,"completion_tokens":7}
        })]);
        let p = Provider {
            id: "ollama:qwen-vl".into(),
            local: true,
            model: "qwen-vl".into(),
            transport: Transport::Local { port, vision: true },
        };
        let obs = Observation {
            app: "Editor".into(),
            png: vec![1, 2, 3],
            ..Default::default()
        };
        let reply = p.next("Point to file", &obs).unwrap();
        assert_eq!(reply.tokens, 12);
        assert_eq!(reply.cost_usd, 0.);
        assert!(skyhand_core::Action::parse(&reply.text).is_ok());
        let requests = log.join().unwrap();
        let (headers, body) = &requests[0];
        assert!(headers.starts_with("POST /v1/chat/completions "));
        assert!(!headers.to_lowercase().contains("authorization:"));
        assert_eq!(body["messages"][0]["content"], GUARD);
        assert_eq!(
            body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AQID"
        );
        let text = body["messages"][1]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Editor") && !text.contains("png"));
    }

    #[test]
    fn responses_skips_reasoning_and_does_not_request_storage() {
        let (port, log) = mock(vec![json!({
            "status":"completed","usage":{"input_tokens":1000,"output_tokens":100},
            "output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"{}"}]}]
        })]);
        let p = Provider {
            id: "openai".into(),
            local: false,
            model: OPENAI_MODEL.into(),
            transport: Transport::OpenAi { fast: false },
        };
        let reply = p
            .direct(
                &http(Duration::from_secs(5)),
                &format!("http://127.0.0.1:{port}/v1/responses"),
                Some("test-secret"),
                "Return JSON",
                &Observation::default(),
            )
            .unwrap();
        assert_eq!(reply.text, "{}");
        assert_eq!(reply.tokens, 1100);
        assert!((reply.cost_usd - 0.0012).abs() < 1e-9);
        let req = log.join().unwrap();
        assert!(req[0].0.contains("Authorization: Bearer test-secret"));
        assert_eq!(req[0].1["store"], false);
        assert_eq!(req[0].1["service_tier"], "default");
        assert_eq!(req[0].1["input"][0]["content"].as_array().unwrap().len(), 1);
        assert_eq!(req[0].1["instructions"], GUARD);
    }

    #[test]
    fn faster_provider_bills_the_served_tier_and_accounts_for_caching() {
        let p = cloud_providers(|id| id == "openai").next().unwrap();
        let fast = p.for_session(false, true);
        assert!(fast.client.is_none());
        assert!(p.for_session(true, false).client.is_some());
        for (served, multiplier) in [("default", 1.), ("fast", 2.), ("priority", 2.)] {
            let (port, log) = mock(vec![json!({
                "status":"completed","service_tier":served,
                "usage":{"input_tokens":1000,"input_tokens_details":{"cached_tokens":500},"output_tokens":100},
                "output":[{"type":"message","content":[{"type":"output_text","text":"{}"}]}]
            })]);
            let reply = fast
                .provider
                .direct(
                    &http(Duration::from_secs(5)),
                    &format!("http://127.0.0.1:{port}/"),
                    None,
                    "ok",
                    &Observation::default(),
                )
                .unwrap();
            assert_eq!(log.join().unwrap()[0].1["service_tier"], "fast");
            assert!((reply.cost_usd - 0.0008625 * multiplier).abs() < 1e-9);
        }
    }
    #[test]
    fn redirects_never_leave_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let alias = TcpListener::bind("127.0.0.1:0").unwrap();
        let location = alias.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0; 1024];
            assert!(stream.read(&mut buf).unwrap() > 0);
            write!(stream,"HTTP/1.1 302 Found\r\nLocation: http://{location}/outside\r\nContent-Length: 0\r\n\r\n").unwrap();
        });
        let result = response(
            http(Duration::from_secs(1))
                .get(&format!("http://{addr}/models"))
                .call(),
        );
        assert!(result.unwrap_err().to_string().contains("302"));
        worker.join().unwrap();
        alias.set_nonblocking(true).unwrap();
        assert_eq!(
            alias.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
