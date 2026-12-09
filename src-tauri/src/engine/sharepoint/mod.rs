//! SharePoint engine: one-way upload from a local/UNC folder to a SharePoint document
//! library folder over Microsoft Graph. Implements the same `SyncEngine` contract as
//! robocopy, so runs, progress, history and the UI work unchanged.
//!
//! A run:
//!   1. Library state: drive-root delta (incremental after the first run) into a local
//!      cache (`state.rs`). Paths are rebuilt from parent ids, since delta does not
//!      return parent paths on SharePoint.
//!   2. Local scan with the job's filters; each file is classified against the cache and
//!      the upload records, like robocopy would (new / newer / changed / older), and
//!      checked against SharePoint's naming rules (problems are reported as failures).
//!   3. Execute: new folders are created, then files are uploaded by N workers in
//!      10 MiB chunks through upload sessions (resumable across retries and runs),
//!      modified/created dates are set, and the resulting item id/eTag is recorded.
//!   4. Mirror: extras are deleted (they go to the site's recycle bin).

pub mod auth;
pub mod credman;
pub mod graph;
pub mod local;
pub mod names;
pub mod quickxor;
pub mod state;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, TimeZone, Utc};
use parking_lot::Mutex;
use serde_json::Value;

use super::robocopy::args::{clean_root, exit_flags};
use super::verify::{self, Target, Verdict};
use super::{EngineEvent, EngineOutcome, EngineRequest, EventSink, SyncEngine};
use crate::model::{ActionClass, JobDraft, RunKind, SpProfile, SpTarget, SyncMode, Totals};
use auth::Tokens;
use graph::{ChunkResult, GResult, Graph, GraphError};
use local::{Matcher, ScanEvent};
use state::{RemoteItem, SessionRecord, SpState, UploadRecord};

/// Upload chunk: must be a multiple of 320 KiB; Graph recommends 5-10 MiB.
pub const CHUNK: u64 = 320 * 1024 * 32;
/// Timestamps closer than this are equal (SharePoint keeps whole seconds).
const MTIME_SLACK: i64 = 2;

pub struct SharePointEngine {
    pub state: Arc<SpState>,
    pub tokens: Arc<Tokens>,
    drive_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

pub fn iso(secs: i64) -> String {
    Utc.timestamp_opt(secs, 0).single().unwrap_or_default().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn parse_time(v: &Value) -> i64 {
    v.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d| d.timestamp()).unwrap_or(0)
}

fn remote_item(v: &Value) -> RemoteItem {
    RemoteItem {
        id: v["id"].as_str().unwrap_or_default().into(),
        parent: v["parentReference"]["id"].as_str().unwrap_or_default().into(),
        name: v["name"].as_str().unwrap_or_default().into(),
        folder: v["folder"].is_object(),
        size: v["size"].as_u64().unwrap_or(0),
        mtime: parse_time(&v["fileSystemInfo"]["lastModifiedDateTime"]),
        etag: v["eTag"].as_str().unwrap_or_default().into(),
        ctag: v["cTag"].as_str().unwrap_or_default().into(),
    }
}

/// Decoded server-relative path of the target folder ("/sites/x/Shared Documents/f").
fn server_path(web_url: &str) -> String {
    reqwest::Url::parse(web_url).map(|u| percent_encoding::percent_decode_str(u.path()).decode_utf8_lossy().into_owned()).unwrap_or_default()
}

fn join_rel(a: &str, b: &str) -> String {
    match (a.trim_matches('/'), b.trim_matches('/')) {
        ("", b) => b.to_string(),
        (a, "") => a.to_string(),
        (a, b) => format!("{a}/{b}"),
    }
}

/// UTF-16 LE log (the run log viewer decodes UTF-16, like robocopy's /UNILOG).
struct Log(Option<File>);

impl Log {
    fn open(p: &Path) -> Log {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let f = File::create(p).ok().map(|mut f| {
            let _ = f.write_all(&[0xFF, 0xFE]);
            f
        });
        Log(f)
    }
    fn line(&mut self, s: &str) {
        if let Some(f) = self.0.as_mut() {
            let mut b = Vec::with_capacity(s.len() * 2 + 4);
            for u in s.encode_utf16().chain("\r\n".encode_utf16()) {
                b.extend_from_slice(&u.to_le_bytes());
            }
            let _ = f.write_all(&b);
        }
    }
}

#[derive(Clone)]
struct Task {
    rel: String,
    size: u64,
    mtime: i64,
    ctime: i64,
    cls: ActionClass,
}

#[derive(Default)]
struct Plan {
    tasks: Vec<Task>,
    new_dirs: Vec<String>,
    /// Remote extras to delete (mirror): (rel, item id, is folder, size)
    extras: Vec<(String, String, bool, u64)>,
    /// Equal files without an upload record: adopt them (execute only).
    adopt: Vec<(String, UploadRecord)>,
    dirs_total: u64,
    files_total: u64,
    bytes_total: u64,
    files_skipped: u64,
    bytes_skipped: u64,
    problems: u64,
    problem_bytes: u64,
}

impl SharePointEngine {
    pub fn new(state: Arc<SpState>) -> Self {
        SharePointEngine { state, tokens: Arc::new(Tokens::default()), drive_locks: Mutex::new(HashMap::new()) }
    }

    pub fn profile(&self, id: &str) -> Result<SpProfile, String> {
        self.state.profile(id)?.ok_or_else(|| "The SharePoint connection of this job no longer exists.".to_string())
    }

    pub fn graph(&self, profile_id: &str) -> Result<Graph, String> {
        Ok(Graph::new(self.profile(profile_id)?, self.tokens.clone()))
    }

    /// Bring the library cache up to date. Returns the drive's root item id.
    pub fn sync_delta(&self, g: &Graph, drive: &str, progress: &mut dyn FnMut(u64)) -> GResult<String> {
        let lock = self.drive_locks.lock().entry(drive.to_string()).or_default().clone();
        let _g = lock.lock();
        let st = |e: String| GraphError::new("state", e);
        let (mut url, mut root) = match self.state.delta(drive).map_err(st)? {
            Some((link, root)) => (Some(link), root),
            None => {
                self.state.reset_drive(drive).map_err(st)?;
                (None, String::new())
            }
        };
        let mut seen = 0u64;
        let mut resynced = false;
        loop {
            let v = match g.delta_page(drive, url.as_deref()) {
                Ok(v) => v,
                Err(e) if e.status == Some(410) && !resynced => {
                    // deltaLink expired: full resync
                    resynced = true;
                    self.state.reset_drive(drive).map_err(st)?;
                    url = None;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let mut ups = Vec::new();
            let mut dels = Vec::new();
            for it in v["value"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
                let id = it["id"].as_str().unwrap_or_default().to_string();
                if it.get("deleted").is_some_and(|d| !d.is_null()) {
                    dels.push(id);
                } else {
                    if it.get("root").is_some_and(|r| !r.is_null()) {
                        root = id.clone();
                    }
                    ups.push(remote_item(it));
                }
            }
            seen += (ups.len() + dels.len()) as u64;
            self.state.apply_delta(drive, &ups, &dels).map_err(st)?;
            progress(seen);
            if let Some(n) = v["@odata.nextLink"].as_str() {
                url = Some(n.to_string());
            } else if let Some(d) = v["@odata.deltaLink"].as_str() {
                if root.is_empty() {
                    root = g.root(drive)?["id"].as_str().unwrap_or_default().to_string();
                }
                self.state.set_delta(drive, d, &root).map_err(st)?;
                return Ok(root);
            } else {
                return Err(GraphError::new("parse", "Delta response had neither nextLink nor deltaLink"));
            }
        }
    }

    fn scan_and_classify(&self, req: &EngineRequest, t: &SpTarget, target_id: &str, sink: &mut dyn EventSink, log: &mut Log) -> Result<Option<Plan>, String> {
        let job = &req.job;
        let drive = &t.drive_id;
        let all = self.state.items(drive)?;
        // Remote tree below the target, keyed by lower-cased relative path.
        let mut children: HashMap<&str, Vec<&RemoteItem>> = HashMap::new();
        for it in all.values() {
            children.entry(it.parent.as_str()).or_default().push(it);
        }
        let mut remote: HashMap<String, (String, &RemoteItem)> = HashMap::new();
        let mut q: VecDeque<(&str, String)> = VecDeque::from([(target_id, String::new())]);
        while let Some((id, rel)) = q.pop_front() {
            for c in children.get(id).map(|v| v.as_slice()).unwrap_or(&[]) {
                let r = join_rel(&rel, &c.name);
                if c.folder {
                    q.push_back((c.id.as_str(), r.clone()));
                }
                remote.insert(r.to_lowercase(), (r, *c));
            }
        }
        let uploads = self.state.uploads(drive)?;
        let base = server_path(&t.web_url);
        let src_root = clean_root(&job.source);
        let m = Matcher::new(&job.filters);
        let mut plan = Plan::default();
        let mut local_dirs: HashSet<String> = HashSet::new();
        let mut local_files: HashSet<String> = HashSet::new();
        let mut scan_errors = Vec::new();
        // Folders SharePoint will refuse; their subfolders are skipped without another message.
        let mut bad_dirs: Vec<String> = Vec::new();
        let local_path = |rel: &str| if rel.is_empty() { format!("{src_root}\\") } else { format!("{src_root}\\{}", rel.replace('/', "\\")) };

        // The run manager's sinks share `req.cancel`, so polling it alone is enough here.
        let cancel = || req.cancel.load(Ordering::Relaxed);
        let src = Path::new(&src_root);
        if !src.is_dir() {
            return Err(format!("Source folder not found: {src_root}"));
        }
        let mut on = |ev: ScanEvent| match ev {
            ScanEvent::Error { path, message } => scan_errors.push((path, message)),
            ScanEvent::Dir { rel, files } => {
                plan.dirs_total += 1;
                local_dirs.insert(rel.to_lowercase());
                if !rel.is_empty() {
                    match remote.get(&rel.to_lowercase()) {
                        Some((_, r)) if r.folder => {}
                        Some(_) => sink.emit(EngineEvent::Failed { path: local_path(rel), size: 0, cls: None, code: 183, message: "A file with this folder's name exists in SharePoint".into() }),
                        None => {
                            let lower = rel.to_lowercase();
                            if bad_dirs.iter().any(|b| lower.starts_with(&format!("{b}/"))) {
                                // parent already reported
                            } else if let Some(msg) = names::check_path(&base, rel, None) {
                                bad_dirs.push(lower);
                                sink.emit(EngineEvent::Failed { path: local_path(rel) + "\\", size: 0, cls: Some(ActionClass::NewDir), code: 123, message: msg });
                            } else {
                                plan.new_dirs.push(rel.to_string());
                                sink.emit(EngineEvent::Item { cls: ActionClass::NewDir, path: local_path(rel) + "\\", size: 0 });
                            }
                        }
                    }
                }
                for f in files {
                    plan.files_total += 1;
                    plan.bytes_total += f.size;
                    let key = f.rel.to_lowercase();
                    local_files.insert(key.clone());
                    let lp = local_path(&f.rel);
                    let cls = match remote.get(&key) {
                        None => Some(ActionClass::New),
                        Some((_, r)) if r.folder => {
                            sink.emit(EngineEvent::Failed { path: lp, size: f.size, cls: None, code: 183, message: "A folder with this file's name exists in SharePoint".into() });
                            plan.problems += 1;
                            plan.problem_bytes += f.size;
                            continue;
                        }
                        Some((_, r)) => {
                            let rec_key = join_rel(&t.folder_path, &f.rel).to_lowercase();
                            let recorded = uploads.get(&rec_key).is_some_and(|u| u.item_id == r.id && u.local_size == f.size && u.local_mtime == f.mtime);
                            let dt = f.mtime - r.mtime;
                            if recorded {
                                None
                            } else if dt.abs() <= MTIME_SLACK && f.size == r.size {
                                plan.adopt.push((rec_key, UploadRecord { item_id: r.id.clone(), local_size: f.size, local_mtime: f.mtime, etag: r.etag.clone() }));
                                None
                            } else if dt.abs() <= MTIME_SLACK {
                                Some(ActionClass::Changed)
                            } else if dt > 0 {
                                Some(ActionClass::Newer)
                            } else {
                                Some(ActionClass::Older)
                            }
                        }
                    };
                    let Some(cls) = cls else {
                        plan.files_skipped += 1;
                        plan.bytes_skipped += f.size;
                        continue;
                    };
                    if let Some(msg) = names::check_path(&base, &f.rel, Some(f.size)) {
                        sink.emit(EngineEvent::Failed { path: lp, size: f.size, cls: None, code: 123, message: msg });
                        plan.problems += 1;
                        plan.problem_bytes += f.size;
                        continue;
                    }
                    sink.emit(EngineEvent::Item { cls, path: lp, size: f.size });
                    plan.tasks.push(Task { rel: f.rel.clone(), size: f.size, mtime: f.mtime, ctime: f.ctime, cls });
                }
                sink.emit(EngineEvent::DirScanned { path: local_path(rel), files: files.len() as u64 });
            }
        };
        let finished = local::scan(src, &m, job.options.sp_backup_read, &cancel, &mut on);
        if !finished {
            return Ok(None);
        }
        for (p, msg) in &scan_errors {
            log.line(&format!("ERROR reading {p}: {msg}"));
            sink.emit(EngineEvent::Failed { path: p.clone(), size: 0, cls: None, code: 5, message: format!("Could not list folder: {msg}") });
        }
        plan.problems += scan_errors.len() as u64;

        if job.mode == SyncMode::Mirror {
            // Extras: remote items with no local counterpart, not protected by a filter.
            let mut keys: Vec<&String> = remote.keys().collect();
            keys.sort();
            let mut extra_dirs: Vec<String> = Vec::new();
            for k in keys {
                let (rel, r) = &remote[k];
                if extra_dirs.iter().any(|d| k.starts_with(&format!("{d}/"))) {
                    continue; // deleted with its folder
                }
                let name = &r.name;
                let parent_excluded = {
                    // any excluded folder on the way protects the item
                    let segs: Vec<&str> = rel.split('/').collect();
                    segs[..segs.len() - 1].iter().any(|s| !m.dir_included(s, None))
                };
                if parent_excluded {
                    continue;
                }
                if r.folder {
                    if !local_dirs.contains(k) && m.dir_included(name, None) {
                        extra_dirs.push(k.clone());
                        sink.emit(EngineEvent::Item { cls: ActionClass::ExtraDir, path: format!("{}/{rel}/", t.web_url.trim_end_matches('/')), size: 0 });
                        plan.extras.push((rel.clone(), r.id.clone(), true, 0));
                    }
                } else if !local_files.contains(k) && m.file_included(name) {
                    sink.emit(EngineEvent::Item { cls: ActionClass::Extra, path: format!("{}/{rel}", t.web_url.trim_end_matches('/')), size: r.size });
                    plan.extras.push((rel.clone(), r.id.clone(), false, r.size));
                }
            }
        }
        Ok(Some(plan))
    }

    fn run_inner(&self, req: &EngineRequest, sink: &mut dyn EventSink, log: &mut Log, out: &mut EngineOutcome) -> Result<(), String> {
        let job = &req.job;
        let t = job.sharepoint.as_ref().ok_or("Job has no SharePoint destination")?;
        let mut g = self.graph(&t.profile_id)?;
        g.retries = job.options.retries.min(10);
        g.cancel = Some(req.cancel.clone());
        log.line(&format!("Syncdeck SharePoint engine · {}", self.command_line(job, req.kind)));
        log.line(&format!("Started {}", Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)));
        // Backup mode: hold SeBackupPrivilege for the whole run, or stop before any work.
        let _backup = if job.options.sp_backup_read {
            let g = local::BackupPrivilege::acquire()?;
            log.line("Backup mode: reading the source with SeBackupPrivilege (read-only, ACLs unchanged)");
            Some(g)
        } else {
            None
        };

        // 1. library delta
        let t0 = Instant::now();
        let mut last = Instant::now();
        let root = self
            .sync_delta(&g, &t.drive_id, &mut |n| {
                if last.elapsed() > Duration::from_millis(400) {
                    last = Instant::now();
                    sink.emit(EngineEvent::DirScanned { path: format!("SharePoint library: {n} changes read"), files: 0 });
                }
            })
            .map_err(|e| if e.is_cancelled() { "cancelled".to_string() } else { format!("Reading the library failed: {e}") })?;
        log.line(&format!("Library delta synced in {:.1}s", t0.elapsed().as_secs_f64()));
        let target_id = if t.folder_id == "root" || t.folder_id.is_empty() { root.clone() } else { t.folder_id.clone() };
        if target_id != root && !self.state.items(&t.drive_id)?.contains_key(&target_id) {
            return Err(format!("The destination folder no longer exists in SharePoint: {}", t.web_url));
        }

        // 2. scan + classify
        let Some(plan) = self.scan_and_classify(req, t, &target_id, sink, log)? else {
            out.cancelled = true;
            return Ok(());
        };
        let plan_bytes: u64 = plan.tasks.iter().map(|t| t.size).sum();
        log.line(&format!(
            "Scanned {} folders, {} files. To upload: {} files ({} bytes). Up to date: {}. Problems: {}. Extras: {}.",
            plan.dirs_total,
            plan.files_total,
            plan.tasks.len(),
            plan_bytes,
            plan.files_skipped,
            plan.problems,
            plan.extras.len()
        ));

        let extra_files = plan.extras.iter().filter(|e| !e.2).count() as u64;
        let extra_bytes: u64 = plan.extras.iter().filter(|e| !e.2).map(|e| e.3).sum();
        let extra_dirs = plan.extras.iter().filter(|e| e.2).count() as u64;
        let mut copied = (plan.tasks.len() as u64, plan_bytes);
        let mut failed = (plan.problems, plan.problem_bytes);
        let mut dirs_made = plan.new_dirs.len() as u64;
        let mut uploaded: Vec<Target<Uploaded>> = Vec::new();

        if req.kind == RunKind::Execute {
            for (k, r) in &plan.adopt {
                let _ = self.state.set_upload(&t.drive_id, k, r);
            }
            // 3a. folders, one depth level at a time (parents first), in parallel
            let (made, cancelled) = self.create_folders(&g, t, &target_id, &plan.new_dirs, req, sink, log);
            if cancelled {
                out.cancelled = true;
                return Ok(());
            }
            dirs_made = made;
            // 3b. files
            let (ok, ok_bytes, bad, bad_bytes, cancelled, done) = self.upload_all(&g, t, &target_id, &plan.tasks, req, sink, log);
            uploaded = done;
            copied = (ok, ok_bytes);
            failed.0 += bad;
            failed.1 += bad_bytes;
            if cancelled {
                out.cancelled = true;
            }
            // 4. mirror deletes
            if !out.cancelled && job.mode == SyncMode::Mirror {
                for (rel, id, is_dir, size) in &plan.extras {
                    if req.cancel.load(Ordering::Relaxed) || sink.cancelled() {
                        out.cancelled = true;
                        break;
                    }
                    let shown = format!("{}/{rel}{}", t.web_url.trim_end_matches('/'), if *is_dir { "/" } else { "" });
                    match g.delete_item(&t.drive_id, id) {
                        Ok(()) => {
                            log.line(&format!("Deleted (to recycle bin): {rel}"));
                            let _ = self.state.delete_upload(&t.drive_id, &join_rel(&t.folder_path, rel).to_lowercase());
                        }
                        Err(e) => {
                            log.line(&format!("ERROR deleting {rel}: {e}"));
                            sink.emit(EngineEvent::Failed { path: shown, size: *size, cls: Some(if *is_dir { ActionClass::ExtraDir } else { ActionClass::Extra }), code: e.win_code(), message: e.to_string() });
                            failed.0 += 1;
                        }
                    }
                }
            }
        }

        // 5. verify uploads: local QuickXorHash against the hash SharePoint stores
        if req.kind == RunKind::Execute && job.options.verify_after_copy && !out.cancelled {
            let tally = verify_uploads(&g, &t.drive_id, &uploaded, job.options.threads.clamp(1, 4) as usize, req, sink);
            for l in tally.log_lines("quickXorHash") {
                log.line(&l);
            }
            out.cancelled |= tally.cancelled;
        }

        let files = Totals { total: plan.files_total, copied: copied.0, skipped: plan.files_skipped, mismatch: 0, failed: failed.0, extras: extra_files };
        let bytes = Totals { total: plan.bytes_total, copied: copied.1, skipped: plan.bytes_skipped, mismatch: 0, failed: failed.1, extras: extra_bytes };
        let dirs = Totals { total: plan.dirs_total, copied: dirs_made, skipped: plan.dirs_total.saturating_sub(plan.new_dirs.len() as u64), mismatch: 0, failed: 0, extras: extra_dirs };
        sink.emit(EngineEvent::Summary { dirs, files, bytes });
        let code = (if copied.0 > 0 { 1 } else { 0 }) | (if extra_files + extra_dirs > 0 { 2 } else { 0 }) | (if failed.0 > 0 { 8 } else { 0 });
        out.exit_code = Some(code);
        out.exit_flags = exit_flags(code);
        let thr = g.throttled.load(Ordering::Relaxed);
        if thr > 0 {
            log.line(&format!("SharePoint throttled {thr} requests; Syncdeck waited as instructed (Retry-After)."));
        }
        log.line(&format!("Files: total {} · uploaded {} · up to date {} · failed {} · extras {}", files.total, files.copied, files.skipped, files.failed, files.extras));
        log.line(&format!("Ended {}", Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)));
        Ok(())
    }

    /// Create the new folders with N workers, one depth level at a time so every parent
    /// exists before its children. Reports "Creating SharePoint folders: x of N" as the
    /// run's status line, since this phase moves no bytes. Subfolders of a folder that
    /// could not be created are skipped (their files fail on upload). Returns (made, cancelled).
    #[allow(clippy::too_many_arguments)]
    fn create_folders(&self, g: &Graph, t: &SpTarget, target_id: &str, dirs: &[String], req: &EngineRequest, sink: &mut dyn EventSink, log: &mut Log) -> (u64, bool) {
        if dirs.is_empty() {
            return (0, false);
        }
        let total = dirs.len();
        let workers = req.job.options.threads.clamp(1, 8) as usize;
        let src_root = clean_root(&req.job.source);
        let status = |done: usize| EngineEvent::DirScanned { path: format!("Creating SharePoint folders: {done} of {total}"), files: 0 };
        log.line(&format!("Creating {total} folders in SharePoint ({workers} at a time)"));
        sink.emit(status(0));
        let mut levels: std::collections::BTreeMap<usize, Vec<String>> = std::collections::BTreeMap::new();
        for d in dirs {
            levels.entry(d.matches('/').count()).or_default().push(d.clone());
        }
        let mut failed: Vec<String> = Vec::new();
        let (mut made, mut done, mut skipped) = (0u64, 0usize, 0usize);
        let mut last = Instant::now();
        for (_, level) in levels {
            let level: VecDeque<String> = level
                .into_iter()
                .filter(|d| {
                    let lower = d.to_lowercase();
                    let under_failed = failed.iter().any(|f| lower.starts_with(&format!("{f}/")));
                    if under_failed {
                        skipped += 1;
                    }
                    !under_failed
                })
                .collect();
            let n = level.len();
            if n == 0 {
                continue;
            }
            let queue = Arc::new(Mutex::new(level));
            let (tx, rx) = mpsc::channel::<(String, Result<(), GraphError>)>();
            let mut handles = Vec::new();
            for _ in 0..workers.min(n) {
                let (q, tx, g, drive, target, cancel) = (queue.clone(), tx.clone(), g.clone(), t.drive_id.clone(), target_id.to_string(), req.cancel.clone());
                handles.push(std::thread::spawn(move || loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Some(d) = q.lock().pop_front() else { break };
                    let (parent, name) = d.rsplit_once('/').unwrap_or(("", d.as_str()));
                    let r = match g.create_folder_at(&drive, &target, parent, name) {
                        Err(e) if e.status == Some(409) => Ok(()),
                        r => r.map(|_| ()),
                    };
                    let _ = tx.send((d, r));
                }));
            }
            drop(tx);
            loop {
                if sink.cancelled() {
                    req.cancel.store(true, Ordering::Relaxed);
                }
                match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok((d, r)) => {
                        done += 1;
                        match r {
                            Ok(()) => made += 1,
                            Err(e) if e.is_cancelled() => req.cancel.store(true, Ordering::Relaxed),
                            Err(e) => {
                                log.line(&format!("ERROR creating folder {d}: {e}"));
                                sink.emit(EngineEvent::Failed { path: format!("{src_root}\\{}\\", d.replace('/', "\\")), size: 0, cls: Some(ActionClass::NewDir), code: e.win_code(), message: e.to_string() });
                                failed.push(d.to_lowercase());
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if last.elapsed() >= Duration::from_millis(300) {
                    last = Instant::now();
                    sink.emit(status(done + skipped));
                }
            }
            for h in handles {
                let _ = h.join();
            }
            if req.cancel.load(Ordering::Relaxed) {
                return (made, true);
            }
        }
        sink.emit(status(total));
        if skipped > 0 {
            log.line(&format!("Skipped {skipped} subfolders of folders that could not be created"));
        }
        log.line(&format!("Folders created: {made} of {total}"));
        (made, false)
    }

    /// Upload with N workers; events are funnelled back to this thread's sink.
    #[allow(clippy::too_many_arguments)]
    fn upload_all(&self, g: &Graph, t: &SpTarget, target_id: &str, tasks: &[Task], req: &EngineRequest, sink: &mut dyn EventSink, log: &mut Log) -> (u64, u64, u64, u64, bool, Vec<Target<Uploaded>>) {
        let workers = req.job.options.threads.clamp(1, 8) as usize;
        let done: Arc<Mutex<Vec<Target<Uploaded>>>> = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(tasks.iter().cloned().collect::<VecDeque<_>>()));
        let (tx, rx) = mpsc::channel::<(EngineEvent, Option<String>)>();
        let src_root = clean_root(&req.job.source);
        let verbose_log = req.job.options.log_level != crate::model::LogLevel::Summary;
        let backup = req.job.options.sp_backup_read;
        let mut handles = Vec::new();
        for _ in 0..workers.min(tasks.len().max(1)) {
            let q = queue.clone();
            let tx = tx.clone();
            let g = g.clone();
            let st = self.state.clone();
            let t = t.clone();
            let target = target_id.to_string();
            let src = src_root.clone();
            let cancel = req.cancel.clone();
            let done = done.clone();
            handles.push(std::thread::spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let Some(task) = q.lock().pop_front() else { break };
                let lp = format!("{src}\\{}", task.rel.replace('/', "\\"));
                let _ = tx.send((EngineEvent::FileStarted { path: lp.clone(), size: task.size, cls: task.cls }, None));
                match upload_one(&g, &st, &t, &target, &src, &task, &lp, backup, &tx) {
                    Ok(up) => {
                        done.lock().push(Target { path: lp.clone(), size: task.size, data: up });
                        let _ = tx.send((EngineEvent::FileCompleted { path: lp.clone(), size: task.size }, Some(format!("Uploaded: {}", task.rel))));
                    }
                    Err(e) if e.is_cancelled() => break,
                    Err(e) => {
                        let _ = tx.send((EngineEvent::Failed { path: lp, size: task.size, cls: Some(task.cls), code: e.win_code(), message: e.to_string() }, Some(format!("ERROR {}: {e}", task.rel))));
                    }
                }
            }));
        }
        drop(tx);
        let (mut ok, mut ok_b, mut bad, mut bad_b) = (0u64, 0u64, 0u64, 0u64);
        loop {
            if sink.cancelled() {
                req.cancel.store(true, Ordering::Relaxed);
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok((ev, line)) => {
                    match &ev {
                        EngineEvent::FileCompleted { size, .. } => {
                            ok += 1;
                            ok_b += size;
                        }
                        EngineEvent::Failed { size, .. } => {
                            bad += 1;
                            bad_b += size;
                        }
                        _ => {}
                    }
                    if let Some(l) = line {
                        if verbose_log || l.starts_with("ERROR") {
                            log.line(&l);
                        }
                    }
                    sink.emit(ev);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        for h in handles {
            let _ = h.join();
        }
        let done = std::mem::take(&mut *done.lock());
        (ok, ok_b, bad, bad_b, req.cancel.load(Ordering::Relaxed), done)
    }
}

/// Reader over one chunk that reports upload progress as reqwest pulls the bytes.
struct ProgressReader {
    data: Arc<Vec<u8>>,
    pos: usize,
    base: u64,
    size: u64,
    path: String,
    tx: mpsc::Sender<(EngineEvent, Option<String>)>,
    last: Instant,
}

impl Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.data.len() - self.pos).min(buf.len()).min(64 * 1024);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        if self.last.elapsed() >= Duration::from_millis(150) || self.pos == self.data.len() {
            self.last = Instant::now();
            let frac = (self.base + self.pos as u64) as f64 / self.size.max(1) as f64;
            let _ = self.tx.send((EngineEvent::FileProgress { path: self.path.clone(), size: self.size, fraction: frac.min(1.0) }, None));
        }
        Ok(n)
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_one(g: &Graph, st: &SpState, t: &SpTarget, target_id: &str, src: &str, task: &Task, lp: &str, backup: bool, tx: &mpsc::Sender<(EngineEvent, Option<String>)>) -> GResult<Uploaded> {
    let io = |e: std::io::Error| GraphError::new("io", format!("Reading the local file failed: {e}"));
    let full = Path::new(src).join(task.rel.replace('/', "\\"));
    let md = std::fs::metadata(&full).map_err(io)?;
    let size = md.len();
    let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(task.mtime);
    let (m_iso, c_iso) = (iso(mtime), iso(task.ctime.min(mtime).max(0)));
    let key = join_rel(&t.folder_path, &task.rel).to_lowercase();
    let drive = &t.drive_id;

    let item: Value = if size == 0 {
        g.put_small(drive, target_id, &task.rel, Vec::new())?
    } else {
        let mut f = local::open_source(&full, backup).map_err(io)?;
        // Resume an earlier session for the same file content, if still open.
        let mut session: Option<(String, u64)> = None;
        if let Ok(Some(s)) = st.session(drive, &key) {
            let fresh = s.expires.as_deref().and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()).is_some_and(|e| e.timestamp() > Utc::now().timestamp() + 300);
            if fresh && s.local_size == size && s.local_mtime == mtime {
                if let Ok(Some(next)) = g.session_next(&s.url) {
                    let msg = format!("Resumed upload of {} at byte {next} of {size}", task.rel);
                    let _ = tx.send((EngineEvent::FileProgress { path: lp.to_string(), size, fraction: next as f64 / size as f64 }, Some(msg)));
                    session = Some((s.url, next));
                }
            }
            if session.is_none() {
                let _ = st.delete_session(drive, &key);
            }
        }
        let mut recreated = false;
        let (mut url, mut pos) = match session {
            Some(s) => s,
            None => {
                let s = g.create_upload_session(drive, target_id, &task.rel, &m_iso, &c_iso)?;
                let _ = st.set_session(drive, &key, &SessionRecord { url: s.url.clone(), local_size: size, local_mtime: mtime, expires: s.expires });
                (s.url, 0)
            }
        };
        let mut chunk_failures = 0;
        loop {
            let len = CHUNK.min(size - pos);
            let mut buf = vec![0u8; len as usize];
            f.seek(SeekFrom::Start(pos)).map_err(io)?;
            f.read_exact(&mut buf).map_err(io)?;
            let data = Arc::new(buf);
            let body = || {
                let r = ProgressReader { data: data.clone(), pos: 0, base: pos, size, path: lp.to_string(), tx: tx.clone(), last: Instant::now() };
                reqwest::blocking::Body::sized(r, len)
            };
            match g.put_chunk(&url, pos, len, size, &body) {
                Ok(ChunkResult::Next(n)) => {
                    pos = n;
                    chunk_failures = 0;
                }
                Ok(ChunkResult::Done(v)) => break v,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) if matches!(e.status, Some(404) | Some(410)) && !recreated => {
                    // session expired or lost: start a new one
                    recreated = true;
                    let s = g.create_upload_session(drive, target_id, &task.rel, &m_iso, &c_iso)?;
                    let _ = st.set_session(drive, &key, &SessionRecord { url: s.url.clone(), local_size: size, local_mtime: mtime, expires: s.expires });
                    url = s.url;
                    pos = 0;
                }
                Err(e) => {
                    chunk_failures += 1;
                    if chunk_failures > 2 {
                        return Err(e);
                    }
                    // Ask the session where to continue (the chunk may have partly landed).
                    match g.session_next(&url)? {
                        Some(n) => pos = n,
                        None => return Err(e),
                    }
                }
            }
        }
    };
    let _ = st.delete_session(drive, &key);
    let mut item = item;
    let got = parse_time(&item["fileSystemInfo"]["lastModifiedDateTime"]);
    if (got - mtime).abs() > 1 {
        if let Some(id) = item["id"].as_str() {
            item = g.set_times(drive, id, &m_iso, &c_iso)?;
        }
    }
    let id = item["id"].as_str().unwrap_or_default().to_string();
    let _ = st.set_upload(drive, &key, &UploadRecord { item_id: id.clone(), local_size: size, local_mtime: mtime, etag: item["eTag"].as_str().unwrap_or_default().into() });
    Ok(Uploaded { local: full, backup, item_id: id, remote_hash: quick_xor_of(&item) })
}

/// What verification needs from one upload.
struct Uploaded {
    local: PathBuf,
    /// Read the local file with backup semantics (job option `spBackupRead`).
    backup: bool,
    item_id: String,
    /// `file.hashes.quickXorHash` from the final upload (or PATCH) response, if SharePoint had it.
    remote_hash: Option<String>,
}

fn quick_xor_of(item: &Value) -> Option<String> {
    item["file"]["hashes"]["quickXorHash"].as_str().filter(|h| !h.is_empty()).map(str::to_string)
}

/// Compares each uploaded file's local QuickXorHash with SharePoint's. A missing remote hash
/// is fetched once more; still missing means skipped. Nothing is downloaded.
fn verify_uploads(g: &Graph, drive: &str, items: &[Target<Uploaded>], threads: usize, req: &EngineRequest, sink: &mut dyn EventSink) -> verify::Tally {
    verify::run("quickXorHash", items, 1, threads, sink, &req.cancel, |t, ctx| {
        let up = &t.data;
        let mut h = quickxor::QuickXor::new();
        if let Err(e) = local::open_source(&up.local, up.backup).and_then(|f| ctx.read_from(f, |b| h.update(b))) {
            return Verdict::skipped(format!("Local file can't be read now: {e}"));
        }
        if h.length() != t.size {
            return Verdict::skipped("Local file changed after it was uploaded");
        }
        let local = h.base64();
        let remote = match &up.remote_hash {
            Some(r) => r.clone(),
            None => match g.item(drive, &up.item_id) {
                Ok(v) => match quick_xor_of(&v) {
                    Some(r) => r,
                    None => return Verdict::skipped("SharePoint has no quickXorHash for this file yet"),
                },
                Err(e) if e.is_cancelled() => return Verdict::skipped("Cancelled"),
                Err(e) => return Verdict::skipped(format!("Could not read the file's hash from SharePoint: {e}")),
            },
        };
        if local == remote {
            Verdict::matched()
        } else if sharepoint_rewrites(&up.local) {
            Verdict::skipped(
                "SharePoint changed this Office document after upload (it writes library properties into the file), \
                 so its hash can't be compared with the local copy",
            )
        } else {
            Verdict::mismatch(format!("quickXorHash differs: local {local}, SharePoint {remote}"))
        }
    })
}

/// Office formats whose document properties SharePoint's parser can write into the stored file
/// after upload ("property promotion"), which changes its size and hash. A hash difference on
/// these is expected and reported as skipped, not as a mismatch.
fn sharepoint_rewrites(path: &Path) -> bool {
    const OFFICE: &[&str] = &[
        "doc", "docx", "docm", "dot", "dotx", "dotm",
        "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "xltm",
        "ppt", "pptx", "pptm", "pot", "potx", "potm", "pps", "ppsx", "ppsm",
        "vsd", "vsdx", "vsdm",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| OFFICE.iter().any(|o| o.eq_ignore_ascii_case(e)))
}

/// Display/identity string. Stable for the same job settings, so the run manager can
/// match earlier runs (expected scan totals).
pub fn describe(job: &JobDraft, kind: RunKind) -> String {
    let f = &job.filters;
    let mut a: Vec<String> = vec!["sharepoint-upload".into(), format!("\"{}\"", clean_root(&job.source)), format!("\"{}\"", job.destination.trim())];
    a.push(if job.mode == SyncMode::Mirror { "/MIR".into() } else { "/E".into() });
    if kind == RunKind::Preview {
        a.push("/L".into());
    }
    a.extend(f.include_masks.iter().filter(|m| !m.trim().is_empty()).cloned());
    let xa = format!("{}{}", if f.exclude_hidden { "H" } else { "" }, if f.exclude_system { "S" } else { "" });
    if !xa.is_empty() {
        a.push(format!("/XA:{xa}"));
    }
    let xf: Vec<String> = f.exclude_files.iter().filter(|m| !m.trim().is_empty()).cloned().collect();
    if !xf.is_empty() {
        a.push("/XF".into());
        a.extend(xf);
    }
    let mut xd: Vec<String> = f.exclude_dirs.iter().filter(|m| !m.trim().is_empty()).cloned().collect();
    if f.exclude_system_folders {
        xd.extend(super::robocopy::args::SYSTEM_FOLDERS.iter().map(|s| s.to_string()));
    }
    if !xd.is_empty() {
        a.push("/XD".into());
        a.extend(xd);
    }
    if kind == RunKind::Execute {
        a.push(format!("/PARALLEL:{}", job.options.threads.clamp(1, 8)));
    }
    a.push(format!("/R:{}", job.options.retries.min(10)));
    if job.options.sp_backup_read {
        a.push("/B".into());
    }
    a.join(" ")
}

impl SyncEngine for SharePointEngine {
    fn name(&self) -> &'static str {
        "sharepoint"
    }

    fn command_line(&self, job: &JobDraft, kind: RunKind) -> String {
        describe(job, kind)
    }

    fn reports_file_progress(&self, _job: &JobDraft) -> bool {
        true
    }

    fn run(&self, req: &EngineRequest, sink: &mut dyn EventSink) -> EngineOutcome {
        let mut out = EngineOutcome::default();
        let mut log = Log::open(&req.log_path);
        match self.run_inner(req, sink, &mut log, &mut out) {
            Ok(()) => {}
            Err(e) if e == "cancelled" => out.cancelled = true,
            Err(e) => {
                log.line(&format!("FATAL: {e}"));
                out.exit_code = Some(16);
                out.exit_flags = exit_flags(16);
                out.error = Some(e);
            }
        }
        if req.cancel.load(Ordering::Relaxed) || sink.cancelled() {
            out.cancelled = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_documents_are_known_rewrites() {
        assert!(sharepoint_rewrites(Path::new(r"C:\a\Plan.docx")));
        assert!(sharepoint_rewrites(Path::new(r"C:\a\Budget.XLSX")));
        assert!(!sharepoint_rewrites(Path::new(r"C:\a\drawing.dwg")));
        assert!(!sharepoint_rewrites(Path::new(r"C:\a\docx")));
    }

    #[test]
    fn server_path_is_decoded() {
        assert_eq!(server_path("https://c.sharepoint.com/sites/P/Shared%20Documents/A%20B"), "/sites/P/Shared Documents/A B");
    }

    #[test]
    fn iso_times() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_time(&Value::String("2024-05-01T10:00:00Z".into())), 1714557600);
    }

    #[test]
    fn chunk_is_multiple_of_320k() {
        assert_eq!(CHUNK % (320 * 1024), 0);
        assert!(CHUNK <= 60 * 1024 * 1024);
    }

    #[test]
    fn rel_join() {
        assert_eq!(join_rel("", "a/b"), "a/b");
        assert_eq!(join_rel("Archive/2024", "x.txt"), "Archive/2024/x.txt");
    }
}
