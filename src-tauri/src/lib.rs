//! Syncdeck: job-based sync console on top of robocopy.
//!
//! Layout:
//!   engine/   SyncEngine trait + robocopy implementation (args, streaming parser, runner)
//!   runs      run orchestration, live progress, persistence of results
//!   items     compact in-memory action lists (1M+ rows)
//!   store     SQLite (jobs, runs, failed/extra items)
//!   scheduler interval/daily scheduling
//!   tray      tray icon, background mode, exit
//!   migration DFS file server migrations (records, seed job preset, prerequisites)
//!   permissions source share + NTFS permission report (read-only)
//!   dfsr        DFS Replication health and backlog of a migration (read-only)
//!   dfsn        DFS Namespace folder targets of a migration (read-only); dfsn::switch adds the
//!               new target / takes the old one offline on confirm, with undo (slice 8)
//!   gpo         GPO drive maps still pointing at a migration's old server (read-only)
//!   share       share on the new server: read-only preview, create on confirm, rollback
//!   powershell local runner for fixed built-in scripts (JSON in/out)

pub mod engine;
pub mod items;
pub mod dfsn;
pub mod dfsr;
pub mod gpo;
pub mod migration;
pub mod permissions;
pub mod share;
pub mod model;
pub mod powershell;
pub mod runs;
pub mod scheduler;
pub mod smb;
pub mod smb_commands;
pub mod sp_commands;
pub mod store;
pub mod tray;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, Emitter as _, Manager, State};

use engine::robocopy::args::clean_root;
use engine::robocopy::RobocopyEngine;
use items::ItemStore;
use model::*;
use runs::{now_iso, Emitter, RunManager};
use store::Store;

pub struct AppState {
    pub(crate) store: Arc<Store>,
    pub(crate) runs: Arc<RunManager>,
    pub(crate) sp: Arc<engine::sharepoint::SharePointEngine>,
    pub(crate) sign_in_cancel: Arc<AtomicBool>,
    /// Pause schedules (tray / Settings). In memory only: every start begins unpaused.
    pub(crate) paused: Arc<AtomicBool>,
}

struct TauriEmitter(AppHandle);

impl Emitter for TauriEmitter {
    fn progress(&self, p: &Progress) {
        let _ = self.0.emit("run-progress", p);
    }
    fn finished(&self, f: &RunFinished) {
        let _ = self.0.emit("run-finished", f);
    }
}

type R<T> = Result<T, String>;

#[tauri::command]
fn list_jobs(s: State<AppState>) -> R<Vec<Job>> {
    Ok(s.store.jobs()?.into_iter().map(|j| scheduler::decorate(&s.store, j)).collect())
}

#[tauri::command]
fn get_job(s: State<AppState>, id: String) -> R<Job> {
    let j = s.store.job(&id)?.ok_or("Job not found")?;
    Ok(scheduler::decorate(&s.store, j))
}

fn validate(d: &JobDraft) -> R<()> {
    if d.name.trim().is_empty() {
        return Err("Job name is required".into());
    }
    if d.source.trim().is_empty() || d.destination.trim().is_empty() {
        return Err("Source and destination are required".into());
    }
    if d.is_sharepoint() {
        return Ok(()); // destination is a SharePoint folder; the engine checks the source
    }
    check_roots(&d.source, &d.destination)
}

/// Normalises both roots and rejects: identical paths, destination inside source,
/// or source inside destination (a mirror would then delete everything else in the destination).
/// Uses `norm_root` alone, not `clean_root`: clean_root turns a drive root `D:\` into
/// `D:\.` (C-runtime quote workaround), which would break the prefix comparison.
fn check_roots(source: &str, destination: &str) -> R<()> {
    let a = engine::robocopy::parser::norm_root(source);
    let b = engine::robocopy::parser::norm_root(destination);
    if a == b {
        return Err("Destination must differ from source".into());
    }
    if b.starts_with(&a) {
        return Err("Destination is inside the source tree".into());
    }
    if a.starts_with(&b) {
        return Err("Source is inside the destination tree. Mirroring would delete everything else in the destination".into());
    }
    Ok(())
}

#[tauri::command]
fn save_job(s: State<AppState>, job: JobDraft) -> R<Job> {
    persist_job(&s.store, job)
}

/// Validates and saves a job draft (new or existing); used by `save_job` and the migration seed job.
pub(crate) fn persist_job(store: &Arc<Store>, job: JobDraft) -> R<Job> {
    validate(&job)?;
    let now = now_iso();
    let saved = match job.id.clone().and_then(|id| store.job(&id).ok().flatten()) {
        Some(existing) => Job { draft: JobDraft { id: Some(existing.id.clone()), ..job }, updated_at: now, ..existing },
        None => {
            let id = format!("job_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
            Job { draft: JobDraft { id: Some(id.clone()), ..job }, id, created_at: now.clone(), updated_at: now, last_run: None, last_preview: None, next_run_at: None }
        }
    };
    store.save_job(&saved)?;
    Ok(scheduler::decorate(store, saved))
}

#[tauri::command]
fn delete_job(s: State<AppState>, id: String) -> R<()> {
    if s.runs.is_job_running(&id) {
        return Err("Stop the running job first".into());
    }
    s.store.delete_job(&id)
}

#[tauri::command]
fn start_run(s: State<AppState>, job_id: String, kind: RunKind) -> R<String> {
    let job = s.store.job(&job_id)?.ok_or("Job not found")?;
    s.runs.start(job, kind)
}

#[tauri::command]
fn cancel_run(s: State<AppState>, run_id: String) {
    s.runs.cancel(&run_id);
}

#[tauri::command]
fn active_runs(s: State<AppState>) -> Vec<Progress> {
    s.runs.active_progress()
}

#[tauri::command]
fn get_run(s: State<AppState>, run_id: String) -> R<RunSummary> {
    s.store.run(&run_id)?.ok_or_else(|| "Run not found".into())
}

#[tauri::command]
fn list_runs(s: State<AppState>, job_id: Option<String>, limit: usize) -> R<Vec<RunSummary>> {
    let mut v = s.store.runs(job_id.as_deref(), None, limit)?;
    for r in &mut v {
        if r.speed_samples.len() > 200 {
            let step = r.speed_samples.len() / 200 + 1;
            r.speed_samples = std::mem::take(&mut r.speed_samples).into_iter().step_by(step).collect();
        }
    }
    Ok(v)
}

/// Items of a run: live state, then memory cache, then SQLite (failed/extra only).
fn with_items<T>(s: &AppState, run_id: &str, f: impl FnOnce(&ItemStore) -> T) -> R<T> {
    if let Some(store) = s.runs.items_for(run_id) {
        return Ok(f(&store.lock()));
    }
    let run = s.store.run(run_id)?.ok_or("Run not found")?;
    let job = s.store.job(&run.job_id)?;
    let roots = job.map(|j| [j.draft.source, j.draft.destination]).unwrap_or_default();
    let items = ItemStore::from_items(s.store.items(run_id)?, roots);
    let out = f(&items);
    s.runs.remember(run_id, items);
    Ok(out)
}

#[tauri::command]
fn query_items(s: State<AppState>, run_id: String, query: ItemQuery) -> R<ItemPage> {
    if let Some(p) = s.runs.query_live(&run_id, &query) {
        return Ok(p);
    }
    with_items(&s, &run_id, |i| i.query(&query))
}

#[tauri::command]
fn folder_breakdown(s: State<AppState>, run_id: String, depth: usize, limit: usize) -> R<Vec<FolderStat>> {
    if let Some(v) = s.runs.folders_live(&run_id, depth, limit) {
        return Ok(v);
    }
    with_items(&s, &run_id, |i| i.folders(depth, limit))
}

/// Reads only the end of a UTF-16 LE log (BOM at byte 0, so code units start at even file
/// offsets) and returns exactly what the old full-read implementation produced: the decoded
/// text without `\r`, sliced to the last `tail_bytes` bytes at a char boundary.
/// The second value is the number of file bytes actually read (so tests can check it).
fn read_log_tail_inner<R: std::io::Read + std::io::Seek>(mut src: R, tail_bytes: usize) -> std::io::Result<(String, usize)> {
    let file_len = std::io::Seek::seek(&mut src, std::io::SeekFrom::End(0))? as usize;
    // Every code unit becomes at least one UTF-8 byte after `\r` removal; 4x + slack is enough
    // for CRLF-heavy text. Rounded to an even start so code units stay whole.
    let want = (tail_bytes as u64).saturating_mul(4).saturating_add(4) as usize;
    let start = if want >= file_len { 0 } else { (file_len - want) & !1 };
    std::io::Seek::seek(&mut src, std::io::SeekFrom::Start(start as u64))?;
    let mut buf = vec![0u8; file_len - start];
    std::io::Read::read_exact(&mut src, &mut buf)?;
    // A low surrogate at the start of the slice belongs to a pair whose high half is in the
    // unread prefix; dropping it matches the old output, which never contained a lone one.
    let units_start = if start > 0 && buf.len() >= 2 {
        let first = u16::from_le_bytes([buf[0], buf[1]]);
        usize::from((0xDC00..0xE000).contains(&first)) * 2
    } else {
        0
    };
    let body = &buf[units_start..];
    let mut text = engine::robocopy::parser::Utf16Decoder::default().decode(body);
    if start == 0 {
        text = text.trim_start_matches('\u{feff}').to_string(); // the BOM is only at byte 0
    }
    text = text.replace('\r', "");
    let cut = text.len().saturating_sub(tail_bytes);
    let cut = (cut..text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(text.len());
    Ok((text[cut..].to_string(), buf.len()))
}

fn read_log_tail(path: &std::path::Path, tail_bytes: usize) -> std::io::Result<String> {
    let (text, _) = read_log_tail_inner(std::fs::File::open(path)?, tail_bytes)?;
    Ok(text)
}

#[tauri::command]
fn read_log(s: State<AppState>, run_id: String, tail_bytes: usize) -> R<String> {
    let run = s.store.run(&run_id)?.ok_or("Run not found")?;
    let tail_bytes = tail_bytes.min(16 * 1024 * 1024); // a bad UI value must not ask for a huge buffer
    let mut out = String::new();
    for suffix in [".scan.log", ".log"] {
        let p = s.runs.log_path(&run.job_id, &format!("{run_id}{}", suffix.trim_end_matches(".log")));
        let Ok(text) = read_log_tail(&p, tail_bytes) else { continue };
        out.push_str(&format!("==> {}\n{}\n", p.display(), text));
    }
    if out.is_empty() {
        out = "(no log file)".into();
    }
    Ok(out)
}

#[tauri::command]
fn command_line(s: State<AppState>, job: JobDraft, kind: RunKind) -> String {
    s.runs.engine().command_line(&job, kind)
}

#[tauri::command]
fn get_settings(s: State<AppState>) -> AppSettings {
    s.store.settings()
}

#[tauri::command]
fn save_settings(s: State<AppState>, settings: AppSettings) -> R<AppSettings> {
    s.store.save_settings(&settings)?;
    Ok(settings)
}

#[tauri::command]
fn get_schedules_paused(s: State<AppState>) -> bool {
    s.paused.load(Ordering::Relaxed)
}

#[tauri::command]
fn set_schedules_paused(app: AppHandle, paused: bool) {
    tray::set_paused(&app, paused);
}

#[tauri::command]
async fn validate_path(app: AppHandle, path: String) -> PathInfo {
    if path.trim().to_lowercase().starts_with("https://") {
        // SharePoint folders are checked by the picker and at run time.
        return PathInfo { exists: true, is_unc: false, message: None };
    }
    let is_unc = path.starts_with("\\\\");
    let p = clean_root(&path);
    if p.is_empty() {
        return PathInfo { exists: false, is_unc, message: Some("Empty path".into()) };
    }
    // Network paths can hang: check off the UI thread with a timeout.
    let store = app.state::<AppState>().store.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Saved SMB credential for this share: connect for the duration of the check.
        let _smb = match smb_commands::acquire(&store, &[p.as_str()]) {
            Ok(g) => g,
            Err(m) => {
                let _ = tx.send(Err(std::io::Error::other(m)));
                return;
            }
        };
        let _ = tx.send(std::fs::metadata(&p).map(|m| m.is_dir()));
    });
    match rx.recv_timeout(std::time::Duration::from_secs(4)) {
        Ok(Ok(true)) => PathInfo { exists: true, is_unc, message: None },
        Ok(Ok(false)) => PathInfo { exists: false, is_unc, message: Some("Not a folder".into()) },
        Ok(Err(e)) => PathInfo { exists: false, is_unc, message: Some(e.to_string()) },
        Err(_) => PathInfo { exists: false, is_unc, message: Some("Timed out reaching path".into()) },
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // First: a second launch only brings the running instance forward (one scheduler).
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| tray::show_main(app)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let store = Arc::new(Store::open(&dir.join("syncdeck.db")).map_err(|e| format!("database: {e}"))?);
            let _ = store.fail_stale_runs();
            let sp_state = Arc::new(engine::sharepoint::state::SpState::open(&dir.join("sharepoint.db")).map_err(|e| format!("sharepoint state: {e}"))?);
            let sp = Arc::new(engine::sharepoint::SharePointEngine::new(sp_state));
            let router = engine::router::EngineRouter { default: Arc::new(RobocopyEngine), sharepoint: sp.clone() };
            let runs = RunManager::new(Arc::new(router), store.clone(), Arc::new(TauriEmitter(app.handle().clone())), dir.join("logs"));
            let paused = Arc::new(AtomicBool::new(false));
            scheduler::spawn(store.clone(), runs.clone(), paused.clone());
            app.manage(AppState { store, runs, sp, sign_in_cancel: sp_commands::new_cancel(), paused });
            tray::build(app.handle())?;
            Ok(())
        })
        .on_window_event(tray::on_window_event)
        .invoke_handler(tauri::generate_handler![
            list_jobs,
            get_job,
            save_job,
            delete_job,
            start_run,
            cancel_run,
            active_runs,
            get_run,
            list_runs,
            query_items,
            folder_breakdown,
            read_log,
            command_line,
            validate_path,
            get_settings,
            save_settings,
            get_schedules_paused,
            set_schedules_paused,
            migration::list_migrations,
            migration::get_migration,
            migration::save_migration,
            migration::delete_migration,
            migration::create_seed_job,
            migration::migration_prereqs,
            permissions::migration_permissions,
            dfsr::migration_dfsr_health,
            dfsn::migration_namespace_check,
            dfsn::switch::migration_namespace_plan,
            dfsn::switch::migration_namespace_change,
            dfsn::switch::migration_namespace_undo,
            gpo::migration_gpo_drive_check,
            share::migration_share_plan,
            share::migration_share_create,
            share::migration_share_remove,
            smb_commands::smb_list,
            smb_commands::smb_save,
            smb_commands::smb_delete,
            smb_commands::smb_test,
            sp_commands::sp_list_profiles,
            sp_commands::sp_save_profile,
            sp_commands::sp_delete_profile,
            sp_commands::sp_sign_in,
            sp_commands::sp_cancel_sign_in,
            sp_commands::sp_search_sites,
            sp_commands::sp_site_by_url,
            sp_commands::sp_list_drives,
            sp_commands::sp_drive_root,
            sp_commands::sp_list_folders,
            sp_commands::sp_create_folder
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(source: &str, destination: &str) -> String {
        check_roots(source, destination).unwrap_err()
    }

    #[test]
    fn source_inside_destination_is_rejected() {
        assert_eq!(err(r"D:\data", r"D:\"), "Source is inside the destination tree. Mirroring would delete everything else in the destination");
        assert_eq!(err(r"D:\data\sub", r"D:\data"), "Source is inside the destination tree. Mirroring would delete everything else in the destination");
        assert_eq!(err(r"\\srv\share\sub", r"\\srv\share"), "Source is inside the destination tree. Mirroring would delete everything else in the destination");
    }

    #[test]
    fn slashes_and_case_are_normalised() {
        assert_eq!(err("D:/Data/", r"d:\"), "Source is inside the destination tree. Mirroring would delete everything else in the destination");
    }

    #[test]
    fn existing_checks_unchanged() {
        assert_eq!(err(r"D:\data", r"D:\data\backup"), "Destination is inside the source tree");
        assert_eq!(err(r"D:\", r"D:\data"), "Destination is inside the source tree");
        assert_eq!(err(r"D:\data", r"d:\DATA\"), "Destination must differ from source");
    }

    #[test]
    fn unrelated_roots_are_accepted() {
        assert!(check_roots(r"D:\data", r"D:\data2").is_ok());
        assert!(check_roots(r"D:\data2", r"D:\data").is_ok());
        assert!(check_roots(r"D:\data", r"E:\data").is_ok());
        assert!(check_roots(r"\\srv\a", r"\\srv\b").is_ok());
    }

    // --- read_log_tail ---

    static TAIL_TEST_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn utf16le(s: &str) -> Vec<u8> {
        let mut v = vec![0xFF, 0xFE];
        for u in s.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v
    }

    /// The pre-change algorithm, kept as the reference.
    fn old_tail(bytes: &[u8], tail_bytes: usize) -> String {
        let text = crate::engine::robocopy::parser::Utf16Decoder::default().decode(bytes);
        let text = text.trim_start_matches('\u{feff}').replace('\r', "");
        let cut = text.len().saturating_sub(tail_bytes);
        let cut = (cut..text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(text.len());
        text[cut..].to_string()
    }

    struct TempLog {
        path: std::path::PathBuf,
    }

    impl TempLog {
        fn new(content: &str) -> Self {
            let seq = TAIL_TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("syncdeck_tail_test_{}_{}.log", std::process::id(), seq));
            std::fs::write(&path, utf16le(content)).unwrap();
            TempLog { path }
        }
    }

    impl Drop for TempLog {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    fn compare(content: &str, tail: usize) {
        let log = TempLog::new(content);
        let bytes = std::fs::read(&log.path).unwrap();
        let expected = old_tail(&bytes, tail);
        let actual = read_log_tail(&log.path, tail).unwrap();
        assert_eq!(actual, expected, "tail={tail}, content chars={}", content.chars().count());
    }

    #[test]
    fn tail_small_file_reads_whole() {
        compare("line one\r\nline two\r\nline three\r\n", 1024);
    }

    #[test]
    fn tail_zero_is_empty() {
        compare("some content here\r\nmore content\r\n", 0);
        compare("ab\r\n", 0);
    }

    #[test]
    fn tail_big_file_reads_only_the_tail() {
        let content: String = (0..200_000).map(|i| format!("line {:06} some text\r\n", i)).collect();
        let log = TempLog::new(&content);
        let tail = 256 * 1024;
        let bytes = std::fs::read(&log.path).unwrap();
        let expected = old_tail(&bytes, tail);
        assert!(!expected.is_empty());
        let f = std::fs::File::open(&log.path).unwrap();
        let (actual, read) = read_log_tail_inner(f, tail).unwrap();
        assert_eq!(actual, expected);
        assert!(read <= tail * 4 + 4, "read {read} bytes, limit {}", tail * 4 + 4);
    }

    #[test]
    fn tail_non_ascii() {
        let content: String = (0..300).map(|i| format!("ä € 漢字 line {i}\r\n")).collect();
        compare(&content, 1000);
    }

    #[test]
    fn tail_surrogate_pairs() {
        for tail in [7usize, 8, 9, 10, 11] {
            compare(&"😀\r\n".repeat(40), tail);
            compare(&"x😀y\r\n".repeat(40), tail);
        }
        // No line endings: the cut lands on every possible unit position.
        let content = "😀".repeat(60);
        for tail in [7usize, 8, 9, 10, 11] {
            compare(&content, tail);
        }
    }

    #[test]
    fn tail_lf_only() {
        let content: String = (0..10_000).map(|i| format!("line {i:04}\n")).collect();
        compare(&content, 4096);
    }

    #[test]
    fn tail_larger_than_file() {
        compare("tiny\r\nlog\r\n", 10 * 1024 * 1024);
    }

    #[test]
    fn tail_missing_file_is_err() {
        let p = std::env::temp_dir().join("syncdeck_tail_test_missing.log");
        assert!(read_log_tail(&p, 1024).is_err());
    }
}
