use super::*;
use serde_json::json;

const DOM: &str = "S-1-5-21-1-2-3";

/// Script output for the Projects share on FS01, previewed on FS02 (nothing there yet).
fn raw() -> serde_json::Value {
    json!({
        "computer": "FS02", "elevated": true, "targetExists": true,
        "source": { "name": "Projects", "path": "D:\\Shares\\Projects", "description": "Project files",
                    "folderEnumerationMode": "AccessBased", "cachingMode": "None" },
        "sourceMethod": "Get-SmbShare", "sourceError": null,
        "sourceAccess": [
            { "account": "BUILTIN\\Administrators", "sid": "S-1-5-32-544", "right": "Full", "allow": true },
            { "account": "CORP\\Projects-RW", "sid": format!("{DOM}-1105"), "right": "Change", "allow": true },
            { "account": "CORP\\Projects-RO", "sid": format!("{DOM}-1106"), "right": "Read", "allow": true },
            { "account": "FS01\\Scanners", "sid": "S-1-5-21-9-9-9-1009", "right": "Change", "allow": true },
            { "account": "S-1-5-21-1-2-3-1874", "sid": null, "right": "Read", "allow": true },
            { "account": "CORP\\gone-group", "sid": null, "right": "Read", "allow": true },
            { "account": "CORP\\Contractors", "sid": format!("{DOM}-1300"), "right": "Read", "allow": false },
            { "account": "CORP\\Odd", "sid": format!("{DOM}-1301"), "right": "Custom", "allow": true }
        ],
        "existing": [], "existingError": null
    })
}

fn plan_with(v: serde_json::Value, name: &str, mode: SharePermissionMode) -> SharePlan {
    let raw: SharePlan = serde_json::from_value(v).unwrap();
    finish(SharePlan {
        source_share: r"\\fs01.corp.local\Projects".into(),
        target_path: r"D:\Shares\Projects".into(),
        share_name: name.into(),
        permission_mode: mode,
        ..raw
    })
}

fn plan(v: serde_json::Value) -> SharePlan {
    plan_with(v, "Projects", SharePermissionMode::Copy)
}

fn existing(name: &str, path: &str, users: Option<i64>, open: Option<i64>) -> serde_json::Value {
    json!({ "name": name, "path": path, "description": "", "folderEnumerationMode": "Unrestricted", "cachingMode": "Manual",
            "access": [{ "account": "Everyone", "sid": "S-1-1-0", "right": "Read", "allow": true }], "currentUsers": users, "openFiles": open })
}

fn action() -> ShareAction {
    ShareAction { computer: "fs02.corp.local".into(), share_name: "Projects".into(), path: r"D:\Shares\Projects".into(), created_at: "t".into(), created_by: r"CORP\admin".into(), ..Default::default() }
}

#[test]
fn validates_share_names() {
    for ok in ["Projects", "Data$", "Proj ects", "Finance-2026", &"a".repeat(80)] {
        assert!(validate_share_name(ok).is_ok(), "{ok}");
    }
    for bad in ["", "  ", "a\\b", "a/b", "x*", "a:b", "q?", "a\"b", "..", ".", "tab\there", &"a".repeat(81)] {
        assert!(validate_share_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn copies_old_share_and_flags_what_it_cannot_copy() {
    let p = plan(raw());
    assert!(p.can_create, "{:?}", p.blockers);
    let g: Vec<(&str, ShareRight)> = p.grants.iter().map(|g| (g.account.as_str(), g.right)).collect();
    assert_eq!(g, [(r"BUILTIN\Administrators", ShareRight::Full), (r"CORP\Projects-RW", ShareRight::Change), (r"CORP\Projects-RO", ShareRight::Read)]);
    let s: Vec<(&str, &str)> = p.skipped.iter().map(|s| (s.account.as_str(), s.reason.split(':').next().unwrap())).collect();
    assert_eq!(
        s,
        [
            (r"FS01\Scanners", "Local account on the old server"),
            ("S-1-5-21-1-2-3-1874", "Orphaned SID"),
            (r"CORP\gone-group", "Does not resolve on this server."),
            (r"CORP\Contractors", "Deny entry"),
            (r"CORP\Odd", "Custom share right"),
        ]
    );
    // ABE and caching copied; description copied.
    assert_eq!((p.folder_enumeration_mode.as_str(), p.caching_mode.as_str()), ("AccessBased", "None"));
    assert_eq!(p.description.as_deref(), Some("Project files"));
    assert!(p.notes.is_empty());
    assert!(!p.share_ready);
    assert_eq!(p.ready_reasons, ["There is no share named Projects on FS02 yet."]);
    assert_eq!(
        p.command,
        r"New-SmbShare -Name 'Projects' -Path 'D:\Shares\Projects' -Description 'Project files' -FolderEnumerationMode AccessBased -CachingMode None -FullAccess 'BUILTIN\Administrators' -ChangeAccess 'CORP\Projects-RW' -ReadAccess 'CORP\Projects-RO'"
    );
}

#[test]
fn one_grant_per_account_with_the_highest_right() {
    let a = |right: &str| ShareAccessRaw { account: r"CORP\Projects-RW".into(), sid: Some(format!("{DOM}-1105")), right: right.into(), allow: true };
    let (g, s) = build_grants(&[a("Read"), a("Full"), a("Change")], "fs01");
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].right, ShareRight::Full);
    assert!(s.is_empty());
}

#[test]
fn authenticated_users_mode() {
    let p = plan_with(raw(), "Projects", SharePermissionMode::AuthenticatedUsers);
    assert!(p.can_create);
    assert_eq!(p.grants, [ShareGrant { account: r"NT AUTHORITY\Authenticated Users".into(), sid: Some("S-1-5-11".into()), right: ShareRight::Full }]);
    assert!(p.skipped.is_empty());
    assert!(p.command.ends_with(r"-FullAccess 'NT AUTHORITY\Authenticated Users'"));
}

#[test]
fn old_server_without_abe_or_caching_uses_defaults() {
    let mut v = raw();
    v["sourceMethod"] = json!("Win32_Share");
    v["source"]["folderEnumerationMode"] = json!(null);
    v["source"]["cachingMode"] = json!(null);
    v["source"]["description"] = json!("");
    let p = plan(v);
    assert_eq!((p.folder_enumeration_mode.as_str(), p.caching_mode.as_str()), ("Unrestricted", "Manual"));
    assert_eq!(p.description, None);
    assert_eq!(p.notes.len(), 1);
    assert!(!p.command.contains("-Description"));
    assert!(p.can_create);
}

#[test]
fn unknown_setting_values_fall_back_to_defaults() {
    let mut v = raw();
    v["source"]["cachingMode"] = json!("Weird");
    assert_eq!(plan(v).caching_mode, "Manual");
}

#[test]
fn source_unreadable_blocks_copy_but_not_authenticated_users() {
    let mut v = raw();
    v["source"] = json!(null);
    v["sourceAccess"] = json!([]);
    v["sourceError"] = json!("Could not read the share Projects on fs01: the server does not answer on SMB (TCP 445)");
    let p = plan(v.clone());
    assert!(!p.can_create);
    assert_eq!(p.blockers, ["Could not read the share Projects on fs01: the server does not answer on SMB (TCP 445)"]);
    let p = plan_with(v, "Projects", SharePermissionMode::AuthenticatedUsers);
    assert!(p.can_create, "{:?}", p.blockers);
    assert_eq!((p.folder_enumeration_mode.as_str(), p.caching_mode.as_str()), ("Unrestricted", "Manual"));
    assert_eq!(p.notes.len(), 1);
}

#[test]
fn nothing_copyable_blocks() {
    let mut v = raw();
    v["sourceAccess"] = json!([{ "account": "FS01\\Scanners", "sid": null, "right": "Full", "allow": true }]);
    let p = plan(v);
    assert!(!p.can_create);
    assert!(p.blockers[0].starts_with("No share permission can be copied"));
}

#[test]
fn existing_share_with_the_name_elsewhere_refuses() {
    let mut v = raw();
    v["existing"] = json!([existing("projects", "E:\\Old\\Projects", Some(0), Some(0))]);
    let p = plan(v);
    assert!(!p.can_create);
    assert_eq!(p.blockers, [r"A share named projects already exists on FS02 at E:\Old\Projects."]);
    assert!(!p.share_ready);
    assert_eq!(p.ready_reasons, [r"The share projects on FS02 points at E:\Old\Projects, not the target folder."]);
}

#[test]
fn target_already_shared_under_another_name_refuses() {
    let mut v = raw();
    v["existing"] = json!([existing("Proj$", "d:\\shares\\projects\\", Some(0), Some(0))]);
    let p = plan(v);
    assert!(!p.can_create);
    assert_eq!(p.blockers, ["The target folder is already shared as Proj$. To use that share, set the share name to Proj$ and preview again."]);
    // Adopting it: preview again with that name.
    let mut v = raw();
    v["existing"] = json!([existing("Proj$", "d:\\shares\\projects\\", Some(0), Some(0))]);
    let p = plan_with(v, "Proj$", SharePermissionMode::Copy);
    assert!(p.share_ready);
    assert!(!p.can_create);
    assert_eq!(p.blockers, [r"\\FS02\Proj$ already exists on the target folder: nothing to create."]);
}

#[test]
fn matching_share_marks_ready_and_refuses_create() {
    let mut v = raw();
    v["existing"] = json!([existing("Projects", "D:\\Shares\\Projects", Some(3), Some(12))]);
    let p = plan(v);
    assert!(p.share_ready && p.ready_reasons.is_empty());
    assert!(!p.can_create);
}

#[test]
fn not_elevated_missing_target_and_remote_target_block() {
    let mut v = raw();
    v["elevated"] = json!(false);
    v["targetExists"] = json!(false);
    let p = plan(v);
    assert_eq!(p.blockers.len(), 2);
    assert!(p.blockers[0].contains("does not exist on this server"));
    assert!(p.blockers[1].contains("not running as administrator"));
    let raw: SharePlan = serde_json::from_value(raw()).unwrap();
    let p = finish(SharePlan { source_share: r"\\fs01\Projects".into(), target_path: r"\\fs02\d$\Projects".into(), share_name: "Projects".into(), ..raw });
    assert!(p.blockers[0].contains("must be a local path"));
}

#[test]
fn script_failure_blocks_everything() {
    let base = SharePlan { computer: "FS02".into(), source_share: r"\\fs01\Projects".into(), target_path: r"D:\Shares\Projects".into(), share_name: "Projects".into(), error: Some("PowerShell share_plan timed out after 60 s".into()), ..Default::default() };
    let p = finish(base);
    assert_eq!(p.blockers, ["PowerShell share_plan timed out after 60 s"]);
    assert!(!p.can_create && !p.share_ready);
    assert_eq!(p.ready_reasons, p.blockers);
}

#[test]
fn stale_preview_is_refused() {
    let p = plan(raw());
    assert!(check_create(&p, &p.fingerprint).is_ok());
    // Same preview again: same fingerprint (checkedAt is not part of it).
    assert_eq!(plan(raw()).fingerprint, p.fingerprint);
    // The old share's permissions changed.
    let mut v = raw();
    v["sourceAccess"][2]["right"] = json!("Change");
    let changed = plan(v);
    assert_ne!(changed.fingerprint, p.fingerprint);
    assert!(check_create(&changed, &p.fingerprint).unwrap_err().contains("Something changed since the preview"));
    // Another name, another mode, a new share on this server: all change it.
    assert_ne!(plan_with(raw(), "Projects2", SharePermissionMode::Copy).fingerprint, p.fingerprint);
    assert_ne!(plan_with(raw(), "Projects", SharePermissionMode::AuthenticatedUsers).fingerprint, p.fingerprint);
    let mut v = raw();
    v["existing"] = json!([existing("Other", "E:\\Other", Some(0), Some(0))]);
    assert_ne!(plan(v).fingerprint, p.fingerprint);
}

#[test]
fn blocked_preview_is_refused_even_with_its_fingerprint() {
    let mut v = raw();
    v["elevated"] = json!(false);
    let p = plan(v);
    assert!(check_create(&p, &p.fingerprint).unwrap_err().starts_with("The share was not created: Syncdeck is not running as administrator"));
}

#[test]
fn create_params_group_grants_by_right() {
    let p = plan(raw());
    let v = create_params(&p);
    assert_eq!(v["mode"], "create");
    assert_eq!(v["name"], "Projects");
    assert_eq!(v["path"], r"D:\Shares\Projects");
    assert_eq!(v["folderEnumerationMode"], "AccessBased");
    assert_eq!(v["full"], json!([{ "account": r"BUILTIN\Administrators", "sid": "S-1-5-32-544" }]));
    assert_eq!(v["change"], json!([{ "account": r"CORP\Projects-RW", "sid": format!("{DOM}-1105") }]));
    assert_eq!(v["read"].as_array().unwrap().len(), 1);
}

#[test]
fn rollback_match_rule() {
    let with = |e: serde_json::Value| {
        let mut v = raw();
        v["existing"] = json!([e]);
        plan(v)
    };
    let free = with(existing("Projects", "D:\\Shares\\Projects\\", Some(0), Some(0)));
    assert_eq!(check_remove(&action(), &free), Ok(RemoveCheck::Remove));
    // Gone: only the record closes.
    assert_eq!(check_remove(&action(), &plan(raw())), Ok(RemoveCheck::AlreadyGone));
    // Repointed since: refused.
    let moved = with(existing("Projects", "E:\\Other", Some(0), Some(0)));
    assert!(check_remove(&action(), &moved).unwrap_err().contains(r"now points at E:\Other"));
    // In use: refused.
    let busy = with(existing("Projects", "D:\\Shares\\Projects", Some(2), Some(5)));
    assert!(check_remove(&action(), &busy).unwrap_err().contains("in use (2 connected user(s), 5 open file(s))"));
    let open = with(existing("Projects", "D:\\Shares\\Projects", Some(0), Some(1)));
    assert!(check_remove(&action(), &open).is_err());
    // Open files not readable: refused.
    let unknown = with(existing("Projects", "D:\\Shares\\Projects", Some(0), None));
    assert!(check_remove(&action(), &unknown).unwrap_err().contains("Could not read"));
    // Another server, already removed, not elevated, script failure: refused.
    let other = ShareAction { computer: "FS09".into(), ..action() };
    assert!(check_remove(&other, &free).unwrap_err().contains("on FS09"));
    let done = ShareAction { removed_at: Some("t".into()), ..action() };
    assert!(check_remove(&done, &free).is_err());
    let mut v = raw();
    v["elevated"] = json!(false);
    v["existing"] = json!([existing("Projects", "D:\\Shares\\Projects", Some(0), Some(0))]);
    assert!(check_remove(&action(), &plan(v)).unwrap_err().contains("administrator"));
    let failed = finish(SharePlan { computer: "FS02".into(), source_share: r"\\fs01\Projects".into(), target_path: r"D:\Shares\Projects".into(), share_name: "Projects".into(), error: Some("boom".into()), ..Default::default() });
    assert_eq!(check_remove(&action(), &failed), Err("Nothing was removed: boom".into()));
}

#[test]
fn apply_result_parses() {
    let r: ApplyResult = serde_json::from_value(json!({ "ok": false, "code": "inUse", "message": "busy", "user": "CORP\\admin", "currentUsers": 1, "openFiles": 0 })).unwrap();
    assert!(!r.ok);
    assert_eq!(r.code.as_deref(), Some("inUse"));
    assert_eq!(r.user, r"CORP\admin");
}

#[test]
fn stored_plan_and_action_roundtrip() {
    let p = plan(raw());
    let back: SharePlan = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
    assert_eq!(back, p);
    let a = ShareAction { grants: p.grants.clone(), ..action() };
    let v = serde_json::to_value(&a).unwrap();
    assert_eq!(v["shareName"], "Projects");
    assert_eq!(v["grants"][0]["right"], "full");
    assert_eq!(serde_json::from_value::<ShareAction>(v).unwrap(), a);
}

#[test]
fn slice6_migration_rows_still_load() {
    let v = json!({
        "id": "mig_1", "name": "Projects", "sourceShare": "\\\\fs01\\Projects", "targetPath": "D:\\Shares\\Projects",
        "namespacePath": null, "seedJobId": null,
        "checklist": { "dfsrHealthyOverride": true, "namespaceOnNewTargetOverride": null, "oldTargetRemovedOverride": null, "noOldDriveMapsOverride": null, "noOldGpoPathsOverride": false },
        "createdAt": "a", "updatedAt": "a", "dfsrHealth": null, "namespaceReport": null, "gpoDriveReport": null
    });
    let m: Migration = serde_json::from_value(v).unwrap();
    assert!(m.share_plan.is_none() && m.share_action.is_none());
    assert_eq!(m.draft.checklist.share_created_override, None);
    assert_eq!(m.draft.checklist.no_old_gpo_paths_override, Some(false));
    let out = serde_json::to_value(&m).unwrap();
    assert!(out["checklist"]["shareCreatedOverride"].is_null());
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
    let s = include_str!("../ps/share_apply.ps1");
    // Writes: New-SmbShare and Remove-SmbShare only. Reads and plumbing otherwise.
    let allowed = ["New-SmbShare", "Remove-SmbShare", "Get-SmbShare", "Get-SmbOpenFile", "Test-Path", "Where-Object", "Select-Object", "ConvertTo-Json", "New-Object", "Get-ErrorText", "Get-NormPath", "Out-Result"];
    for c in commands(s) {
        assert!(allowed.contains(&c.as_str()), "share_apply.ps1 uses {c}, which is not on the allow-list");
    }
    let lower = s.to_ascii_lowercase();
    for bad in ["icacls", "set-acl", "set-smbshare", "grant-smbshareaccess", "revoke-smbshareaccess", "block-smbshareaccess", "remove-item", "invoke-", "iex", ".exe", "[io.", "system.io", "registry", "hklm:", "start-process", "-cimsession"] {
        assert!(!lower.contains(bad), "share_apply.ps1 must not contain {bad}");
    }
    // Each write appears exactly once.
    assert_eq!(s.matches("New-SmbShare @splat").count(), 1);
    assert_eq!(s.matches("Remove-SmbShare -Name $name -Force").count(), 1);
}

#[test]
fn plan_script_is_read_only() {
    let s = include_str!("../ps/share_plan.ps1");
    for c in commands(s) {
        let verb = c.split('-').next().unwrap();
        assert!(["Get", "Test", "Where", "Select", "ConvertTo", "ForEach"].contains(&verb) || ["New-CimSession", "New-CimSessionOption", "New-Object", "Remove-CimSession", "Invoke-CimMethod"].contains(&c.as_str()), "share_plan.ps1 uses {c}");
    }
    // The only CIM method is the read of the old share's security descriptor.
    assert_eq!(s.matches("Invoke-CimMethod").count(), 1);
    assert!(s.contains("Invoke-CimMethod -InputObject $setting -MethodName GetSecurityDescriptor"));
    let lower = s.to_ascii_lowercase();
    for bad in ["new-smbshare", "set-smbshare", "remove-smbshare", "grant-smbshareaccess", "revoke-smbshareaccess", "set-acl", "icacls", "setsecuritydescriptor"] {
        assert!(!lower.contains(bad), "share_plan.ps1 must not contain {bad}");
    }
}

/// Runs the real preview script on this machine (read-only). Expect clean JSON with a source error.
#[cfg(windows)]
#[test]
#[ignore = "runs PowerShell; cargo test --lib -- --ignored share_plan_script_runs_here"]
fn share_plan_script_runs_here() {
    let params = json!({ "sourceServer": "fs-nope.invalid", "sourceShareName": "Nope", "targetPath": r"C:\SyncdeckNoSuchFolder", "shareName": "SyncdeckNoSuchShare" });
    let v = powershell::run_json(Script::SharePlan, &params, DEFAULT_TIMEOUT).unwrap();
    println!("{v}");
    let raw: SharePlan = serde_json::from_value(v).unwrap();
    let p = finish(SharePlan { source_share: r"\\fs-nope.invalid\Nope".into(), target_path: r"C:\SyncdeckNoSuchFolder".into(), share_name: "SyncdeckNoSuchShare".into(), ..raw });
    assert!(p.source_error.is_some());
    assert!(!p.target_exists);
    assert!(p.existing.is_empty());
    assert!(!p.can_create && !p.share_ready);
}
