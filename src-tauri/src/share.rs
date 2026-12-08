//! Share on the new server for a migration (slice 7): the first step that changes anything.
//!
//! - Preview (`migration_share_plan`, read-only): `ps/share_plan.ps1` reads the old share's
//!   settings and share permissions and the shares on this server with the planned name or on
//!   the target folder; `finish` here decides what to grant, what to flag, whether creating is
//!   allowed and whether the share already exists. The preview is stored on the migration and
//!   drives the "Share created on new server" checklist step.
//! - Create (`migration_share_create`): only from an explicit confirm in the UI. Runs the
//!   preview again and refuses when anything changed since the one the user confirmed
//!   (fingerprint) or when a blocker appeared. `ps/share_apply.ps1` (mode create) runs
//!   `New-SmbShare` once and checks again right before it. What was created is recorded on the
//!   migration (`ShareAction`).
//! - Rollback (`migration_share_remove`): removes only the recorded share, only on the server
//!   that created it, only if it still has the recorded name and path, and only while nobody is
//!   connected and no file is open.
//!
//! Never: NTFS permissions, other shares, namespace targets (slice 8), anything on the old server.

use sha2::{Digest, Sha256};
use tauri::State;

use crate::dfsr::same_computer;
use crate::model::*;
use crate::permissions::split_unc;
use crate::powershell::{self, Script, DEFAULT_TIMEOUT};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

const AUTH_USERS_SID: &str = "S-1-5-11";
const AUTH_USERS_NAME: &str = r"NT AUTHORITY\Authenticated Users";
const ABE_MODES: [&str; 2] = ["AccessBased", "Unrestricted"];
const CACHING_MODES: [&str; 5] = ["Manual", "Documents", "Programs", "None", "BranchCache"];

/// Lower-case, `/` as `\`, no trailing `\`: for comparing Windows paths.
fn norm(p: &str) -> String {
    p.trim().replace('/', r"\").trim_end_matches('\\').to_ascii_lowercase()
}

/// `D:\...`: a local absolute path on this server.
fn is_local_path(p: &str) -> bool {
    let b = p.trim().as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

/// SMB share name rules (same as the apply script): 1-80 characters, none of `\/[]:|<>+=;,?*"`
/// or control characters, not `.` or `..`. A trailing `$` (hidden share) is fine.
pub fn validate_share_name(n: &str) -> R<()> {
    let n = n.trim();
    if n.is_empty() {
        return Err("Enter a share name".into());
    }
    if n.chars().count() > 80 {
        return Err("A share name can have at most 80 characters".into());
    }
    if n == "." || n == ".." {
        return Err(format!("{n} is not a valid share name"));
    }
    if let Some(c) = n.chars().find(|c| r#"\/[]:|<>+=;,?*""#.contains(*c) || c.is_control()) {
        return Err(format!("A share name cannot contain {}", if c.is_control() { "control characters".to_string() } else { format!("'{c}'") }));
    }
    Ok(())
}

fn right_of(s: &str) -> Option<ShareRight> {
    match s.trim() {
        "Full" => Some(ShareRight::Full),
        "Change" => Some(ShareRight::Change),
        "Read" => Some(ShareRight::Read),
        _ => None,
    }
}

/// The old share's entries as grants for the new share. Flags what is not copied: deny and
/// custom entries, accounts local to the old server, orphaned SIDs, accounts that do not resolve
/// on this server. One grant per account, with the highest right it had.
pub fn build_grants(access: &[ShareAccessRaw], old_server: &str) -> (Vec<ShareGrant>, Vec<SkippedGrant>) {
    let mut grants: Vec<ShareGrant> = Vec::new();
    let mut skipped = Vec::new();
    for a in access {
        let account = a.account.trim();
        let skip = |reason: &str| SkippedGrant { account: account.to_string(), right: a.right.clone(), reason: reason.to_string() };
        let host = account.split_once('\\').map(|(h, _)| h).unwrap_or("");
        let right = right_of(&a.right);
        if !a.allow {
            skipped.push(skip("Deny entry: not copied. Add it by hand if you still need it."));
        } else if right.is_none() {
            skipped.push(skip("Custom share right: not copied."));
        } else if !host.is_empty() && same_computer(host, old_server) {
            skipped.push(skip("Local account on the old server: it does not exist on this server."));
        } else if account.starts_with("S-1-") {
            skipped.push(skip("Orphaned SID: the account no longer exists."));
        } else if a.sid.as_deref().is_none_or(|s| s.trim().is_empty()) {
            skipped.push(skip("Does not resolve on this server."));
        } else {
            let (sid, right) = (a.sid.clone().unwrap_or_default(), right.unwrap_or_default());
            match grants.iter_mut().find(|g| g.sid.as_deref() == Some(sid.as_str())) {
                Some(g) => g.right = g.right.max(right),
                None => grants.push(ShareGrant { account: account.to_string(), sid: Some(sid), right }),
            }
        }
    }
    (grants, skipped)
}

/// PowerShell string literal.
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The command the apply script runs, for the preview. The script gets the same values as data.
fn command_text(p: &SharePlan) -> String {
    let mut c = format!("New-SmbShare -Name {} -Path {}", q(&p.share_name), q(&p.target_path));
    if let Some(d) = &p.description {
        c += &format!(" -Description {}", q(d));
    }
    c += &format!(" -FolderEnumerationMode {} -CachingMode {}", p.folder_enumeration_mode, p.caching_mode);
    for (r, param) in [(ShareRight::Full, "FullAccess"), (ShareRight::Change, "ChangeAccess"), (ShareRight::Read, "ReadAccess")] {
        let names: Vec<String> = p.grants.iter().filter(|g| g.right == r).map(|g| q(&g.account)).collect();
        if !names.is_empty() {
            c += &format!(" -{param} {}", names.join(","));
        }
    }
    c
}

/// Hash of everything the create depends on. Any change since the confirmed preview refuses.
fn fingerprint(p: &SharePlan) -> String {
    let mut existing: Vec<(String, String)> = p.existing.iter().map(|e| (e.settings.name.to_ascii_lowercase(), norm(e.settings.path.as_deref().unwrap_or("")))).collect();
    existing.sort();
    let key = serde_json::json!([
        p.computer.to_ascii_lowercase(), p.source_share, p.target_path, p.share_name, p.permission_mode,
        p.description, p.folder_enumeration_mode, p.caching_mode, p.grants, existing, p.elevated, p.target_exists,
    ]);
    let h = Sha256::digest(key.to_string().as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn find_by_name<'a>(p: &'a SharePlan, name: &str) -> Option<&'a ExistingShare> {
    p.existing.iter().find(|e| e.settings.name.trim().eq_ignore_ascii_case(name.trim()))
}

/// Works out the grants, settings, blockers, "already there" verdict, command and fingerprint.
/// `computer`, `source_share`, `target_path`, `share_name` and `permission_mode` must be set.
pub fn finish(mut p: SharePlan) -> SharePlan {
    p.share_name = p.share_name.trim().to_string();
    p.target_path = p.target_path.trim().to_string();
    let me = p.computer.clone();
    let old_server = split_unc(&p.source_share).map(|(s, _)| s).unwrap_or_default();
    let (mut notes, mut blockers) = (Vec::new(), Vec::new());

    // Settings: description, ABE and caching mode from the old share; the rest stays default.
    let src = p.source.clone().unwrap_or_default();
    p.description = src.description.filter(|d| !d.trim().is_empty());
    let pick = |v: &Option<String>, allowed: &[&str], default: &str| -> Option<String> {
        v.as_deref().and_then(|v| allowed.iter().find(|a| a.eq_ignore_ascii_case(v.trim()))).map(|s| s.to_string()).or(if v.is_none() { None } else { Some(default.to_string()) })
    };
    let abe = pick(&src.folder_enumeration_mode, &ABE_MODES, "Unrestricted");
    let caching = pick(&src.caching_mode, &CACHING_MODES, "Manual");
    if p.source.is_some() && (abe.is_none() || caching.is_none()) {
        notes.push("The old server does not report access-based enumeration or the caching mode (Windows Server 2008 R2 or older): the defaults are used (ABE off, manual caching).".into());
    }
    p.folder_enumeration_mode = abe.unwrap_or_else(|| "Unrestricted".into());
    p.caching_mode = caching.unwrap_or_else(|| "Manual".into());

    // Permissions.
    match p.permission_mode {
        SharePermissionMode::Copy => {
            let (g, s) = build_grants(&p.source_access, &old_server);
            p.grants = g;
            p.skipped = s;
        }
        SharePermissionMode::AuthenticatedUsers => {
            p.grants = vec![ShareGrant { account: AUTH_USERS_NAME.into(), sid: Some(AUTH_USERS_SID.into()), right: ShareRight::Full }];
            p.skipped = vec![];
        }
    }

    // Blockers.
    if let Some(e) = &p.error {
        blockers.push(e.clone());
    } else {
        if !is_local_path(&p.target_path) {
            blockers.push(r"The target folder must be a local path on this server, like D:\Shares\Projects.".into());
        } else if !p.target_exists {
            blockers.push(format!("The target folder {} does not exist on this server. Run the seed job first.", p.target_path));
        }
        if let Some(e) = &p.source_error {
            match p.permission_mode {
                SharePermissionMode::Copy => blockers.push(e.clone()),
                SharePermissionMode::AuthenticatedUsers => notes.push(format!("The old share's settings could not be read, so the defaults are used. {e}")),
            }
        }
        if let Some(e) = &p.existing_error {
            blockers.push(e.clone());
        }
        let tp = norm(&p.target_path);
        match find_by_name(&p, &p.share_name) {
            Some(e) if norm(e.settings.path.as_deref().unwrap_or("")) == tp => {
                blockers.push(format!(r"\\{me}\{} already exists on the target folder: nothing to create.", e.settings.name));
            }
            Some(e) => blockers.push(format!("A share named {} already exists on {me} at {}.", e.settings.name, e.settings.path.as_deref().unwrap_or("an unknown path"))),
            None => {}
        }
        for e in p.existing.iter().filter(|e| norm(e.settings.path.as_deref().unwrap_or("")) == tp && !e.settings.name.trim().eq_ignore_ascii_case(&p.share_name)) {
            blockers.push(format!("The target folder is already shared as {}. To use that share, set the share name to {} and preview again.", e.settings.name, e.settings.name));
        }
        if p.grants.is_empty() && p.source_error.is_none() {
            blockers.push("No share permission can be copied from the old share. Choose Authenticated Users: Full Control, or fix the old share's permissions.".into());
        }
        if !p.elevated {
            blockers.push("Syncdeck is not running as administrator on this server. Restart it with Run as administrator to create the share.".into());
        }
    }
    p.can_create = blockers.is_empty();
    p.blockers = blockers;
    p.notes = notes;

    // Already there (created by Syncdeck or by hand): name and target folder match.
    p.ready_reasons = if let Some(e) = &p.error {
        vec![e.clone()]
    } else if let Some(e) = &p.existing_error {
        vec![e.clone()]
    } else {
        match find_by_name(&p, &p.share_name) {
            Some(e) if norm(e.settings.path.as_deref().unwrap_or("")) == norm(&p.target_path) => vec![],
            Some(e) => vec![format!("The share {} on {me} points at {}, not the target folder.", e.settings.name, e.settings.path.as_deref().unwrap_or("an unknown path"))],
            None => vec![format!("There is no share named {} on {me} yet.", p.share_name)],
        }
    };
    p.share_ready = p.ready_reasons.is_empty();

    p.command = command_text(&p);
    p.fingerprint = fingerprint(&p);
    p.checked_at = now_iso();
    p
}

/// Create only from the preview the user confirmed, and only when nothing blocks it.
pub fn check_create(p: &SharePlan, confirmed_fingerprint: &str) -> R<()> {
    if let Some(b) = p.blockers.first() {
        return Err(format!("The share was not created: {b}"));
    }
    if p.fingerprint != confirmed_fingerprint {
        return Err("Something changed since the preview (the old share, the target folder or the shares on this server). Nothing was created: review the new preview and confirm again.".into());
    }
    Ok(())
}

fn grant_list(p: &SharePlan, r: ShareRight) -> Vec<serde_json::Value> {
    p.grants.iter().filter(|g| g.right == r).map(|g| serde_json::json!({ "account": g.account, "sid": g.sid })).collect()
}

/// Parameters for `share_apply.ps1` in create mode. Values go in as data only.
pub fn create_params(p: &SharePlan) -> serde_json::Value {
    serde_json::json!({
        "mode": "create",
        "name": p.share_name,
        "path": p.target_path,
        "description": p.description,
        "folderEnumerationMode": p.folder_enumeration_mode,
        "cachingMode": p.caching_mode,
        "full": grant_list(p, ShareRight::Full),
        "change": grant_list(p, ShareRight::Change),
        "read": grant_list(p, ShareRight::Read),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum RemoveCheck {
    /// The recorded share is there, unchanged and not in use.
    Remove,
    /// The recorded share no longer exists: only the record is closed.
    AlreadyGone,
}

/// Rollback rule: only the recorded share, on the server that created it, with the recorded
/// name and path, with no connected user and no open file (and both must be readable).
pub fn check_remove(rec: &ShareAction, p: &SharePlan) -> R<RemoveCheck> {
    if !rec.active() {
        return Err("This share was already removed.".into());
    }
    if !same_computer(&rec.computer, &p.computer) {
        return Err(format!("Syncdeck created this share on {}. Remove it there.", rec.computer));
    }
    if let Some(e) = p.error.as_ref().or(p.existing_error.as_ref()) {
        return Err(format!("Nothing was removed: {e}"));
    }
    if !p.elevated {
        return Err("Syncdeck is not running as administrator on this server. Nothing was removed.".into());
    }
    let Some(e) = find_by_name(p, &rec.share_name) else {
        return Ok(RemoveCheck::AlreadyGone);
    };
    let path = e.settings.path.as_deref().unwrap_or("");
    if norm(path) != norm(&rec.path) {
        return Err(format!("The share {} now points at {path}, not {} as created by Syncdeck. Nothing was removed.", rec.share_name, rec.path));
    }
    match (e.current_users, e.open_files) {
        (Some(0), Some(0)) => Ok(RemoveCheck::Remove),
        (None, _) | (_, None) => Err("Could not read the connections and open files of the share. Nothing was removed.".into()),
        (Some(u), Some(f)) => Err(format!("The share {} is in use ({u} connected user(s), {f} open file(s)). Nothing was removed: try again when it is free.", rec.share_name)),
    }
}

/// Output of `share_apply.ps1`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApplyResult {
    pub ok: bool,
    pub code: Option<String>,
    pub message: String,
    pub user: String,
}

/// Runs the preview script for `m` with this name and permission mode (blocking).
fn run_plan(m: &Migration, share_name: &str, mode: SharePermissionMode) -> SharePlan {
    let base = SharePlan {
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
        source_share: m.draft.source_share.trim().to_string(),
        target_path: m.draft.target_path.trim().to_string(),
        share_name: share_name.trim().to_string(),
        permission_mode: mode,
        ..Default::default()
    };
    let Some((server, src_name)) = split_unc(&base.source_share) else {
        return finish(SharePlan { error: Some(r"Source share must be a UNC path like \\oldfs\Projects".into()), ..base });
    };
    let params = serde_json::json!({ "sourceServer": server, "sourceShareName": src_name, "targetPath": base.target_path, "shareName": base.share_name });
    match powershell::run::<SharePlan>(Script::SharePlan, &params, DEFAULT_TIMEOUT) {
        // The script reports raw facts only; the request comes from `base`.
        Ok(raw) => finish(SharePlan {
            source_share: base.source_share.clone(),
            target_path: base.target_path.clone(),
            share_name: base.share_name.clone(),
            permission_mode: mode,
            computer: if raw.computer.is_empty() { base.computer.clone() } else { raw.computer.clone() },
            ..raw
        }),
        Err(e) => finish(SharePlan { error: Some(e), ..base }),
    }
}

/// The name to preview: the one given, else the old share's name.
fn share_name_or_default(m: &Migration, share_name: Option<String>) -> R<String> {
    let n = share_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let n = match n {
        Some(n) => n,
        None => split_unc(&m.draft.source_share).map(|(_, s)| s).ok_or(r"Source share must be a UNC path like \\oldfs\Projects")?,
    };
    validate_share_name(&n)?;
    Ok(n)
}

/// Stores `plan` on the migration (re-read first, so a save made meanwhile is not lost).
fn store_plan(s: &AppState, id: &str, plan: SharePlan, action: Option<ShareAction>) -> R<Migration> {
    let mut m = s.store.migration(id)?.ok_or("Migration not found")?;
    m.share_plan = Some(plan);
    if let Some(a) = action {
        m.share_action = Some(a);
    }
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

/// Read-only preview of the share to create; stored on the migration.
#[tauri::command]
pub async fn migration_share_plan(s: State<'_, AppState>, migration_id: String, share_name: Option<String>, permission_mode: SharePermissionMode) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let name = share_name_or_default(&m, share_name)?;
    let plan = tauri::async_runtime::spawn_blocking(move || run_plan(&m, &name, permission_mode)).await.map_err(|e| e.to_string())?;
    store_plan(&s, &migration_id, plan, None)
}

/// Creates the share from a confirmed preview. Writes: one `New-SmbShare` on this server.
#[tauri::command]
pub async fn migration_share_create(s: State<'_, AppState>, migration_id: String, share_name: String, permission_mode: SharePermissionMode, fingerprint: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    if m.share_action.as_ref().is_some_and(ShareAction::active) {
        return Err("Syncdeck already created a share for this migration. Remove it first to create it again.".into());
    }
    let name = share_name_or_default(&m, Some(share_name))?;
    let m2 = m.clone();
    let (plan, res) = tauri::async_runtime::spawn_blocking(move || {
        let plan = run_plan(&m2, &name, permission_mode);
        if let Err(e) = check_create(&plan, &fingerprint) {
            return (plan, Err(e));
        }
        let res = powershell::run::<ApplyResult>(Script::ShareApply, &create_params(&plan), DEFAULT_TIMEOUT);
        (plan, res)
    })
    .await
    .map_err(|e| e.to_string())?;
    let res = match res {
        Ok(r) if r.ok => r,
        Ok(r) => {
            log::warn!("share create for {migration_id}: refused ({})", r.code.as_deref().unwrap_or("?"));
            store_plan(&s, &migration_id, plan, None)?;
            return Err(r.message);
        }
        Err(e) => {
            store_plan(&s, &migration_id, plan, None)?;
            return Err(e);
        }
    };
    log::info!("share create for {migration_id}: created");
    let action = ShareAction {
        computer: plan.computer.clone(),
        share_name: plan.share_name.clone(),
        path: plan.target_path.clone(),
        description: plan.description.clone(),
        folder_enumeration_mode: plan.folder_enumeration_mode.clone(),
        caching_mode: plan.caching_mode.clone(),
        permission_mode: plan.permission_mode,
        grants: plan.grants.clone(),
        fingerprint: plan.fingerprint.clone(),
        created_at: now_iso(),
        created_by: res.user,
        ..Default::default()
    };
    // Record first, so a failing refresh cannot lose what was created.
    store_plan(&s, &migration_id, plan, Some(action))?;
    // Refresh the preview (read-only) so the checklist step sees the new share.
    let m3 = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let rec_name = m3.share_action.as_ref().map(|a| a.share_name.clone()).unwrap_or_default();
    let fresh = tauri::async_runtime::spawn_blocking(move || run_plan(&m3, &rec_name, permission_mode)).await.map_err(|e| e.to_string())?;
    store_plan(&s, &migration_id, fresh, None)
}

/// Rollback: removes the share recorded on the migration. Writes: one `Remove-SmbShare`.
#[tauri::command]
pub async fn migration_share_remove(s: State<'_, AppState>, migration_id: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let rec = m.share_action.clone().filter(ShareAction::active).ok_or("Syncdeck has not created a share for this migration")?;
    let r2 = rec.clone();
    let (plan, outcome) = tauri::async_runtime::spawn_blocking(move || {
        let plan = run_plan(&m, &r2.share_name, r2.permission_mode);
        let outcome = match check_remove(&r2, &plan) {
            Ok(RemoveCheck::Remove) => {
                let params = serde_json::json!({ "mode": "remove", "name": r2.share_name, "path": r2.path });
                match powershell::run::<ApplyResult>(Script::ShareApply, &params, DEFAULT_TIMEOUT) {
                    Ok(r) if r.ok => Ok((Some(r.user), None)),
                    Ok(r) if r.code.as_deref() == Some("notFound") => Ok((None, Some("The share was already gone when you rolled back.".to_string()))),
                    Ok(r) => Err(r.message),
                    Err(e) => Err(e),
                }
            }
            Ok(RemoveCheck::AlreadyGone) => Ok((None, Some("The share was already gone when you rolled back.".to_string()))),
            Err(e) => Err(e),
        };
        (plan, outcome)
    })
    .await
    .map_err(|e| e.to_string())?;
    let (by, note) = match outcome {
        Ok(v) => v,
        Err(e) => {
            log::warn!("share remove for {migration_id}: refused");
            store_plan(&s, &migration_id, plan, None)?;
            return Err(e);
        }
    };
    log::info!("share remove for {migration_id}: done");
    let done = ShareAction { removed_at: Some(now_iso()), removed_by: by, remove_note: note, ..rec.clone() };
    store_plan(&s, &migration_id, plan, Some(done))?;
    let m3 = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let fresh = tauri::async_runtime::spawn_blocking(move || run_plan(&m3, &rec.share_name, rec.permission_mode)).await.map_err(|e| e.to_string())?;
    store_plan(&s, &migration_id, fresh, None)
}

#[cfg(test)]
mod tests;
