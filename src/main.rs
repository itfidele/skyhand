//! Skyhand: a Rust rewrite of Opensky for the terminal — control your desktop with typed commands.
//! Simple phrases run right here; anything else goes to an AI model that
//! sees the screen and answers with desktop actions you approve.

mod ai;
mod commands;
mod desktop;
mod guard;
mod overlay;
mod shot;
mod workflows;

use commands::{validate, LocalCommands, Step};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(windows) {
    "win32"
} else {
    "linux"
};
const VERSION: &str = env!("CARGO_PKG_VERSION");
const LOCAL_ONLY: &str = "Try scroll, screenshot, open or label.";

const HELP: &str = "Skyhand — control your desktop by typed commands

Usage:
  skyhand [options] <command…>     run one command and exit
  skyhand [options]                type commands one per line (quit to leave)

Commands that run on this computer:
  open calculator · open my downloads folder · scroll down a little
  press cmd+shift+t · type Hello · click · double click · go back · tab 3
  screenshot (copies the screen) · record 5 seconds · label Look here
  list workflows · save workflow NAME [\"open browser\", \"type {{query}}\"]
  run workflow NAME with VALUE · delete workflow NAME
Anything else is sent, with a screenshot, to your AI connection.

Options:
  -n, --dry-run           show the planned actions as JSON, don't do them
      --approval MODE     smart (default): the AI works on its own and asks only
                          before risky steps (deleting, sending, buying,
                          publishing, security changes); all, clicks or never
  -y, --yes               same as --approval never
      --max-rounds N      AI rounds before pausing (default 20, up to 100)
      --no-notify         no notification when a long AI task finishes
      --activity          show the last 40 things Skyhand did
      --provider ID       gemini, api, openrouter, vercel, deepseek,
                          trustedrouter, custom or ollama (default: first key found)
      --model ID          model to use with that connection
      --base-url URL      root of an OpenAI-compatible API (with --provider custom)
      --instructions TEXT custom instructions for the AI (up to 3000 characters)
      --language CODE     language of your commands (default auto)
      --pointer MODE      sensitive (5 px, default), standard (10 px), controller (16 px)
      --slow              move the mouse slowly
  -q, --quiet             don't print progress lines
      --apps              list the apps and folders `open` knows
      --logo FILE.png     save the Skyhand logo as a 512 px PNG
      --screenshot FILE.png  save a picture of the command bar and exit
  -h, --help              show this help
  -V, --version           show the version

While the AI works: press Esc to stop, or move the mouse to take over.
In the interactive prompt, type “continue” to pick up a paused task.
Labels, boxes and questions are drawn on screen; answer questions in the terminal.

Keys come from OPENAI_API_KEY, GEMINI_API_KEY, OPENROUTER_API_KEY,
AI_GATEWAY_API_KEY, DEEPSEEK_API_KEY, TRUSTEDROUTER_API_KEY or
SKYHAND_CUSTOM_API_KEY with SKYHAND_CUSTOM_BASE_URL. Ollama needs no key.\nSettings: SKYHAND_HOME (data folder), SKYHAND_INSTRUCTIONS, SKYHAND_MODEL,\nSKYHAND_PROVIDER, SKYHAND_OLLAMA_PORT, SKYHAND_OLLAMA_MODEL (OPENSKY_ names also work).
Exit codes: 0 done, 1 the command failed or was stopped, 2 bad options.";

struct Settings {
    dry_run: bool,
    approval: String,
    provider: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
    instructions: String,
    language: String,
    pointer: String,
    slow: bool,
    quiet: bool,
    max_rounds: usize,
    notify: bool,
}

enum Mode {
    Activity,
    OverlayCheck(String),
    Run(Vec<String>),
    Screenshot(PathBuf),
    Logo(PathBuf),
    Apps,
    Help,
    Version,
}

fn parse(args: Vec<String>) -> Result<(Settings, Mode), String> {
    let mut s = Settings {
        dry_run: false,
        approval: "smart".into(),
        provider: None,
        model: None,
        base_url: None,
        instructions: std::env::var("SKYHAND_INSTRUCTIONS").or_else(|_| std::env::var("OPENSKY_INSTRUCTIONS")).unwrap_or_default(),
        language: "auto".into(),
        pointer: "sensitive".into(),
        slow: false,
        quiet: false,
        max_rounds: ai::MAX_ROUNDS,
        notify: true,
    };
    let mut words = Vec::new();
    let mut mode = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let mut value = |name: &str| -> Result<String, String> {
            inline.clone().or_else(|| it.next()).ok_or(format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--" => {
                words.extend(it.by_ref());
            }
            "-h" | "--help" => mode = Some(Mode::Help),
            "-V" | "--version" => mode = Some(Mode::Version),
            "-n" | "--dry-run" => s.dry_run = true,
            "-y" | "--yes" => s.approval = "never".into(),
            "-q" | "--quiet" => s.quiet = true,
            "--slow" => s.slow = true,
            "--apps" => mode = Some(Mode::Apps),
            "--approval" => {
                let v = value("--approval")?;
                if !["smart", "all", "clicks", "never"].contains(&v.as_str()) {
                    return Err("--approval must be smart, all, clicks or never".into());
                }
                s.approval = v;
            }
            "--max-rounds" => {
                let v = value("--max-rounds")?;
                s.max_rounds = match v.parse::<usize>() {
                    Ok(n) if (1..=100).contains(&n) => n,
                    _ => return Err("--max-rounds must be a number from 1 to 100".into()),
                };
            }
            "--no-notify" => s.notify = false,
            "--activity" => mode = Some(Mode::Activity),
            "--overlay-check" => mode = Some(Mode::OverlayCheck(value("--overlay-check")?)),
            "--pointer" => {
                let v = value("--pointer")?;
                if !["sensitive", "standard", "controller"].contains(&v.as_str()) {
                    return Err("--pointer must be sensitive, standard or controller".into());
                }
                s.pointer = v;
            }
            "--provider" => s.provider = Some(value("--provider")?),
            "--model" => s.model = Some(value("--model")?),
            "--base-url" => s.base_url = Some(value("--base-url")?),
            "--instructions" => s.instructions = value("--instructions")?,
            "--language" => s.language = value("--language")?,
            "--screenshot" => mode = Some(Mode::Screenshot(PathBuf::from(value("--screenshot")?))),
            "--logo" => mode = Some(Mode::Logo(PathBuf::from(value("--logo")?))),
            f if f.starts_with('-') && f.len() > 1 && words.is_empty() => {
                return Err(format!("unknown option {f}"));
            }
            _ => words.push(a),
        }
    }
    if s.instructions.chars().count() > ai::MAX_INSTRUCTIONS {
        return Err(format!("--instructions can be up to {} characters", ai::MAX_INSTRUCTIONS));
    }
    Ok((s, mode.unwrap_or(Mode::Run(words))))
}

fn data_directory() -> PathBuf {
    if let Some(d) = std::env::var_os("SKYHAND_HOME").or_else(|| std::env::var_os("OPENSKY_HOME")) {
        return PathBuf::from(d);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Skyhand")
    } else if let Some(c) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(c).join("Skyhand")
    } else {
        home.join(".config/Skyhand")
    }
}

struct App {
    settings: Settings,
    shortcuts: LocalCommands,
    session: Option<ai::Session>,
    provider_error: Option<String>,
    /// Where the pointer was after the last AI batch.
    last_cursor: Option<desktop::Point>,
    interactive: bool,
}

impl App {
    fn status(&self, text: &str) {
        if !self.settings.quiet {
            eprintln!("· {text}");
        }
    }

    fn options(&self, from_model: bool) -> desktop::Options {
        desktop::Options {
            from_model,
            slow: self.settings.slow,
            pointer_mode: self.settings.pointer.clone(),
            expected_start: if from_model { self.last_cursor } else { None },
        }
    }

    fn run_steps(&self, steps: &[Step], from_model: bool) -> Result<String, String> {
        if self.settings.dry_run {
            for s in steps {
                println!("{}", s.to_json());
            }
            return Ok(String::new());
        }
        let quiet = self.settings.quiet;
        desktop::execute(steps, &self.options(from_model), &|t| {
            if !quiet {
                eprintln!("· {t}");
            }
        })
    }

    fn handle(&mut self, text: &str) -> Result<String, String> {
        if workflows::is_workflow(text) {
            self.shortcuts.reset();
            return match workflows::workflow(text, &data_directory())? {
                workflows::Outcome::Message(m) => Ok(m),
                workflows::Outcome::Run(steps) => {
                    for step in &steps {
                        if ["click", "wait for", "expect"].contains(&step.action.as_str()) && step.text.is_some() {
                            return Err("Named controls aren’t supported in Skyhand yet. Use positions or shortcuts.".into());
                        }
                    }
                    let checked: Vec<Step> = steps
                        .into_iter()
                        .map(|s| {
                            let mut one = [s];
                            validate(&mut one).map(|_| one[0].clone())
                        })
                        .collect::<Result<_, _>>()?;
                    for chunk in checked.chunks(commands::MAX_STEPS) {
                        self.run_steps(chunk, true)?;
                    }
                    Ok(if self.settings.dry_run { "Planned workflow".into() } else { "Workflow complete".into() })
                }
            };
        }
        if let Some(step) = self.shortcuts.matches(text, &self.settings.language, PLATFORM) {
            let mut steps = vec![step.clone()];
            validate(&mut steps)?;
            if !self.settings.dry_run && !["label", "open", "record"].contains(&step.action.as_str()) {
                std::thread::sleep(desktop::LOCAL_PAUSE);
            }
            if !self.settings.dry_run {
                log_activity("local", &steps[0].describe());
            }
            let result = self.run_steps(&steps, false)?;
            self.shortcuts.completed(&step);
            if self.settings.dry_run {
                return Ok(format!("Planned · {}", text.trim()));
            }
            return Ok(if result.is_empty() { format!("Done · {}", text.trim()) } else { result });
        }
        if let Some(e) = &self.provider_error {
            return Err(e.clone());
        }
        let Some(mut session) = self.session.take() else {
            return Err(LOCAL_ONLY.into());
        };
        log_activity("task", text.trim());
        guard::start_watch();
        self.last_cursor = None;
        if !self.settings.dry_run {
            overlay::working("Skyhand is working · Esc to stop · move the mouse to take over");
        }
        let result = session.ask(text, self);
        overlay::clear(overlay::Layer::Working);
        overlay::clear(overlay::Layer::Question);
        guard::stop_watch();
        let resumable = session.can_resume();
        self.session = Some(session);
        result.map_err(|e| {
            log_activity("paused", &e);
            if resumable && self.interactive {
                format!("{e} · Type “continue” to pick up where it left off.")
            } else {
                e
            }
        })
    }
}

/// Read one answer line from the terminal (None at end of input).
fn read_answer() -> Option<String> {
    let mut answer = String::new();
    match std::io::stdin().lock().read_line(&mut answer) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(answer.trim().to_string()),
    }
}

impl ai::Desk for App {
    fn status(&self, text: &str) {
        App::status(self, text);
    }
    fn frame(&self) -> Result<(Vec<u8>, Vec<u8>), String> {
        desktop::frame()
    }
    fn act(&mut self, steps: Vec<Step>, intent: &str) -> Result<String, String> {
        self.shortcuts.reset();
        let summary = steps.iter().map(Step::describe).collect::<Vec<_>>().join(" · ");
        let reason = match self.settings.approval.as_str() {
            "never" => None,
            "smart" => guard::assess(&steps, intent),
            "clicks" => steps.iter().any(|s| s.action.contains("click")).then(|| "it clicks".to_string()),
            _ => Some("you asked to approve every action".to_string()),
        };
        if let (Some(reason), false) = (reason, self.settings.dry_run) {
            let what = if intent.is_empty() { summary.clone() } else { intent.to_string() };
            eprintln!("⚠ Skyhand needs your OK — {reason}.");
            for (i, s) in steps.iter().enumerate() {
                eprintln!("  {}. {}", i + 1, s.describe());
            }
            overlay::question(&format!("{what}\nNeeds your OK: {reason}. Allow it? (y/n)"));
            eprint!("Allow? [y/N] ");
            let _ = std::io::stderr().flush();
            let answer = read_answer().unwrap_or_default();
            overlay::clear(overlay::Layer::Question);
            if !matches!(answer.to_lowercase().as_str(), "y" | "yes") {
                log_activity("declined", &format!("{what} ({reason})"));
                return Ok(format!("The user declined this batch ({reason}). Nothing was done. Don't try it another way; explain and stop or ask what to do instead."));
            }
        }
        log_activity("ai", &if intent.is_empty() { summary } else { format!("{intent} — {summary}") });
        let result = self.run_steps(&steps, true);
        self.last_cursor = Some(desktop::cursor());
        let result = result?;
        Ok(if self.settings.dry_run { "Not run: dry run.".into() } else { result })
    }
    fn ask_user(&mut self, question: &str) -> Option<String> {
        if !std::io::stdin().is_terminal() {
            return None;
        }
        overlay::question(question);
        eprintln!("\n{question}");
        eprint!("Your answer (Enter to stop) › ");
        let _ = std::io::stderr().flush();
        let answer = read_answer();
        overlay::clear(overlay::Layer::Question);
        // Moving the mouse to answer isn't taking over.
        self.last_cursor = Some(desktop::cursor());
        let answer = answer.filter(|a| !a.is_empty())?;
        log_activity("answer", &answer);
        Some(answer)
    }
    fn finished(&mut self, answer: &str, took: std::time::Duration) {
        log_activity("done", answer);
        if self.settings.notify && took.as_secs() >= NOTIFY_AFTER_SECS {
            let short: String = answer.chars().take(180).collect();
            desktop::notify(&short);
        }
    }
}

/// Long AI tasks end with a notification (seconds).
const NOTIFY_AFTER_SECS: u64 = 15;

fn activity_file() -> PathBuf {
    data_directory().join("activity.log")
}

/// Civil date from Unix seconds (UTC).
fn timestamp(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem / 60 % 60, rem % 60)
}

/// Keep a plain history of what Skyhand did, so you can review it later.
fn log_activity(kind: &str, text: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = format!("{}  {kind:<8} {}\n", timestamp(secs), text.replace('\n', " "));
    let file = activity_file();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn main() -> ExitCode {
    let (settings, mode) = match parse(std::env::args().skip(1).collect()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("skyhand: {e}\nTry 'skyhand --help'.");
            return ExitCode::from(2);
        }
    };
    let words = match mode {
        Mode::Help => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Mode::Version => {
            println!("skyhand {VERSION}");
            return ExitCode::SUCCESS;
        }
        Mode::Apps => {
            for (name, mac, _) in commands::PROGRAMS {
                println!("{name:<12} {mac}");
            }
            for f in commands::FOLDERS {
                println!("{f:<12} {}", desktop::folder_path(f).display());
            }
            return ExitCode::SUCCESS;
        }
        Mode::Screenshot(path) => {
            // A console program draws no window; render the bar off-screen instead.
            return match shot::save(&path) {
                Ok(()) => {
                    println!("Saved {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("skyhand: {e}");
                    ExitCode::from(1)
                }
            };
        }
        Mode::Logo(path) => {
            return match shot::save_logo(&path, 512) {
                Ok(()) => {
                    println!("Saved {}", path.display());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("skyhand: {e}");
                    ExitCode::from(1)
                }
            };
        }
        Mode::Activity => {
            let text = std::fs::read_to_string(activity_file()).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            if lines.is_empty() {
                println!("No activity yet");
            }
            for l in &lines[lines.len().saturating_sub(40)..] {
                println!("{l}");
            }
            return ExitCode::SUCCESS;
        }
        Mode::OverlayCheck(kind) => {
            return match overlay::check(&kind, 2.0) {
                Ok(()) => {
                    println!("Overlay drawn");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("skyhand: overlay failed: {e}");
                    ExitCode::from(1)
                }
            };
        }
        Mode::Run(words) => words,
    };

    let (session, provider_error) =
        match ai::resolve(settings.provider.as_deref(), settings.model.as_deref(), settings.base_url.as_deref()) {
            Ok(Some(provider)) => (
                Some(ai::Session::new(
                    provider,
                    settings.instructions.clone(),
                    settings.max_rounds,
                    settings.approval == "smart",
                )),
                None,
            ),
            Ok(None) => (None, None),
            Err(e) => (None, Some(e)),
        };
    let interactive = std::io::stdin().is_terminal();
    let mut app = App {
        settings,
        shortcuts: LocalCommands::default(),
        session,
        provider_error,
        last_cursor: None,
        interactive: interactive && words.is_empty(),
    };

    if !words.is_empty() {
        let text = words.join(" ");
        return match app.handle(&text) {
            Ok(m) => {
                if !m.is_empty() {
                    println!("{m}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("skyhand: {e}");
                ExitCode::from(1)
            }
        };
    }

    // Interactive: one command per line.
    if interactive && !app.settings.quiet {
        let via = app
            .session
            .as_ref()
            .map(|s| format!("{} · {}", s.provider.label, s.provider.model))
            .unwrap_or_else(|| "local commands only".into());
        eprintln!("Skyhand {VERSION} · {via}. Type a command, or quit.");
    }
    let mut failed = false;
    let stdin = std::io::stdin();
    loop {
        if interactive {
            eprint!("Ask Skyhand… › ");
            let _ = std::io::stderr().flush();
        }
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if matches!(text.to_lowercase().as_str(), "quit" | "exit" | "quit skyhand") {
            overlay::clear_all();
            break;
        }
        match app.handle(text) {
            Ok(m) => {
                if !m.is_empty() {
                    println!("{m}");
                }
            }
            Err(e) => {
                failed = true;
                eprintln!("skyhand: {e}");
            }
        }
    }
    if failed && !interactive {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
