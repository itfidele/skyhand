use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// Resolve the data location without creating it. Used by installer probes.
pub fn home_path() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("SKYHAND_HOME") {
        ensure!(!home.is_empty(), "SKYHAND_HOME cannot be empty");
        return Ok(PathBuf::from(home));
    }
    let dir = dirs::data_local_dir().context("App data unavailable")?;
    Ok(dir.join(APP_ID))
}

pub fn home() -> Result<PathBuf> {
    let root = home_path()?;
    prepare_home(&root)?;
    Ok(root)
}

fn prepare_home(root: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(root)?;
    #[cfg(unix)]
    verify_private_home(root)?;
    Ok(())
}
#[cfg(unix)]
fn verify_private_home(root: &Path) -> Result<()> {
    // The socket grants access to task text and approvals. A pre-existing
    // directory must be private too, including a custom SKYHAND_HOME.
    use std::os::unix::fs::MetadataExt;
    let meta = root.symlink_metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    let user = unsafe { libc::geteuid() };
    ensure!(
        meta.is_dir() && meta.uid() == user && meta.mode() & 0o077 == 0,
        "Skyhand requires a private data directory owned by you (mode 0700): {}",
        root.display()
    );
    Ok(())
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Settings {
    pub local_only: bool,
    /// The user explicitly chose to remember interactive control consent.
    /// OS permissions, app restrictions and exact action approvals are separate.
    pub remember_control: bool,
    pub consent: Vec<String>,
    pub order: Vec<String>,
    pub pinned: String,
    pub speed: f32,
    /// Appearance, dispatch pacing and observation speed are independent.
    pub pace_ms: u64,
    pub fast: bool,
    pub openai_fast: bool,
    pub move_pointer: bool,
    pub shortcut: u8,
    pub live_screen: bool,
    pub live_desktop: bool,
    pub live_audio: bool,
    pub policy: Policy,
    pub idle: u64,
    pub setup: bool,
    pub login: bool,
    pub router: bool,
    /// Read results aloud.
    pub voice: bool,
    /// The microphone to use. Empty for the system's choice.
    pub microphone: String,
    /// How easily a sound counts as speech, from 0 to 1.
    pub sensitivity: f32,
    pub spend: f64,
    pub sort_pdfs: bool,
    /// Skills that a model may read, by folder.
    pub skills: Vec<String>,
    /// MCP servers that a model may use, by ID.
    pub servers: Vec<String>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            local_only: false,
            remember_control: false,
            consent: vec![],
            order: vec![],
            pinned: COMMANDS.into(),
            speed: 1.,
            pace_ms: 0,
            fast: false,
            openai_fast: false,
            move_pointer: false,
            shortcut: 0,
            live_screen: false,
            live_desktop: false,
            live_audio: false,
            policy: Policy::default(),
            idle: 60,
            setup: false,
            login: false,
            router: false,
            voice: false,
            microphone: String::new(),
            sensitivity: 0.5,
            spend: 1.,
            sort_pdfs: false,
            skills: vec![],
            servers: vec![],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: i64,
    pub task: Task,
    pub state: String,
    /// Unix milliseconds, strictly increasing per task even for same-tick writes.
    pub updated: i64,
}
pub struct Store {
    pub conn: Connection,
}
impl Store {
    pub fn open() -> Result<Self> {
        Self::init(Connection::open(home()?.join("tasks.sqlite3"))?)
    }
    pub fn init(conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(4))?;
        conn.execute_batch("PRAGMA journal_mode=WAL;
 CREATE TABLE IF NOT EXISTS settings(id INTEGER PRIMARY KEY,data TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS tasks(id INTEGER PRIMARY KEY AUTOINCREMENT,data TEXT NOT NULL,state TEXT NOT NULL,updated INTEGER NOT NULL DEFAULT(unixepoch()));
 CREATE TABLE IF NOT EXISTS audit(task INTEGER,stamp INTEGER DEFAULT(unixepoch()),message TEXT NOT NULL);
 CREATE TRIGGER IF NOT EXISTS task_revision AFTER UPDATE OF data,state ON tasks
 BEGIN
   UPDATE tasks SET updated=MAX(OLD.updated+1, CAST(unixepoch('subsec')*1000 AS INTEGER)) WHERE id=NEW.id;
 END;")?;
        if conn.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? == 0 {
            // Preserve the age of existing requests, invalidate old notification
            // tokens and make the conversion safe when UI and daemon start together.
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                UPDATE tasks SET updated=updated*1000 WHERE updated<100000000000;
                PRAGMA user_version=1;
                COMMIT;",
            )?;
        }
        Ok(Self { conn })
    }
    pub fn settings(&self) -> Result<Settings> {
        let s: Option<String> = self
            .conn
            .query_row("SELECT data FROM settings WHERE id=1", [], |r| r.get(0))
            .optional()?;
        Ok(s.map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default())
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO settings VALUES(1,?)",
            [serde_json::to_string(&s)?],
        )?;
        Ok(())
    }
    /// Commit the explicit control choice before an OS permission prompt can
    /// restart the app. Only an existing profile can accept this choice.
    pub fn save_control_choice(enabled: bool) -> Result<()> {
        Self::save_control_choice_in(&home_path()?, enabled)
    }
    fn save_control_choice_in(root: &Path, enabled: bool) -> Result<()> {
        #[cfg(unix)]
        verify_private_home(root)?;
        let conn = Connection::open_with_flags(
            root.join("tasks.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(150))?;
        ensure!(
            conn.execute(
                "UPDATE settings SET data=json_set(data,'$.remember_control',json(?))
                 WHERE id=1 AND json_type(data)='object'",
                [if enabled { "true" } else { "false" }],
            )? == 1,
            "Skyhand preferences are missing or invalid"
        );
        Ok(())
    }
    /// A queued preference snapshot may predate a grant or revocation.
    /// Exclude that field from the update in the same SQLite statement.
    pub fn save_preferences(&self, prefs: &Settings) -> Result<()> {
        ensure!(
            self.conn.execute(
                "UPDATE settings SET data=json_patch(data,json_remove(?,'$.remember_control'))
                 WHERE id=1 AND json_type(data)='object'",
                [serde_json::to_string(prefs)?],
            )? == 1,
            "Skyhand preferences are missing or invalid"
        );
        Ok(())
    }
    /// Whether an emergency stop is on. It also holds after a restart.
    pub fn locked(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE id=2)",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn lock(&self, on: bool) -> Result<()> {
        self.conn.execute(
            if on {
                "INSERT OR REPLACE INTO settings VALUES(2,'emergency stop')"
            } else {
                "DELETE FROM settings WHERE id=2"
            },
            [],
        )?;
        Ok(())
    }
    pub fn enqueue(&self, t: &Task) -> Result<i64> {
        ensure!(
            !t.goal.trim().is_empty() && t.goal.len() <= 8192,
            "Enter a task"
        );
        if let Some(region) = &t.region {
            region.validate()?;
        }
        self.conn.execute(
            "INSERT INTO tasks(data,state,updated) VALUES(?,'queued',CAST(unixepoch('subsec')*1000 AS INTEGER))",
            [serde_json::to_string(t)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
    /// A late worker response must never revive work the user already stopped.
    pub fn checkpoint(&self, id: i64, t: &Task, state: &str) -> Result<()> {
        ensure!(
            self.conn.execute(
                "UPDATE tasks SET data=?,state=? WHERE id=? AND state='running'",
                params![serde_json::to_string(t)?, state, id]
            )? == 1,
            "Task is no longer running"
        );
        Ok(())
    }
    pub fn get(&self, id: i64) -> Result<Record> {
        let (data, state, updated): (String, String, i64) = self.conn.query_row(
            "SELECT data,state,updated FROM tasks WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut task: Task = serde_json::from_str(&data)?;
        // A stop or expiry can change just the row state, leaving the original
        // JSON intact. Never offer a previous reply as a new presentation.
        if !task.can_present(&state) || task.presentation.as_ref().is_some_and(|p| !p.fresh()) {
            task.presentation = None;
        }
        Ok(Record {
            id,
            task,
            state,
            updated,
        })
    }
    pub fn list(&self) -> Result<Vec<Record>> {
        let mut stmt=self.conn.prepare("SELECT id FROM tasks ORDER BY state IN ('question','approval','running','paused','queued','approved','restart') DESC,id DESC LIMIT 100")?;
        stmt.query_map([], |r| r.get(0))?
            .map(|id| self.get(id?))
            .collect()
    }
    pub fn log(&self, id: i64, message: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit(task,message) VALUES(?,?)",
            params![id, message],
        )?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_is_opt_in_for_new_and_existing_profiles() -> Result<()> {
        let db = Store::init(Connection::open_in_memory()?)?;
        assert!(!db.settings()?.remember_control);
        db.conn.execute(
            "INSERT INTO settings(id,data) VALUES(1,?)",
            [r#"{"voice":true}"#],
        )?;
        let mut old = db.settings()?;
        assert!(!old.remember_control && old.voice);
        for enabled in [true, false] {
            old.remember_control = enabled;
            db.save_settings(&old)?;
            let saved = db.settings()?;
            assert_eq!(saved.remember_control, enabled);
            assert!(saved.voice && saved.consent.is_empty());
        }
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn control_choice_survives_reopen_and_stale_preference_writes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("profile");
        prepare_home(&root)?;
        let open = || Store::init(Connection::open(root.join("tasks.sqlite3"))?);
        let db = open()?;
        db.conn.execute(
            "INSERT INTO settings(id,data) VALUES(1,?)",
            [r#"{"voice":true,"consent":["local"],"future":{"option":4}}"#],
        )?;
        db.lock(true)?;
        let mut queued = db.settings()?;
        drop(db);
        for enabled in [true, false] {
            assert_ne!(queued.remember_control, enabled);
            Store::save_control_choice_in(&root, enabled)?;
            let db = open()?;
            let saved = db.settings()?;
            assert_eq!(saved.remember_control, enabled);
            assert!(saved.voice && saved.consent == ["local"]);
            queued.speed += 0.25;
            db.save_preferences(&queued)?;
            drop(db);
            let db = open()?;
            queued = db.settings()?;
            assert_eq!(queued.remember_control, enabled);
            assert_eq!(queued.speed, saved.speed + 0.25);
            assert!(db.locked()?);
            let future: i64 = db.conn.query_row(
                "SELECT json_extract(data,'$.future.option') FROM settings WHERE id=1",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(future, 4);
        }
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn control_choice_never_creates_missing_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("profile");
        let path = root.join("tasks.sqlite3");
        prepare_home(&root)?;
        assert!(Store::save_control_choice_in(&root, true).is_err());
        assert!(!path.exists());
        let db = Store::init(Connection::open(&path)?)?;
        assert!(Store::save_control_choice_in(&root, true).is_err());
        assert!(db.save_preferences(&Settings::default()).is_err());
        let count: i64 = db
            .conn
            .query_row("SELECT count(*) FROM settings", [], |row| row.get(0))?;
        assert_eq!(count, 0);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn busy_profile_does_not_queue_a_late_grant() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("profile");
        prepare_home(&root)?;
        let db = Store::init(Connection::open(root.join("tasks.sqlite3"))?)?;
        db.save_settings(&Settings::default())?;
        db.conn.execute_batch("BEGIN IMMEDIATE")?;
        let failure = Store::save_control_choice_in(&root, true).unwrap_err();
        assert_eq!(
            failure
                .downcast_ref::<rusqlite::Error>()
                .and_then(rusqlite::Error::sqlite_error_code),
            Some(rusqlite::ErrorCode::DatabaseBusy)
        );
        db.conn.execute_batch("COMMIT")?;
        assert!(!db.settings()?.remember_control);
        Store::save_control_choice_in(&root, true)?;
        assert!(db.settings()?.remember_control);
        Ok(())
    }
    #[test]
    fn checkpoints() {
        let db = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut task = Task {
            goal: "find dark mode".into(),
            ..Default::default()
        };
        let id = db.enqueue(&task).unwrap();
        task.steps.push("inspected".into());
        db.conn
            .execute("UPDATE tasks SET state='running'", [])
            .unwrap();
        let running = db.get(id).unwrap().updated;
        db.checkpoint(id, &task, "paused").unwrap();
        assert!(db.get(id).unwrap().updated > running);
        assert!(db.checkpoint(id, &task, "running").is_err());
        assert_eq!(db.list().unwrap()[0].task.steps, task.steps);
        assert_eq!(db.get(id).unwrap().state, "paused");
        let mut prefs = db.settings().unwrap();
        assert_eq!(prefs.idle, 60);
        prefs.local_only = true;
        db.save_settings(&prefs).unwrap();
        assert!(db.settings().unwrap().local_only);
        // The emergency stop is separate, so saving preferences cannot clear it.
        assert!(!db.locked().unwrap());
        db.lock(true).unwrap();
        db.lock(true).unwrap();
        db.save_settings(&Settings::default()).unwrap();
        assert!(db.locked().unwrap());
        db.lock(false).unwrap();
        assert!(!db.locked().unwrap() && !db.settings().unwrap().local_only);
    }
    #[cfg(unix)]
    #[test]
    fn requires_private_home() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        prepare_home(&root).unwrap();
        let link = dir.path().join("link");
        symlink(&root, &link).unwrap();
        assert!(prepare_home(&link).is_err());
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(prepare_home(&root).is_err());
    }
}
