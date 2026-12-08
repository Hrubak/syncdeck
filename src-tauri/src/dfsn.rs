//! DFS Namespace folder targets for a migration's namespace folder (read-only).
//!
//! `ps/dfsn.ps1` returns raw facts (folder state, each target's path, state and referral
//! priority, and for targets on this server the local share path); `finish` here labels each
//! target's server, works out where a target on this server points, and gives two verdicts, all
//! unit-tested:
//! - "Namespace on new target": an online target on this server whose share resolves to the
//!   migration's target folder, in an online folder;
//! - "Old target removed": no online target on the old server (offline or absent both count).
//! The last result is stored on the migration and drives those two checklist steps.
//! Nothing here changes DFSN configuration or shares; the changes (slice 8) live in `switch`.

pub mod switch;

use tauri::State;

use crate::dfsr::same_computer;
use crate::model::*;
use crate::permissions::split_unc;
use crate::powershell::{self, Script, DEFAULT_TIMEOUT};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

/// Lower-case, `/` as `\`, no trailing `\`: for comparing Windows paths.
pub(crate) fn norm(p: &str) -> String {
    p.trim().replace('/', r"\").trim_end_matches('\\').to_ascii_lowercase()
}

/// `\\host\share\sub\dir` -> ("host", "sub\dir"); None when not a UNC path with a share.
pub(crate) fn target_parts(t: &str) -> Option<(String, String)> {
    let p = t.trim().replace('/', r"\");
    let rest = p.strip_prefix(r"\\")?;
    let parts: Vec<&str> = rest.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    Some((parts[0].to_string(), parts[2..].join(r"\")))
}

fn finish_target(t: &mut NamespaceTarget, me: &str, old: &str) {
    let (host, sub) = target_parts(&t.target_path).unwrap_or_default();
    t.role = if same_computer(&host, me) {
        DfsrMemberRole::This
    } else if same_computer(&host, old) {
        DfsrMemberRole::Old
    } else {
        DfsrMemberRole::Other
    };
    t.host = host;
    t.online = t.state.trim().eq_ignore_ascii_case("Online");
    t.local_path = t.share_path.as_deref().filter(|s| !s.trim().is_empty()).map(|s| {
        let base = s.trim().trim_end_matches('\\');
        if sub.is_empty() { base.to_string() } else { format!(r"{base}\{sub}") }
    });
}

/// Why a target on this server does not count, or None when it does.
fn new_target_problem(t: &NamespaceTarget, target_path: &str) -> Option<String> {
    if !t.online {
        return Some(format!("The target {} is {}, not Online.", t.target_path, if t.state.is_empty() { "in an unknown state" } else { &t.state }));
    }
    if let Some(e) = &t.share_error {
        return Some(e.clone());
    }
    match &t.local_path {
        None => Some(format!("The share of {} could not be read on this server.", t.target_path)),
        Some(l) if norm(l) != norm(target_path) => {
            Some(format!("The target {} points at {l}, not the migration's target folder {}.", t.target_path, target_path.trim()))
        }
        _ => None,
    }
}

fn new_target_reasons(r: &NamespaceReport) -> Vec<String> {
    if let Some(e) = &r.error {
        return vec![e.message.clone()];
    }
    let mut out = Vec::new();
    if let Some(s) = r.folder_state.as_deref().filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("Online")) {
        out.push(format!("The namespace folder {} is {s}.", r.namespace_path));
    }
    let mine: Vec<&NamespaceTarget> = r.targets.iter().filter(|t| t.role == DfsrMemberRole::This).collect();
    if mine.is_empty() {
        out.push(format!("{} has no target on {}.", r.namespace_path, r.computer));
    } else {
        let problems: Vec<String> = mine.iter().filter_map(|t| new_target_problem(t, &r.target_path)).collect();
        if problems.len() == mine.len() {
            out.extend(problems);
        }
    }
    out
}

fn old_target_reasons(r: &NamespaceReport) -> Vec<String> {
    if let Some(e) = &r.error {
        return vec![e.message.clone()];
    }
    r.targets
        .iter()
        .filter(|t| t.role == DfsrMemberRole::Old && t.online)
        .map(|t| format!("The old server's target {} is still Online.", t.target_path))
        .collect()
}

/// Labels the targets and gives both verdicts. `old_server` and `target_path` must be set.
pub fn finish(mut r: NamespaceReport) -> NamespaceReport {
    let (me, old) = (r.computer.clone(), r.old_server.clone());
    for t in &mut r.targets {
        finish_target(t, &me, &old);
    }
    r.new_target_reasons = new_target_reasons(&r);
    r.on_new_target = r.new_target_reasons.is_empty();
    r.old_target_reasons = old_target_reasons(&r);
    r.old_target_removed = r.old_target_reasons.is_empty();
    r.checked_at = now_iso();
    r
}

/// Report for a failed run (PowerShell error or timeout), so the stored result reflects it.
fn failed(base: NamespaceReport, msg: String) -> NamespaceReport {
    finish(NamespaceReport { error: Some(NamespaceError { code: NamespaceErrorCode::ScriptFailed, message: msg }), ..base })
}

/// The migration's side of a namespace check; fails when the migration lacks what it needs.
pub(crate) fn report_base(m: &Migration) -> R<NamespaceReport> {
    let ns = m.draft.namespace_path.as_deref().map(str::trim).filter(|p| !p.is_empty()).ok_or("Set the DFS namespace folder on this migration first")?.to_string();
    let (old_server, _) = split_unc(&m.draft.source_share).ok_or(r"Source share must be a UNC path like \\oldfs\Projects")?;
    Ok(NamespaceReport {
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
        namespace_path: ns,
        old_server,
        target_path: m.draft.target_path.trim().to_string(),
        ..Default::default()
    })
}

/// Runs `ps/dfsn.ps1` (read-only, blocking). `share_name`: also read that share on this server.
pub(crate) fn run_check(base: NamespaceReport, share_name: Option<&str>) -> NamespaceReport {
    let params = serde_json::json!({ "namespacePath": base.namespace_path, "shareName": share_name });
    match powershell::run::<NamespaceReport>(Script::Dfsn, &params, DEFAULT_TIMEOUT) {
        // The script reports raw facts only; the migration's side comes from `base`.
        Ok(raw) => finish(NamespaceReport { old_server: base.old_server.clone(), target_path: base.target_path.clone(), ..raw }),
        Err(e) => failed(base, e),
    }
}

/// Runs the namespace check for a migration, stores the result on it and returns the migration.
#[tauri::command]
pub async fn migration_namespace_check(s: State<'_, AppState>, migration_id: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let base = report_base(&m)?;
    let report = tauri::async_runtime::spawn_blocking(move || run_check(base, None)).await.map_err(|e| e.to_string())?;
    // Re-read so a save made while the check ran is not lost.
    let mut m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    m.namespace_report = Some(report);
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Cut over: FS02 online at the target folder, FS01 offline, a branch target online.
    fn raw() -> serde_json::Value {
        json!({
            "computer": "FS02", "namespacePath": "\\\\corp.local\\files\\Projects",
            "oldServer": "fs01.corp.local", "targetPath": "D:\\Shares\\Projects\\",
            "error": null, "folderState": "Online",
            "targets": [
                { "targetPath": "\\\\FS01\\Projects", "state": "Offline", "priorityClass": "SiteCostNormal", "priorityRank": 0 },
                { "targetPath": "\\\\fs02.corp.local\\Projects$", "state": "Online", "priorityClass": "SiteCostNormal", "priorityRank": 0, "sharePath": "d:\\shares\\projects" },
                { "targetPath": "\\\\BRANCH01\\Projects", "state": "Online", "priorityClass": "GlobalLow", "priorityRank": 0 }
            ]
        })
    }

    fn run(v: serde_json::Value) -> NamespaceReport {
        finish(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn cut_over_folder() {
        let r = run(raw());
        assert!(r.on_new_target, "{:?}", r.new_target_reasons);
        assert!(r.old_target_removed, "{:?}", r.old_target_reasons);
        assert_eq!(r.targets.iter().map(|t| t.role).collect::<Vec<_>>(), [DfsrMemberRole::Old, DfsrMemberRole::This, DfsrMemberRole::Other]);
        assert_eq!(r.targets[1].host, "fs02.corp.local");
        assert_eq!(r.targets[1].local_path.as_deref(), Some("d:\\shares\\projects"));
        assert!(!r.targets[0].online);
    }

    #[test]
    fn subfolder_of_share_is_joined() {
        let mut v = raw();
        v["targets"][1]["targetPath"] = json!("\\\\FS02\\Data\\Projects");
        v["targets"][1]["sharePath"] = json!("D:\\Shares\\");
        let r = run(v);
        assert_eq!(r.targets[1].local_path.as_deref(), Some("D:\\Shares\\Projects"));
        assert!(r.on_new_target, "{:?}", r.new_target_reasons);
    }

    #[test]
    fn wrong_share_path_blocks() {
        let mut v = raw();
        v["targets"][1]["sharePath"] = json!("E:\\Old\\Projects");
        let r = run(v);
        assert!(!r.on_new_target);
        assert_eq!(r.new_target_reasons, [r"The target \\fs02.corp.local\Projects$ points at E:\Old\Projects, not the migration's target folder D:\Shares\Projects\."]);
    }

    #[test]
    fn missing_share_blocks() {
        let mut v = raw();
        v["targets"][1]["sharePath"] = json!(null);
        v["targets"][1]["shareError"] = json!("No share Projects$ on FS02: No MSFT_SMBShare objects found");
        let r = run(v);
        assert_eq!(r.new_target_reasons, ["No share Projects$ on FS02: No MSFT_SMBShare objects found"]);
    }

    #[test]
    fn no_target_on_this_server() {
        let mut v = raw();
        v["targets"].as_array_mut().unwrap().remove(1);
        let r = run(v);
        assert!(!r.on_new_target);
        assert_eq!(r.new_target_reasons, [r"\\corp.local\files\Projects has no target on FS02."]);
    }

    #[test]
    fn offline_new_target_and_online_old_target() {
        let mut v = raw();
        v["targets"][0]["state"] = json!("Online");
        v["targets"][1]["state"] = json!("Offline");
        let r = run(v);
        assert!(!r.on_new_target);
        assert_eq!(r.new_target_reasons, [r"The target \\fs02.corp.local\Projects$ is Offline, not Online."]);
        assert!(!r.old_target_removed);
        assert_eq!(r.old_target_reasons, [r"The old server's target \\FS01\Projects is still Online."]);
    }

    #[test]
    fn one_good_target_on_this_server_is_enough() {
        let mut v = raw();
        v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\FS02\\Other", "state": "Online", "sharePath": "D:\\Other" }));
        assert!(run(v).on_new_target);
    }

    #[test]
    fn offline_folder_blocks() {
        let mut v = raw();
        v["folderState"] = json!("Offline");
        let r = run(v);
        assert_eq!(r.new_target_reasons, [r"The namespace folder \\corp.local\files\Projects is Offline."]);
        assert!(r.old_target_removed);
    }

    #[test]
    fn old_target_absent_counts_as_removed() {
        let mut v = raw();
        v["targets"].as_array_mut().unwrap().remove(0);
        assert!(run(v).old_target_removed);
    }

    #[test]
    fn fatal_errors_fail_both() {
        for (code, want) in [("moduleMissing", NamespaceErrorCode::ModuleMissing), ("notAFolder", NamespaceErrorCode::NotAFolder), ("queryFailed", NamespaceErrorCode::QueryFailed)] {
            let r = run(json!({ "computer": "FS02", "namespacePath": "\\\\corp.local\\files", "oldServer": "fs01", "targetPath": "D:\\x", "error": { "code": code, "message": "boom" } }));
            assert_eq!(r.error.as_ref().unwrap().code, want);
            assert!(!r.on_new_target && !r.old_target_removed);
            assert_eq!(r.new_target_reasons, ["boom"]);
            assert_eq!(r.old_target_reasons, ["boom"]);
        }
        let base = NamespaceReport { computer: "FS02".into(), old_server: "fs01".into(), ..Default::default() };
        let f = failed(base, "PowerShell dfsn timed out after 60 s".into());
        assert_eq!(f.error.unwrap().code, NamespaceErrorCode::ScriptFailed);
        assert!(!f.on_new_target && !f.old_target_removed);
    }

    #[test]
    fn stored_report_roundtrips() {
        let r = run(raw());
        let back: NamespaceReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn legacy_manual_ticks_become_overrides() {
        let c: MigrationChecklist = serde_json::from_value(json!({ "namespaceOnNewTarget": true, "oldTargetRemoved": false })).unwrap();
        assert_eq!(c.namespace_on_new_target_override, Some(true));
        assert_eq!(c.old_target_removed_override, None);
        let c: MigrationChecklist = serde_json::from_value(json!({ "oldTargetRemoved": true, "oldTargetRemovedOverride": false })).unwrap();
        assert_eq!(c.old_target_removed_override, Some(false));
        let out = serde_json::to_value(&c).unwrap();
        assert!(out.get("oldTargetRemoved").is_none() && out.get("namespaceOnNewTarget").is_none());
    }

    #[test]
    fn target_parts_parses_unc() {
        assert_eq!(target_parts(r"\\FS02\Projects"), Some(("FS02".into(), "".into())));
        assert_eq!(target_parts(r"\\fs02\Data\a\b\"), Some(("fs02".into(), r"a\b".into())));
        assert_eq!(target_parts(r"\\fs02"), None);
        assert_eq!(target_parts(r"D:\x"), None);
    }

    /// Runs the real script on this machine. Expect a clean fatal error where DFSN is absent.
    #[cfg(windows)]
    #[test]
    #[ignore = "runs PowerShell; cargo test --lib -- --ignored dfsn_script_runs_here"]
    fn dfsn_script_runs_here() {
        let v = powershell::run_json(Script::Dfsn, &json!({ "namespacePath": r"\\corp.invalid\files\Nope", "shareName": "SyncdeckNoSuchShare" }), DEFAULT_TIMEOUT).unwrap();
        println!("{v}");
        let r = finish(serde_json::from_value(v).unwrap());
        let s = r.planned_share.as_ref().expect("planned share read");
        assert!(s.path.is_none() && s.error.is_some(), "{s:?}");
        assert!(matches!(r.error.map(|e| e.code), Some(NamespaceErrorCode::ModuleMissing | NamespaceErrorCode::QueryFailed)));
    }

    #[test]
    fn script_is_read_only() {
        let s = include_str!("ps/dfsn.ps1").to_ascii_lowercase();
        for verb in ["Set-Dfsn", "New-Dfsn", "Remove-Dfsn", "Grant-Dfsn", "Revoke-Dfsn", "Set-SmbShare", "New-SmbShare", "Remove-SmbShare", "Grant-SmbShare", "Revoke-SmbShare", "Block-SmbShare", "Unblock-SmbShare", "Invoke-CimMethod", "Set-CimInstance", "dfsutil", "dfscmd"] {
            assert!(!s.contains(&verb.to_ascii_lowercase()), "dfsn.ps1 must not contain {verb}");
        }
    }
}
