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
}
