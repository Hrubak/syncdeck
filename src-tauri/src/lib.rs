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

#[tauri::command]
fn read_log(s: State<AppState>, run_id: String, tail_bytes: usize) -> R<String> {
    let run = s.store.run(&run_id)?.ok_or("Run not found")?;
    let mut out = String::new();
    for suffix in [".scan.log", ".log"] {
        let p = s.runs.log_path(&run.job_id, &format!("{run_id}{}", suffix.trim_end_matches(".log")));
        let Ok(bytes) = std::fs::read(&p) else { continue };
        let text = engine::robocopy::parser::Utf16Decoder::default().decode(&bytes);
        let text = text.trim_start_matches('\u{feff}').replace('\r', "");
        let start = text.len().saturating_sub(tail_bytes);
        let start = (start..text.len()).find(|&i| text.is_char_boundary(i)).unwrap_or(text.len());
        out.push_str(&format!("==> {}\n{}\n", p.display(), &text[start..]));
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
}
