//! The emergency stop. The shortcut works in every Skyhand process that can
//! send input. The saved lock keeps them all stopped, also after a restart,
//! until the user turns control back on in the app.
use anyhow::{Result, ensure};
use skyhand_core::{safety::Arbiter, store::Store};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    time::Duration,
};

pub const EMERGENCY: &str = "Emergency stop is on. Open Skyhand and turn control back on.";

struct Guard {
    driver: Arbiter,
    /// Emergency stops already saved. A newer one is never cleared by mistake.
    saved: AtomicU64,
}
static GUARD: OnceLock<Result<Guard, String>> = OnceLock::new();

fn guard() -> Option<&'static Guard> {
    GUARD.get()?.as_ref().ok()
}

/// The input monitor of this process, started on first use.
pub fn monitor() -> Result<Arbiter> {
    // Permission can be granted while the daemon stays alive. Avoid caching
    // an initial denial, and re-check before reusing a previous monitor.
    ensure!(
        skyhand_actuation::monitoring_permission(),
        "Input Monitoring is required for Control mode"
    );
    initialize(
        &GUARD,
        |driver| {
            let copy = driver.clone();
            // Keep the callback short. The system disables slow input taps.
            use skyhand_actuation::Input;
            skyhand_actuation::monitor(move |event| match event {
                Input::Stop => copy.halt(),
                Input::Mouse => copy.mouse_input(),
                Input::Button { index, down } => copy.mouse_button(index, down),
                Input::Other => copy.interrupt(false),
            })
        },
        || {
            std::thread::spawn(watch);
        },
    )
}

fn initialize(
    guard: &OnceLock<Result<Guard, String>>,
    install: impl FnOnce(&Arbiter) -> Result<()>,
    start_watcher: impl FnOnce(),
) -> Result<Arbiter> {
    let guard = guard
        .get_or_init(|| {
            let driver = Arbiter::default();
            #[cfg(not(target_os = "macos"))]
            install(&driver).map_err(|e| e.to_string())?;
            start_watcher();
            Ok(Guard {
                driver,
                saved: AtomicU64::new(0),
            })
        })
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    // The macOS event tap can be lost independently of the process. A new
    // task may restore it, but must retain every stop and the single watcher.
    #[cfg(target_os = "macos")]
    install(&guard.driver)?;
    Ok(guard.driver.clone())
}

/// Whether the shortcut was pressed in this process and not yet cleared.
pub fn halted() -> bool {
    guard().is_some_and(|g| g.driver.halted())
}

/// Stop all input until `reactivate`.
pub fn halt(db: &Store) -> Result<()> {
    if let Some(guard) = guard() {
        guard.driver.halt();
    }
    db.lock(true)
}

/// Only for an explicit choice by the user on this computer.
pub fn reactivate(db: &Store) -> Result<()> {
    db.lock(false)?;
    if let Some(guard) = guard() {
        guard.driver.reactivate(guard.saved.load(SeqCst));
    }
    Ok(())
}

fn watch() {
    let mut db = None;
    let mut tick = 0_u64;
    loop {
        std::thread::sleep(Duration::from_millis(40));
        tick += 1;
        let Some(guard) = guard() else { continue };
        if db.is_none() {
            db = Store::open().ok();
        }
        if let Some(open) = &db
            && follow(guard, open, tick.is_multiple_of(25)).is_err()
        {
            db = None;
        }
    }
}

/// Save a new emergency stop. Once a second, follow a change that another
/// process saved.
fn follow(guard: &Guard, db: &Store, poll: bool) -> Result<()> {
    let pressed = guard.driver.halts();
    if pressed > guard.saved.load(SeqCst) {
        db.lock(true)?;
        guard.saved.store(pressed, SeqCst);
    } else if poll {
        match (db.locked()?, guard.driver.halted()) {
            (true, false) => {
                guard.driver.halt();
                guard.saved.store(guard.driver.halts(), SeqCst);
            }
            (false, true) => guard.driver.reactivate(pressed),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn tap_retry_uses_one_watcher_and_preserves_emergency_stops() {
        let guard = OnceLock::new();
        let watchers = AtomicU64::new(0);
        let watch = || {
            watchers.fetch_add(1, SeqCst);
        };
        let install = |driver: &Arbiter| {
            driver.halt();
            anyhow::bail!("Tap unavailable")
        };
        assert!(initialize(&guard, install, watch).is_err());
        let first = initialize(&guard, |_| Ok(()), watch).unwrap();
        assert!(first.halted());
        first.halt();
        let second = initialize(&guard, |_| Ok(()), watch).unwrap();
        assert_eq!(second.halts(), 2);
        assert_eq!(watchers.load(SeqCst), 1);
    }

    #[test]
    fn processes_agree_and_a_new_press_is_never_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks.sqlite3");
        let open = || Store::init(rusqlite::Connection::open(&path).unwrap()).unwrap();
        let process = || Guard {
            driver: Arbiter::default(),
            saved: AtomicU64::new(0),
        };
        let (agent, client) = (process(), process());
        let (first, second) = (open(), open());
        // Pressed in one process, seen by the other.
        agent.driver.halt();
        follow(&agent, &first, false).unwrap();
        assert!(second.locked().unwrap());
        follow(&client, &second, true).unwrap();
        assert!(client.driver.halted());
        // Turned back on, and pressed again before this process noticed.
        first.lock(false).unwrap();
        client.driver.halt();
        follow(&client, &second, true).unwrap();
        assert!(client.driver.halted() && first.locked().unwrap());
        // Turned back on for good.
        first.lock(false).unwrap();
        for (guard, db) in [(&agent, &first), (&client, &second)] {
            follow(guard, db, true).unwrap();
            assert!(!guard.driver.halted());
        }
        assert!(!second.locked().unwrap());
    }
}
