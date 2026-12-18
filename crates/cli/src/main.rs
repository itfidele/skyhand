use anyhow::{Context, Result};
use skyhand_core::{PRODUCT, VERSION};
use skyhand_mcp::{Session, protocol};
fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if matches!(args.first().map(String::as_str), Some("--version" | "-V")) {
        println!("skyhand {VERSION}");
        return Ok(());
    }
    let flag = |s: &str| args.iter().any(|a| a == s);
    let value = |s: &str| args.windows(2).find(|p| p[0] == s).map(|p| p[1].clone());
    let mut session = Session::default();
    session.settings = skyhand_core::store::Store::open()?.settings()?;
    session.settings.local_only |= flag("--local-only");
    if flag("--act") {
        session.task.mode = skyhand_core::Mode::Act;
        session.attach()?;
    }
    match args.first().map(String::as_str) {
        Some("__overlay") => return skyhand_overlay::serve(),
        Some("doctor" | "brains") => {
            println!("{PRODUCT}");
            if args[0] == "doctor" {
                let (screen, ax) = skyhand_perception::permissions();
                println!(
                    "Screen Recording {screen} · Accessibility {ax} · Input Monitoring {} · Start at login {} · Local only {}",
                    skyhand_actuation::monitoring_permission(),
                    session.settings.login,
                    session.settings.local_only
                );
            }
            let brains = skyhand_mcp::ordered(
                skyhand_brains::discover(session.settings.local_only),
                &session.settings.order,
                &session.settings.pinned,
                |p| &p.id,
            );
            for brain in &brains {
                println!("{}   {}", brain.id, brain.model)
            }
            if brains.is_empty() {
                println!("No available brain. Open setup to choose a model.")
            }
        }
        Some("mcp") if flag("--http") => {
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
        Some("mcp") => protocol::stdio(&mut session)?,
        Some("schedule") => {
            skyhand_daemon::start()?;
            let res = skyhand_daemon::request(skyhand_daemon::Request::Schedule(
                args.get(1).context("Task required")?.clone(),
                value("--cron").context("Use --cron with a schedule")?,
            ))?;
            println!("{} schedules saved", res.schedules.len());
        }
        Some("run") => {
            session.task.goal = args.get(1).context("Task required")?.clone();
            session.task.brain = value("--brain").unwrap_or_default();
            if let Some(id) = value("--share-screen-with") {
                session.settings.consent.push(id);
            }
            println!("{}", session.run()?);
        }
        _ => println!(
            "{PRODUCT}\n  run <task> [--brain <id>] [--local-only] [--act]\n  schedule <task> --cron <expression>\n  brains | doctor | mcp [--http <port>] | --version"
        ),
    }
    Ok(())
}
