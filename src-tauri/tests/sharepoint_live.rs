//! Live SharePoint test against a real tenant. Opt-in: needs a job and a signed-in
//! connection saved by the app.
//!
//! It NEVER opens the app's databases for writing: on first use (or with
//! SYNCDECK_LIVE_FRESH=1) it snapshots them with `VACUUM INTO` into
//! %TEMP%\syncdeck-live\ and works there, keeping engine state (delta cache, upload
//! records, sessions) between runs. Tokens come from Credential Manager as in the app.
//!
//!   $env:SYNCDECK_LIVE_JOB = "job_..."
//!   $env:SYNCDECK_LIVE_KIND = "preview"      # or "execute"
//!   $env:SYNCDECK_LIVE_MODE = "mirror"       # optional: override the job's mode
//!   $env:SYNCDECK_LIVE_CANCEL_AT = "8388608" # optional: cancel after N bytes
//!   cargo test --test sharepoint_live -- --ignored --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use syncdeck_lib::engine::robocopy::RobocopyEngine;
use syncdeck_lib::engine::router::EngineRouter;
use syncdeck_lib::engine::sharepoint::state::SpState;
use syncdeck_lib::engine::sharepoint::SharePointEngine;
use syncdeck_lib::model::*;
use syncdeck_lib::runs::{Emitter, RunManager};
use syncdeck_lib::store::Store;

#[derive(Default)]
struct Collect {
    progress: Mutex<Vec<Progress>>,
    finished: Mutex<Vec<RunFinished>>,
}

impl Emitter for Collect {
    fn progress(&self, p: &Progress) {
        self.progress.lock().push(p.clone());
    }
    fn finished(&self, f: &RunFinished) {
        self.finished.lock().push(f.clone());
    }
}

#[test]
#[ignore]
fn live_run() {
    let job_id = std::env::var("SYNCDECK_LIVE_JOB").expect("set SYNCDECK_LIVE_JOB");
    let kind = if std::env::var("SYNCDECK_LIVE_KIND").as_deref() == Ok("execute") { RunKind::Execute } else { RunKind::Preview };
    let app_dir = std::path::PathBuf::from(std::env::var("APPDATA").unwrap()).join("com.syncdeck.app");
    let dir = std::env::temp_dir().join("syncdeck-live");
    let fresh = std::env::var("SYNCDECK_LIVE_FRESH").as_deref() == Ok("1");
    if fresh || !dir.join("syncdeck.db").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for db in ["syncdeck.db", "sharepoint.db"] {
            let src = rusqlite::Connection::open_with_flags(app_dir.join(db), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            src.execute("VACUUM INTO ?1", [dir.join(db).to_string_lossy().to_string()]).unwrap();
        }
        println!("snapshot of the app databases taken into {}", dir.display());
    }
    let store = Arc::new(Store::open(&dir.join("syncdeck.db")).unwrap());
    let sp = Arc::new(SharePointEngine::new(Arc::new(SpState::open(&dir.join("sharepoint.db")).unwrap())));
    let router = EngineRouter { default: Arc::new(RobocopyEngine), sharepoint: sp };
    let em = Arc::new(Collect::default());
    let mgr = RunManager::new(Arc::new(router), store.clone(), em.clone(), dir.join("logs"));
    let mut job = store.job(&job_id).unwrap().expect("job not found (re-snapshot with SYNCDECK_LIVE_FRESH=1?)");
    if let Ok(m) = std::env::var("SYNCDECK_LIVE_MODE") {
        job.draft.mode = if m == "mirror" { SyncMode::Mirror } else { SyncMode::Copy };
    }
    let t = Instant::now();
    let run_id = mgr.start(job, kind).unwrap();
    // Optional: cancel once this many bytes are uploaded (to test resume).
    let cancel_at: Option<u64> = std::env::var("SYNCDECK_LIVE_CANCEL_AT").ok().and_then(|v| v.parse().ok());
    let mut cancelled = false;
    let summary = loop {
        if let (Some(at), false) = (cancel_at, cancelled) {
            if em.progress.lock().last().is_some_and(|p| p.bytes_done >= at) {
                println!("cancelling at {} bytes", em.progress.lock().last().unwrap().bytes_done);
                mgr.cancel(&run_id);
                cancelled = true;
            }
        }
        if let Some(f) = em.finished.lock().iter().find(|f| f.run_id == run_id) {
            break f.summary.clone();
        }
        assert!(t.elapsed() < Duration::from_secs(1800), "timed out");
        std::thread::sleep(Duration::from_millis(50));
    };
    let prog = em.progress.lock();
    let max_pct = prog.iter().map(|p| p.current_file_pct).fold(0.0, f64::max);
    let mid_file = prog.iter().filter(|p| p.current_file_pct > 0.0 && p.current_file_pct < 1.0).count();
    println!("run {run_id}: {:?} in {:.1}s, error: {:?}", summary.status, summary.duration_sec, summary.error);
    println!("files {:?}\nbytes {:?}\ndirs {:?}", summary.files, summary.bytes, summary.dirs);
    println!("by class: {:?}", summary.by_class);
    println!("exit {:?} {:?}; progress events {}, mid-file progress events {mid_file}, max file pct {max_pct:.2}; peak {:.0} B/s", summary.exit_code, summary.exit_flags, prog.len(), summary.peak_bps);
    let page = mgr.query_live(&run_id, &ItemQuery { classes: vec![], search: String::new(), offset: 0, limit: 100 });
    let items = page.or_else(|| mgr.items_for(&run_id).map(|s| s.lock().query(&ItemQuery { classes: vec![], search: String::new(), offset: 0, limit: 100 })));
    for it in items.map(|p| p.items).unwrap_or_default() {
        println!("  {:?} {} {} {:?}", it.cls, it.size, it.path, it.message);
    }
    if let Some(lp) = &summary.log_path {
        let b = std::fs::read(lp).unwrap_or_default();
        let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        println!("---- log ----\n{}", String::from_utf16_lossy(&u).trim_start_matches('\u{feff}'));
    }
}
