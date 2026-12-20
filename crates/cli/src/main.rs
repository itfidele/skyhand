use anyhow::{Context, Result};
use skyhand_core::{Mode, PRODUCT, VERSION};
use skyhand_mcp as protocol;
use skyhand_session::Session;
use std::io::IsTerminal;

const HELP: &str = "Usage: skyhand <command>

  doctor [--local-only]       Check permissions, data directory and available models
  doctor --test-local-model   Test the built-in model offline with a synthetic sample
  brains [--local-only]       List available providers
  run <task> [--ask | --control]   Highlight a control. Use --ask to get an
                              answer instead, or --control to allow input
      [--brain <id>] [--local-only] [--share-screen-with <id>]
  schedule <task> --cron <expression>   Schedule a Control task
  mcp [--http <port>] [--ask | --control]   Serve MCP over stdio or loopback HTTP
  -V, --version               Print the installed version
  -h, --help                  Show this help

Built-in commands work offline. Try skyhand run \"Find Search\" --brain commands";

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("skyhand {VERSION}");
            return Ok(());
        }
        None | Some("--help" | "-h" | "help") => {
            println!(
                "{PRODUCT} {VERSION}\n{HELP}\n\n{}",
                env!("CARGO_PKG_HOMEPAGE")
            );
            return Ok(());
        }
        Some("__overlay") => return skyhand_overlay::serve(),
        Some("doctor") if args.get(1).is_some_and(|s| s == "--test-local-model") => {
            skyhand_brains::test_builtin()?;
            println!("Built-in model returned a JSON response to the offline sample.");
            return Ok(());
        }
        Some("doctor" | "brains" | "run" | "schedule" | "mcp") => {}
        Some(_) => anyhow::bail!("Unknown command. Run skyhand --help for usage."),
    }
    #[cfg(target_os = "macos")]
    skyhand_perception::background();
    let flag = |s: &str| args.iter().any(|a| a == s);
    let value = |s: &str| args.windows(2).find(|p| p[0] == s).map(|p| p[1].clone());
    let mut session = Session::default();
    session.settings = skyhand_core::store::Store::open()?.settings()?;
    session.settings.local_only |= flag("--local-only");
    // Earlier versions called this option --act.
    session.task.mode = match (flag("--ask"), flag("--control") || flag("--act")) {
        (true, true) => anyhow::bail!("Choose either --ask or --control"),
        (true, false) => Mode::Ask,
        (false, true) => Mode::Control,
        (false, false) => Mode::Guide,
    };
    if session.task.mode == Mode::Control && args[0] == "mcp" {
        session.attach()?;
    }
    match args[0].as_str() {
        "doctor" | "brains" => {
            println!("{PRODUCT} {VERSION}");
            if args[0] == "doctor" {
                println!(
                    "Data directory: {}",
                    skyhand_core::store::home_path()?.display()
                );
                let (screen, ax) = skyhand_perception::permissions();
                println!(
                    "Screen Recording {screen} · Accessibility {ax} · Input Monitoring {} · Start at login {} · Local only {}",
                    skyhand_actuation::monitoring_permission(),
                    session.settings.login,
                    session.settings.local_only
                );
                if skyhand_core::store::Store::open()?.locked()? {
                    println!("{}", skyhand_session::lock::EMERGENCY);
                }
            }
            println!("{}   Built-in commands (offline)", skyhand_core::COMMANDS);
            if args[0] == "doctor" && session.settings.pinned == skyhand_core::COMMANDS {
                println!("Run skyhand brains to discover optional models.");
                return Ok(());
            }
            let brains = skyhand_session::ordered(
                skyhand_brains::discover(session.settings.local_only),
                &session.settings.order,
                &session.settings.pinned,
                |p| &p.id,
            );
            for brain in &brains {
                println!("{}   {}", brain.id, brain.model)
            }
        }
        "mcp" if flag("--http") => {
            let listener =
                protocol::listener(value("--http").unwrap_or_else(|| "0".into()).parse()?)?;
            let secret = protocol::token();
            eprintln!("http://{}/mcp  Bearer {secret}", listener.local_addr()?);
            for stream in listener.incoming().flatten() {
                if let Err(e) = protocol::handle(stream, &secret, &mut session) {
                    eprintln!("{e}")
                }
            }
        }
        "mcp" => protocol::stdio(&mut session)?,
        "schedule" => {
            let goal = args.get(1).context("Task required")?.clone();
            let rule = value("--cron").context("Use --cron with a schedule")?;
            skyhand_daemon::start()?;
            let res = skyhand_daemon::request(skyhand_daemon::Request::Schedule(goal, rule))?;
            println!("{} schedules saved", res.schedules.len());
        }
        "run" => {
            session.task.goal = args.get(1).context("Task required")?.clone();
            session.task.brain = value("--brain").unwrap_or_default();
            if let Some(id) = value("--share-screen-with") {
                session.settings.consent.push(id);
            }
            if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() {
                eprintln!("Switch to the target window. Starting in 3 seconds…");
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
            println!("{}", session.run()?);
        }
        _ => unreachable!(),
    }
    Ok(())
}
