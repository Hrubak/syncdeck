//! DFS file server migrations: records, the DFSR pre-seed job preset, prerequisites.
//!
//! A migration is not a job type. It links an ordinary robocopy job (the seed job) and reads
//! that job's last run; nothing here touches `engine/`.

use tauri::State;

use crate::model::*;
use crate::powershell::{self, Script};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

/// Microsoft's DFSR pre-seed command is `robocopy /E /B /COPYALL /R:6 /W:5 /MT:64 /XD DfsrPrivate`.
/// Mapped onto the job model, this gives `/E /COPY:DATSO /DCOPY:DAT /ZB /MT:64 /R:6 /W:5 /XD
/// DfsrPrivate`. Not expressible: `U` (auditing / SACL) of /COPYALL; the UI and docs warn.
pub fn seed_job_draft(m: &MigrationDraft) -> JobDraft {
    JobDraft {
        id: None,
        name: format!("{} â€” DFSR pre-seed", m.name.trim()),
        source: m.source_share.trim().to_string(),
        destination: m.target_path.trim().to_string(),
        mode: SyncMode::Copy,
        filters: Filters {
            include_masks: vec![],
            exclude_files: vec![],
            exclude_dirs: vec!["DfsrPrivate".into()],
            exclude_hidden: false,
            exclude_system: false,
            exclude_system_folders: false,
        },
        options: Options {
            copy_attributes: true,
            copy_security: true,
            backup_mode: true,
            retries: 6,
            wait_seconds: 5,
            threads: 64,
            log_level: LogLevel::Files,
            verify_after_copy: false,
            sp_backup_read: false,
        },
        schedule: Schedule { kind: ScheduleKind::None, interval_minutes: 60, daily_time: "22:00".into(), days: vec![], enabled: false },
        sharepoint: None,
    }
}

fn validate(d: &MigrationDraft) -> R<()> {
    if d.name.trim().is_empty() {
        return Err("Migration name is required".into());
    }
    let src = d.source_share.trim();
    if !src.starts_with(r"\\") || src.trim_start_matches('\\').split('\\').filter(|s| !s.is_empty()).count() < 2 {
        return Err(r"Source share must be a UNC path like \\oldfs\Projects".into());
    }
    if d.target_path.trim().is_empty() {
        return Err("Target path is required".into());
    }
    if let Some(ns) = d.namespace_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !ns.starts_with(r"\\") {
            return Err(r"DFS namespace path must be a UNC path like \\corp.local\files\Projects".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub fn list_migrations(s: State<AppState>) -> R<Vec<Migration>> {
    s.store.migrations()
}

#[tauri::command]
pub fn get_migration(s: State<AppState>, id: String) -> R<Migration> {
    s.store.migration(&id)?.ok_or_else(|| "Migration not found".into())
}

#[tauri::command]
pub fn save_migration(s: State<AppState>, migration: MigrationDraft) -> R<Migration> {
    validate(&migration)?;
    let mut d = migration;
    d.namespace_path = d.namespace_path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let now = now_iso();
    let saved = match d.id.clone().and_then(|id| s.store.migration(&id).ok().flatten()) {
        Some(existing) => Migration { draft: MigrationDraft { id: Some(existing.id.clone()), ..d }, updated_at: now, ..existing },
        None => {
            let id = format!("mig_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
            Migration { draft: MigrationDraft { id: Some(id.clone()), ..d }, id, created_at: now.clone(), updated_at: now, dfsr_health: None, namespace_report: None, gpo_drive_report: None, share_plan: None, share_action: None, namespace_plan: None, namespace_actions: vec![] }
        }
    };
    s.store.save_migration(&saved)?;
    Ok(saved)
}

#[tauri::command]
pub fn delete_migration(s: State<AppState>, id: String) -> R<()> {
    s.store.delete_migration(&id)
}

/// Creates the pre-seed job from the migration's source and target and links it.
/// Refuses when a linked job still exists, so a second click cannot make duplicates.
#[tauri::command]
pub fn create_seed_job(s: State<AppState>, migration_id: String) -> R<Migration> {
    let mut m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    if let Some(id) = &m.draft.seed_job_id {
        if s.store.job(id)?.is_some() {
            return Err("This migration already has a seed job".into());
        }
    }
    let job = crate::persist_job(&s.store, seed_job_draft(&m.draft))?;
    m.draft.seed_job_id = Some(job.id);
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

/// robocopy exit-code bit for a fatal error (`ROBOCOPY_FATAL_BIT` in src/lib/migration.ts).
const ROBOCOPY_FATAL_BIT: i32 = 16;

/// What the seed step reads: whether the linked job still exists and its latest real run.
#[derive(Debug, Default)]
pub struct SeedFacts {
    pub job_exists: bool,
    pub last_execute: Option<RunSummary>,
}

impl SeedFacts {
    pub fn read(store: &crate::store::Store, m: &Migration) -> R<SeedFacts> {
        let Some(id) = m.draft.seed_job_id.as_deref() else {
            return Ok(SeedFacts::default());
        };
        Ok(SeedFacts {
            job_exists: store.job(id)?.is_some(),
            last_execute: store.runs(Some(id), Some(RunKind::Execute), 1)?.into_iter().next(),
        })
    }
}

/// "Seed complete", as `seedState` in src/lib/migration.ts: why not, or None.
fn seed_problem(m: &Migration, seed: &SeedFacts) -> Option<String> {
    if m.draft.seed_job_id.is_none() {
        return Some("create the seed job first".into());
    }
    if !seed.job_exists {
        return Some("the linked seed job was deleted".into());
    }
    let Some(run) = &seed.last_execute else {
        return Some("the seed job has not run yet (previews do not count)".into());
    };
    match run.status {
        RunStatus::Success | RunStatus::Warning => {}
        RunStatus::Running => return Some("the seed job is running".into()),
        s => return Some(format!("its last run {}", format!("{s:?}").to_ascii_lowercase())),
    }
    if run.by_class.failed.files > 0 {
        return Some(format!("{} file(s) failed to copy", run.by_class.failed.files));
    }
    if run.exit_code.is_some_and(|c| c & ROBOCOPY_FATAL_BIT != 0) {
        return Some(format!("fatal error (exit code {})", run.exit_code.unwrap_or_default()));
    }
    None
}

/// The cutover checklist steps that are not done from their own checks: `checklist` in
/// src/lib/migration.ts (same rules, same stale checks), except that overrides never count.
/// Gates writes that need "Safe to remove old server". The two namespace steps are left to the
/// caller, which has a fresh namespace check. Each entry reads "Step: why".
pub fn checks_not_done(m: &Migration, seed: &SeedFacts) -> Vec<String> {
    let norm = crate::dfsn::norm;
    let c = &m.draft.checklist;
    let mut out = Vec::new();
    let mut step = |label: &str, problem: Option<String>, over: Option<bool>| {
        if let Some(p) = problem {
            let forced = if over == Some(true) { " (forced done by you, but changes need the check itself)" } else { "" };
            out.push(format!("{label}: {p}{forced}."));
        }
    };
    step("Seed complete", seed_problem(m, seed), None);

    let dfsr = match &m.dfsr_health {
        None => Some("not checked yet".to_string()),
        Some(r) if !r.healthy => Some(format!("the last check is not Healthy{}", r.reasons.first().map(|x| format!(" ({})", x.trim_end_matches('.'))).unwrap_or_default())),
        _ => None,
    };
    step("DFSR healthy", dfsr, c.dfsr_healthy_override);

    let share = match &m.share_plan {
        None => Some("not previewed yet".to_string()),
        Some(p) if norm(&p.source_share) != norm(&m.draft.source_share) || norm(&p.target_path) != norm(&m.draft.target_path) => {
            Some("the source share or target folder changed since the last preview".into())
        }
        Some(p) if !p.share_ready => Some(p.ready_reasons.first().map(|x| x.trim_end_matches('.').to_string()).unwrap_or_else(|| "not ready".into())),
        _ => None,
    };
    step("Share created on new server", share, c.share_created_override);

    let old_host = crate::permissions::split_unc(&m.draft.source_share).map(|(h, _)| h.to_ascii_lowercase()).unwrap_or_default();
    let ns = m.draft.namespace_path.as_deref().unwrap_or("");
    let gpo = m.gpo_drive_report.as_ref();
    let gpo_stale = gpo.is_some_and(|r| r.old_server.trim().to_ascii_lowercase() != old_host || norm(&r.namespace_path) != norm(ns));
    let first = |v: &[String]| v.first().map(|x| x.trim_end_matches('.').to_string()).unwrap_or_else(|| "not done".into());
    let maps = match gpo {
        None => Some("not checked yet".to_string()),
        Some(_) if gpo_stale => Some("the source share or namespace folder changed since the last check".into()),
        Some(r) if !r.no_old_drive_maps => Some(first(&r.reasons)),
        _ => None,
    };
    step("No drive maps to old server", maps, c.no_old_drive_maps_override);
    let paths = match gpo {
        None => Some("not checked yet".to_string()),
        Some(_) if gpo_stale => Some("the source share or namespace folder changed since the last check".into()),
        Some(r) if !r.paths_checked => Some("the last GPO check did not cover redirects and shortcuts".into()),
        Some(r) if !r.no_old_gpo_paths => Some(first(&r.path_reasons)),
        _ => None,
    };
    step("No redirects/shortcuts to old server", paths, c.no_old_gpo_paths_override);
    out
}

/// RSAT modules check. Runs off the UI thread; PowerShell can take a few seconds.
#[tauri::command]
pub async fn migration_prereqs() -> R<PrereqReport> {
    tauri::async_runtime::spawn_blocking(|| powershell::run::<PrereqReport>(Script::Prereqs, &serde_json::json!({}), powershell::DEFAULT_TIMEOUT))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::robocopy::args::build_args;

    fn draft() -> MigrationDraft {
        MigrationDraft {
            id: None,
            name: "Projects".into(),
            source_share: r"\\oldfs\Projects".into(),
            target_path: r"D:\Shares\Projects".into(),
            namespace_path: None,
            seed_job_id: None,
            checklist: MigrationChecklist::default(),
        }
    }

    #[test]
    fn seed_job_maps_microsoft_preseed_flags() {
        let j = seed_job_draft(&draft());
        assert_eq!(j.mode, SyncMode::Copy);
        let a = build_args(&j, RunKind::Execute, None).join(" ");
        for want in ["/E", "/COPY:DATSO", "/DCOPY:DAT", "/ZB", "/MT:64", "/R:6", "/W:5", "/XD DfsrPrivate"] {
            assert!(a.contains(want), "missing {want} in {a}");
        }
        assert!(!a.contains("/MIR"));
        assert!(!a.contains("/XA:"));
    }

    #[test]
    fn validates_unc_source() {
        assert!(validate(&draft()).is_ok());
        assert!(validate(&MigrationDraft { source_share: r"D:\Projects".into(), ..draft() }).is_err());
        assert!(validate(&MigrationDraft { source_share: r"\\oldfs".into(), ..draft() }).is_err());
        assert!(validate(&MigrationDraft { target_path: " ".into(), ..draft() }).is_err());
        assert!(validate(&MigrationDraft { namespace_path: Some(r"files\Projects".into()), ..draft() }).is_err());
    }

    #[test]
    fn prereq_report_parses_script_shape() {
        let v = serde_json::json!({
            "isServer": true, "osCaption": "Microsoft Windows Server 2022 Standard",
            "modules": [{"name":"DFSR","installed":true,"version":"2.0.0.0"},{"name":"DFSN","installed":true,"version":"1.0.0.0"},{"name":"GroupPolicy","installed":false,"version":null}],
            "installCommand": "Install-WindowsFeature GPMC"
        });
        let r: PrereqReport = serde_json::from_value(v).unwrap();
        assert_eq!(r.modules.iter().filter(|m| !m.installed).count(), 1);
        assert_eq!(r.install_command.as_deref(), Some("Install-WindowsFeature GPMC"));
    }

    fn run(status: &str, failed: u64, exit: i32) -> RunSummary {
        let stat = serde_json::json!({ "files": 0, "bytes": 0 });
        let totals = serde_json::json!({ "total": 0, "copied": 0, "skipped": 0, "mismatch": 0, "failed": 0, "extras": 0 });
        serde_json::from_value(serde_json::json!({
            "id": "r1", "jobId": "job_1", "jobName": "seed", "kind": "execute", "mode": "copy", "status": status,
            "startedAt": "2026-12-01T00:00:00Z", "endedAt": null, "durationSec": 1.0, "exitCode": exit, "exitFlags": [],
            "byClass": { "new": stat, "newer": stat, "changed": stat, "older": stat, "extra": stat,
                         "failed": { "files": failed, "bytes": 0 }, "newDir": stat, "extraDir": stat },
            "dirs": totals, "files": totals, "bytes": totals, "bytesPlanned": 0, "bytesDone": 0, "filesPlanned": 0, "filesDone": 0,
            "avgBps": 0.0, "peakBps": 0.0, "speedSamples": [], "itemsStored": "all", "commandLine": "", "error": null, "logPath": null
        }))
        .unwrap()
    }

    /// Every step done from its check.
    fn ready() -> (Migration, SeedFacts) {
        let d = MigrationDraft { namespace_path: Some(r"\\corp.local\files\Projects".into()), seed_job_id: Some("job_1".into()), ..draft() };
        let m = Migration {
            draft: d,
            id: "mig_1".into(),
            created_at: "a".into(),
            updated_at: "a".into(),
            dfsr_health: Some(DfsrReport { healthy: true, ..Default::default() }),
            namespace_report: None,
            gpo_drive_report: Some(GpoDriveReport {
                old_server: "OLDFS".into(),
                namespace_path: r"\\corp.local\files\Projects\".into(),
                no_old_drive_maps: true,
                paths_checked: true,
                no_old_gpo_paths: true,
                ..Default::default()
            }),
            share_plan: Some(SharePlan { source_share: r"\\oldfs\projects".into(), target_path: r"D:\Shares\Projects".into(), share_ready: true, ..Default::default() }),
            share_action: None,
            namespace_plan: None,
            namespace_actions: vec![],
        };
        (m, SeedFacts { job_exists: true, last_execute: Some(run("warning", 0, 1)) })
    }

    #[test]
    fn checklist_done_from_checks() {
        let (m, seed) = ready();
        assert_eq!(checks_not_done(&m, &seed), Vec::<String>::new());
    }

    #[test]
    fn seed_step_follows_the_last_real_run() {
        let (m, _) = ready();
        let cases = [
            (SeedFacts { job_exists: false, last_execute: None }, "Seed complete: the linked seed job was deleted."),
            (SeedFacts { job_exists: true, last_execute: None }, "Seed complete: the seed job has not run yet (previews do not count)."),
            (SeedFacts { job_exists: true, last_execute: Some(run("running", 0, 0)) }, "Seed complete: the seed job is running."),
            (SeedFacts { job_exists: true, last_execute: Some(run("failed", 0, 8)) }, "Seed complete: its last run failed."),
            (SeedFacts { job_exists: true, last_execute: Some(run("success", 3, 1)) }, "Seed complete: 3 file(s) failed to copy."),
            (SeedFacts { job_exists: true, last_execute: Some(run("warning", 0, 17)) }, "Seed complete: fatal error (exit code 17)."),
        ];
        for (seed, want) in cases {
            assert_eq!(checks_not_done(&m, &seed), [want]);
        }
        let no_job = Migration { draft: MigrationDraft { seed_job_id: None, ..m.draft.clone() }, ..m };
        assert_eq!(checks_not_done(&no_job, &SeedFacts::default()), ["Seed complete: create the seed job first."]);
    }

    #[test]
    fn overrides_never_count() {
        let (mut m, seed) = ready();
        m.dfsr_health = None;
        m.draft.checklist.dfsr_healthy_override = Some(true);
        m.share_plan.as_mut().unwrap().share_ready = false;
        m.share_plan.as_mut().unwrap().ready_reasons = vec!["No share Projects on FS02.".into()];
        assert_eq!(
            checks_not_done(&m, &seed),
            ["DFSR healthy: not checked yet (forced done by you, but changes need the check itself).", "Share created on new server: No share Projects on FS02."]
        );
    }

    #[test]
    fn stale_and_partial_checks_do_not_count() {
        let (mut m, seed) = ready();
        m.share_plan.as_mut().unwrap().target_path = r"E:\Other".into();
        m.gpo_drive_report.as_mut().unwrap().paths_checked = false;
        assert_eq!(
            checks_not_done(&m, &seed),
            [
                "Share created on new server: the source share or target folder changed since the last preview.",
                "No redirects/shortcuts to old server: the last GPO check did not cover redirects and shortcuts.",
            ]
        );
        let (mut m, seed) = ready();
        m.draft.source_share = r"\\otherfs\Projects".into();
        let out = checks_not_done(&m, &seed);
        assert!(out.iter().any(|s| s.starts_with("No drive maps to old server: the source share or namespace folder changed")), "{out:?}");
        let (mut m, seed) = ready();
        m.dfsr_health = Some(DfsrReport { healthy: false, reasons: vec!["Backlog 120 files.".into()], ..Default::default() });
        assert_eq!(checks_not_done(&m, &seed), ["DFSR healthy: the last check is not Healthy (Backlog 120 files)."]);
    }
}
