//! SQLite persistence: jobs, run summaries, and failed/extra items.
//!
//! Full per-file action lists are NOT persisted (a migration can produce millions);
//! only failed and extra items are written, in one batched transaction per run.

use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{config::DbConfig, params, Connection, OptionalExtension};

use crate::model::{ActionClass, ActionItem, AppSettings, Job, Migration, RunKind, RunSummary, SmbCredential};

pub struct Store {
    conn: Mutex<Connection>,
}

type R<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

/// Called before a database's tables are created. No tables but data pages, or no tables but a
/// non-empty `-wal`, means the schema page could not be read (the main file and its `-wal` are
/// out of step, as in the 2026-12-07 loss). Creating tables then writes an empty database over
/// what is left, so fail instead and leave the files as they are for recovery. A new database
/// has at most one page and an empty or missing `-wal`.
pub(crate) fn refuse_blank_over_data(conn: &Connection) -> R<()> {
    let tables: i64 = conn.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table'", [], |r| r.get(0)).map_err(e)?;
    if tables > 0 {
        return Ok(());
    }
    // page_count reads page 1's header, so it says 1 when page 1 is the empty shell.
    let pages: i64 = conn.query_row("PRAGMA page_count", [], |r| r.get(0)).map_err(e)?;
    let path = conn.path().filter(|p| !p.is_empty()).map(str::to_string);
    let wal = path.as_ref().and_then(|p| std::fs::metadata(format!("{p}-wal")).ok()).map_or(0, |m| m.len());
    if pages > 1 || wal > 0 {
        // Closing must not checkpoint this view into the main file either.
        let _ = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
        return Err(format!(
            "{} has data but no readable tables. Syncdeck stopped instead of setting up an empty \
             database over it. Close any other program using it, keep a copy of the .db and .db-wal \
             files, and start Syncdeck again.",
            path.as_deref().unwrap_or("The database")
        ));
    }
    Ok(())
}

/// Copies the write-ahead log into the main database file. Syncdeck is usually stopped without
/// closing the database (dev restarts, crashes, shutdown), so without this the main file stays
/// an empty shell and every row lives only in the `-wal` file. Passive: never waits on other
/// connections; whatever they still need stays in the log.
pub(crate) fn checkpoint(conn: &Connection) {
    match conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))) {
        Ok((log, done)) if done < log => log::info!("checkpoint: {done} of {log} WAL frames copied, rest in use"),
        Ok(_) => {}
        Err(err) => log::warn!("checkpoint failed: {err}"),
    }
}

impl Store {
    pub fn open(path: &Path) -> R<Self> {
        let conn = Connection::open(path).map_err(e)?;
        let store = Self::init(conn)?;
        checkpoint(&store.conn.lock());
        Ok(store)
    }

    pub fn open_in_memory() -> R<Self> {
        Self::init(Connection::open_in_memory().map_err(e)?)
    }

    fn init(conn: Connection) -> R<Self> {
        refuse_blank_over_data(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS runs (
                id TEXT PRIMARY KEY,
                job_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                started_at TEXT NOT NULL,
                json TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS runs_job ON runs(job_id, started_at DESC);
             CREATE INDEX IF NOT EXISTS runs_started ON runs(started_at DESC);
             CREATE TABLE IF NOT EXISTS run_items (
                run_id TEXT NOT NULL,
                cls INTEGER NOT NULL,
                path TEXT NOT NULL,
                size INTEGER NOT NULL,
                error INTEGER,
                message TEXT
             );
             CREATE INDEX IF NOT EXISTS run_items_run ON run_items(run_id, cls);
             CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS migrations (
                id TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
             );",
        )
        .map_err(e)?;
        Ok(Store { conn: Mutex::new(conn) })
    }

    /// App settings; defaults when never saved or unreadable.
    pub fn settings(&self) -> AppSettings {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM settings WHERE key='app'", [], |r| r.get(0)).optional().ok().flatten();
        s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> R<()> {
        let json = serde_json::to_string(settings).map_err(e)?;
        self.conn
            .lock()
            .execute("INSERT INTO settings(key,json) VALUES('app',?1) ON CONFLICT(key) DO UPDATE SET json=excluded.json", [json])
            .map_err(e)?;
        Ok(())
    }

    /// Saved SMB credentials (no passwords: those are in Credential Manager).
    pub fn smb_credentials(&self) -> Vec<SmbCredential> {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM settings WHERE key='smb'", [], |r| r.get(0)).optional().ok().flatten();
        s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save_smb_credentials(&self, v: &[SmbCredential]) -> R<()> {
        // has_password is derived on read; never persist it.
        let clean: Vec<SmbCredential> = v.iter().map(|c| SmbCredential { has_password: false, ..c.clone() }).collect();
        let json = serde_json::to_string(&clean).map_err(e)?;
        self.conn
            .lock()
            .execute("INSERT INTO settings(key,json) VALUES('smb',?1) ON CONFLICT(key) DO UPDATE SET json=excluded.json", [json])
            .map_err(e)?;
        Ok(())
    }

    pub fn save_job(&self, job: &Job) -> R<()> {
        // last_run / last_preview / next_run_at are derived on read.
        let mut j = job.clone();
        j.last_run = None;
        j.last_preview = None;
        j.next_run_at = None;
        let json = serde_json::to_string(&j).map_err(e)?;
        self.conn
            .lock()
            .execute(
                "INSERT INTO jobs(id,json,created_at,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET json=excluded.json, updated_at=excluded.updated_at",
                params![j.id, json, j.created_at, j.updated_at],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn jobs(&self) -> R<Vec<Job>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT json FROM jobs ORDER BY created_at").map_err(e)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?;
        let mut v = Vec::new();
        for r in rows {
            let s = r.map_err(e)?;
            match serde_json::from_str::<Job>(&s) {
                Ok(j) => v.push(j),
                Err(err) => log::warn!("skipping unreadable job: {err}"),
            }
        }
        Ok(v)
    }

    pub fn job(&self, id: &str) -> R<Option<Job>> {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM jobs WHERE id=?1", [id], |r| r.get(0)).optional().map_err(e)?;
        s.map(|s| serde_json::from_str(&s).map_err(e)).transpose()
    }

    pub fn delete_job(&self, id: &str) -> R<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction().map_err(e)?;
        tx.execute("DELETE FROM run_items WHERE run_id IN (SELECT id FROM runs WHERE job_id=?1)", [id]).map_err(e)?;
        tx.execute("DELETE FROM runs WHERE job_id=?1", [id]).map_err(e)?;
        tx.execute("DELETE FROM jobs WHERE id=?1", [id]).map_err(e)?;
        tx.commit().map_err(e)
    }

    pub fn save_migration(&self, m: &Migration) -> R<()> {
        let json = serde_json::to_string(m).map_err(e)?;
        self.conn
            .lock()
            .execute(
                "INSERT INTO migrations(id,json,created_at,updated_at) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(id) DO UPDATE SET json=excluded.json, updated_at=excluded.updated_at",
                params![m.id, json, m.created_at, m.updated_at],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn migrations(&self) -> R<Vec<Migration>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT json FROM migrations ORDER BY created_at").map_err(e)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?;
        let mut v = Vec::new();
        for r in rows {
            match serde_json::from_str::<Migration>(&r.map_err(e)?) {
                Ok(m) => v.push(m),
                Err(err) => log::warn!("skipping unreadable migration: {err}"),
            }
        }
        Ok(v)
    }

    pub fn migration(&self, id: &str) -> R<Option<Migration>> {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM migrations WHERE id=?1", [id], |r| r.get(0)).optional().map_err(e)?;
        s.map(|s| serde_json::from_str(&s).map_err(e)).transpose()
    }

    /// Removes the migration record only; its seed job stays.
    pub fn delete_migration(&self, id: &str) -> R<()> {
        self.conn.lock().execute("DELETE FROM migrations WHERE id=?1", [id]).map_err(e)?;
        Ok(())
    }

    pub fn save_run(&self, run: &RunSummary) -> R<()> {
        let json = serde_json::to_string(run).map_err(e)?;
        let kind = match run.kind {
            RunKind::Preview => "preview",
            RunKind::Execute => "execute",
        };
        self.conn
            .lock()
            .execute(
                "INSERT INTO runs(id,job_id,kind,started_at,json) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(id) DO UPDATE SET json=excluded.json",
                params![run.id, run.job_id, kind, run.started_at, json],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn run(&self, id: &str) -> R<Option<RunSummary>> {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM runs WHERE id=?1", [id], |r| r.get(0)).optional().map_err(e)?;
        s.map(|s| serde_json::from_str(&s).map_err(e)).transpose()
    }

    pub fn runs(&self, job_id: Option<&str>, kind: Option<RunKind>, limit: usize) -> R<Vec<RunSummary>> {
        let c = self.conn.lock();
        let kind_s = kind.map(|k| if k == RunKind::Preview { "preview" } else { "execute" });
        let mut st = c
            .prepare(
                "SELECT json FROM runs WHERE (?1 IS NULL OR job_id=?1) AND (?2 IS NULL OR kind=?2)
                 ORDER BY started_at DESC LIMIT ?3",
            )
            .map_err(e)?;
        let rows = st.query_map(params![job_id, kind_s, limit as i64], |r| r.get::<_, String>(0)).map_err(e)?;
        let mut v = Vec::new();
        for r in rows {
            if let Ok(run) = serde_json::from_str(&r.map_err(e)?) {
                v.push(run);
            }
        }
        Ok(v)
    }

    /// Batched insert of failed/extra items (one transaction, prepared statement).
    pub fn save_items(&self, run_id: &str, items: impl Iterator<Item = ActionItem>) -> R<usize> {
        let mut c = self.conn.lock();
        let tx = c.transaction().map_err(e)?;
        let mut n = 0;
        {
            let mut st = tx.prepare("INSERT INTO run_items(run_id,cls,path,size,error,message) VALUES(?1,?2,?3,?4,?5,?6)").map_err(e)?;
            for it in items {
                st.execute(params![run_id, it.cls as u8, it.path, it.size as i64, it.error, it.message]).map_err(e)?;
                n += 1;
            }
        }
        tx.commit().map_err(e)?;
        Ok(n)
    }

    pub fn items(&self, run_id: &str) -> R<Vec<ActionItem>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT cls,path,size,error,message FROM run_items WHERE run_id=?1 ORDER BY rowid").map_err(e)?;
        let rows = st
            .query_map([run_id], |r| {
                Ok(ActionItem {
                    cls: ActionClass::from_u8(r.get::<_, u8>(0)?).unwrap_or(ActionClass::Failed),
                    path: r.get(1)?,
                    size: r.get::<_, i64>(2)? as u64,
                    error: r.get(3)?,
                    message: r.get(4)?,
                })
            })
            .map_err(e)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(e)
    }

    /// Runs left "running" by a crash are marked failed at startup.
    pub fn fail_stale_runs(&self) -> R<()> {
        let stale: Vec<RunSummary> = self.runs(None, None, 10_000)?.into_iter().filter(|r| r.status == crate::model::RunStatus::Running).collect();
        for mut r in stale {
            r.status = crate::model::RunStatus::Failed;
            r.error = Some("The application exited while this run was in progress.".into());
            self.save_run(&r)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Job;

    fn job(id: &str) -> Job {
        let draft = crate::engine::robocopy::args::tests::job();
        Job { draft, id: id.into(), created_at: "a".into(), updated_at: "a".into(), last_run: None, last_preview: None, next_run_at: None }
    }

    #[test]
    fn migrations_roundtrip() {
        use crate::model::{MigrationChecklist, MigrationDraft};
        let s = Store::open_in_memory().unwrap();
        let draft = MigrationDraft {
            id: None,
            name: "Projects".into(),
            source_share: r"\\oldfs\Projects".into(),
            target_path: r"D:\Shares\Projects".into(),
            namespace_path: None,
            seed_job_id: Some("job_1".into()),
            checklist: MigrationChecklist { dfsr_healthy_override: Some(true), ..Default::default() },
        };
        let m = Migration { draft, id: "mig_1".into(), created_at: "a".into(), updated_at: "a".into(), dfsr_health: None, namespace_report: None, gpo_drive_report: None, share_plan: None, share_action: None, namespace_plan: None, namespace_actions: vec![] };
        s.save_migration(&m).unwrap();
        let back = s.migration("mig_1").unwrap().unwrap();
        assert_eq!(back.draft.seed_job_id.as_deref(), Some("job_1"));
        assert_eq!(back.draft.checklist.dfsr_healthy_override, Some(true));
        assert_eq!(s.migrations().unwrap().len(), 1);
        s.delete_migration("mig_1").unwrap();
        assert!(s.migration("mig_1").unwrap().is_none());
    }

    #[test]
    fn smb_credentials_roundtrip() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.smb_credentials().is_empty());
        let v = vec![
            SmbCredential { id: "a".into(), root: r"\\nas\share".into(), username: r"NAS\sync".into(), has_password: true },
            SmbCredential { id: "b".into(), root: r"\\fs01\data".into(), username: r"OLD\admin".into(), has_password: false },
        ];
        s.save_smb_credentials(&v).unwrap();
        let back = s.smb_credentials();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].root, v[0].root);
        assert_eq!(back[1].username, v[1].username);
        let raw: String = s.conn.lock().query_row("SELECT json FROM settings WHERE key='smb'", [], |r| r.get(0)).unwrap();
        assert!(!raw.contains("\"password\""), "{raw}");
        assert!(!raw.contains("\"hasPassword\":true"), "{raw}");
    }

    #[test]
    fn settings_default_then_round_trip() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.settings().run_in_background, "background mode is on by default");
        s.save_settings(&AppSettings { run_in_background: false }).unwrap();
        assert!(!s.settings().run_in_background);
        s.save_settings(&AppSettings { run_in_background: true }).unwrap();
        assert!(s.settings().run_in_background);
    }

    /// The 2026-12-07 loss: the main file was still the one-page shell written when WAL mode
    /// was switched on, the `-wal` held every row but not the schema page. Opening that must
    /// fail and leave the files alone, not create empty tables.
    #[test]
    fn refuses_to_set_up_tables_over_unreadable_data() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("live.db");
        let broken = t.path().join("broken.db");
        let c = Connection::open(&live).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        std::fs::copy(&live, &broken).unwrap(); // the empty one-page shell
        c.execute_batch(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, json TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO jobs VALUES ('job_1', '{}', 'a', 'a');
             PRAGMA wal_checkpoint(TRUNCATE);
             UPDATE jobs SET updated_at = 'b';", // a new log generation without the schema page
        )
        .unwrap();
        std::fs::copy(t.path().join("live.db-wal"), t.path().join("broken.db-wal")).unwrap();
        let wal_before = std::fs::read(t.path().join("broken.db-wal")).unwrap();

        let err = Store::open(&broken).err().expect("must refuse");
        assert!(err.contains("no readable tables"), "{err}");
        // Without the guard this opened fine and created empty tables over the data.
        assert_eq!(std::fs::read(t.path().join("broken.db-wal")).unwrap(), wal_before, "log left as it was");
        assert_eq!(std::fs::metadata(&broken).unwrap().len(), 4096, "main file left as it was");
    }

    #[test]
    fn new_and_existing_databases_open() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("s.db");
        Store::open(&p).unwrap().save_job(&job("job_1")).unwrap();
        assert_eq!(Store::open(&p).unwrap().jobs().unwrap().len(), 1);
    }

    /// After a hard kill the rows are only in the `-wal`; the next start moves them into the
    /// main file, so the main file alone (a copy, a backup tool) has the data.
    #[test]
    fn open_moves_logged_rows_into_the_main_file() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("s.db");
        let killed = Store::open(&p).unwrap(); // stays open, like a killed process's leftovers
        killed.save_job(&job("job_1")).unwrap();
        let _restarted = Store::open(&p).unwrap();
        let copy = t.path().join("copy.db");
        std::fs::copy(&p, &copy).unwrap(); // main file only, no -wal
        assert_eq!(Store::open(&copy).unwrap().jobs().unwrap().len(), 1);
    }
}
