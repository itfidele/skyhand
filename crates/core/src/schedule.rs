use crate::{Mode, Task, store::Store};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Local, Timelike};
use std::{collections::BTreeSet, fs, path::PathBuf};
fn field(s: &str, low: u32, high: u32, n: u32) -> Result<bool> {
    let mut matches = false;
    for part in s.split(',') {
        let (base, step) = if let Some((b, k)) = part.split_once('/') {
            (b, k.parse::<u32>()?)
        } else {
            (part, 1)
        };
        let (lo, hi) = if base == "*" {
            (low, high)
        } else if let Some((a, b)) = base.split_once('-') {
            (a.parse()?, b.parse()?)
        } else {
            (base.parse()?, base.parse()?)
        };
        ensure!(
            step > 0 && lo >= low && hi <= high && lo <= hi,
            "Invalid range or step"
        );
        matches |= n >= lo && n <= hi && (n - lo).is_multiple_of(step)
    }
    Ok(matches)
}
fn due(expr: &str, t: DateTime<Local>) -> Result<bool> {
    if let Some(time) = expr.strip_prefix("time:") {
        let (h, m) = time.split_once(':').context("Use time:HH:MM")?;
        let h = h.parse::<u32>()?;
        let m = m.parse::<u32>()?;
        ensure!(h < 24 && m < 60, "Invalid time");
        return Ok(h == t.hour() && m == t.minute());
    }
    let parts = expr.split_whitespace().collect::<Vec<_>>();
    ensure!(parts.len() == 5, "Expected five cron fields");
    let m = field(parts[0], 0, 59, t.minute())?;
    let h = field(parts[1], 0, 23, t.hour())?;
    let d = field(parts[2], 1, 31, t.day())?;
    let mo = field(parts[3], 1, 12, t.month())?;
    let w = field(parts[4], 0, 6, t.weekday().num_days_from_sunday())?;
    Ok(m && h
        && mo
        && if parts[2] == "*" || parts[4] == "*" {
            d && w
        } else {
            d || w
        })
}
fn files(path: &str) -> Result<BTreeSet<String>> {
    let root = if let Some(p) = path.strip_prefix("~/") {
        dirs::home_dir().context("No home")?.join(p)
    } else {
        PathBuf::from(path)
    };
    ensure!(root.is_absolute(), "Use an absolute folder");
    Ok(fs::read_dir(root)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ty| ty.is_file()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect())
}
impl Store {
    pub fn schedules(&self) -> Result<Vec<(i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id,goal,expr FROM schedules ORDER BY id DESC")?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn schedule(&self, goal: &str, expr: &str) -> Result<i64> {
        ensure!(
            !goal.trim().is_empty() && goal.len() <= 8192,
            "Enter a task"
        );
        let seen = if let Some(path) = expr.strip_prefix("folder:") {
            serde_json::to_string(&files(path)?)?
        } else if let Some(app) = expr.strip_prefix("app:") {
            ensure!(!app.trim().is_empty(), "App name required");
            String::new()
        } else {
            due(expr, Local::now())?;
            String::new()
        };
        self.conn.execute(
            "INSERT INTO schedules(goal,expr,seen) VALUES(?,?,?)",
            (goal, expr, seen),
        )?;
        Ok(self.conn.last_insert_rowid())
    }
    pub fn unschedule(&self, id: i64) -> Result<()> {
        self.conn
            .execute("DELETE FROM schedules WHERE id=?", [id])?;
        Ok(())
    }
    pub fn tick(&self, app: &str) -> Result<()> {
        self.tick_with_app(|| app.to_owned())
    }
    /// Resolve the foreground app at most once, and only for an app trigger.
    pub fn tick_with_app(&self, app: impl FnOnce() -> String) -> Result<()> {
        self.at(app, Local::now())
    }
    fn at(&self, app: impl FnOnce() -> String, t: DateTime<Local>) -> Result<()> {
        let app = std::cell::LazyCell::new(app);
        for (id, goal, expr) in self.schedules()? {
            let seen: String =
                self.conn
                    .query_row("SELECT seen FROM schedules WHERE id=?", [id], |r| r.get(0))?;
            let (next, fire) = if let Some(path) = expr.strip_prefix("folder:") {
                let Ok(current) = files(path) else { continue };
                let old: BTreeSet<String> = serde_json::from_str(&seen)?;
                (
                    serde_json::to_string(&current)?,
                    current.difference(&old).next().is_some(),
                )
            } else if let Some(name) = expr.strip_prefix("app:") {
                if app.is_empty() {
                    continue;
                }
                (
                    app.to_string(),
                    !seen.is_empty() && name.eq_ignore_ascii_case(&app),
                )
            } else {
                if !due(&expr, t)? {
                    continue;
                }
                ((t.timestamp() / 60).to_string(), true)
            };
            if next == seen {
                continue;
            }
            let tx = self.conn.unchecked_transaction()?;
            if tx.execute(
                "UPDATE schedules SET seen=?1 WHERE id=?2 AND seen=?3",
                (&next, id, &seen),
            )? == 1
                && fire
            {
                self.enqueue(&Task {
                    goal,
                    mode: Mode::Control,
                    unattended: true,
                    ..Default::default()
                })?;
            }
            tx.commit()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    #[test]
    fn only_app_triggers_look_up_the_foreground_application() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        db.tick_with_app(|| panic!("no schedules")).unwrap();
        db.schedule("clock", "time:08:00").unwrap();
        db.tick_with_app(|| panic!("only timed schedules")).unwrap();
    }
    #[test]
    fn weekdays_dedup_and_app() {
        let db = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let t = Local.with_ymd_and_hms(2026, 12, 17, 8, 0, 22).unwrap();
        db.schedule("move", "0 8 * * 1-5").unwrap();
        db.schedule("test", "app:Finder").unwrap();
        db.at(|| "Mail".into(), t).unwrap();
        db.at(|| "Finder".into(), t).unwrap();
        db.at(|| "Finder".into(), t).unwrap();
        assert_eq!(db.list().unwrap().len(), 2);
        assert!(!due("0 8 * * 1-5", t + chrono::Duration::days(2)).unwrap());
        assert!(due("time:08:00", t).unwrap());
        assert!(due("*/0 * * * *", t).is_err());
    }
}
