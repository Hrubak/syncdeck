//! SQLite persistence: jobs, run summaries, and failed/extra items.
//!
//! Full per-file action lists are NOT persisted (a migration can produce millions);
//! only failed and extra items are written, in one batched transaction per run.

use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};

use crate::model::{ActionClass, ActionItem, Job, RunKind, RunSummary};

pub struct Store {
    conn: Mutex<Connection>,
}

type R<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

impl Store {
    pub fn open(path: &Path) -> R<Self> {
        let conn = Connection::open(path).map_err(e)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> R<Self> {
        Self::init(Connection::open_in_memory().map_err(e)?)
    }

    fn init(conn: Connection) -> R<Self> {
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
             CREATE INDEX IF NOT EXISTS run_items_run ON run_items(run_id, cls);",
        )
        .map_err(e)?;
        Ok(Store { conn: Mutex::new(conn) })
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
