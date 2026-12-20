//! Session-scoped CLI invocations. The host receives no filesystem path to the
//! user's desktop, no saved project trust and no reusable MCP capability.
use super::{Provider, Transport};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use skyhand_core::GUARD;
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const TOOLS: [&str; 17] = [
    "ui_tree",
    "screenshot",
    "find_element",
    "point",
    "annotate",
    "click",
    "type_text",
    "key",
    "scroll",
    "open_app",
    "web_search",
    "wait_for_change",
    "clarify",
    "task_status",
    "use_skill",
    "list_tools",
    "use_tool",
];
const TOKEN: &str = "SKYHAND_MCP_BEARER";

#[derive(Debug, Clone)]
pub(super) struct Cli {
    name: &'static str,
    path: PathBuf,
}

fn locate(name: &'static str) -> Option<Cli> {
    let mut dirs: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
    #[cfg(unix)]
    {
        if let Some(home) = env::home_dir() {
            dirs.push(home.join(".local/bin"));
        }
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/Applications/Codex.app/Contents/Resources",
            ]
            .map(PathBuf::from),
        );
    }
    #[cfg(windows)]
    if let Some(home) = env::home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    dirs.into_iter()
        .filter(|path| path.is_absolute())
        .map(|dir| dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)))
        .find(|path| path.is_file())
        .map(|path| Cli { name, path })
}

pub(super) fn discover() -> Vec<Provider> {
    thread::scope(|scope| {
        let jobs = ["codex", "claude"].map(|name| scope.spawn(move || locate(name)?.detect()));
        jobs.into_iter()
            .filter_map(|job| job.join().ok().flatten())
            .collect()
    })
}

impl Cli {
    fn command(&self) -> Command {
        let mut cmd = Command::new(&self.path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        // Suppress ambient pay-as-you-go overrides. The CLI owns its login.
        for key in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
        ] {
            cmd.env_remove(key);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd
    }

    fn detect(self) -> Option<Provider> {
        let dir = tempfile::tempdir().ok()?;
        let args: &[&str] = match self.name {
            "codex" => &["login", "status"],
            "claude" => &["auth", "status", "--json"],
            _ => return None,
        };
        let mut child = self
            .command()
            .args(args)
            .current_dir(dir.path())
            .spawn()
            .ok()?;
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                    thread::sleep(Duration::from_millis(15))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        Some(Provider {
            id: self.name.into(),
            model: "CLI default · plan usage".into(),
            local: false,
            transport: Transport::Host(self),
        })
    }

    fn configure(&self, url: &str, token: &str, dir: &std::path::Path) -> Result<Command> {
        let mut cmd = self.command();
        cmd.current_dir(dir)
            .env(TOKEN, token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let guard = format!(
            "{GUARD} Use only the skyhand MCP tools. Request screenshot only when necessary. Never invoke run_task. If a tool refuses an action, stop and report what remains. Finish with a short plain-text result."
        );
        match self.name {
            "codex" => {
                cmd.args([
                    "exec",
                    "--json",
                    "--ephemeral",
                    "--ignore-user-config",
                    "--skip-git-repo-check",
                    "--sandbox",
                    "read-only",
                ]);
                for feature in [
                    "shell_tool",
                    "unified_exec",
                    "apps",
                    "browser_use",
                    "computer_use",
                    "plugins",
                    "hooks",
                    "view_image",
                    "image_generation",
                    "multi_agent",
                ] {
                    cmd.args(["--disable", feature]);
                }
                for value in [
                    "web_search=\"disabled\"".into(),
                    format!("developer_instructions={}", json!(guard)),
                    format!("mcp_servers.skyhand.url={}", json!(url)),
                    format!("mcp_servers.skyhand.bearer_token_env_var={}", json!(TOKEN)),
                    format!("mcp_servers.skyhand.enabled_tools={}", json!(TOOLS)),
                    "mcp_servers.skyhand.required=true".into(),
                    // Codex cannot ask anyone here, so it would cancel each call.
                    // Skyhand decides which of its tools need an approval.
                    "mcp_servers.skyhand.default_tools_approval_mode=\"approve\"".into(),
                    // A server may have to download before its first answer.
                    "mcp_servers.skyhand.tool_timeout_sec=180".into(),
                ] {
                    cmd.arg("-c").arg(value);
                }
                cmd.arg("-");
            }
            "claude" => {
                let config = json!({"mcpServers":{"skyhand":{"type":"http","url":url,"headers":{"Authorization":"Bearer ${SKYHAND_MCP_BEARER}"}}}});
                let path = dir.join("session.mcp.json");
                fs::write(&path, config.to_string())?;
                let tools = TOOLS
                    .iter()
                    .map(|name| format!("mcp__skyhand__{name}"))
                    .collect::<Vec<_>>()
                    .join(",");
                cmd.args([
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--restricted",
                    "--strict-mcp-config",
                    "--no-session-persistence",
                    "--disable-slash-commands",
                    "--tools",
                    "",
                    "--permission-mode",
                    "dontAsk",
                    "--allowedTools",
                    &tools,
                    "--append-system-prompt",
                    &guard,
                    "--mcp-config",
                ])
                .arg(path);
            }
            _ => bail!("unknown agent host"),
        }
        Ok(cmd)
    }
}

impl Provider {
    pub fn is_host(&self) -> bool {
        matches!(self.transport, Transport::Host(_))
    }

    pub fn host(
        &self,
        prompt: &str,
        url: &str,
        token: &str,
        poll: &mut dyn FnMut() -> Result<()>,
    ) -> Result<String> {
        let Transport::Host(cli) = &self.transport else {
            bail!("direct brain cannot host a session")
        };
        let address = url
            .strip_prefix("http://")
            .and_then(|s| s.split('/').next())
            .and_then(|host| host.parse::<std::net::SocketAddr>().ok());
        ensure!(
            address.is_some_and(|a| a.ip().is_loopback() && a.port() != 0) && !token.is_empty(),
            "expected authenticated loopback MCP endpoint"
        );
        poll()?;
        let dir = tempfile::tempdir()?;
        let mut child = cli
            .configure(url, token, dir.path())?
            .spawn()
            .context("failed to launch CLI brain")?;
        let result = (|| {
            let mut stdin = child.stdin.take().context("missing host stdin")?;
            let stdout = child.stdout.take().context("missing host stdout")?;
            let task = prompt.to_owned();
            let writer = thread::spawn(move || writeln!(stdin, "{task}"));
            let reader = thread::spawn(move || summary(BufReader::new(stdout)));
            let start = Instant::now();
            loop {
                poll()?;
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.success(),
                        "CLI unavailable, out of quota or failed ({status})"
                    );
                    break;
                }
                ensure!(start.elapsed() < Duration::from_secs(900), "host timeout");
                thread::sleep(Duration::from_millis(10));
            }
            // Descendants can inherit an I/O handle. Stay cancellable on drain.
            let drain = Instant::now();
            while !reader.is_finished() || !writer.is_finished() {
                poll()?;
                ensure!(
                    drain.elapsed() < Duration::from_secs(3),
                    "CLI kept session pipes open"
                );
                thread::sleep(Duration::from_millis(10));
            }
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("host input failed"))??;
            reader
                .join()
                .map_err(|_| anyhow::anyhow!("host output failed"))?
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

fn summary(mut output: impl BufRead) -> Result<String> {
    let mut summary = None;
    let mut failed = false;
    // Host events can echo a large screenshot. Skip oversized lines without
    // holding them in memory or misinterpreting a suffix as a new event.
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = output
            .by_ref()
            .take(128 * 1024)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if n == 128 * 1024 && !line.ends_with(b"\n") {
            output.skip_until(b'\n')?;
            continue;
        }
        let Ok(event) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        match event["type"].as_str() {
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                summary = event["item"]["text"].as_str().map(str::to_owned);
            }
            Some("result") => {
                failed |= event["is_error"] == true || event["subtype"] != "success";
                summary = event["result"].as_str().map(str::to_owned);
            }
            Some("turn.failed") => failed = true,
            _ => {}
        }
    }
    ensure!(!failed, "CLI failed or reached a usage limit");
    summary
        .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
        .context("host returned no usable summary")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fixture(name: &'static str, script: &str) -> (tempfile::TempDir, Cli) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        // Another process writes the script. If this one did, a program started by a
        // parallel test could inherit the open file and Linux would refuse to run it.
        let written = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$2" >"$1" && chmod 700 "$1""#, "sh"])
            .arg(&path)
            .arg(format!("#!/bin/sh\nset -eu\n{script}\n"))
            .status()
            .unwrap();
        assert!(written.success());
        (dir, Cli { name, path })
    }

    #[test]
    fn codex_host_uses_temporary_workspace_and_isolated_config() {
        let (_dir, cli) = fixture(
            "codex",
            r#"
if [ "$1" = login ]; then test "$2" = status; exit; fi
test "$1" = exec
test "$2" = --json
test "$SKYHAND_MCP_BEARER" = session_secret
case "$*" in *session_secret*|*task_goal*) exit 1 ;; esac
case "$*" in *--ephemeral*--ignore-user-config*read-only*developer_instructions*enabled_tools*skyhand.default_tools_approval_mode=*) ;; *) exit 2 ;; esac
read -r line
test "$line" = task_goal
echo '{"type":"item.completed","item":{"type":"agent_message","text":"Done"}}'
echo '{"type":"turn.completed"}'
"#,
        );
        let p = cli.detect().unwrap();
        assert!(p.is_host());
        let mut polls = 0;
        let summary = p
            .host(
                "task_goal",
                "http://127.0.0.1:4242/mcp",
                "session_secret",
                &mut || {
                    polls += 1;
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(summary, "Done");
        assert!(polls > 1);
    }

    #[test]
    fn claude_host_passes_scoped_mcp_and_parses_final_result() {
        let (_dir, cli) = fixture(
            "claude",
            r#"
if [ "$1" = auth ]; then test "$2" = status; exit; fi
test "$1" = -p
case "$*" in *stream-json*--restricted*--strict-mcp-config*--no-session-persistence*mcp__skyhand__click*) ;; *) exit 1 ;; esac
case "$*" in *mcp__skyhand__run_task*|*session_secret*) exit 2 ;; esac
grep -q SKYHAND_MCP_BEARER session.mcp.json
if grep -q session_secret session.mcp.json; then exit 3; fi
read -r line
test "$line" = task_goal
echo '{"type":"result","subtype":"success","result":"Done"}'
"#,
        );
        let p = cli.detect().unwrap();
        assert_eq!(
            p.host(
                "task_goal",
                "http://127.0.0.1:4242/mcp",
                "session_secret",
                &mut || Ok(())
            )
            .unwrap(),
            "Done"
        );
    }

    #[test]
    fn unsigned_or_failed_host_cannot_succeed() {
        let (_dir, cli) = fixture("codex", "exit 1");
        assert!(cli.detect().is_none());
        for event in [
            r#"{"type":"result","subtype":"success","is_error":true,"result":"limit"}"#,
            r#"{"type":"turn.failed"}"#,
        ] {
            assert!(summary(event.as_bytes()).is_err());
        }
    }

    #[test]
    fn caller_can_stop_the_running_host() {
        let (_dir, cli) = fixture(
            "codex",
            r#"
if [ "$1" = login ]; then exit 0; fi
exec sleep 20
"#,
        );
        let p = cli.detect().unwrap();
        let mut polls = 0;
        let error = p
            .host("stop", "http://127.0.0.1:4242/mcp", "test", &mut || {
                polls += 1;
                ensure!(polls < 3, "cancelled");
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "cancelled");
    }
}
