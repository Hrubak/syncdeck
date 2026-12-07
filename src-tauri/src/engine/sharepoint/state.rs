//! Persistent state of the SharePoint engine (its own SQLite file, `sharepoint.db`):
//!
//! * `profiles`  connections (app registrations); secrets live in Credential Manager
//! * `items`     cached driveItems per library, kept current with Graph delta
//! * `delta`     the deltaLink per library
//! * `uploads`   what Syncdeck uploaded: local size+mtime and the resulting item id/eTag.
//!               SharePoint rewrites Office files after upload (property promotion), so
//!               their remote size and eTag change; while the local file still matches
//!               the record and the item is the same, the file is up to date.
//! * `sessions`  open upload sessions, so an interrupted large upload resumes

use std::collections::HashMap;
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};

use crate::model::SpProfile;

type R<T> = Result<T, String>;
fn e<E: std::fmt::Display>(x: E) -> String {
    x.to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteItem {
    pub id: String,
    pub parent: String,
    pub name: String,
    pub folder: bool,
    pub size: u64,
    /// fileSystemInfo.lastModifiedDateTime, Unix seconds
    pub mtime: i64,
    pub etag: String,
    pub ctag: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UploadRecord {
    pub item_id: String,
    pub local_size: u64,
    pub local_mtime: i64,
    pub etag: String,
}

#[derive(Debug, Clone)]
pub struct SessionRecord {
    pub url: String,
    pub local_size: u64,
    pub local_mtime: i64,
    pub expires: Option<String>,
}

pub struct SpState {
    conn: Mutex<Connection>,
}

impl SpState {
    pub fn open(path: &Path) -> R<Self> {
        let state = Self::init(Connection::open(path).map_err(e)?)?;
        crate::store::checkpoint(&state.conn.lock());
        Ok(state)
    }

    pub fn open_in_memory() -> R<Self> {
        Self::init(Connection::open_in_memory().map_err(e)?)
    }

    fn init(conn: Connection) -> R<Self> {
        crate::store::refuse_blank_over_data(&conn)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS profiles (id TEXT PRIMARY KEY, json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS items (
                drive TEXT NOT NULL, id TEXT NOT NULL, parent TEXT NOT NULL, name TEXT NOT NULL,
                folder INTEGER NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
                etag TEXT NOT NULL, ctag TEXT NOT NULL,
                PRIMARY KEY (drive, id));
             CREATE TABLE IF NOT EXISTS delta (drive TEXT PRIMARY KEY, link TEXT NOT NULL, root_id TEXT NOT NULL, updated TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS uploads (
                drive TEXT NOT NULL, path TEXT NOT NULL, item_id TEXT NOT NULL,
                local_size INTEGER NOT NULL, local_mtime INTEGER NOT NULL, etag TEXT NOT NULL,
                PRIMARY KEY (drive, path));
             CREATE TABLE IF NOT EXISTS sessions (
                drive TEXT NOT NULL, path TEXT NOT NULL, url TEXT NOT NULL,
                local_size INTEGER NOT NULL, local_mtime INTEGER NOT NULL, expires TEXT,
                PRIMARY KEY (drive, path));",
        )
        .map_err(e)?;
        Ok(SpState { conn: Mutex::new(conn) })
    }

    // ---- profiles ----

    pub fn profiles(&self) -> R<Vec<SpProfile>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT json FROM profiles ORDER BY rowid").map_err(e)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(e)?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|s| serde_json::from_str(&s).ok()).collect())
    }

    pub fn profile(&self, id: &str) -> R<Option<SpProfile>> {
        let c = self.conn.lock();
        let s: Option<String> = c.query_row("SELECT json FROM profiles WHERE id=?1", [id], |r| r.get(0)).optional().map_err(e)?;
        s.map(|s| serde_json::from_str(&s).map_err(e)).transpose()
    }

    pub fn save_profile(&self, p: &SpProfile) -> R<()> {
        let mut p = p.clone();
        p.has_credential = false;
        let json = serde_json::to_string(&p).map_err(e)?;
        self.conn.lock().execute("INSERT INTO profiles(id,json) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET json=excluded.json", params![p.id, json]).map_err(e)?;
        Ok(())
    }

    pub fn delete_profile(&self, id: &str) -> R<()> {
        self.conn.lock().execute("DELETE FROM profiles WHERE id=?1", [id]).map_err(e)?;
        Ok(())
    }

    // ---- delta cache ----

    /// (deltaLink, root item id)
    pub fn delta(&self, drive: &str) -> R<Option<(String, String)>> {
        self.conn.lock().query_row("SELECT link, root_id FROM delta WHERE drive=?1", [drive], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(e)
    }

    pub fn reset_drive(&self, drive: &str) -> R<()> {
        let c = self.conn.lock();
        c.execute("DELETE FROM items WHERE drive=?1", [drive]).map_err(e)?;
        c.execute("DELETE FROM delta WHERE drive=?1", [drive]).map_err(e)?;
        Ok(())
    }

    /// Apply one delta page (upserts and deletions) in a transaction.
    pub fn apply_delta(&self, drive: &str, upserts: &[RemoteItem], deletes: &[String]) -> R<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction().map_err(e)?;
        {
            let mut up = tx
                .prepare(
                    "INSERT INTO items(drive,id,parent,name,folder,size,mtime,etag,ctag) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                     ON CONFLICT(drive,id) DO UPDATE SET parent=excluded.parent,name=excluded.name,folder=excluded.folder,
                     size=excluded.size,mtime=excluded.mtime,etag=excluded.etag,ctag=excluded.ctag",
                )
                .map_err(e)?;
            for i in upserts {
                up.execute(params![drive, i.id, i.parent, i.name, i.folder as i32, i.size as i64, i.mtime, i.etag, i.ctag]).map_err(e)?;
            }
            let mut del = tx.prepare("DELETE FROM items WHERE drive=?1 AND id=?2").map_err(e)?;
            for id in deletes {
                del.execute(params![drive, id]).map_err(e)?;
            }
        }
        tx.commit().map_err(e)
    }

    pub fn set_delta(&self, drive: &str, link: &str, root_id: &str) -> R<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO delta(drive,link,root_id,updated) VALUES(?1,?2,?3,datetime('now'))
                 ON CONFLICT(drive) DO UPDATE SET link=excluded.link, root_id=excluded.root_id, updated=excluded.updated",
                params![drive, link, root_id],
            )
            .map_err(e)?;
        Ok(())
    }

    /// Record an item we created/changed ourselves, so the cache is right before the next delta.
    pub fn upsert_item(&self, drive: &str, i: &RemoteItem) -> R<()> {
        self.apply_delta(drive, std::slice::from_ref(i), &[])
    }

    pub fn remove_item(&self, drive: &str, id: &str) -> R<()> {
        self.apply_delta(drive, &[], &[id.to_string()])
    }

    pub fn items(&self, drive: &str) -> R<HashMap<String, RemoteItem>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT id,parent,name,folder,size,mtime,etag,ctag FROM items WHERE drive=?1").map_err(e)?;
        let rows = st
            .query_map([drive], |r| {
                Ok(RemoteItem {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    name: r.get(2)?,
                    folder: r.get::<_, i32>(3)? != 0,
                    size: r.get::<_, i64>(4)? as u64,
                    mtime: r.get(5)?,
                    etag: r.get(6)?,
                    ctag: r.get(7)?,
                })
            })
            .map_err(e)?;
        let mut m = HashMap::new();
        for r in rows {
            let r = r.map_err(e)?;
            m.insert(r.id.clone(), r);
        }
        Ok(m)
    }

    // ---- upload records ----

    pub fn uploads(&self, drive: &str) -> R<HashMap<String, UploadRecord>> {
        let c = self.conn.lock();
        let mut st = c.prepare("SELECT path,item_id,local_size,local_mtime,etag FROM uploads WHERE drive=?1").map_err(e)?;
        let rows = st
            .query_map([drive], |r| Ok((r.get::<_, String>(0)?, UploadRecord { item_id: r.get(1)?, local_size: r.get::<_, i64>(2)? as u64, local_mtime: r.get(3)?, etag: r.get(4)? })))
            .map_err(e)?;
        rows.collect::<Result<HashMap<_, _>, _>>().map_err(e)
    }

    /// `path`: lower-cased path from the library root.
    pub fn set_upload(&self, drive: &str, path: &str, r: &UploadRecord) -> R<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO uploads(drive,path,item_id,local_size,local_mtime,etag) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(drive,path) DO UPDATE SET item_id=excluded.item_id,local_size=excluded.local_size,local_mtime=excluded.local_mtime,etag=excluded.etag",
                params![drive, path, r.item_id, r.local_size as i64, r.local_mtime, r.etag],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn delete_upload(&self, drive: &str, path: &str) -> R<()> {
        self.conn.lock().execute("DELETE FROM uploads WHERE drive=?1 AND path=?2", params![drive, path]).map_err(e)?;
        Ok(())
    }

    // ---- resumable sessions ----

    pub fn session(&self, drive: &str, path: &str) -> R<Option<SessionRecord>> {
        self.conn
            .lock()
            .query_row("SELECT url,local_size,local_mtime,expires FROM sessions WHERE drive=?1 AND path=?2", params![drive, path], |r| {
                Ok(SessionRecord { url: r.get(0)?, local_size: r.get::<_, i64>(1)? as u64, local_mtime: r.get(2)?, expires: r.get(3)? })
            })
            .optional()
            .map_err(e)
    }

    pub fn set_session(&self, drive: &str, path: &str, s: &SessionRecord) -> R<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO sessions(drive,path,url,local_size,local_mtime,expires) VALUES(?1,?2,?3,?4,?5,?6)
                 ON CONFLICT(drive,path) DO UPDATE SET url=excluded.url,local_size=excluded.local_size,local_mtime=excluded.local_mtime,expires=excluded.expires",
                params![drive, path, s.url, s.local_size as i64, s.local_mtime, s.expires],
            )
            .map_err(e)?;
        Ok(())
    }

    pub fn delete_session(&self, drive: &str, path: &str) -> R<()> {
        self.conn.lock().execute("DELETE FROM sessions WHERE drive=?1 AND path=?2", params![drive, path]).map_err(e)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, parent: &str, name: &str) -> RemoteItem {
        RemoteItem { id: id.into(), parent: parent.into(), name: name.into(), folder: false, size: 1, mtime: 0, etag: "e".into(), ctag: "c".into() }
    }

    #[test]
    fn delta_apply_and_records() {
        let s = SpState::open_in_memory().unwrap();
        s.apply_delta("d", &[item("1", "r", "a"), item("2", "r", "b")], &[]).unwrap();
        s.apply_delta("d", &[item("1", "r", "a2")], &["2".into()]).unwrap();
        let m = s.items("d").unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m["1"].name, "a2");
        let r = UploadRecord { item_id: "1".into(), local_size: 5, local_mtime: 9, etag: "x".into() };
        s.set_upload("d", "folder/a2", &r).unwrap();
        assert_eq!(s.uploads("d").unwrap()["folder/a2"], r);
        s.set_delta("d", "link", "r").unwrap();
        assert_eq!(s.delta("d").unwrap(), Some(("link".into(), "r".into())));
        s.reset_drive("d").unwrap();
        assert!(s.items("d").unwrap().is_empty());
    }
}
