//! Run orchestration: starts engine runs on worker threads, turns engine events into
//! live `Progress` snapshots (throttled), and persists the final `RunSummary`.
//!
//! Progress accounting (execute):
//!   bytes_done = bytes of completed files + partial bytes of in-flight files.
//!   Partial bytes come from robocopy's own `NN%` output when present (single-threaded).
//!   Fallback (always needed under /MT, where robocopy prints no per-file %): the robocopy
//!   process's I/O write counter. Destination-size polling does NOT work: robocopy
//!   pre-allocates each destination file at full size before writing (verified).
//!   Limitation: server-side copy offload (ODX / SMB copy-chunk) writes no bytes through
//!   the process, so progress then advances per completed file only.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, Utc};
use parking_lot::Mutex;

use crate::engine::robocopy::args::clean_root;
use crate::engine::{EngineEvent, EngineOutcome, EngineRequest, EventSink, SyncEngine, VerifyOutcome};
use crate::items::ItemStore;
use crate::model::*;
use crate::store::Store;

pub trait Emitter: Send + Sync {
    fn progress(&self, p: &Progress);
    fn finished(&self, f: &RunFinished);
}

const ITEM_CAP: usize = 5_000_000;
const MEMORY_RUNS: usize = 4;
const MAX_SAMPLES: usize = 1800;

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

struct FlightInfo {
    size: u64,
    partial: u64,
}

/// Live scan feedback (folders/files compared so far).
#[derive(Default, Clone)]
struct ScanInfo {
    dirs: u64,
    files: u64,
    current_dir: String,
    expected_dirs: Option<u64>,
    expected_files: Option<u64>,
}

struct RunState {
    run_id: String,
    job_id: String,
    job_name: String,
    job: JobDraft,
    kind: RunKind,
    phase: &'static str,
    started: Instant,
    started_at: String,
    items: ItemStore,
    by_class: ClassStats,
    counts: ClassCounts,
    bytes_total: u64,
    files_total: u64,
    bytes_done: u64,
    files_done: u64,
    in_flight: HashMap<String, FlightInfo>,
    io_written: u64,
    current_file: String,
    current_size: u64,
    current_pct: f64,
    failed_live: u64,
    summary: Option<(Totals, Totals, Totals)>,
    samples: Vec<SpeedSample>,
    last_sample: (f64, u64),
    ema_bps: f64,
    copy_started: Option<Instant>,
    /// When the engine moved on from copying to verifying (speed and average stop here).
    copy_ended: Option<Instant>,
    verify: Option<VerifySummary>,
    verify_started: Option<Instant>,
    scan: ScanInfo,
}

impl RunState {
    fn live_bytes(&self) -> u64 {
        let partial: u64 = self.in_flight.values().map(|f| f.partial.min(f.size)).sum();
        // Engine-reported bytes, or the process write counter when that is ahead (/MT, large files).
        let v = (self.bytes_done + partial).max(self.io_written);
        if self.bytes_total > 0 {
            v.min(self.bytes_total)
        } else {
            v
        }
    }

    fn progress(&self) -> Progress {
        let elapsed = self.started.elapsed().as_secs_f64();
        let bytes = self.live_bytes();
        let eta = if self.kind == RunKind::Execute && self.phase == "copying" && self.bytes_total > 0 {
            let copy_elapsed = self.copy_started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(elapsed);
            let avg = bytes as f64 / copy_elapsed.max(0.5);
            // Blend overall average with recent speed so ETA reacts but doesn't jump.
            let rate = if self.ema_bps > 0.0 { 0.6 * avg + 0.4 * self.ema_bps } else { avg };
            if rate > 1.0 {
                Some(self.bytes_total.saturating_sub(bytes) as f64 / rate)
            } else {
                None
            }
        } else {
            None
        };
        Progress {
            run_id: self.run_id.clone(),
            job_id: self.job_id.clone(),
            kind: self.kind,
            phase: self.phase.to_string(),
            bytes_done: bytes,
            bytes_total: self.bytes_total,
            files_done: self.files_done,
            files_total: self.files_total,
            current_file: self.current_file.clone(),
            current_file_size: self.current_size,
            current_file_pct: self.current_pct,
            // Before the first 1 s sample, report the average since the copy started.
            bps: if self.samples.is_empty() && self.kind == RunKind::Execute && self.phase == "copying" {
                self.copy_started.map(|c| bytes as f64 / c.elapsed().as_secs_f64().max(0.25)).unwrap_or(0.0)
            } else {
                self.ema_bps
            },
            eta_sec: eta,
            elapsed_sec: elapsed,
            counts: self.counts.clone(),
            failed: self.failed_live,
            samples: self.samples.clone(),
            dirs_scanned: self.scan.dirs,
            files_scanned: self.scan.files,
            current_dir: self.scan.current_dir.clone(),
            expected_dirs: self.scan.expected_dirs,
            expected_files: self.scan.expected_files,
            verify: self.verify_live(),
        }
    }

    fn verify_live(&self) -> Option<VerifySummary> {
        let mut v = self.verify.clone()?;
        v.duration_sec = self.verify_started.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        Some(v)
    }

    /// Seconds from the first copied byte to the end of copying (verification excluded).
    fn copy_secs(&self) -> Option<f64> {
        let start = self.copy_started?;
        Some(self.copy_ended.unwrap_or_else(Instant::now).saturating_duration_since(start).as_secs_f64())
    }

    fn sample(&mut self) {
        if self.kind != RunKind::Execute || self.phase != "copying" {
            return;
        }
        let t = self.copy_started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0);
        let bytes = self.live_bytes();
        let (t0, b0) = self.last_sample;
        let dt = t - t0;
        if dt < 0.9 {
            return;
        }
        let inst = bytes.saturating_sub(b0) as f64 / dt;
        self.ema_bps = if self.samples.is_empty() { inst } else { 0.35 * inst + 0.65 * self.ema_bps };
        self.samples.push(SpeedSample { t, bps: inst, bytes: bytes as f64 });
        self.last_sample = (t, bytes);
        if self.samples.len() > MAX_SAMPLES {
            // halve resolution, keeping the latest point
            let last = *self.samples.last().unwrap();
            self.samples = self.samples.iter().step_by(2).copied().collect();
            if self.samples.last().map(|s| s.t) != Some(last.t) {
                self.samples.push(last);
            }
        }
    }

    fn on_event(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::Item { cls, path, size } => {
                self.items.push(cls, &path, size);
                self.by_class.add(cls, size);
                self.counts.inc(cls);
                if self.kind == RunKind::Preview && cls.is_copy() {
                    self.files_done += 1;
                    self.bytes_done += size;
                    self.bytes_total = self.bytes_done;
                    self.files_total = self.files_done;
                    self.current_file = path;
                }
            }
            EngineEvent::FileStarted { path, size, .. } => {
                self.current_file = path.clone();
                self.current_size = size;
                self.current_pct = 0.0;
                self.in_flight.insert(path, FlightInfo { size, partial: 0 });
            }
            EngineEvent::FileProgress { path, size, fraction } => {
                if let Some(f) = self.in_flight.get_mut(&path) {
                    f.partial = f.partial.max((fraction * size as f64) as u64);
                }
                // Parallel engines: once the shown file has finished, follow a file that is
                // still moving instead of leaving a completed one on screen at 100%.
                if path != self.current_file && !self.in_flight.contains_key(&self.current_file) && self.in_flight.contains_key(&path) {
                    self.current_file = path.clone();
                    self.current_size = size;
                }
                if path == self.current_file {
                    self.current_pct = fraction;
                }
            }
            EngineEvent::FileCompleted { path, size } => {
                self.in_flight.remove(&path);
                self.bytes_done += size;
                self.files_done += 1;
                if path == self.current_file {
                    self.current_pct = 1.0;
                }
            }
            EngineEvent::Error { .. } | EngineEvent::ErrorMessage { .. } => {}
            EngineEvent::RetryLimit => self.failed_live += 1,
            EngineEvent::Failed { path, size, cls, code, message } => {
                self.in_flight.remove(&path);
                if let Some(c) = cls {
                    let s = self.by_class.get_mut(c);
                    s.files = s.files.saturating_sub(1);
                    s.bytes = s.bytes.saturating_sub(size);
                }
                self.by_class.add(ActionClass::Failed, size);
                self.counts.failed = self.by_class.failed.files;
                self.failed_live = self.failed_live.max(self.by_class.failed.files);
                self.items.mark_failed(&path, size, code, &message);
            }
            EngineEvent::IoWritten(w) => {
                if self.kind == RunKind::Execute {
                    self.io_written = self.io_written.max(w);
                }
            }
            EngineEvent::DirScanned { path, files } => {
                self.scan.dirs += 1;
                self.scan.files += files;
                self.scan.current_dir = path;
            }
            EngineEvent::Summary { dirs, files, bytes } => self.summary = Some((dirs, files, bytes)),
            EngineEvent::Fatal(_) => {}
            EngineEvent::VerifyStarted { algorithm, files, bytes } => {
                self.phase = "verifying";
                self.copy_ended.get_or_insert_with(Instant::now);
                self.verify_started = Some(Instant::now());
                self.in_flight.clear();
                self.current_file.clear();
                self.current_size = 0;
                self.current_pct = 0.0;
                self.verify = Some(VerifySummary { algorithm: algorithm.into(), files_total: files, bytes_total: bytes, ..Default::default() });
            }
            EngineEvent::VerifyProgress { bytes } => {
                if let Some(v) = &mut self.verify {
                    v.bytes_done = v.bytes_done.max(bytes);
                }
            }
            EngineEvent::Verified { path, size, outcome, message } => {
                if let Some(v) = &mut self.verify {
                    match outcome {
                        VerifyOutcome::Match => v.files_verified += 1,
                        VerifyOutcome::Mismatch => v.files_mismatched += 1,
                        VerifyOutcome::Skipped => v.files_skipped += 1,
                    }
                }
                if outcome == VerifyOutcome::Mismatch {
                    self.items.push_with_message(ActionClass::Mismatch, &path, size, message.as_deref().unwrap_or(""));
                    self.by_class.add(ActionClass::Mismatch, size);
                    self.counts.inc(ActionClass::Mismatch);
                }
                self.current_file = path;
                self.current_size = size;
            }
        }
    }
}

struct Sink {
    state: Arc<Mutex<RunState>>,
    cancel: Arc<AtomicBool>,
}

impl EventSink for Sink {
    fn emit(&mut self, ev: EngineEvent) {
        self.state.lock().on_event(ev);
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

struct Active {
    state: Arc<Mutex<RunState>>,
    cancel: Arc<AtomicBool>,
}

pub struct RunManager {
    engine: Arc<dyn SyncEngine>,
    store: Arc<Store>,
    emitter: Arc<dyn Emitter>,
    log_dir: PathBuf,
    active: Mutex<HashMap<String, Active>>,
    memory: Mutex<VecDeque<(String, Arc<Mutex<ItemStore>>)>>,
}

impl RunManager {
    pub fn new(engine: Arc<dyn SyncEngine>, store: Arc<Store>, emitter: Arc<dyn Emitter>, log_dir: PathBuf) -> Arc<Self> {
        Arc::new(RunManager { engine, store, emitter, log_dir, active: Mutex::new(HashMap::new()), memory: Mutex::new(VecDeque::new()) })
    }

    pub fn engine(&self) -> &Arc<dyn SyncEngine> {
        &self.engine
    }

    pub fn is_job_running(&self, job_id: &str) -> bool {
        self.active.lock().values().any(|a| a.state.lock().job_id == job_id)
    }

    pub fn active_progress(&self) -> Vec<Progress> {
        self.active.lock().values().map(|a| a.state.lock().progress()).collect()
    }

    pub fn cancel(&self, run_id: &str) {
        if let Some(a) = self.active.lock().get(run_id) {
            a.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn active_count(&self) -> usize {
        self.active.lock().len()
    }

    /// Signals every active run to stop (Exit from the tray).
    pub fn cancel_all(&self) {
        for a in self.active.lock().values() {
            a.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn items_for(&self, run_id: &str) -> Option<Arc<Mutex<ItemStore>>> {
        self.memory.lock().iter().find(|(id, _)| id == run_id).map(|(_, s)| s.clone())
    }

    /// Query items of a live run (while it is still producing them).
    pub fn query_live(&self, run_id: &str, q: &ItemQuery) -> Option<ItemPage> {
        self.active.lock().get(run_id).map(|a| a.state.lock().items.query(q))
    }

    pub fn folders_live(&self, run_id: &str, depth: usize, limit: usize) -> Option<Vec<FolderStat>> {
        self.active.lock().get(run_id).map(|a| a.state.lock().items.folders(depth, limit))
    }

    pub fn remember(&self, run_id: &str, items: ItemStore) {
        let mut m = self.memory.lock();
        m.retain(|(id, _)| id != run_id);
        m.push_front((run_id.to_string(), Arc::new(Mutex::new(items))));
        while m.len() > MEMORY_RUNS {
            m.pop_back();
        }
    }

    pub fn log_path(&self, job_id: &str, run_id: &str) -> PathBuf {
        self.log_dir.join(job_id).join(format!("{run_id}.log"))
    }

    pub fn start(self: &Arc<Self>, job: Job, kind: RunKind) -> Result<String, String> {
        if self.is_job_running(&job.id) {
            return Err("This job is already running.".into());
        }
        let run_id = format!("run_{}", uuid::Uuid::new_v4().simple());
        let roots = [clean_root(&job.draft.source), clean_root(&job.draft.destination)];
        let mut items = ItemStore::new(ITEM_CAP, roots.clone());
        if kind == RunKind::Execute {
            items.enable_path_index();
        }
        let expected = self.expected_scan(&job);
        let state = Arc::new(Mutex::new(RunState {
            run_id: run_id.clone(),
            job_id: job.id.clone(),
            job_name: job.draft.name.clone(),
            job: job.draft.clone(),
            kind,
            phase: "starting",
            started: Instant::now(),
            started_at: now_iso(),
            items,
            by_class: ClassStats::default(),
            counts: ClassCounts::default(),
            bytes_total: 0,
            files_total: 0,
            bytes_done: 0,
            files_done: 0,
            in_flight: HashMap::new(),
            io_written: 0,
            current_file: String::new(),
            current_size: 0,
            current_pct: 0.0,
            failed_live: 0,
            summary: None,
            samples: Vec::new(),
            last_sample: (0.0, 0),
            ema_bps: 0.0,
            copy_started: None,
            copy_ended: None,
            verify: None,
            verify_started: None,
            scan: ScanInfo { expected_dirs: expected.map(|e| e.0), expected_files: expected.map(|e| e.1), ..Default::default() },
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        self.active.lock().insert(run_id.clone(), Active { state: state.clone(), cancel: cancel.clone() });

        // Placeholder row so a crash mid-run is visible in history.
        let mut placeholder = self.build_summary(&state.lock(), &EngineOutcome::default(), 0.0, RunStatus::Running);
        placeholder.ended_at = None;
        let _ = self.store.save_run(&placeholder);

        let done = Arc::new(AtomicBool::new(false));
        // Ticker: progress events (4 Hz), speed samples (1 Hz), destination-size polling fallback.
        let ticker = {
            let me = self.clone();
            let state = state.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                let mut last_poll = Instant::now();
                // Immediate first event so the UI shows the run (and its expected size) at once.
                let p = state.lock().progress();
                me.emitter.progress(&p);
                while !done.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                    if last_poll.elapsed() >= Duration::from_secs(1) {
                        last_poll = Instant::now();
                        state.lock().sample();
                    }
                    if done.load(Ordering::Relaxed) {
                        break;
                    }
                    let p = state.lock().progress();
                    me.emitter.progress(&p);
                }
            })
        };

        let me = self.clone();
        std::thread::spawn(move || {
            let outcome = me.execute_phases(&job, kind, &state, &cancel);
            done.store(true, Ordering::Relaxed);
            // No progress event may follow the finished event.
            let _ = ticker.join();
            me.complete(&state, outcome, &cancel);
        });
        Ok(run_id)
    }

    fn execute_phases(&self, job: &Job, kind: RunKind, state: &Arc<Mutex<RunState>>, cancel: &Arc<AtomicBool>) -> EngineOutcome {
        // Saved SMB credentials for UNC source/destination: held until the run (incl. verify) ends.
        let _smb = match crate::smb_commands::acquire(&self.store, &[&job.draft.source, &job.draft.destination]) {
            Ok(g) => g,
            Err(m) => return EngineOutcome { error: Some(m), ..Default::default() },
        };
        let run_id = state.lock().run_id.clone();
        if kind == RunKind::Execute {
            // Plan totals for % and ETA: reuse a fresh preview, else scan first (/L).
            let plan = self.fresh_preview(job);
            match plan {
                Some(p) => {
                    let mut s = state.lock();
                    let ct = p.by_class.copy_totals();
                    s.bytes_total = ct.bytes;
                    s.files_total = ct.files;
                }
                None => {
                    state.lock().phase = "scanning";
                    let scan_state = Arc::new(Mutex::new(RunState {
                        run_id: run_id.clone(),
                        kind: RunKind::Preview,
                        items: ItemStore::new(0, [String::new(), String::new()]),
                        ..clone_shell(&state.lock())
                    }));
                    let mut sink = ScanSink { scan: scan_state.clone(), live: state.clone(), cancel: cancel.clone() };
                    let req = EngineRequest { job: job.draft.clone(), kind: RunKind::Preview, log_path: self.log_path(&job.id, &format!("{run_id}.scan")), cancel: cancel.clone() };
                    let out = self.engine.run(&req, &mut sink);
                    if out.cancelled || out.error.is_some() {
                        return out;
                    }
                    let scan = scan_state.lock();
                    let ct = scan.by_class.copy_totals();
                    // Prefer robocopy's own totals when available.
                    let (files, bytes) = scan.summary.map(|(_, f, b)| (f.copied, b.copied)).unwrap_or((ct.files, ct.bytes));
                    let mut s = state.lock();
                    s.bytes_total = bytes;
                    s.files_total = files;
                    s.files_done = 0;
                    s.bytes_done = 0;
                    s.current_file.clear();
                }
            }
            let mut s = state.lock();
            s.phase = "copying";
            s.copy_started = Some(Instant::now());
            // The copy pass reports its own folder headers; start the scan counters over.
            s.scan.dirs = 0;
            s.scan.files = 0;
        } else {
            state.lock().phase = "scanning";
        }
        let req = EngineRequest { job: job.draft.clone(), kind, log_path: self.log_path(&job.id, &run_id), cancel: cancel.clone() };
        let mut sink = Sink { state: state.clone(), cancel: cancel.clone() };
        let out = self.engine.run(&req, &mut sink);
        state.lock().phase = "finishing";
        out
    }

    /// Folder/file totals from the latest completed run of this job with the same robocopy
    /// command line (same paths and filters), used as the expected size of a new scan.
    fn expected_scan(&self, job: &Job) -> Option<(u64, u64)> {
        let runs = self.store.runs(Some(&job.id), None, 20).ok()?;
        runs.into_iter()
            .filter(|r| matches!(r.status, RunStatus::Success | RunStatus::Warning) && r.files.total + r.dirs.total > 0)
            .find(|r| r.command_line == self.engine.command_line(&job.draft, r.kind))
            .map(|r| (r.dirs.total, r.files.total))
    }

    fn fresh_preview(&self, job: &Job) -> Option<RunSummary> {
        let p = self.store.runs(Some(&job.id), Some(RunKind::Preview), 1).ok()?.into_iter().next()?;
        let age = chrono::DateTime::parse_from_rfc3339(&p.started_at).ok()?;
        let fresh = Utc::now().signed_duration_since(age) < chrono::Duration::minutes(30);
        let after_edit = p.started_at > job.updated_at;
        (fresh && after_edit && p.status != RunStatus::Failed && p.status != RunStatus::Cancelled).then_some(p)
    }

    fn build_summary(&self, s: &RunState, out: &EngineOutcome, duration: f64, status: RunStatus) -> RunSummary {
        let ct = s.by_class.copy_totals();
        let (dirs, files, bytes) = s.summary.unwrap_or_else(|| {
            let files = Totals { total: ct.files + s.by_class.failed.files, copied: ct.files, skipped: 0, mismatch: 0, failed: s.by_class.failed.files, extras: s.by_class.extra.files };
            let bytes = Totals { total: ct.bytes + s.by_class.failed.bytes, copied: ct.bytes, skipped: 0, mismatch: 0, failed: s.by_class.failed.bytes, extras: s.by_class.extra.bytes };
            let dirs = Totals { total: 0, copied: s.by_class.new_dir.files, skipped: 0, mismatch: 0, failed: 0, extras: s.by_class.extra_dir.files };
            (dirs, files, bytes)
        });
        let copy_secs = s.copy_secs().unwrap_or(duration);
        let bytes_done = if s.kind == RunKind::Execute { s.bytes_done } else { 0 };
        let mut error = out.error.clone();
        if !out.warnings.is_empty() && status != RunStatus::Running {
            let w = out.warnings.join("\n");
            error = Some(match error {
                Some(e) => format!("{e}\n{w}"),
                None => w,
            });
        }
        RunSummary {
            id: s.run_id.clone(),
            job_id: s.job_id.clone(),
            job_name: s.job_name.clone(),
            kind: s.kind,
            mode: s.job.mode,
            status,
            started_at: s.started_at.clone(),
            ended_at: Some(now_iso()),
            duration_sec: duration,
            exit_code: out.exit_code,
            exit_flags: out.exit_flags.clone(),
            by_class: s.by_class.clone(),
            dirs,
            files,
            bytes,
            bytes_planned: if s.kind == RunKind::Execute { s.bytes_total } else { bytes.copied },
            bytes_done,
            files_planned: if s.kind == RunKind::Execute { s.files_total } else { files.copied },
            files_done: if s.kind == RunKind::Execute { s.files_done } else { 0 },
            avg_bps: if s.kind == RunKind::Execute && copy_secs > 0.0 { bytes_done as f64 / copy_secs } else { 0.0 },
            peak_bps: s.samples.iter().map(|x| x.bps).fold(0.0, f64::max),
            speed_samples: s.samples.clone(),
            items_stored: if s.items.partial { ItemsStored::Partial } else { ItemsStored::All },
            command_line: self.engine.command_line(&s.job, s.kind),
            error,
            log_path: Some(self.log_path(&s.job_id, &s.run_id).to_string_lossy().to_string()),
            verify: s.verify_live(),
        }
    }

    fn complete(&self, state: &Arc<Mutex<RunState>>, out: EngineOutcome, cancel: &Arc<AtomicBool>) {
        let (summary, items) = {
            let mut s = state.lock();
            s.sample();
            // final sample so the chart reaches the end
            if s.kind == RunKind::Execute {
                let t = s.copy_secs().unwrap_or(0.0);
                let b = s.bytes_done as f64;
                if s.samples.last().map(|x| x.t < t - 0.2).unwrap_or(true) && t > 0.0 {
                    let bps = s.ema_bps;
                    s.samples.push(SpeedSample { t, bps, bytes: b });
                }
            }
            let duration = s.started.elapsed().as_secs_f64();
            let failed_files = s.summary.map(|(_, f, _)| f.failed).unwrap_or(s.by_class.failed.files);
            let mismatched = s.verify.as_ref().map_or(0, |v| v.files_mismatched);
            let status = if out.cancelled || cancel.load(Ordering::Relaxed) {
                RunStatus::Cancelled
            } else if out.error.is_some() && out.exit_code.map(|c| c >= 16 || c < 0).unwrap_or(true) {
                RunStatus::Failed
            } else if mismatched > 0 {
                RunStatus::Failed
            } else if failed_files > 0 || out.exit_code.map(|c| c >= 8).unwrap_or(false) || !out.warnings.is_empty() {
                RunStatus::Warning
            } else {
                RunStatus::Success
            };
            let mut summary = self.build_summary(&s, &out, duration, status);
            if mismatched > 0 {
                let what = if mismatched == 1 { "1 file differs".to_string() } else { format!("{mismatched} files differ") };
                let note = format!("Verification failed: {what} between source and destination (see Mismatch in Actions).");
                summary.error = Some(match summary.error.take() {
                    Some(e) => format!("{note}
{e}"),
                    None => note,
                });
            }
            let items = std::mem::replace(&mut s.items, ItemStore::new(0, [String::new(), String::new()]));
            (summary, items)
        };
        if let Err(e) = self.store.save_run(&summary) {
            log::error!("saving run failed: {e}");
        }
        if let Err(e) = self.store.save_items(&summary.id, items.persistent_items()) {
            log::error!("saving items failed: {e}");
        }
        self.remember(&summary.id, items);
        self.active.lock().remove(&summary.id);
        self.emitter.finished(&RunFinished { run_id: summary.id.clone(), job_id: summary.job_id.clone(), summary });
    }
}

/// Sink for the pre-copy scan: classify into a throwaway state, mirror counts into the live run.
struct ScanSink {
    scan: Arc<Mutex<RunState>>,
    live: Arc<Mutex<RunState>>,
    cancel: Arc<AtomicBool>,
}

impl EventSink for ScanSink {
    fn emit(&mut self, ev: EngineEvent) {
        let mut sc = self.scan.lock();
        sc.on_event(ev);
        let mut l = self.live.lock();
        l.files_total = sc.files_done;
        l.bytes_total = sc.bytes_done;
        l.current_file = sc.current_file.clone();
        l.scan.dirs = sc.scan.dirs;
        l.scan.files = sc.scan.files;
        if l.scan.current_dir != sc.scan.current_dir {
            l.scan.current_dir = sc.scan.current_dir.clone();
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

fn clone_shell(s: &RunState) -> RunState {
    RunState {
        run_id: s.run_id.clone(),
        job_id: s.job_id.clone(),
        job_name: s.job_name.clone(),
        job: s.job.clone(),
        kind: s.kind,
        phase: "scanning",
        started: Instant::now(),
        started_at: s.started_at.clone(),
        items: ItemStore::new(0, [String::new(), String::new()]),
        by_class: ClassStats::default(),
        counts: ClassCounts::default(),
        bytes_total: 0,
        files_total: 0,
        bytes_done: 0,
        files_done: 0,
        in_flight: HashMap::new(),
        io_written: 0,
        current_file: String::new(),
        current_size: 0,
        current_pct: 0.0,
        failed_live: 0,
        summary: None,
        samples: Vec::new(),
        last_sample: (0.0, 0),
        ema_bps: 0.0,
        copy_started: None,
        copy_ended: None,
        verify: None,
        verify_started: None,
        scan: ScanInfo { expected_dirs: s.scan.expected_dirs, expected_files: s.scan.expected_files, ..Default::default() },
    }
}
