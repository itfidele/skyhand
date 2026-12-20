//! MCP servers that the user set up for other assistants, or adds in Skyhand,
//! and a client for them. The caller decides which calls need approval.
use crate::{cut, expand};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use skyhand_core::{PRODUCT, VERSION, store};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

/// Starting a server can download it first.
const START: Duration = Duration::from_secs(60);
const CALL: Duration = Duration::from_secs(90);
/// The longest message to accept from a server.
const MESSAGE: u64 = 8 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// What a model calls it.
    pub name: String,
    /// Whose setup this is from.
    pub source: &'static str,
    launch: Launch,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Launch {
    Program {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Web {
        url: String,
        headers: BTreeMap<String, String>,
    },
}
impl Server {
    pub fn id(&self) -> String {
        format!("{}/{}", self.source, self.name)
    }
    pub fn own(&self) -> bool {
        self.source == PRODUCT
    }
    /// What it is, without arguments. Those can hold passwords.
    pub fn summary(&self) -> String {
        match &self.launch {
            Launch::Program { command, .. } => {
                let name = Path::new(command).file_name().unwrap_or(command.as_ref());
                format!("Runs {} on this computer", name.to_string_lossy())
            }
            Launch::Web { url, .. } => format!("Connects to {}", site(url)),
        }
    }
}
fn site(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit('@').next().unwrap_or(host)
}

fn own() -> Result<PathBuf> {
    Ok(store::home_path()?.join("mcp.json"))
}
/// Every server that is set up on this computer. The first of several with one
/// name counts.
pub fn find() -> Vec<Server> {
    let json = |path: PathBuf| serde_json::from_slice(&fs::read(path).ok()?).ok();
    let mut setups: Vec<(&'static str, Option<Value>)> = vec![(PRODUCT, own().ok().and_then(json))];
    if let Some(user) = dirs::home_dir() {
        let codex = env::var_os("CODEX_HOME").map_or(user.join(".codex"), PathBuf::from);
        let codex = fs::read_to_string(codex.join("config.toml")).unwrap_or_default();
        setups.push(("Claude", json(user.join(".claude.json"))));
        setups.push(("Codex", toml::from_str(&codex).ok()));
        setups.push(("Cursor", json(user.join(".cursor/mcp.json"))));
    }
    if let Some(dir) = dirs::config_dir() {
        let path = dir.join("Claude/claude_desktop_config.json");
        setups.push(("Claude Desktop", json(path)));
    }
    let mut names = HashSet::new();
    setups
        .into_iter()
        .filter_map(|(source, setup)| Some(parse(source, &setup?)))
        .flatten()
        .filter(|s| names.insert(s.name.to_lowercase()))
        .collect()
}
/// The servers in a setup file. Assistants use much the same format.
pub fn parse(source: &'static str, setup: &Value) -> Vec<Server> {
    let servers = setup.get("mcpServers").or_else(|| setup.get("mcp_servers"));
    let texts = |v: &Value| -> BTreeMap<String, String> {
        v.as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.clone(), variables(v.as_str()?))))
            .collect()
    };
    servers
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, s)| s["enabled"] != false && s["disabled"] != true && s["type"] != "sse")
        .filter_map(|(name, s)| {
            let launch = if let Some(url) = s["url"].as_str() {
                let mut headers = texts(&s["headers"]);
                headers.extend(texts(&s["http_headers"]));
                if let Some(token) = s["bearer_token_env_var"].as_str() {
                    headers.insert(
                        "Authorization".into(),
                        format!("Bearer {}", env::var(token).unwrap_or_default()),
                    );
                }
                Launch::Web {
                    url: variables(url),
                    headers,
                }
            } else {
                Launch::Program {
                    command: variables(s["command"].as_str()?),
                    args: s["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| Some(variables(a.as_str()?)))
                        .collect(),
                    env: texts(&s["env"]),
                }
            };
            // Skyhand must not control itself.
            let skyhand = matches!(&launch, Launch::Program { command, .. }
                if command.to_lowercase().contains("skyhand"));
            (!skyhand).then(|| Server {
                name: name.clone(),
                source,
                launch,
            })
        })
        .collect()
}
/// Fill in `${NAME}` and `${NAME:-default}` from the environment.
fn variables(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let Some((name, after)) = after.split_once('}') else {
            break;
        };
        let (name, default) = name.split_once(":-").unwrap_or((name, ""));
        out.push_str(before);
        out.push_str(&env::var(name).unwrap_or(default.into()));
        rest = after;
    }
    out + rest
}

/// Save a server from its web address, or from the command that starts it.
pub fn add(text: &str) -> Result<Server> {
    let words = words(text)?;
    let first = words
        .first()
        .context("Enter a web address, or the command that starts the server")?;
    let (name, entry) = if first.contains("://") {
        ensure!(words.len() == 1, "Enter only the web address");
        ensure!(secure(first), "The address has to start with https://");
        (
            site(first).to_owned(),
            json!({"type": "http", "url": first}),
        )
    } else {
        // In `npx -y @scope/server-files ~/Documents`, the name is the package.
        let runner = ["npx", "uvx", "bunx", "pnpx", "node", "python", "python3"];
        let named = words[1..]
            .iter()
            .find(|w| !w.starts_with('-'))
            .filter(|_| runner.contains(&first.as_str()))
            .unwrap_or(first);
        let name = named.rsplit(['/', '\\']).next().unwrap_or(named);
        let name = name.split('@').next().unwrap_or(name);
        let args: Vec<_> = words[1..]
            .iter()
            .map(|w| expand(w).display().to_string())
            .collect();
        (name.to_owned(), json!({"command": first, "args": args}))
    };
    ensure!(!name.is_empty(), "Skyhand cannot tell the server's name");
    change(|servers| {
        ensure!(!servers.contains_key(&name), "“{name}” is already there");
        servers.insert(name.clone(), entry.clone());
        Ok(())
    })?;
    parse(PRODUCT, &json!({"mcpServers": {&name: entry}}))
        .pop()
        .context("Skyhand cannot use this server")
}
/// Forget a server that was added in Skyhand.
pub fn remove(id: &str) -> Result<()> {
    let name = id.strip_prefix(PRODUCT).and_then(|s| s.strip_prefix('/'));
    let name = name.context("Skyhand did not add this server")?;
    change(|servers| {
        servers.remove(name);
        Ok(())
    })
}
fn change(edit: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<()>) -> Result<()> {
    store::home()?;
    let path = own()?;
    let mut setup: Value = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).context("mcp.json is damaged")?,
        Err(_) => json!({"mcpServers": {}}),
    };
    edit(
        setup["mcpServers"]
            .as_object_mut()
            .context("mcp.json is damaged")?,
    )?;
    let mut file = tempfile::NamedTempFile::new_in(store::home()?)?;
    file.write_all(&serde_json::to_vec_pretty(&setup)?)?;
    file.persist(path)?;
    Ok(())
}
/// Split a command as a shell would, with quotes but nothing else.
fn words(text: &str) -> Result<Vec<String>> {
    let (mut words, mut word, mut quote) = (vec![], None::<String>, None);
    for c in text.trim().chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    ensure!(quote.is_none(), "A quotation mark is missing");
    words.extend(word);
    Ok(words)
}
/// Only a server on this computer may be reached without encryption.
fn secure(url: &str) -> bool {
    let host = site(url);
    let host = host.rsplit_once(':').map_or(host, |(host, _)| host);
    url.starts_with("https://")
        || (url.starts_with("http://") && matches!(host, "127.0.0.1" | "localhost" | "[::1]"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    description: String,
    input: Value,
    /// Whether it only reads, if the server says so.
    pub reads: Option<bool>,
}
/// Called while waiting for a server. An error ends the wait.
type Poll<'a> = &'a dyn Fn() -> Result<()>;

/// A connection to a server. Dropping it ends a program that it started.
pub struct Client {
    name: String,
    link: Link,
    id: u64,
    tools: Vec<Tool>,
}
enum Link {
    Program {
        child: Child,
        stdin: Option<ChildStdin>,
        messages: Receiver<Value>,
    },
    Web {
        url: String,
        headers: BTreeMap<String, String>,
        session: Option<String>,
    },
}
impl Drop for Link {
    fn drop(&mut self) {
        let Link::Program { child, stdin, .. } = self else {
            return;
        };
        // A server ends by itself when its input does.
        drop(stdin.take());
        for _ in 0..25 {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
impl Client {
    /// Connect to a server that the user turned on.
    pub fn named(name: &str, on: &[String], poll: Poll) -> Result<Self> {
        let server = find()
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(name) && on.contains(&s.id()))
            .with_context(|| format!("No MCP server named “{name}” is turned on"))?;
        Self::open(&server, poll)
    }
    pub fn open(server: &Server, poll: Poll) -> Result<Self> {
        let link = match &server.launch {
            Launch::Program { command, args, env } => start(command, args, env)
                .with_context(|| format!("Could not start {}", server.name))?,
            Launch::Web { url, headers } => {
                ensure!(secure(url), "{} has no https:// address", server.name);
                Link::Web {
                    url: url.clone(),
                    headers: headers.clone(),
                    session: None,
                }
            }
        };
        let mut client = Self {
            name: server.name.clone(),
            link,
            id: 0,
            tools: vec![],
        };
        client.request(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": {"name": PRODUCT, "version": VERSION}}),
            START,
            poll,
        )?;
        client.send(
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            START,
            poll,
        )?;
        let mut page = json!({});
        for _ in 0..20 {
            let list = client.request("tools/list", page, START, poll)?;
            let tools = list["tools"].as_array().into_iter().flatten();
            client.tools.extend(tools.filter_map(|tool| {
                let hints = &tool["annotations"];
                let reads = hints["readOnlyHint"].as_bool();
                Some(Tool {
                    name: tool["name"].as_str()?.into(),
                    description: tool["description"].as_str().unwrap_or_default().into(),
                    input: tool["inputSchema"].clone(),
                    reads: reads.map(|reads| reads && hints["destructiveHint"] != true),
                })
            }));
            let Some(next) = list["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                break;
            };
            page = json!({"cursor": next});
        }
        Ok(client)
    }
    pub fn tool(&self, name: &str) -> Result<&Tool> {
        self.tools
            .iter()
            .find(|t| t.name == name)
            .with_context(|| format!("{} has no tool named “{name}”. List its tools", self.name))
    }
    /// What the tools do and take, or only the one that `name` gives. A long
    /// list leaves out what the tools take.
    pub fn describe(&self, name: Option<&str>) -> Result<String> {
        if let Some(name) = name {
            let t = self.tool(name)?;
            return Ok(cut(format!(
                "{}\n{}\nInput: {}",
                t.name, t.description, t.input
            )));
        }
        let full: Vec<_> = self
            .tools
            .iter()
            .map(|t| format!("{}\n{}\nInput: {}", t.name, t.description, t.input))
            .collect();
        let full = full.join("\n\n");
        if full.len() <= 12 * 1024 {
            return Ok(full);
        }
        let short: Vec<_> = self
            .tools
            .iter()
            .map(|t| {
                let first = t.description.trim().lines().next().unwrap_or_default();
                format!("{}: {}", t.name, shorten(first, 160))
            })
            .collect();
        Ok(cut(format!(
            "Before you use one of these, list it as {}/TOOL to see what it takes.\n{}",
            self.name,
            short.join("\n")
        )))
    }
    /// Call a tool. A problem that the tool reports is a result too.
    pub fn call(&mut self, tool: &str, input: &Value, poll: Poll) -> Result<String> {
        let params = json!({"name": tool, "arguments": input});
        let result = self.request("tools/call", params, CALL, poll)?;
        let mut parts: Vec<String> = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|part| match part["type"].as_str() {
                Some("text") => part["text"].as_str().unwrap_or_default().into(),
                Some("resource") => part["resource"]["text"]
                    .as_str()
                    .unwrap_or("[resource]")
                    .into(),
                kind => format!("[{}]", kind.unwrap_or("unknown")),
            })
            .collect();
        if parts.is_empty() && !result["structuredContent"].is_null() {
            parts.push(result["structuredContent"].to_string());
        }
        if result["isError"] == true {
            parts.insert(0, "The tool reported a problem:".into());
        }
        Ok(cut(parts.join("\n")))
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
        poll: Poll,
    ) -> Result<Value> {
        self.id += 1;
        let message = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        let mut reply = self
            .send(message, limit, poll)?
            .with_context(|| format!("{} gave no answer", self.name))?;
        if let Some(error) = reply.get("error") {
            let text = error["message"].as_str().unwrap_or("unknown error");
            bail!("{}: {}", self.name, shorten(text, 400));
        }
        Ok(reply["result"].take())
    }
    /// Send a message and wait for the reply to it, if it is a request.
    fn send(&mut self, message: Value, limit: Duration, poll: Poll) -> Result<Option<Value>> {
        let name = self.name.clone();
        let late = || anyhow!("{name} took too long to answer");
        let deadline = Instant::now() + limit;
        match &mut self.link {
            Link::Program {
                stdin, messages, ..
            } => {
                let gone = || anyhow!("{name} stopped unexpectedly");
                let stdin = stdin.as_mut().with_context(gone)?;
                writeln!(stdin, "{message}").with_context(gone)?;
                let Some(id) = message.get("id") else {
                    return Ok(None);
                };
                loop {
                    let reply = messages.recv_timeout(Duration::from_millis(40));
                    poll()?;
                    match reply {
                        Ok(reply) if reply.get("method").is_some() => {
                            // Skyhand offers nothing to a server, except a sign of life.
                            if let Some(id) = reply.get("id") {
                                let answer = if reply["method"] == "ping" {
                                    json!({"jsonrpc": "2.0", "id": id, "result": {}})
                                } else {
                                    json!({"jsonrpc": "2.0", "id": id,
                                        "error": {"code": -32601, "message": "Not supported"}})
                                };
                                writeln!(stdin, "{answer}").with_context(gone)?;
                            }
                        }
                        Ok(reply) if reply.get("id") == Some(id) => return Ok(Some(reply)),
                        Ok(_) => {}
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return Err(gone()),
                    }
                    ensure!(Instant::now() < deadline, late());
                }
            }
            Link::Web {
                url,
                headers,
                session,
            } => {
                let (url, headers, id) = (url.clone(), headers.clone(), session.clone());
                let (tx, rx) = mpsc::sync_channel(1);
                // The wait has to end when the user stops the task.
                thread::spawn(move || {
                    let _ = tx.send(post(&url, &headers, id, &message, limit));
                });
                loop {
                    let reply = rx.recv_timeout(Duration::from_millis(40));
                    poll()?;
                    match reply {
                        Ok(reply) => {
                            let (id, reply) = reply.map_err(|e| anyhow!("{name}: {e}"))?;
                            *session = id.or(session.take());
                            return Ok(reply);
                        }
                        Err(_) => ensure!(Instant::now() < deadline, late()),
                    }
                }
            }
        }
    }
}
fn shorten(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

/// Where tools are usually installed. An app that was not started from a
/// terminal does not have these in its `PATH`.
fn places() -> Vec<PathBuf> {
    let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
    if let Some(home) = dirs::home_dir() {
        for dir in [
            ".local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".deno/bin",
            ".volta/bin",
        ] {
            dirs.push(home.join(dir));
        }
        let versions = fs::read_dir(home.join(".nvm/versions/node"));
        let mut versions: Vec<_> = versions.into_iter().flatten().flatten().collect();
        versions.sort_by_key(|v| v.metadata().and_then(|m| m.modified()).ok());
        dirs.extend(versions.iter().rev().map(|v| v.path().join("bin")));
    }
    #[cfg(unix)]
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    dirs.retain(|dir| dir.is_absolute());
    dirs
}
fn start(command: &str, args: &[String], env: &BTreeMap<String, String>) -> Result<Link> {
    let places = places();
    let program = if command.contains(['/', '\\']) {
        expand(command)
    } else {
        let endings: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd", ".bat"]
        } else {
            &[""]
        };
        places
            .iter()
            .flat_map(|dir| {
                endings
                    .iter()
                    .map(move |end| dir.join(format!("{command}{end}")))
            })
            .find(|path| path.is_file())
            .with_context(|| format!("{command} is not installed"))?
    };
    let mut process = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x08000000);
    }
    process
        .args(args)
        .env("PATH", env::join_paths(&places)?)
        .envs(env)
        .current_dir(dirs::home_dir().unwrap_or_else(env::temp_dir))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = process.spawn()?;
    let stdin = child.stdin.take();
    let mut output = BufReader::new(child.stdout.take().context("No output")?);
    let (tx, messages) = mpsc::sync_channel(64);
    thread::spawn(move || {
        let mut line = vec![];
        loop {
            line.clear();
            match output.by_ref().take(MESSAGE).read_until(b'\n', &mut line) {
                Ok(1..) => {}
                _ => return,
            }
            // Some servers print other text too.
            if let Ok(message) = serde_json::from_slice(&line)
                && tx.send(message).is_err()
            {
                return;
            }
        }
    });
    Ok(Link::Program {
        child,
        stdin,
        messages,
    })
}
/// Send one message over HTTP. Returns the session that the server starts, and
/// the reply if the message is a request.
fn post(
    url: &str,
    headers: &BTreeMap<String, String>,
    session: Option<String>,
    message: &Value,
    limit: Duration,
) -> Result<(Option<String>, Option<Value>)> {
    let mut request = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(limit)
        .build()
        .post(url)
        .set("Accept", "application/json, text/event-stream")
        .set("MCP-Protocol-Version", "2025-06-18");
    for (name, value) in headers {
        request = request.set(name, value);
    }
    if let Some(session) = &session {
        request = request.set("Mcp-Session-Id", session);
    }
    let response = match request.send_json(message) {
        Ok(response) => response,
        Err(ureq::Error::Status(401 | 403, _)) => bail!(
            "It needs a sign-in, which Skyhand cannot do yet. Use a server that takes a key in its setup"
        ),
        Err(ureq::Error::Status(code, _)) => bail!("It answered with HTTP {code}"),
        Err(ureq::Error::Transport(error)) => bail!("No connection ({:?})", error.kind()),
    };
    let session = response.header("Mcp-Session-Id").map(str::to_owned);
    let Some(id) = message.get("id") else {
        return Ok((session, None));
    };
    let stream = response.content_type() == "text/event-stream";
    let body = response.into_reader().take(MESSAGE);
    if !stream {
        return Ok((session, Some(serde_json::from_reader(body)?)));
    }
    let mut data = String::new();
    for line in BufReader::new(body).lines() {
        let line = line?;
        if let Some(text) = line.strip_prefix("data:") {
            data.push_str(text.strip_prefix(' ').unwrap_or(text));
        } else if line.is_empty() {
            // The reply can come after progress reports.
            if let Ok(event) = serde_json::from_str::<Value>(&data)
                && event.get("id") == Some(id)
                && event.get("method").is_none()
            {
                return Ok((session, Some(event)));
            }
            data.clear();
        }
    }
    Ok((session, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn setups_of_other_assistants() {
        let claude = json!({"mcpServers": {
            "files": {"command": "npx", "args": ["-y", "files", "${NO_SUCH_VARIABLE:-/tmp}"], "env": {"A": "b"}},
            "old": {"type": "sse", "url": "https://old.test"},
            "web": {"type": "http", "url": "https://user:pass@web.test/mcp?key=1", "headers": {"X-Key": "k"}},
            "me": {"command": "/usr/local/bin/skyhand", "args": ["mcp"]},
            "broken": {}
        }});
        let servers = parse("Claude", &claude);
        let names: Vec<_> = servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["files", "web"]);
        assert_eq!(servers[0].id(), "Claude/files");
        assert_eq!(servers[0].summary(), "Runs npx on this computer");
        assert!(matches!(&servers[0].launch, Launch::Program { args, .. } if args[2] == "/tmp"));
        // Neither passwords nor keys are shown.
        assert_eq!(servers[1].summary(), "Connects to web.test");
        let codex = "[mcp_servers.docs]\nurl = \"https://docs.test\"\n[mcp_servers.off]\ncommand = \"a\"\nenabled = false\n";
        let servers = parse("Codex", &toml::from_str(codex).unwrap());
        assert_eq!(servers.len(), 1);
    }

    #[test]
    fn commands_and_addresses() {
        assert_eq!(
            words(r#"npx -y "a b" 'c'd """#).unwrap(),
            ["npx", "-y", "a b", "cd", ""]
        );
        assert!(words("npx \"a").is_err());
        assert!(secure("https://a.test") && secure("http://localhost:3000/mcp"));
        for url in [
            "http://a.test",
            "http://localhost.evil.test",
            "http://localhost@evil.test/",
            "file:///etc/passwd",
        ] {
            assert!(!secure(url), "{url}");
        }
    }

    #[cfg(unix)]
    fn script(body: &str) -> Server {
        Server {
            name: "test".into(),
            source: "Claude",
            launch: Launch::Program {
                command: "/bin/sh".into(),
                args: vec!["-c".into(), body.into()],
                env: Default::default(),
            },
        }
    }
    /// Answers in order: the start, then the list in two parts, then one call.
    #[cfg(unix)]
    const SERVER: &str = r#"
read -r line; echo 'Starting up'
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18"}}'
read -r line
read -r line
echo '{"jsonrpc":"2.0","id":9,"method":"ping"}'
read -r pong; case "$pong" in *'"id":9'*) ;; *) exit 1 ;; esac
echo '{"jsonrpc":"2.0","id":2,"result":{"nextCursor":"b","tools":[{"name":"look","description":"Looks","inputSchema":{"type":"object"},"annotations":{"readOnlyHint":true}}]}}'
read -r line; case "$line" in *'"cursor":"b"'*) ;; *) exit 1 ;; esac
echo '{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"wipe","annotations":{"readOnlyHint":true,"destructiveHint":true}},{"name":"other"}]}}'
read -r line
"#;

    #[cfg(unix)]
    #[test]
    fn a_program_lists_and_runs_tools() {
        let server = script(&format!(
            "{SERVER}echo '{{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{{\"isError\":true,\"content\":[{{\"type\":\"text\",\"text\":\"No\"}},{{\"type\":\"image\"}}]}}}}'; read -r line"
        ));
        let mut client = Client::open(&server, &|| Ok(())).unwrap();
        let reads = |name: &str| client.tool(name).unwrap().reads;
        assert_eq!(
            (reads("look"), reads("wipe"), reads("other")),
            (Some(true), Some(false), None)
        );
        assert!(client.tool("missing").is_err());
        assert!(
            client
                .describe(None)
                .unwrap()
                .starts_with("look\nLooks\nInput: {")
        );
        let result = client.call("look", &json!({}), &|| Ok(())).unwrap();
        assert_eq!(result, "The tool reported a problem:\nNo\n[image]");
        // It has ended, and says so instead of waiting.
        let error = client.call("look", &json!({}), &|| Ok(())).unwrap_err();
        assert!(error.to_string().contains("stopped"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_stop_ends_the_wait_and_the_program() {
        let server = script(&format!("{SERVER}exec sleep 30"));
        let mut client = Client::open(&server, &|| Ok(())).unwrap();
        let start = Instant::now();
        let stop = || {
            ensure!(start.elapsed() < Duration::from_millis(100), "Stopped");
            Ok(())
        };
        let error = client.call("look", &json!({}), &stop).unwrap_err();
        assert_eq!(error.to_string(), "Stopped");
        drop(client);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(Client::open(&script("exit 1"), &|| Ok(())).is_err());
    }

    #[test]
    fn a_web_server_keeps_its_session() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let replies = [
                ("application/json", r#"{"id":1,"result":{}}"#.to_owned()),
                ("application/json", String::new()),
                (
                    "text/event-stream",
                    "event: message\ndata: {\"method\":\"progress\"}\n\ndata: {\"id\":2,\ndata: \"result\":{\"tools\":[{\"name\":\"look\"}]}}\n\n".into(),
                ),
                ("text/plain", "no".into()),
            ];
            let mut seen = vec![];
            for (n, (kind, body)) in replies.into_iter().enumerate() {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut head).unwrap() > 0);
                }
                let head = head.to_lowercase();
                let size = head.split("content-length: ").nth(1).unwrap();
                let size = size.lines().next().unwrap().parse().unwrap();
                reader.read_exact(&mut vec![0; size]).unwrap();
                let status = if n == 3 { "401 Unauthorized" } else { "200 OK" };
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nMcp-Session-Id: s1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                seen.push(head);
            }
            seen
        });
        let server = Server {
            name: "web".into(),
            source: "Claude",
            launch: Launch::Web {
                url,
                headers: [("X-Key".to_owned(), "k".to_owned())].into(),
            },
        };
        let mut client = Client::open(&server, &|| Ok(())).unwrap();
        assert!(client.tool("look").is_ok());
        let error = client.call("look", &json!({}), &|| Ok(())).unwrap_err();
        assert!(error.to_string().contains("sign-in"), "{error}");
        let seen = worker.join().unwrap();
        assert!(!seen[0].contains("mcp-session-id") && seen[2].contains("mcp-session-id: s1"));
        assert!(seen.iter().all(|head| head.contains("x-key: k")));
    }
}
