//! DFS Replication health and backlog for a migration's target folder (read-only).
//!
//! `ps/dfsr.ps1` returns raw facts (memberships, WMI state code, connections, backlog records and
//! the verbose backlog count); `finish` here labels the state, assigns member roles, works out
//! the backlog counts and gives the Healthy / Not healthy verdict, all unit-tested. The last
//! result is stored on the migration and drives the "DFSR healthy" checklist step.
//! Nothing here changes DFSR configuration.

use std::time::Duration;

use tauri::State;

use crate::model::*;
use crate::permissions::split_unc;
use crate::powershell::{self, Script};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

/// Healthy needs a backlog at or under this many files in each direction.
pub const BACKLOG_THRESHOLD: u64 = 50;
/// Records Get-DfsrBacklog returns at most; with no verbose count, this many is a lower bound.
const BACKLOG_RECORD_CAP: u64 = 100;
/// Backlog queries contact both members and can be slow over a WAN.
const TIMEOUT: Duration = Duration::from_secs(120);

pub fn state_from_code(code: Option<i64>) -> DfsrState {
    match code {
        Some(0) => DfsrState::Uninitialized,
        Some(1) => DfsrState::Initialized,
        Some(2) => DfsrState::InitialSync,
        Some(3) => DfsrState::AutoRecovery,
        Some(4) => DfsrState::Normal,
        Some(5) => DfsrState::InError,
        _ => DfsrState::Unknown,
    }
}

pub fn state_label(s: DfsrState) -> &'static str {
    match s {
        DfsrState::Uninitialized => "Uninitialized",
        DfsrState::Initialized => "Initialized",
        DfsrState::InitialSync => "Initial sync",
        DfsrState::AutoRecovery => "Auto recovery",
        DfsrState::Normal => "Normal",
        DfsrState::InError => "In error",
        DfsrState::Unknown => "Unknown",
    }
}

/// Initial sync is done once the member reaches Normal; before that (0-2) it is not. Auto
/// recovery and In error do not say.
fn initial_sync_done(s: DfsrState) -> Option<bool> {
    match s {
        DfsrState::Normal => Some(true),
        DfsrState::Uninitialized | DfsrState::Initialized | DfsrState::InitialSync => Some(false),
        _ => None,
    }
}

/// Computer names compare on their first DNS label, case-insensitive.
pub(crate) fn same_computer(a: &str, b: &str) -> bool {
    let short = |s: &str| s.trim().split('.').next().unwrap_or("").to_ascii_lowercase();
    !a.trim().is_empty() && short(a) == short(b)
}

fn finish_backlog(b: &mut DfsrBacklog) {
    if b.error.is_some() {
        b.count = None;
        b.count_at_least = false;
    } else if let Some(n) = b.verbose_count {
        b.count = Some(n);
        b.count_at_least = false;
    } else {
        b.count = Some(b.records);
        b.count_at_least = b.records >= BACKLOG_RECORD_CAP;
    }
}

fn fmt_count(b: &DfsrBacklog) -> String {
    match b.count {
        Some(n) if b.count_at_least => format!("at least {n}"),
        Some(n) => n.to_string(),
        None => "unknown".into(),
    }
}

fn reasons(r: &DfsrReport) -> Vec<String> {
    if let Some(e) = &r.error {
        return vec![e.message.clone()];
    }
    let mut out = Vec::new();
    if let Some(s) = r.service_status.as_deref().filter(|s| !s.eq_ignore_ascii_case("Running")) {
        out.push(format!("The DFS Replication service on {} is {s}.", r.computer));
    }
    if let Some(m) = r.members.iter().find(|m| m.role == DfsrMemberRole::This) {
        if !m.enabled {
            out.push(format!("This server's membership of {} is disabled.", r.folder_name.as_deref().unwrap_or("the folder")));
        }
    }
    match r.state {
        DfsrState::Normal => {}
        DfsrState::Unknown => out.push(r.state_error.clone().unwrap_or_else(|| "The replication state of this server could not be read.".into())),
        s => out.push(format!("This server's replication state is {}, not Normal.", state_label(s))),
    }
    if r.initial_sync_done == Some(false) {
        out.push("Initial sync has not finished on this server.".into());
    }
    let Some(old) = r.old_member.as_deref() else {
        out.push(format!("The old server {} is not a member of this replicated folder.", r.old_server));
        return out;
    };
    for c in &r.connections {
        match (&c.error, c.found, c.enabled) {
            (Some(e), _, _) => out.push(format!("Connection {} → {} could not be read: {e}", c.source, c.destination)),
            (None, false, _) => out.push(format!("There is no connection {} → {}.", c.source, c.destination)),
            (None, true, Some(false)) => out.push(format!("Connection {} → {} is disabled.", c.source, c.destination)),
            _ => {}
        }
    }
    if r.old_reachable == Some(false) {
        out.push(format!("The old server {old} does not answer on RPC (TCP 135)."));
    }
    for b in &r.backlog {
        match (&b.error, b.count) {
            (Some(e), _) if r.old_reachable != Some(false) => out.push(format!("Backlog {} → {} could not be read: {e}", b.source, b.destination)),
            (Some(_), _) => {}
            (None, Some(n)) if n > r.threshold || b.count_at_least && n >= r.threshold => {
                out.push(format!("Backlog {} → {} is {} files (limit {}).", b.source, b.destination, fmt_count(b), r.threshold))
            }
            _ => {}
        }
    }
    if r.backlog.is_empty() {
        out.push("The backlog was not read.".into());
    }
    out
}

/// Labels the state, assigns roles, works out backlog counts and the verdict.
pub fn finish(mut r: DfsrReport) -> DfsrReport {
    let (me, old) = (r.computer.clone(), r.old_member.clone());
    for m in &mut r.members {
        m.role = if same_computer(&m.computer, &me) {
            DfsrMemberRole::This
        } else if old.as_deref().is_some_and(|o| same_computer(&m.computer, o)) {
            DfsrMemberRole::Old
        } else {
            DfsrMemberRole::Other
        };
    }
    for b in &mut r.backlog {
        finish_backlog(b);
    }
    r.state = state_from_code(r.state_code);
    r.initial_sync_done = if r.error.is_some() { None } else { initial_sync_done(r.state) };
    r.threshold = BACKLOG_THRESHOLD;
    r.reasons = reasons(&r);
    r.healthy = r.reasons.is_empty();
    r.checked_at = now_iso();
    r
}

/// Report for a failed run (PowerShell error or timeout), so the stored result reflects it.
fn failed(computer: String, old_server: String, msg: String) -> DfsrReport {
    finish(DfsrReport { computer, old_server, error: Some(DfsrError { code: DfsrErrorCode::ScriptFailed, message: msg }), ..Default::default() })
}

/// Runs the DFSR health check for a migration, stores the result on it and returns the migration.
#[tauri::command]
pub async fn migration_dfsr_health(s: State<'_, AppState>, migration_id: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let (old_server, _) = split_unc(&m.draft.source_share).ok_or(r"Source share must be a UNC path like \\oldfs\Projects")?;
    let target = m.draft.target_path.trim().to_string();
    let report = tauri::async_runtime::spawn_blocking(move || {
        let params = serde_json::json!({ "targetPath": target, "oldServer": old_server });
        match powershell::run::<DfsrReport>(Script::Dfsr, &params, TIMEOUT) {
            Ok(r) => finish(r),
            Err(e) => failed(std::env::var("COMPUTERNAME").unwrap_or_default(), old_server, e),
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    // Re-read so a save made while the check ran is not lost.
    let mut m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    m.dfsr_health = Some(report);
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Script output for a healthy two-member folder.
    fn healthy_raw() -> serde_json::Value {
        json!({
            "computer": "FS02", "oldServer": "fs01.corp.local", "error": null,
            "groupName": "Projects", "folderName": "Projects", "domain": "corp.local",
            "localPaths": ["D:\\Shares\\Projects"],
            "members": [
                { "computer": "FS01", "contentPath": "D:\\Shares\\Projects", "enabled": true, "readOnly": false, "primaryMember": true },
                { "computer": "FS02", "contentPath": "D:\\Shares\\Projects", "enabled": true, "readOnly": false, "primaryMember": false },
                { "computer": "BRANCH01", "contentPath": "E:\\Projects", "enabled": true, "readOnly": true, "primaryMember": false }
            ],
            "oldMember": "FS01", "oldReachable": true, "serviceStatus": "Running",
            "stateCode": 4, "stateError": null,
            "connections": [
                { "source": "FS01", "destination": "FS02", "found": true, "enabled": true, "error": null },
                { "source": "FS02", "destination": "FS01", "found": true, "enabled": true, "error": null }
            ],
            "backlog": [
                { "source": "FS01", "destination": "FS02", "verboseCount": 12, "records": 12, "sample": ["\\Plans\\a.docx"], "error": null },
                { "source": "FS02", "destination": "FS01", "verboseCount": null, "records": 0, "sample": [], "error": null }
            ]
        })
    }

    fn run(v: serde_json::Value) -> DfsrReport {
        finish(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn healthy_report() {
        let r = run(healthy_raw());
        assert!(r.healthy, "{:?}", r.reasons);
        assert_eq!(r.state, DfsrState::Normal);
        assert_eq!(r.initial_sync_done, Some(true));
        assert_eq!(r.members.iter().map(|m| m.role).collect::<Vec<_>>(), [DfsrMemberRole::Old, DfsrMemberRole::This, DfsrMemberRole::Other]);
        assert_eq!(r.backlog[0].count, Some(12));
        assert_eq!(r.backlog[1].count, Some(0));
        assert_eq!(r.threshold, BACKLOG_THRESHOLD);
    }

    #[test]
    fn threshold_is_inclusive() {
        let mut v = healthy_raw();
        v["backlog"][0]["verboseCount"] = json!(50);
        assert!(run(v.clone()).healthy);
        v["backlog"][0]["verboseCount"] = json!(51);
        let r = run(v);
        assert!(!r.healthy);
        assert_eq!(r.reasons, ["Backlog FS01 → FS02 is 51 files (limit 50)."]);
    }

    #[test]
    fn verbose_count_beats_the_100_record_cap() {
        let mut v = healthy_raw();
        v["backlog"][0]["verboseCount"] = json!(12431);
        v["backlog"][0]["records"] = json!(100);
        let r = run(v);
        assert_eq!(r.backlog[0].count, Some(12431));
        assert!(!r.backlog[0].count_at_least);
        assert!(r.reasons[0].contains("12431 files"));
    }

    #[test]
    fn capped_records_without_verbose_count_are_a_lower_bound() {
        let mut v = healthy_raw();
        v["backlog"][1]["records"] = json!(100);
        let r = run(v);
        assert_eq!(r.backlog[1].count, Some(100));
        assert!(r.backlog[1].count_at_least);
        assert!(r.reasons[0].contains("at least 100"), "{:?}", r.reasons);
    }

    #[test]
    fn initial_sync_and_state() {
        let mut v = healthy_raw();
        v["stateCode"] = json!(2);
        let r = run(v);
        assert_eq!(r.state, DfsrState::InitialSync);
        assert_eq!(r.initial_sync_done, Some(false));
        assert!(!r.healthy);
        assert!(r.reasons.iter().any(|s| s.contains("Initial sync, not Normal")));
        assert!(r.reasons.iter().any(|s| s.contains("Initial sync has not finished")));
        assert_eq!(initial_sync_done(DfsrState::InError), None);
        assert_eq!(state_from_code(Some(9)), DfsrState::Unknown);
    }

    #[test]
    fn unreadable_state_is_not_healthy() {
        let mut v = healthy_raw();
        v["stateCode"] = json!(null);
        v["stateError"] = json!("Could not read the replication state on FS02: Access denied");
        let r = run(v);
        assert!(!r.healthy);
        assert_eq!(r.initial_sync_done, None);
        assert!(r.reasons[0].contains("Access denied"));
    }

    #[test]
    fn disabled_or_missing_connection() {
        let mut v = healthy_raw();
        v["connections"][0]["enabled"] = json!(false);
        v["connections"][1] = json!({ "source": "FS02", "destination": "FS01", "found": false, "enabled": null, "error": null });
        let r = run(v);
        assert_eq!(r.reasons, ["Connection FS01 → FS02 is disabled.", "There is no connection FS02 → FS01."]);
    }

    #[test]
    fn unreachable_old_server_gives_one_reason_not_three() {
        let mut v = healthy_raw();
        v["oldReachable"] = json!(false);
        for b in 0..2 {
            v["backlog"][b] = json!({ "source": "x", "destination": "y", "records": 0, "sample": [], "error": "fs01.corp.local does not answer on RPC (TCP 135): name, DNS or firewall." });
        }
        let r = run(v);
        assert!(!r.healthy);
        assert_eq!(r.reasons, ["The old server FS01 does not answer on RPC (TCP 135)."]);
        assert_eq!(r.backlog[0].count, None);
    }

    #[test]
    fn backlog_error_and_stopped_service() {
        let mut v = healthy_raw();
        v["serviceStatus"] = json!("Stopped");
        v["backlog"][1]["error"] = json!("Access is denied.");
        let r = run(v);
        assert_eq!(r.reasons, ["The DFS Replication service on FS02 is Stopped.", "Backlog FS02 → FS01 could not be read: Access is denied."]);
    }

    #[test]
    fn old_server_not_a_member() {
        let mut v = healthy_raw();
        v["oldMember"] = json!(null);
        v["connections"] = json!([]);
        v["backlog"] = json!([]);
        let r = run(v);
        assert_eq!(r.reasons, ["The old server fs01.corp.local is not a member of this replicated folder."]);
        assert!(r.members.iter().all(|m| m.role != DfsrMemberRole::Old));
    }

    #[test]
    fn fatal_errors() {
        for (code, want) in [("moduleMissing", DfsrErrorCode::ModuleMissing), ("noReplicatedFolder", DfsrErrorCode::NoReplicatedFolder), ("queryFailed", DfsrErrorCode::QueryFailed)] {
            let r = run(json!({ "computer": "FS02", "oldServer": "fs01", "error": { "code": code, "message": "boom" }, "serviceStatus": "NotInstalled" }));
            assert_eq!(r.error.as_ref().unwrap().code, want);
            assert!(!r.healthy);
            assert_eq!(r.reasons, ["boom"]);
            assert_eq!(r.initial_sync_done, None);
        }
        let f = failed("FS02".into(), "fs01".into(), "PowerShell dfsr timed out after 120 s".into());
        assert_eq!(f.error.unwrap().code, DfsrErrorCode::ScriptFailed);
        assert!(!f.healthy);
    }

    #[test]
    fn stored_report_roundtrips() {
        let r = run(healthy_raw());
        let back: DfsrReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn legacy_manual_tick_becomes_override() {
        let c: MigrationChecklist = serde_json::from_value(json!({ "dfsrHealthy": true, "oldTargetRemoved": true })).unwrap();
        assert_eq!(c.dfsr_healthy_override, Some(true));
        assert_eq!(c.old_target_removed_override, Some(true));
        let c: MigrationChecklist = serde_json::from_value(json!({ "dfsrHealthy": false })).unwrap();
        assert_eq!(c.dfsr_healthy_override, None);
        let c: MigrationChecklist = serde_json::from_value(json!({ "dfsrHealthy": true, "dfsrHealthyOverride": false })).unwrap();
        assert_eq!(c.dfsr_healthy_override, Some(false));
        // Written back without the legacy field.
        assert!(serde_json::to_value(&c).unwrap().get("dfsrHealthy").is_none());
    }

    /// Runs the real script on this machine. Expect a clean fatal error where DFSR is absent.
    #[cfg(windows)]
    #[test]
    #[ignore = "runs PowerShell; cargo test --lib -- --ignored dfsr_script_runs_here"]
    fn dfsr_script_runs_here() {
        let v = powershell::run_json(Script::Dfsr, &json!({ "targetPath": r"D:\Shares\Nope", "oldServer": "fs01" }), TIMEOUT).unwrap();
        println!("{v}");
        let r = finish(serde_json::from_value(v).unwrap());
        println!("{:?} {:?}", r.error, r.reasons);
        assert!(matches!(r.error.map(|e| e.code), Some(DfsrErrorCode::ModuleMissing | DfsrErrorCode::NoReplicatedFolder | DfsrErrorCode::QueryFailed)));
    }

    #[test]
    fn script_is_read_only() {
        let s = include_str!("ps/dfsr.ps1");
        for verb in ["Set-Dfs", "New-Dfs", "Remove-Dfs", "Add-Dfs", "Update-Dfs", "Sync-DfsReplicationGroup", "Suspend-Dfs", "Restore-Dfs", "Grant-Dfs", "Revoke-Dfs", "Invoke-CimMethod", "Set-CimInstance", "dfsrdiag"] {
            assert!(!s.to_ascii_lowercase().contains(&verb.to_ascii_lowercase()), "dfsr.ps1 must not contain {verb}");
        }
    }
}
