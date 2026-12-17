use super::*;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::PathBuf;
pub fn home() -> Result<PathBuf> {
    let root = if let Some(home) = std::env::var_os("SKYHAND_HOME") {
        PathBuf::from(home)
    } else {
        dirs::data_local_dir()
            .context("App data unavailable")?
            .join("com.nexttek.skyhand")
    };
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&root)?;
    Ok(root)
}
#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Settings {
    pub local_only: bool,
    pub consent: Vec<String>,
    pub order: Vec<String>,
    pub pinned: String,
    pub speed: f32,
    pub policy: Policy,
    pub idle: u64,
    pub setup: bool,
    pub login: bool,
    pub router: bool,
    pub voice: bool,
    pub spend: f64,
    pub sort_pdfs: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            local_only: false,
            consent: vec![],
            order: vec![],
            pinned: String::new(),
            speed: 1.,
            policy: Policy::default(),
            idle: 60,
            setup: false,
            login: false,
            router: false,
            voice: false,
            spend: 1.,
            sort_pdfs: false,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: i64,
    pub task: Task,
    pub state: String,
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
 CREATE TABLE IF NOT EXISTS audit(task INTEGER,stamp INTEGER DEFAULT(unixepoch()),message TEXT NOT NULL);")?;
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
    pub fn enqueue(&self, t: &Task) -> Result<i64> {
        ensure!(
            !t.goal.trim().is_empty() && t.goal.len() <= 8192,
            "Enter a task"
        );
        self.conn.execute(
            "INSERT INTO tasks(data,state) VALUES(?,'queued')",
            [serde_json::to_string(t)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
    pub fn save(&self, id: i64, t: &Task, state: &str) -> Result<()> {
        ensure!(
            self.conn.execute(
                "UPDATE tasks SET data=?,state=?,updated=unixepoch() WHERE id=?",
                params![serde_json::to_string(t)?, state, id]
            )? == 1,
            "Unknown task"
        );
        Ok(())
    }
    pub fn get(&self, id: i64) -> Result<Record> {
        let (data, state, updated): (String, String, i64) = self.conn.query_row(
            "SELECT data,state,updated FROM tasks WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(Record {
            id,
            task: serde_json::from_str(&data)?,
            state,
            updated,
        })
    }
    pub fn list(&self) -> Result<Vec<Record>> {
        let mut stmt=self.conn.prepare("SELECT id FROM tasks ORDER BY state IN ('approval','running','paused','queued') DESC,id DESC LIMIT 100")?;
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
    fn checkpoints() {
        let db = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut task = Task {
            goal: "find dark mode".into(),
            ..Default::default()
        };
        let id = db.enqueue(&task).unwrap();
        task.steps.push("inspected".into());
        db.save(id, &task, "paused").unwrap();
        assert_eq!(db.list().unwrap()[0].task.steps, task.steps);
        assert_eq!(db.get(id).unwrap().state, "paused");
        let mut prefs = db.settings().unwrap();
        assert_eq!(prefs.idle, 60);
        prefs.local_only = true;
        db.save_settings(&prefs).unwrap();
        assert!(db.settings().unwrap().local_only);
    }
}
