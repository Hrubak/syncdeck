//! End-to-end: real robocopy against the generated test tree.
//! Needs C:\SyncTest (scripts/make-test-tree.ps1). The tree is rebuilt by each test.
//! Run: cargo test --test engine_e2e -- --ignored --test-threads=1 --nocapture

use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use syncdeck_lib::engine::robocopy::RobocopyEngine;
use syncdeck_lib::model::*;
use syncdeck_lib::runs::{now_iso, Emitter, RunManager};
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

fn rebuild_tree() {
    let script = format!("{}/../scripts/make-test-tree.ps1", env!("CARGO_MANIFEST_DIR"));
    let st = std::process::Command::new("powershell").args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &script]).status().unwrap();
    assert!(st.success(), "tree generator failed");
}

fn job(threads: u32) -> Job {
    let draft = JobDraft {
        id: None,
        name: format!("e2e mt{threads}"),
        source: r"C:\SyncTest\src".into(),
        destination: r"C:\SyncTest\dst\".into(),
        mode: SyncMode::Mirror,
        filters: Filters { include_masks: vec![], exclude_files: vec!["*.dwl2".into()], exclude_dirs: vec![], exclude_hidden: false, exclude_system: false, exclude_system_folders: true },
        options: Options { copy_attributes: true, copy_security: false, backup_mode: false, retries: 1, wait_seconds: 1, threads, log_level: LogLevel::Files, verify_after_copy: false, sp_backup_read: false },
        schedule: Schedule { kind: ScheduleKind::None, interval_minutes: 60, daily_time: "22:00".into(), days: vec![], enabled: false },
        sharepoint: None,
    };
    let now = now_iso();
    Job { draft, id: format!("job_e2e{threads}"), created_at: now.clone(), updated_at: now, last_run: None, last_preview: None, next_run_at: None }
}

fn run(mgr: &Arc<RunManager>, em: &Collect, job: &Job, kind: RunKind) -> RunSummary {
    let id = mgr.start(job.clone(), kind).unwrap();
    let t = Instant::now();
    loop {
        if let Some(f) = em.finished.lock().iter().find(|f| f.run_id == id) {
            return f.summary.clone();
        }
        assert!(t.elapsed() < Duration::from_secs(600), "run timed out");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn scenario(threads: u32) {
    rebuild_tree();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let em = Arc::new(Collect::default());
    let logs = std::env::temp_dir().join(format!("syncdeck-e2e-{threads}"));
    let mgr = RunManager::new(Arc::new(RobocopyEngine), store.clone(), em.clone(), logs);
    let job = job(threads);
    store.save_job(&job).unwrap();

    // 1. Preview: exact delta, nothing copied.
    let p = run(&mgr, &em, &job, RunKind::Preview);
    println!("preview: status={:?} exit={:?} files={:?} bytes={:?} err={:?}", p.status, p.exit_code, p.files, p.bytes, p.error);
    assert_eq!(p.status, RunStatus::Success, "{:?}", p.error);
    assert!(p.files.copied > 0 && p.bytes.copied > 3_000_000_000 / 2);
    assert_eq!(p.by_class.copy_totals().bytes, p.bytes.copied, "listed bytes == robocopy total");
    assert_eq!(p.by_class.extra.files, p.files.extras);
    let page = mgr.items_for(&p.id).unwrap().lock().query(&ItemQuery { classes: vec![], search: "žluťoučký".into(), offset: 0, limit: 10 });
    assert!(page.total >= 1, "unicode name searchable");

    // 2. Execute: copies exactly the previewed delta, with live progress.
    em.progress.lock().clear();
    let e = run(&mgr, &em, &job, RunKind::Execute);
    println!("execute: status={:?} exit={:?} files={:?} bytes={:?} avg={:.0} MB/s samples={} err={:?}", e.status, e.exit_code, e.files, e.bytes, e.avg_bps / 1e6, e.speed_samples.len(), e.error);
    assert_eq!(e.status, RunStatus::Success, "{:?}", e.error);
    assert_eq!(e.bytes.copied, p.bytes.copied, "execute copied what preview predicted");
    assert_eq!(e.files.copied, p.files.copied);
    assert_eq!(e.files.extras, p.files.extras);
    assert_eq!(e.bytes_done, e.bytes.copied, "tracked bytes == robocopy bytes");
    assert_eq!(e.bytes_planned, p.bytes.copied, "plan reused from fresh preview");

    let prog = em.progress.lock().clone();
    let copying: Vec<&Progress> = prog.iter().filter(|x| x.phase == "copying" && x.kind == RunKind::Execute).collect();
    let mid = copying.iter().filter(|x| x.bytes_done > 0 && x.bytes_done < x.bytes_total).count();
    println!("progress events: {} copying, {} with partial bytes", copying.len(), mid);
    assert!(mid >= 2, "live progress must move before completion");
    assert!(copying.windows(2).all(|w| w[1].bytes_done >= w[0].bytes_done), "bytes_done monotonic");

    // 3. In sync now: a new preview finds nothing to copy and no extras.
    em.progress.lock().clear();
    let p2 = run(&mgr, &em, &job, RunKind::Preview);
    println!("re-preview: exit={:?} files={:?}", p2.exit_code, p2.files);
    // Scan feedback: sized from the earlier run with the same command line, and the
    // folders/files checked never exceed robocopy's own totals.
    let scan: Vec<Progress> = em.progress.lock().iter().filter(|x| x.run_id == p2.id).cloned().collect();
    assert!(!scan.is_empty(), "progress during re-preview");
    assert!(scan.iter().all(|x| x.expected_files == Some(p.files.total) && x.expected_dirs == Some(p.dirs.total)), "expected totals from the first preview");
    assert!(scan.iter().all(|x| x.files_scanned <= p2.files.total && x.dirs_scanned <= p2.dirs.total));
    assert!(scan.windows(2).all(|w| w[1].files_scanned >= w[0].files_scanned), "files checked monotonic");
    assert_eq!(p2.files.copied, 0);
    assert_eq!(p2.files.extras, 0);
    assert_eq!(p2.exit_code, Some(0));
}

#[test]
#[ignore]
fn mirror_single_threaded() {
    scenario(1);
}

#[test]
#[ignore]
fn mirror_multi_threaded() {
    scenario(8);
}
