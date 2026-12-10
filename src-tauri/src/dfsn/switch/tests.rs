use super::*;
use crate::dfsn::finish;
use serde_json::json;

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-08T12:00:00Z").unwrap().with_timezone(&Utc)
}

fn dfsr(healthy: bool, checked_at: &str) -> DfsrReport {
    DfsrReport { healthy, checked_at: checked_at.into(), ..Default::default() }
}

fn fresh() -> DfsrReport {
    dfsr(true, "2026-12-08T09:00:00.000Z")
}

/// Before cutover: FS01 online, no FS02 target yet, the Projects share exists on FS02.
fn raw() -> serde_json::Value {
    json!({
        "computer": "FS02", "computerFqdn": "fs02.corp.local", "namespacePath": "\\\\corp.local\\files\\Projects",
        "error": null, "folderState": "Online",
        "targets": [
            { "targetPath": "\\\\FS01\\Projects", "state": "Online", "priorityClass": "SiteCostNormal", "priorityRank": 0 },
            { "targetPath": "\\\\BRANCH01\\Projects", "state": "Online", "priorityClass": "GlobalLow", "priorityRank": 0 }
        ],
        "plannedShare": { "name": "Projects", "path": "D:\\Shares\\Projects", "error": null }
    })
}

fn report(v: serde_json::Value) -> NamespaceReport {
    let r: NamespaceReport = serde_json::from_value(v).unwrap();
    finish(NamespaceReport { old_server: "fs01".into(), target_path: r"D:\Shares\Projects".into(), ..r })
}

fn plan_for(v: serde_json::Value, d: Option<&DfsrReport>, requested: Option<&str>) -> NamespacePlan {
    build_plan(&report(v), d, Some("Projects".into()), requested, &RemovalInputs::default(), now())
}

fn plan(v: serde_json::Value) -> NamespacePlan {
    plan_for(v, Some(&fresh()), None)
}

/// FS02 target added and online on the target folder.
fn with_new_target(state: &str) -> serde_json::Value {
    let mut v = raw();
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\FS02\\Projects", "state": state, "priorityClass": "SiteCostNormal", "priorityRank": 0, "sharePath": "D:\\Shares\\Projects" }));
    v
}

#[test]
fn add_target_online_with_fresh_healthy_dfsr() {
    let p = plan(raw());
    assert!(p.can_add, "{:?}", p.add_blockers);
    assert_eq!(p.suggested_target_path, r"\\FS02\Projects");
    assert_eq!(p.new_target_path, r"\\FS02\Projects");
    assert_eq!(p.new_target_state, "Online");
    assert_eq!(p.add_command, r"New-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS02\Projects' -State Online");
    // Old target offline is gated on the new target.
    assert!(!p.can_take_old_offline);
    assert_eq!(p.old_online_targets, [r"\\FS01\Projects"]);
    assert!(p.offline_blockers[0].starts_with("Take the old target offline only once the new target is Online"), "{:?}", p.offline_blockers);
    assert!(!p.can_bring_online);
    assert!(p.notes.is_empty(), "{:?}", p.notes);
}

#[test]
fn add_target_offline_when_dfsr_is_old_unhealthy_or_missing() {
    for (d, why) in [
        (Some(dfsr(true, "2026-12-07T11:00:00Z")), "25 hours old"),
        (Some(dfsr(false, "2026-12-08T11:00:00Z")), "not Healthy"),
        (Some(dfsr(true, "garbage")), "unknown"),
        (Some(dfsr(true, "2026-12-09T12:00:00Z")), "future"),
        (None, "not been checked"),
    ] {
        let p = plan_for(raw(), d.as_ref(), None);
        assert!(p.can_add, "{:?}", p.add_blockers);
        assert_eq!(p.new_target_state, "Offline");
        assert!(p.new_target_state_reason.contains(why), "{why}: {}", p.new_target_state_reason);
        assert!(p.add_command.ends_with("-State Offline"));
    }
    // Exactly 24 hours still counts.
    assert_eq!(plan_for(raw(), Some(&dfsr(true, "2026-12-07T12:00:00Z")), None).new_target_state, "Online");
}

#[test]
fn naming_follows_the_old_target() {
    let mut v = raw();
    v["targets"][0]["targetPath"] = json!("\\\\fs01.corp.local\\Projects");
    let p = plan(v.clone());
    assert_eq!(p.new_target_path, r"\\fs02.corp.local\Projects");
    assert!(p.can_add, "{:?}", p.add_blockers);
    // DNS name unknown: short name and a note.
    v["computerFqdn"] = json!(null);
    let p = plan(v);
    assert_eq!(p.new_target_path, r"\\FS02\Projects");
    assert!(p.notes[0].contains("DNS name could not be read"));
}

#[test]
fn edited_target_path_is_validated() {
    let ok = plan_for(raw(), Some(&fresh()), Some(r"\\fs02.corp.local\Projects"));
    assert!(ok.can_add, "{:?}", ok.add_blockers);
    assert_eq!(ok.new_target_path, r"\\fs02.corp.local\Projects");
    for (path, want) in [
        (r"\\FS03\Projects", "must be on this server (FS02)"),
        (r"\\FS02\Other", "must use the share Projects"),
        (r"\\FS02\Projects\Sub", "without a subfolder"),
        (r"\\FS02\Projects\", "without a subfolder"),
        (r"D:\Shares\Projects", "is not a target path"),
        (r"\\FS02 x\Projects", "not a valid server name"),
    ] {
        let p = plan_for(raw(), Some(&fresh()), Some(path));
        assert!(!p.can_add, "{path}");
        assert!(p.add_blockers.iter().any(|b| b.contains(want)), "{path}: {:?}", p.add_blockers);
    }
}

#[test]
fn share_gates_block_add() {
    // No share known yet.
    let p = build_plan(&report(raw()), Some(&fresh()), None, None, &RemovalInputs::default(), now());
    assert_eq!(p.add_blockers, ["Create the share on this server first (Share on this server), then preview again."]);
    // Live check: missing, or on another folder.
    let mut v = raw();
    v["plannedShare"] = json!({ "name": "Projects", "path": null, "error": "No share Projects on FS02: No MSFT_SMBShare objects found" });
    assert_eq!(plan(v).add_blockers, ["No share Projects on FS02: No MSFT_SMBShare objects found"]);
    let mut v = raw();
    v["plannedShare"]["path"] = json!("E:\\Old\\Projects");
    assert_eq!(plan(v).add_blockers, [r"The share Projects on FS02 points at E:\Old\Projects, not the target folder D:\Shares\Projects."]);
    // Not checked (stored report from before slice 8).
    let mut v = raw();
    v["plannedShare"] = json!(null);
    assert_eq!(plan(v).add_blockers, ["The share Projects on FS02 was not checked. Preview again."]);
}

#[test]
fn existing_target_on_this_server_blocks_add() {
    let mut v = with_new_target("Offline");
    v["targets"][2]["targetPath"] = json!("\\\\fs02.corp.local\\PROJECTS");
    let p = plan(v);
    assert!(!p.can_add);
    assert_eq!(p.add_blockers, [r"\\fs02.corp.local\PROJECTS is already a target of this folder (Offline)."]);
}

#[test]
fn bring_online_needs_a_good_offline_target_and_fresh_dfsr() {
    let p = plan(with_new_target("Offline"));
    assert!(p.can_bring_online, "{:?}", p.online_blockers);
    assert_eq!(p.online_target.as_deref(), Some(r"\\FS02\Projects"));
    assert_eq!(p.online_command, r"Set-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS02\Projects' -State Online");
    let p = plan_for(with_new_target("Offline"), Some(&dfsr(true, "2026-12-06T12:00:00Z")), None);
    assert!(!p.can_bring_online);
    assert!(p.online_blockers[0].contains("48 hours old"), "{:?}", p.online_blockers);
    let mut v = with_new_target("Offline");
    v["targets"][2]["sharePath"] = json!("E:\\Old");
    let p = plan(v);
    assert_eq!(p.online_blockers, [r"The target \\FS02\Projects points at E:\Old, not the target folder D:\Shares\Projects."]);
    assert!(!plan(with_new_target("Online")).can_bring_online);
}

#[test]
fn take_old_offline_lists_every_old_target_once_new_is_online() {
    let mut v = with_new_target("Online");
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Online" }));
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\FS01\\Archive", "state": "Offline" }));
    let p = plan(v);
    assert!(p.can_take_old_offline, "{:?}", p.offline_blockers);
    assert_eq!(p.old_online_targets, [r"\\FS01\Projects", r"\\fs01.corp.local\Projects"]);
    assert_eq!(p.offline_commands.len(), 2);
    assert!(p.offline_commands[1].ends_with(r"-TargetPath '\\fs01.corp.local\Projects' -State Offline"));
    let params = change_params(&p, NamespaceActionKind::TakeOldOffline);
    assert_eq!(params["mode"], "setState");
    assert_eq!(params["host"], "fs01");
    assert_eq!(params["targets"][1], json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "from": "Online", "to": "Offline" }));
    // Nothing old left online.
    let mut v = with_new_target("Online");
    v["targets"][0]["state"] = json!("Offline");
    assert_eq!(plan(v).offline_blockers, ["The old server has no Online target: nothing to take offline."]);
}

#[test]
fn notes_for_priority_and_offline_folder() {
    let mut v = raw();
    v["targets"][0]["priorityClass"] = json!("GlobalHigh");
    v["folderState"] = json!("Offline");
    let p = plan(v);
    assert!(p.notes.iter().any(|n| n.contains("namespace folder itself is Offline")));
    assert!(p.notes.iter().any(|n| n.contains("uses referral priority GlobalHigh")));
}

#[test]
fn fatal_check_blocks_every_change() {
    let r = finish(NamespaceReport {
        computer: "FS02".into(), old_server: "fs01".into(), target_path: r"D:\x".into(),
        error: Some(NamespaceError { code: NamespaceErrorCode::QueryFailed, message: "no DC".into() }), ..Default::default()
    });
    let p = build_plan(&r, Some(&fresh()), Some("Projects".into()), None, &RemovalInputs::default(), now());
    for b in [&p.add_blockers, &p.online_blockers, &p.offline_blockers, &p.remove_blockers] {
        assert_eq!(b, &["The namespace could not be read: no DC"]);
    }
}

#[test]
fn stale_preview_is_refused() {
    let p = plan(raw());
    assert!(check_change(&p, NamespaceActionKind::AddTarget, &p.fingerprint).is_ok());
    // A target changed state.
    let mut v = raw();
    v["targets"][1]["state"] = json!("Offline");
    let later = plan(v);
    assert_ne!(later.fingerprint, p.fingerprint);
    assert!(check_change(&later, NamespaceActionKind::AddTarget, &p.fingerprint).unwrap_err().contains("Something changed"));
    // The DFSR check aged past 24 hours: the state to add with changes.
    let aged = build_plan(&report(raw()), Some(&fresh()), Some("Projects".into()), None, &RemovalInputs::default(), now() + Duration::hours(22));
    assert_ne!(aged.fingerprint, p.fingerprint);
    // The share moved.
    let mut v = raw();
    v["plannedShare"]["path"] = json!("D:\\Shares\\Projects2");
    assert_ne!(plan(v).fingerprint, p.fingerprint);
    // Same facts, same fingerprint.
    assert_eq!(plan(raw()).fingerprint, p.fingerprint);
}

#[test]
fn blocked_preview_is_refused_even_with_its_fingerprint() {
    let p = plan(raw());
    let e = check_change(&p, NamespaceActionKind::TakeOldOffline, &p.fingerprint).unwrap_err();
    assert!(e.starts_with("Nothing was changed: Take the old target offline only once"), "{e}");
    let e = check_change(&p, NamespaceActionKind::BringOnline, &p.fingerprint).unwrap_err();
    assert_eq!(e, "Nothing was changed: There is no Offline target on this server to bring online.");
}

#[test]
fn add_params_and_record() {
    let p = plan(raw());
    assert_eq!(
        change_params(&p, NamespaceActionKind::AddTarget),
        json!({ "mode": "addTarget", "namespacePath": "\\\\corp.local\\files\\Projects", "targetPath": "\\\\FS02\\Projects", "state": "Online", "shareName": "Projects", "localPath": "D:\\Shares\\Projects" })
    );
    let rec = record_for(&p, NamespaceActionKind::AddTarget, &[r"\\FS02\Projects".into()], r"CORP\admin".into());
    assert_eq!(rec.targets, [NamespaceActionTarget { target_path: r"\\FS02\Projects".into(), previous_state: None, new_state: "Online".into(), ..Default::default() }]);
    assert_eq!(rec.undo_commands, [r"Remove-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS02\Projects'"]);
    assert_eq!(rec.done_by, r"CORP\admin");
    assert!(rec.active());
}

#[test]
fn partial_take_offline_records_only_what_changed() {
    let mut v = with_new_target("Online");
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Online" }));
    let p = plan(v);
    let rec = record_for(&p, NamespaceActionKind::TakeOldOffline, &[r"\\fs01\projects".into()], "u".into());
    assert_eq!(rec.targets.len(), 1);
    assert_eq!(rec.targets[0].target_path, r"\\FS01\Projects");
    assert_eq!(rec.targets[0].previous_state.as_deref(), Some("Online"));
    assert_eq!(rec.undo_commands, [r"Set-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS01\Projects' -State Online"]);
}

fn rec(kind: NamespaceActionKind, targets: &[(&str, Option<&str>, &str)]) -> NamespaceAction {
    NamespaceAction {
        kind,
        computer: "FS02".into(),
        namespace_path: r"\\corp.local\files\Projects".into(),
        targets: targets.iter().map(|(t, prev, new)| NamespaceActionTarget { target_path: t.to_string(), previous_state: prev.map(str::to_string), new_state: new.to_string(), ..Default::default() }).collect(),
        done_at: "2026-12-08T10:00:00Z".into(),
        ..Default::default()
    }
}

fn add_rec(state: &str) -> NamespaceAction {
    rec(NamespaceActionKind::AddTarget, &[(r"\\FS02\Projects", None, state)])
}

#[test]
fn undo_add_only_while_the_target_is_unchanged() {
    let r = report(with_new_target("Online"));
    match check_undo(&[add_rec("Online")], 0, &r).unwrap() {
        UndoCheck::Apply(p, None) => assert_eq!(p, json!({ "mode": "removeTarget", "namespacePath": "\\\\corp.local\\files\\Projects", "targetPath": "\\\\FS02\\Projects", "expectedState": "Online" })),
        x => panic!("{x:?}"),
    }
    // Changed by hand since.
    let e = check_undo(&[add_rec("Offline")], 0, &r).unwrap_err();
    assert!(e.contains("is now Online, not Offline"), "{e}");
    // Already gone.
    assert_eq!(check_undo(&[add_rec("Online")], 0, &report(raw())).unwrap(), UndoCheck::Nothing("The added target was already gone.".into()));
    // Would leave no Online target.
    let mut v = with_new_target("Online");
    v["targets"][0]["state"] = json!("Offline");
    v["targets"][1]["state"] = json!("Offline");
    let e = check_undo(&[add_rec("Online")], 0, &report(v)).unwrap_err();
    assert!(e.contains("only Online target"), "{e}");
}

#[test]
fn undo_is_newest_first_same_server_same_folder() {
    let r = report(with_new_target("Online"));
    let off = rec(NamespaceActionKind::TakeOldOffline, &[(r"\\FS01\Projects", Some("Online"), "Offline")]);
    let e = check_undo(&[add_rec("Online"), off.clone()], 0, &r).unwrap_err();
    assert!(e.starts_with("Undo the later namespace change first"), "{e}");
    // Once the later one is undone, the earlier one can go.
    let undone = NamespaceAction { undone_at: Some("x".into()), ..off };
    assert!(check_undo(&[add_rec("Online"), undone.clone()], 0, &r).is_ok());
    assert_eq!(check_undo(&[add_rec("Online"), undone], 1, &r).unwrap_err(), "This change was already undone.");
    let other = NamespaceAction { computer: "FS09".into(), ..add_rec("Online") };
    assert_eq!(check_undo(&[other], 0, &r).unwrap_err(), "Syncdeck made this change on FS09. Undo it there.");
    let moved = NamespaceAction { namespace_path: r"\\corp.local\files\Other".into(), ..add_rec("Online") };
    assert!(check_undo(&[moved], 0, &r).unwrap_err().contains("namespace folder changed"));
    assert_eq!(check_undo(&[], 0, &r).unwrap_err(), "This change is not recorded.");
}

#[test]
fn undo_bring_online() {
    let on = rec(NamespaceActionKind::BringOnline, &[(r"\\FS02\Projects", Some("Offline"), "Online")]);
    match check_undo(&[on.clone()], 0, &report(with_new_target("Online"))).unwrap() {
        UndoCheck::Apply(p, _) => {
            assert_eq!(p["host"], "FS02");
            assert_eq!(p["targets"][0], json!({ "targetPath": "\\\\FS02\\Projects", "from": "Online", "to": "Offline" }));
        }
        x => panic!("{x:?}"),
    }
    assert_eq!(check_undo(&[on], 0, &report(with_new_target("Offline"))).unwrap(), UndoCheck::Nothing("The target was already Offline.".into()));
}

#[test]
fn undo_take_offline_sets_back_only_what_is_still_offline() {
    let mut v = with_new_target("Online");
    v["targets"][0]["state"] = json!("Offline");
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Online" }));
    let off = rec(
        NamespaceActionKind::TakeOldOffline,
        &[(r"\\FS01\Projects", Some("Online"), "Offline"), (r"\\fs01.corp.local\Projects", Some("Online"), "Offline"), (r"\\FS01\Gone", Some("Online"), "Offline")],
    );
    match check_undo(&[off.clone()], 0, &report(v)).unwrap() {
        UndoCheck::Apply(p, note) => {
            assert_eq!(p["host"], "FS01");
            assert_eq!(p["targets"].as_array().unwrap().len(), 1);
            assert_eq!(p["targets"][0], json!({ "targetPath": "\\\\FS01\\Projects", "from": "Offline", "to": "Online" }));
            assert_eq!(note.as_deref(), Some(r"Skipped: \\fs01.corp.local\Projects is already Online; \\FS01\Gone is gone."));
        }
        x => panic!("{x:?}"),
    }
    // All back online by hand: only the record closes.
    assert!(matches!(check_undo(&[off], 0, &report(with_new_target("Online"))).unwrap(), UndoCheck::Nothing(_)));
}

#[test]
fn fatal_check_refuses_undo() {
    let r = finish(NamespaceReport { computer: "FS02".into(), namespace_path: r"\\corp.local\files\Projects".into(), error: Some(NamespaceError { code: NamespaceErrorCode::ScriptFailed, message: "timed out".into() }), ..Default::default() });
    assert!(check_undo(&[add_rec("Online")], 0, &r).unwrap_err().contains("timed out"));
}

#[test]
fn planned_share_comes_from_the_record_or_a_ready_preview() {
    let mut m: Migration = serde_json::from_value(json!({
        "id": "mig_1", "name": "Projects", "sourceShare": "\\\\fs01\\Projects", "targetPath": "D:\\Shares\\Projects", "createdAt": "a", "updatedAt": "a"
    }))
    .unwrap();
    assert_eq!(planned_share_name(&m), None);
    m.share_plan = Some(SharePlan { share_name: "Proj".into(), target_path: r"d:\shares\projects\".into(), share_ready: true, ..Default::default() });
    assert_eq!(planned_share_name(&m).as_deref(), Some("Proj"));
    m.share_plan.as_mut().unwrap().share_ready = false;
    assert_eq!(planned_share_name(&m), None);
    m.share_action = Some(ShareAction { share_name: "Projects$".into(), ..Default::default() });
    assert_eq!(planned_share_name(&m).as_deref(), Some("Projects$"));
    m.share_action.as_mut().unwrap().removed_at = Some("x".into());
    assert_eq!(planned_share_name(&m), None);
}

#[test]
fn apply_result_parses() {
    let r: ApplyResult = serde_json::from_value(json!({ "ok": false, "code": "accessDenied", "message": "Access denied: CORP\\u cannot change", "user": "CORP\\u", "done": [] })).unwrap();
    assert!(!r.ok && r.done.is_empty());
    assert_eq!(r.code.as_deref(), Some("accessDenied"));
    // PowerShell 5 writes a one-item array as a bare string only when not wrapped in @(); done is always @().
    let r: ApplyResult = serde_json::from_value(json!({ "ok": true, "code": null, "message": "m", "user": "u", "done": ["\\\\FS02\\Projects"] })).unwrap();
    assert_eq!(r.done, [r"\\FS02\Projects"]);
}

#[test]
fn stored_plan_and_actions_roundtrip() {
    let p = plan(raw());
    let back: NamespacePlan = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(back, p);
    let a = add_rec("Online");
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["kind"], "addTarget");
    assert_eq!(v["targets"][0]["newState"], "Online");
    assert_eq!(serde_json::from_value::<NamespaceAction>(v).unwrap(), a);
    assert_eq!(serde_json::to_value(NamespaceActionKind::TakeOldOffline).unwrap(), "takeOldOffline");
}

#[test]
fn slice7_migration_rows_still_load() {
    let v = json!({
        "id": "mig_1", "name": "Projects", "sourceShare": "\\\\fs01\\Projects", "targetPath": "D:\\Shares\\Projects",
        "namespacePath": "\\\\corp.local\\files\\Projects", "seedJobId": null,
        "checklist": { "dfsrHealthyOverride": null, "shareCreatedOverride": true },
        "createdAt": "a", "updatedAt": "a", "dfsrHealth": null, "gpoDriveReport": null, "sharePlan": null, "shareAction": null,
        "namespaceReport": { "computer": "FS02", "namespacePath": "\\\\corp.local\\files\\Projects", "oldServer": "fs01", "targetPath": "D:\\x",
                             "targets": [], "onNewTarget": false, "newTargetReasons": [], "oldTargetRemoved": true, "oldTargetReasons": [], "checkedAt": "a" }
    });
    let m: Migration = serde_json::from_value(v).unwrap();
    assert!(m.namespace_plan.is_none() && m.namespace_actions.is_empty());
    let r = m.namespace_report.unwrap();
    assert!(r.planned_share.is_none() && r.computer_fqdn.is_none());
}

/// Every Verb-Noun token in a script (commands and own functions).
fn commands(script: &str) -> Vec<String> {
    let mut out: Vec<String> = script
        .lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .flat_map(|l| l.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).map(str::to_string).collect::<Vec<_>>())
        .filter(|t| {
            let mut parts = t.split('-');
            matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if a.starts_with(|c: char| c.is_ascii_uppercase()) && b.starts_with(|c: char| c.is_ascii_uppercase()))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn apply_script_uses_only_allowed_cmdlets() {
    let s = include_str!("../../ps/dfsn_apply.ps1");
    // Writes: the three DFSN target cmdlets only. Reads and plumbing otherwise.
    let allowed = [
        "New-DfsnFolderTarget", "Remove-DfsnFolderTarget", "Set-DfsnFolderTarget", "Get-DfsnFolder", "Get-DfsnFolderTarget", "Get-SmbShare", "Import-Module",
        "Where-Object", "Select-Object", "ForEach-Object", "ConvertTo-Json",
        "Get-ErrorText", "Get-NormPath", "Get-Short", "Get-UncHost", "Out-Result", "Test-Denied", "Stop-Write", "Find-Target", "Get-OnlineLeft",
    ];
    for c in commands(s) {
        assert!(allowed.contains(&c.as_str()), "dfsn_apply.ps1 uses {c}, which is not on the allow-list");
    }
    let lower = s.to_ascii_lowercase();
    for bad in [
        "set-dfsnfolder ", "set-dfsnroot", "new-dfsnfolder ", "remove-dfsnfolder ", "grant-dfsn", "revoke-dfsn", "referralpriority", "-timetolivesec",
        "new-smbshare", "set-smbshare", "remove-smbshare", "set-acl", "icacls", "dfsutil", "dfscmd", "dfsrmig", "invoke-", "iex", ".exe", "start-process",
        "credential", "-cimsession", "remove-item", "registry", "hklm:",
    ] {
        assert!(!lower.contains(bad), "dfsn_apply.ps1 must not contain {bad}");
    }
    // Each write appears exactly once, with only these parameters.
    let writes: Vec<&str> = s.lines().map(str::trim).filter(|l| ["New-DfsnFolderTarget ", "Remove-DfsnFolderTarget ", "Set-DfsnFolderTarget "].iter().any(|w| l.contains(&format!("{{ $null = {w}")) || l.contains(&format!("{{ {w}")))).collect();
    assert_eq!(writes.len(), 3, "{writes:?}");
    assert_eq!(s.matches("New-DfsnFolderTarget -Path $ns -TargetPath $tp -State $state }").count(), 1);
    assert_eq!(s.matches("Remove-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -Confirm:$false }").count(), 1);
    assert_eq!(s.matches("Set-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -State ([string]$x.to) }").count(), 1);
}

#[test]
fn remove_script_uses_only_allowed_cmdlets() {
    let s = include_str!("../../ps/dfsn_remove.ps1");
    // Writes: Remove-DfsnFolderTarget, and New-DfsnFolderTarget for undo only. No Set-.
    let allowed = [
        "New-DfsnFolderTarget", "Remove-DfsnFolderTarget", "Get-DfsnFolder", "Get-DfsnFolderTarget", "Import-Module",
        "Where-Object", "Select-Object", "ConvertTo-Json",
        "Get-ErrorText", "Get-NormPath", "Get-Short", "Get-UncHost", "Out-Result", "Test-Denied", "Stop-Write", "Find-Target",
    ];
    for c in commands(s) {
        assert!(allowed.contains(&c.as_str()), "dfsn_remove.ps1 uses {c}, which is not on the allow-list");
    }
    let lower = s.to_ascii_lowercase();
    for bad in [
        "set-dfsn", "new-dfsnfolder ", "remove-dfsnfolder ", "new-dfsnroot", "remove-dfsnroot", "grant-dfsn", "revoke-dfsn", "-timetolivesec", "-state online",
        "smbshare", "set-acl", "icacls", "dfsutil", "dfscmd", "dfsrmig", "invoke-", "iex", ".exe", "start-process",
        "credential", "-cimsession", "remove-item", "registry", "hklm:",
    ] {
        assert!(!lower.contains(bad), "dfsn_remove.ps1 must not contain {bad}");
    }
    // Referral priority is set only by the undo re-add, Offline, from the recorded params.
    let undo_add = "New-DfsnFolderTarget -Path $ns -TargetPath $tp -State Offline -ReferralPriorityClass $class -ReferralPriorityRank $rank }";
    let prio: Vec<&str> = s.lines().filter(|l| l.to_ascii_lowercase().contains("-referralpriority")).collect();
    assert_eq!(prio.len(), 1, "{prio:?}");
    assert!(prio[0].contains(undo_add), "{prio:?}");
    assert_eq!(lower.matches("-referralpriority").count(), 2);
    // Exactly two writes, each once.
    let writes: Vec<&str> = s.lines().map(str::trim).filter(|l| ["New-DfsnFolderTarget ", "Remove-DfsnFolderTarget "].iter().any(|w| l.contains(&format!("{{ $null = {w}")) || l.contains(&format!("{{ {w}")))).collect();
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(s.matches(undo_add).count(), 1);
    assert_eq!(s.matches("Remove-DfsnFolderTarget -Path $ns -TargetPath ([string]$t.TargetPath) -Confirm:$false }").count(), 1);
    // Removal refuses anything but Offline, a changed priority, and this server.
    assert!(s.contains("if (([string]$t.State) -ne 'Offline') { Out-Result $false 'mismatch'"));
    assert!(s.contains("if (([string]$t.ReferralPriorityClass) -ne $class -or [int]$t.ReferralPriorityRank -ne $rank) {"));
    assert!(s.contains("if ($hostShort -eq (Get-Short $me)) { Out-Result $false 'invalidInput'"));
    // Every check runs before the first write.
    assert!(s.find("Out-Result $false 'exists'").unwrap() < s.find("try { Remove-DfsnFolderTarget").unwrap());
}

#[test]
fn removal_and_its_undo_use_the_remove_script() {
    let p = plan_rm(cutover(), &[], &soaked());
    assert_eq!(script_for(&change_params(&p, NamespaceActionKind::RemoveOldTargets)), Script::DfsnRemove);
    assert_eq!(script_for(&change_params(&p, NamespaceActionKind::TakeOldOffline)), Script::DfsnApply);
    match check_undo(&[removed_rec()], 0, &report(after_removal())).unwrap() {
        UndoCheck::Apply(params, _) => assert_eq!(script_for(&params), Script::DfsnRemove),
        x => panic!("{x:?}"),
    }
    assert_eq!(script_for(&json!({ "mode": "removeTarget" })), Script::DfsnApply);
}

#[test]
fn check_script_stays_read_only() {
    let s = include_str!("../../ps/dfsn.ps1");
    for c in commands(s) {
        let verb = c.split('-').next().unwrap();
        assert!(["Get", "Import", "Where", "ConvertTo", "Out", "Stop"].contains(&verb), "dfsn.ps1 uses {c}");
    }
}

// ---- Slice 9: remove the old target(s). ----

/// After cutover: FS02 Online on the target folder, FS01 Offline, BRANCH01 (another server) Online.
fn cutover() -> serde_json::Value {
    let mut v = with_new_target("Online");
    v["targets"][0]["state"] = json!("Offline");
    v
}

/// Syncdeck took `tp` offline at `at`.
fn offline_rec(tp: &str, at: &str) -> NamespaceAction {
    NamespaceAction { done_at: at.into(), ..rec(NamespaceActionKind::TakeOldOffline, &[(tp, Some("Online"), "Offline")]) }
}

fn plan_rm(v: serde_json::Value, not_done: &[&str], actions: &[NamespaceAction]) -> NamespacePlan {
    let removal = RemovalInputs { not_done: not_done.iter().map(|s| s.to_string()).collect(), actions };
    build_plan(&report(v), Some(&fresh()), Some("Projects".into()), None, &removal, now())
}

/// Taken offline by Syncdeck 7 days and 2 hours before `now()`.
fn soaked() -> Vec<NamespaceAction> {
    vec![add_rec("Online"), offline_rec(r"\\FS01\Projects", "2026-12-01T10:00:00Z")]
}

#[test]
fn remove_old_target_after_soak_with_checklist_done() {
    let p = plan_rm(cutover(), &[], &soaked());
    assert!(p.can_remove_old, "{:?}", p.remove_blockers);
    assert!(p.remove_warnings.is_empty(), "{:?}", p.remove_warnings);
    assert_eq!(
        p.remove_targets,
        [RemovableTarget {
            target_path: r"\\FS01\Projects".into(),
            state: "Offline".into(),
            priority_class: Some("SiteCostNormal".into()),
            priority_rank: Some(0),
            offline_since: Some("2026-12-01T10:00:00Z".into()),
        }]
    );
    // Never the target on another server (BRANCH01) or this one.
    assert_eq!(p.remove_commands, [r"Remove-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS01\Projects'"]);
    assert_eq!(
        change_params(&p, NamespaceActionKind::RemoveOldTargets),
        json!({ "mode": "removeTargets", "namespacePath": "\\\\corp.local\\files\\Projects", "host": "fs01",
                "targets": [{ "targetPath": "\\\\FS01\\Projects", "priorityClass": "SiteCostNormal", "priorityRank": 0 }] })
    );
    assert!(check_change(&p, NamespaceActionKind::RemoveOldTargets, &p.fingerprint).is_ok());
}

#[test]
fn remove_is_blocked_while_an_old_target_is_online() {
    let p = plan_rm(with_new_target("Online"), &[], &[]);
    assert!(!p.can_remove_old);
    assert_eq!(
        p.remove_blockers,
        ["The old server has no Offline target to remove.", r"\\FS01\Projects is still Online: take the old target offline first (step 3), then wait 7 days."]
    );
    // One old target offline, another still online: nothing is removed.
    let mut v = cutover();
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Online", "priorityClass": "SiteCostNormal", "priorityRank": 0 }));
    let p = plan_rm(v, &[], &soaked());
    assert!(p.remove_blockers.iter().any(|b| b.starts_with(r"\\fs01.corp.local\Projects is still Online")), "{:?}", p.remove_blockers);
}

#[test]
fn remove_needs_the_new_target_online() {
    let mut v = cutover();
    v["targets"][2]["state"] = json!("Offline");
    let p = plan_rm(v, &[], &soaked());
    assert!(p.remove_blockers[0].starts_with("The new target must be Online and point at the target folder."), "{:?}", p.remove_blockers);
}

#[test]
fn remove_needs_every_checklist_step_done_from_its_check() {
    let p = plan_rm(cutover(), &["Seed complete: the seed job has not run yet (previews do not count).", "DFSR healthy: not checked yet."], &soaked());
    assert!(!p.can_remove_old);
    assert_eq!(
        p.remove_blockers,
        [
            "Removal needs every cutover checklist step done from its own check (Safe to remove old server); overrides do not count.",
            "Seed complete: the seed job has not run yet (previews do not count).",
            "DFSR healthy: not checked yet.",
        ]
    );
    let e = check_change(&p, NamespaceActionKind::RemoveOldTargets, &p.fingerprint).unwrap_err();
    assert!(e.starts_with("Nothing was changed: Removal needs every cutover checklist step"), "{e}");
}

#[test]
fn remove_waits_seven_days_after_syncdeck_took_it_offline() {
    let too_soon = vec![offline_rec(r"\\FS01\Projects", "2026-12-05T09:30:00Z")];
    let p = plan_rm(cutover(), &[], &too_soon);
    assert_eq!(p.remove_blockers, [r"Syncdeck took \\FS01\Projects offline on 2026-12-05 09:30 UTC: remove it from 2026-12-12 09:30 UTC (7 days Offline first)."]);
    // Exactly 7 days is enough.
    assert!(plan_rm(cutover(), &[], &[offline_rec(r"\\FS01\Projects", "2026-12-01T12:00:00Z")]).can_remove_old);
    // Unknown or future time: blocked.
    assert!(plan_rm(cutover(), &[], &[offline_rec(r"\\FS01\Projects", "garbage")]).remove_blockers[0].contains("is unknown"));
    assert!(plan_rm(cutover(), &[], &[offline_rec(r"\\FS01\Projects", "2026-12-09T12:00:00Z")]).remove_blockers[0].contains("in the future"));
    // The latest active record counts; a record for another folder does not.
    let later = vec![offline_rec(r"\\FS01\Projects", "2026-11-01T00:00:00Z"), offline_rec(r"\\fs01\projects", "2026-12-06T00:00:00Z")];
    assert!(!plan_rm(cutover(), &[], &later).can_remove_old);
    let other = NamespaceAction { namespace_path: r"\\corp.local\files\Other".into(), ..offline_rec(r"\\FS01\Projects", "2026-12-06T00:00:00Z") };
    assert!(plan_rm(cutover(), &[], &[other]).remove_targets[0].offline_since.is_none());
}

#[test]
fn offline_by_hand_warns_instead_of_blocking() {
    let p = plan_rm(cutover(), &[], &[]);
    assert!(p.can_remove_old, "{:?}", p.remove_blockers);
    assert_eq!(p.remove_targets[0].offline_since, None);
    assert_eq!(
        p.remove_warnings,
        [r"\\FS01\Projects was taken offline outside Syncdeck, so Syncdeck cannot tell how long it has been Offline. Remove it only once clients have used the new target for at least 7 days."]
    );
    // A take-offline record that was undone no longer counts.
    let undone = NamespaceAction { undone_at: Some("x".into()), ..offline_rec(r"\\FS01\Projects", "2026-12-07T00:00:00Z") };
    let p = plan_rm(cutover(), &[], &[undone]);
    assert!(p.can_remove_old && p.remove_warnings.len() == 1);
}

#[test]
fn remove_needs_a_readable_referral_priority_and_offline_state() {
    for (class, rank) in [(json!("Weird"), json!(0)), (json!(null), json!(0)), (json!("GlobalHigh"), json!(null)), (json!("GlobalHigh"), json!(32))] {
        let mut v = cutover();
        v["targets"][0]["priorityClass"] = class.clone();
        v["targets"][0]["priorityRank"] = rank.clone();
        let p = plan_rm(v, &[], &soaked());
        assert!(!p.can_remove_old, "{class} {rank}");
        assert!(p.remove_blockers[0].starts_with(r"The referral priority of \\FS01\Projects could not be read"), "{:?}", p.remove_blockers);
    }
    // Any spelling of a known class is fine, and is kept as read.
    let mut v = cutover();
    v["targets"][0]["priorityClass"] = json!("sitecost-low");
    v["targets"][0]["priorityRank"] = json!(3);
    let p = plan_rm(v, &[], &soaked());
    assert!(p.can_remove_old, "{:?}", p.remove_blockers);
    assert_eq!(p.remove_targets[0].priority_class.as_deref(), Some("sitecost-low"));
    // An unknown state is not Offline.
    let mut v = cutover();
    v["targets"][0]["state"] = json!("");
    assert_eq!(plan_rm(v, &[], &[]).remove_blockers, [r"\\FS01\Projects is in an unknown state, not Offline."]);
}

#[test]
fn removal_preview_goes_stale_when_priority_or_state_changes() {
    let p = plan_rm(cutover(), &[], &soaked());
    let mut v = cutover();
    v["targets"][0]["priorityRank"] = json!(5);
    let later = plan_rm(v, &[], &soaked());
    assert_ne!(later.fingerprint, p.fingerprint);
    assert!(check_change(&later, NamespaceActionKind::RemoveOldTargets, &p.fingerprint).unwrap_err().contains("Something changed"));
    assert_eq!(plan_rm(cutover(), &[], &soaked()).fingerprint, p.fingerprint);
}

#[test]
fn remove_record_keeps_priority_for_an_exact_undo() {
    let mut v = cutover();
    v["targets"][0]["priorityClass"] = json!("GlobalLow");
    v["targets"][0]["priorityRank"] = json!(2);
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Offline", "priorityClass": "SiteCostNormal", "priorityRank": 0 }));
    let p = plan_rm(v, &[], &[]);
    assert!(p.can_remove_old, "{:?}", p.remove_blockers);
    // Only what the script reports as done is recorded.
    let rec = record_for(&p, NamespaceActionKind::RemoveOldTargets, &[r"\\fs01\projects".into()], r"CORP\admin".into());
    assert_eq!(
        rec.targets,
        [NamespaceActionTarget {
            target_path: r"\\FS01\Projects".into(),
            previous_state: Some("Offline".into()),
            new_state: "Removed".into(),
            priority_class: Some("GlobalLow".into()),
            priority_rank: Some(2),
        }]
    );
    assert_eq!(
        rec.undo_commands,
        [r"New-DfsnFolderTarget -Path '\\corp.local\files\Projects' -TargetPath '\\FS01\Projects' -State Offline -ReferralPriorityClass 'GlobalLow' -ReferralPriorityRank 2"]
    );
}

fn removed_rec() -> NamespaceAction {
    let t = |tp: &str, class: &str, rank: i64| NamespaceActionTarget {
        target_path: tp.into(),
        previous_state: Some("Offline".into()),
        new_state: "Removed".into(),
        priority_class: Some(class.into()),
        priority_rank: Some(rank),
    };
    NamespaceAction {
        targets: vec![t(r"\\FS01\Projects", "GlobalLow", 2), t(r"\\fs01.corp.local\Projects", "sitecost-normal", 0)],
        ..rec(NamespaceActionKind::RemoveOldTargets, &[])
    }
}

/// After removal: FS01 targets gone, FS02 Online, BRANCH01 Online.
fn after_removal() -> serde_json::Value {
    let mut v = with_new_target("Online");
    v["targets"].as_array_mut().unwrap().remove(0);
    v
}

#[test]
fn undo_remove_re_adds_offline_with_the_recorded_priority() {
    match check_undo(&[removed_rec()], 0, &report(after_removal())).unwrap() {
        UndoCheck::Apply(p, None) => assert_eq!(
            p,
            json!({ "mode": "addTargets", "namespacePath": "\\\\corp.local\\files\\Projects", "host": "FS01", "targets": [
                { "targetPath": "\\\\FS01\\Projects", "priorityClass": "GlobalLow", "priorityRank": 2 },
                { "targetPath": "\\\\fs01.corp.local\\Projects", "priorityClass": "sitecost-normal", "priorityRank": 0 }
            ] })
        ),
        x => panic!("{x:?}"),
    }
}

#[test]
fn undo_remove_skips_targets_re_added_by_hand() {
    // One is back already: only the other is re-added.
    let mut v = after_removal();
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\FS01\\Projects", "state": "Offline" }));
    match check_undo(&[removed_rec()], 0, &report(v)).unwrap() {
        UndoCheck::Apply(p, note) => {
            assert_eq!(p["targets"].as_array().unwrap().len(), 1);
            assert_eq!(p["targets"][0]["targetPath"], "\\\\fs01.corp.local\\Projects");
            assert_eq!(note.as_deref(), Some(r"Skipped: \\FS01\Projects is a target again (Offline)."));
        }
        x => panic!("{x:?}"),
    }
    // Both back: only the record closes.
    let mut v = cutover();
    v["targets"].as_array_mut().unwrap().push(json!({ "targetPath": "\\\\fs01.corp.local\\Projects", "state": "Online" }));
    assert!(matches!(check_undo(&[removed_rec()], 0, &report(v)), Ok(UndoCheck::Nothing(n)) if n.contains("is a target again")));
}

#[test]
fn undo_remove_refuses_without_priority_and_comes_first() {
    let mut bad = removed_rec();
    bad.targets[0].priority_class = None;
    assert!(check_undo(&[bad], 0, &report(after_removal())).unwrap_err().contains("no usable referral priority"));
    // Newest first: the take-offline before it waits until the removal is undone.
    let actions = [offline_rec(r"\\FS01\Projects", "2026-12-01T10:00:00Z"), removed_rec()];
    assert!(check_undo(&actions, 0, &report(after_removal())).unwrap_err().starts_with("Undo the later namespace change first"));
    assert!(check_undo(&actions, 1, &report(after_removal())).is_ok());
}

#[test]
fn slice8_rows_and_plans_still_load() {
    let a: NamespaceAction = serde_json::from_value(json!({
        "kind": "takeOldOffline", "computer": "FS02", "namespacePath": "\\\\corp.local\\files\\Projects",
        "targets": [{ "targetPath": "\\\\FS01\\Projects", "previousState": "Online", "newState": "Offline" }],
        "fingerprint": "x", "doneAt": "a", "doneBy": "u", "undoCommands": [], "undoneAt": null, "undoneBy": null, "undoNote": null
    }))
    .unwrap();
    assert_eq!(a.targets[0].priority_class, None);
    let p: NamespacePlan = serde_json::from_value(json!({ "computer": "FS02", "canAdd": true, "offlineBlockers": [] })).unwrap();
    assert!(p.remove_targets.is_empty() && !p.can_remove_old);
    assert_eq!(serde_json::to_value(NamespaceActionKind::RemoveOldTargets).unwrap(), "removeOldTargets");
}
