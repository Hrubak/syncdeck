//! Namespace target changes for a migration (slice 8, and slice 9 for removing the old target).
//!
//! - Preview (`migration_namespace_plan`, read-only): runs the namespace check (`ps/dfsn.ps1`,
//!   also reading the planned share on this server) and `build_plan` works out four changes,
//!   each with its blockers, the exact PowerShell and one fingerprint over everything they read:
//!   1. add `\\this server\share` as a folder target (Online only when the last DFSR check is
//!      Healthy and at most 24 h old, else Offline);
//!   2. bring an Offline target on this server Online (same DFSR gate);
//!   3. take the old server's Online target(s) Offline, only once a fresh check shows the new
//!      target Online on the target folder;
//!   4. remove the old server's Offline target(s), only when every checklist step is done from
//!      its own check (overrides never count) and Syncdeck took each one offline at least
//!      7 days ago (taken offline by hand: a warning, the time is unknown). The referral
//!      priority is recorded so undo re-adds each target exactly as it was (Offline).
//! - Change (`migration_namespace_change`): only from an explicit confirm in the UI. Runs the
//!   preview again and refuses when it is blocked or differs from the confirmed one.
//!   `ps/dfsn_apply.ps1` (removing old targets: `ps/dfsn_remove.ps1`) checks again and writes. What changed is recorded
//!   (`Migration.namespace_actions`) before the preview is refreshed.
//! - Undo (`migration_namespace_undo`): the latest active change only (so the new target cannot
//!   be removed while the old one is offline), only on the server that made it, only while the
//!   targets still look the way Syncdeck left them, never leaving the folder without an Online
//!   target.
//!
//! Never: remove an Online target or one on another server, set referral priority (except the
//! undo re-add, with the recorded values), namespace settings, shares, NTFS, DFSR, clients. The
//! read-only checklist steps stay driven by the namespace check.

use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use tauri::State;

use super::{norm, report_base, run_check, target_parts};
use crate::dfsr::same_computer;
use crate::model::*;
use crate::powershell::{self, Script, DEFAULT_TIMEOUT};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

/// A target on this server goes Online only after a Healthy DFSR check at most this old.
pub const DFSR_MAX_AGE_HOURS: i64 = 24;
/// An old target Syncdeck took offline can be removed this long after.
pub const SOAK_DAYS: i64 = 7;
const ONLINE: &str = "Online";
const OFFLINE: &str = "Offline";
const REMOVED: &str = "Removed";
/// DFS referral priority rank range.
const MAX_PRIORITY_RANK: i64 = 31;

/// PowerShell string literal.
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn set_state_command(ns: &str, tp: &str, state: &str) -> String {
    format!("Set-DfsnFolderTarget -Path {} -TargetPath {} -State {state}", q(ns), q(tp))
}

fn remove_command(ns: &str, tp: &str) -> String {
    format!("Remove-DfsnFolderTarget -Path {} -TargetPath {}", q(ns), q(tp))
}

/// The undo of a removal: the target back, Offline, with its recorded referral priority.
fn add_back_command(ns: &str, tp: &str, class: &str, rank: i64) -> String {
    format!("New-DfsnFolderTarget -Path {} -TargetPath {} -State Offline -ReferralPriorityClass {} -ReferralPriorityRank {rank}", q(ns), q(tp), q(class))
}

/// Referral priority class without case or separators: `sitecost-normal`, `SiteCostNormal` and
/// `sitecost_normal` all give `sitecostnormal`.
fn priority_key(c: &str) -> String {
    c.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase()
}

/// One of the five DFS referral priority classes, in any spelling Get-DfsnFolderTarget may use.
pub fn known_priority_class(c: &str) -> bool {
    ["globalhigh", "sitecosthigh", "sitecostnormal", "sitecostlow", "globallow"].contains(&priority_key(c).as_str())
}

/// When Syncdeck took `tp` offline: its latest active take-offline record for this folder.
fn offline_since(actions: &[NamespaceAction], ns: &str, tp: &str) -> Option<String> {
    actions
        .iter()
        .rev()
        .filter(|a| a.active() && a.kind == NamespaceActionKind::TakeOldOffline && norm(&a.namespace_path) == norm(ns))
        .find(|a| a.targets.iter().any(|t| norm(&t.target_path) == norm(tp)))
        .map(|a| a.done_at.clone())
}

/// What removing the old target(s) depends on beyond the namespace check.
#[derive(Debug, Default)]
pub struct RemovalInputs<'a> {
    /// Checklist steps other than the two namespace ones that are not done from their own
    /// checks (`migration::checks_not_done`).
    pub not_done: Vec<String>,
    /// Syncdeck's namespace changes: when each old target was taken offline.
    pub actions: &'a [NamespaceAction],
}

/// DFSR gate for putting a target on this server Online.
pub fn dfsr_gate(h: Option<&DfsrReport>, now: DateTime<Utc>) -> R<()> {
    let Some(h) = h else {
        return Err("DFS Replication has not been checked yet.".into());
    };
    if !h.healthy {
        return Err("The last DFS Replication check is not Healthy.".into());
    }
    let Ok(t) = DateTime::parse_from_rfc3339(&h.checked_at) else {
        return Err("The time of the last DFS Replication check is unknown.".into());
    };
    let age = now - t.with_timezone(&Utc);
    if age > Duration::hours(DFSR_MAX_AGE_HOURS) {
        return Err(format!("The last DFS Replication check is {} hours old (limit {DFSR_MAX_AGE_HOURS}).", age.num_hours()));
    }
    if age < Duration::minutes(-5) {
        return Err("The last DFS Replication check is dated in the future.".into());
    }
    Ok(())
}

/// The share a new target points at: Syncdeck's share record, else the last share preview that
/// found the share on the target folder. The plan checks it live either way.
pub fn planned_share_name(m: &Migration) -> Option<String> {
    if let Some(a) = m.share_action.as_ref().filter(|a| a.active()) {
        return Some(a.share_name.clone());
    }
    m.share_plan.as_ref().filter(|p| p.share_ready && norm(&p.target_path) == norm(&m.draft.target_path)).map(|p| p.share_name.clone())
}

/// `\\me\share`, or `\\me.fqdn\share` when the old target uses a DNS name. Second value: a note
/// when the DNS name was wanted but is unknown.
fn suggested_target(r: &NamespaceReport, share: &str) -> (String, Option<String>) {
    let me = r.computer.trim();
    let old_uses_fqdn = r.targets.iter().any(|t| t.role == DfsrMemberRole::Old && t.host.contains('.'));
    if !old_uses_fqdn {
        return (format!(r"\\{me}\{share}"), None);
    }
    match r.computer_fqdn.as_deref().map(str::trim).filter(|f| f.contains('.') && same_computer(f, me)) {
        Some(f) => (format!(r"\\{f}\{share}"), None),
        None => (
            format!(r"\\{me}\{share}"),
            Some("The old target uses a DNS name, but this server's DNS name could not be read: the short name is used. Edit the path if you need the DNS name.".into()),
        ),
    }
}

/// The share part of `\\host\share[\sub]`.
fn share_part(t: &str) -> String {
    t.trim().replace('/', r"\").trim_start_matches('\\').split('\\').nth(1).unwrap_or("").to_string()
}

/// A new target must be `\\<this server, short or DNS name>\<the planned share>`.
pub fn validate_new_target(path: &str, me: &str, share: &str) -> R<()> {
    let p = path.trim();
    let Some((host, sub)) = target_parts(p) else {
        return Err(format!(r"{p} is not a target path like \\server\share."));
    };
    if !sub.is_empty() || p.ends_with('\\') {
        return Err("The new target must be the share itself, without a subfolder or trailing backslash.".into());
    }
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') {
        return Err(format!("{host} is not a valid server name."));
    }
    if !same_computer(&host, me) {
        return Err(format!("The new target must be on this server ({me}), not {host}."));
    }
    if !share_part(p).eq_ignore_ascii_case(share) {
        return Err(format!("The new target must use the share {share}."));
    }
    Ok(())
}

/// Why a target on this server cannot serve the target folder, or None.
fn mine_problem(t: &NamespaceTarget, target_path: &str) -> Option<String> {
    if let Some(e) = &t.share_error {
        return Some(e.clone());
    }
    match &t.local_path {
        None => Some(format!("The share of {} could not be read on this server.", t.target_path)),
        Some(l) if norm(l) != norm(target_path) => Some(format!("The target {} points at {l}, not the target folder {}.", t.target_path, target_path.trim())),
        _ => None,
    }
}

fn fingerprint(p: &NamespacePlan, r: &NamespaceReport) -> String {
    // Referral priority too: a removal records it for undo.
    let mut targets: Vec<(String, String, String, String, Option<i64>)> = r
        .targets
        .iter()
        .map(|t| (norm(&t.target_path), t.state.trim().to_ascii_lowercase(), norm(t.local_path.as_deref().unwrap_or("")), t.priority_class.clone().unwrap_or_default(), t.priority_rank))
        .collect();
    targets.sort();
    let planned = r.planned_share.as_ref().map(|s| (s.name.to_ascii_lowercase(), norm(s.path.as_deref().unwrap_or("")), s.error.is_some()));
    let key = serde_json::json!([
        p.computer.to_ascii_lowercase(), norm(&p.namespace_path), norm(&p.target_path), p.share_name.as_deref().map(str::to_ascii_lowercase),
        planned, norm(&p.new_target_path), p.new_target_state, r.folder_state, targets, p.online_target.as_deref().map(norm),
        p.old_online_targets.iter().map(|t| norm(t)).collect::<Vec<_>>(), r.error.as_ref().map(|e| &e.message),
    ]);
    let h = Sha256::digest(key.to_string().as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Works out the four changes from a fresh, finished namespace check. `requested`: the new
/// target path the user typed (None = the suggestion).
pub fn build_plan(r: &NamespaceReport, dfsr: Option<&DfsrReport>, share_name: Option<String>, requested: Option<&str>, removal: &RemovalInputs, now: DateTime<Utc>) -> NamespacePlan {
    let me = r.computer.clone();
    let ns = r.namespace_path.clone();
    let mut p = NamespacePlan {
        computer: me.clone(),
        namespace_path: ns.clone(),
        old_server: r.old_server.clone(),
        target_path: r.target_path.clone(),
        share_name: share_name.clone(),
        report_checked_at: r.checked_at.clone(),
        ..Default::default()
    };
    let gate = dfsr_gate(dfsr, now);
    let fatal = r.error.as_ref().map(|e| format!("The namespace could not be read: {}", e.message));

    // 1. Add the new target.
    let share = share_name.unwrap_or_default();
    if !share.is_empty() {
        let (suggested, note) = suggested_target(r, &share);
        p.suggested_target_path = suggested;
        p.notes.extend(note);
    }
    p.new_target_path = requested.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| p.suggested_target_path.clone());
    (p.new_target_state, p.new_target_state_reason) = match &gate {
        Ok(()) => (ONLINE.into(), "The last DFS Replication check is Healthy and less than 24 hours old.".into()),
        Err(e) => (OFFLINE.into(), format!("Added Offline: {e} Bring it online once a DFS Replication check is Healthy.")),
    };
    let mut add = Vec::new();
    if let Some(f) = &fatal {
        add.push(f.clone());
    } else if share.is_empty() {
        add.push("Create the share on this server first (Share on this server), then preview again.".into());
    } else {
        match r.planned_share.as_ref().filter(|s| s.name.eq_ignore_ascii_case(&share)) {
            None => add.push(format!("The share {share} on {me} was not checked. Preview again.")),
            Some(s) => match (&s.error, &s.path) {
                (Some(e), _) => add.push(e.clone()),
                (None, None) => add.push(format!("The share {share} on {me} has no folder path.")),
                (None, Some(path)) if norm(path) != norm(&r.target_path) => {
                    add.push(format!("The share {share} on {me} points at {path}, not the target folder {}.", r.target_path.trim()))
                }
                _ => {}
            },
        }
        if let Err(e) = validate_new_target(&p.new_target_path, &me, &share) {
            add.push(e);
        }
        if let Some(t) = r.targets.iter().find(|t| t.role == DfsrMemberRole::This && share_part(&t.target_path).eq_ignore_ascii_case(&share) && target_parts(&t.target_path).is_some_and(|(_, sub)| sub.is_empty())) {
            add.push(format!("{} is already a target of this folder ({}).", t.target_path, if t.state.is_empty() { "unknown state" } else { &t.state }));
        }
    }
    p.can_add = add.is_empty();
    p.add_blockers = add;
    p.add_command = format!("New-DfsnFolderTarget -Path {} -TargetPath {} -State {}", q(&ns), q(&p.new_target_path), p.new_target_state);

    // 2. Bring an Offline target on this server Online.
    let offline_mine: Vec<&NamespaceTarget> = r.targets.iter().filter(|t| t.role == DfsrMemberRole::This && !t.online).collect();
    let good = offline_mine.iter().find(|t| mine_problem(t, &r.target_path).is_none());
    p.online_target = good.or(offline_mine.first()).map(|t| t.target_path.clone());
    let mut online = Vec::new();
    if let Some(f) = &fatal {
        online.push(f.clone());
    } else if offline_mine.is_empty() {
        online.push("There is no Offline target on this server to bring online.".into());
    } else {
        if r.on_new_target {
            online.push("A target on this server is already Online on the target folder.".into());
        }
        if good.is_none() {
            online.extend(offline_mine.first().and_then(|t| mine_problem(t, &r.target_path)));
        }
        if let Err(e) = &gate {
            online.push(format!("Bringing it online needs a Healthy DFS Replication check from the last {DFSR_MAX_AGE_HOURS} hours. {e} Check DFS Replication again."));
        }
    }
    p.can_bring_online = online.is_empty();
    p.online_blockers = online;
    p.online_command = p.online_target.as_deref().map(|t| set_state_command(&ns, t, ONLINE)).unwrap_or_default();

    // 3. Take the old server's Online target(s) Offline.
    p.old_online_targets = r.targets.iter().filter(|t| t.role == DfsrMemberRole::Old && t.online).map(|t| t.target_path.clone()).collect();
    let mut off = Vec::new();
    if let Some(f) = &fatal {
        off.push(f.clone());
    } else if p.old_online_targets.is_empty() {
        off.push("The old server has no Online target: nothing to take offline.".into());
    } else if !r.on_new_target {
        let why = r.new_target_reasons.first().cloned().unwrap_or_default();
        off.push(format!("Take the old target offline only once the new target is Online and points at the target folder. {why}").trim().to_string());
    }
    p.can_take_old_offline = off.is_empty();
    p.offline_blockers = off;
    p.offline_commands = p.old_online_targets.iter().map(|t| set_state_command(&ns, t, OFFLINE)).collect();

    // 4. Remove the old server's Offline target(s).
    plan_removal(&mut p, r, fatal.as_deref(), removal, now);

    // Things worth knowing.
    if let Some(s) = r.folder_state.as_deref().filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case(ONLINE)) {
        p.notes.push(format!("The namespace folder itself is {s}: clients get no referral until it is Online. Syncdeck does not change folder settings."));
    }
    for t in r.targets.iter().filter(|t| t.role == DfsrMemberRole::Old) {
        let class = t.priority_class.as_deref().unwrap_or("").trim();
        let rank = t.priority_rank.unwrap_or(0);
        if (!class.is_empty() && priority_key(class) != "sitecostnormal") || rank != 0 {
            p.notes.push(format!("The old target {} uses referral priority {class} (rank {rank}). The new target gets the default (SiteCostNormal); Syncdeck does not copy or change referral priority.", t.target_path));
        }
    }
    p.fingerprint = fingerprint(&p, r);
    p.checked_at = now_iso();
    p
}

fn utc_text(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// Step 4: the old server's Offline targets, and what blocks removing them.
fn plan_removal(p: &mut NamespacePlan, r: &NamespaceReport, fatal: Option<&str>, removal: &RemovalInputs, now: DateTime<Utc>) {
    let ns = r.namespace_path.clone();
    let old: Vec<&NamespaceTarget> = r.targets.iter().filter(|t| t.role == DfsrMemberRole::Old).collect();
    p.remove_targets = old
        .iter()
        .filter(|t| !t.online)
        .map(|t| RemovableTarget {
            target_path: t.target_path.clone(),
            state: t.state.trim().to_string(),
            priority_class: t.priority_class.clone(),
            priority_rank: t.priority_rank,
            offline_since: offline_since(removal.actions, &ns, &t.target_path),
        })
        .collect();
    let (mut rm, mut warn) = (Vec::new(), Vec::new());
    if let Some(f) = fatal {
        rm.push(f.to_string());
    } else {
        if p.remove_targets.is_empty() {
            rm.push("The old server has no Offline target to remove.".into());
        }
        for t in old.iter().filter(|t| t.online) {
            rm.push(format!("{} is still Online: take the old target offline first (step 3), then wait {SOAK_DAYS} days.", t.target_path));
        }
        if !p.remove_targets.is_empty() {
            if !r.on_new_target {
                let why = r.new_target_reasons.first().cloned().unwrap_or_default();
                rm.push(format!("The new target must be Online and point at the target folder. {why}").trim().to_string());
            }
            if !removal.not_done.is_empty() {
                rm.push("Removal needs every cutover checklist step done from its own check (Safe to remove old server); overrides do not count.".into());
                rm.extend(removal.not_done.iter().cloned());
            }
            for t in &p.remove_targets {
                if !t.state.eq_ignore_ascii_case(OFFLINE) {
                    rm.push(format!("{} is {}, not Offline.", t.target_path, if t.state.is_empty() { "in an unknown state" } else { &t.state }));
                }
                let class_ok = t.priority_class.as_deref().is_some_and(known_priority_class);
                let rank_ok = t.priority_rank.is_some_and(|k| (0..=MAX_PRIORITY_RANK).contains(&k));
                if !class_ok || !rank_ok {
                    rm.push(format!(
                        "The referral priority of {} could not be read ({} rank {}), so undo could not re-add it as it was. Remove it by hand if you need to.",
                        t.target_path,
                        t.priority_class.as_deref().unwrap_or("no class"),
                        t.priority_rank.map(|k| k.to_string()).unwrap_or_else(|| "none".into())
                    ));
                }
                match t.offline_since.as_deref() {
                    None => warn.push(format!(
                        "{} was taken offline outside Syncdeck, so Syncdeck cannot tell how long it has been Offline. Remove it only once clients have used the new target for at least {SOAK_DAYS} days.",
                        t.target_path
                    )),
                    Some(s) => match DateTime::parse_from_rfc3339(s).map(|d| d.with_timezone(&Utc)) {
                        Err(_) => rm.push(format!("The time Syncdeck took {} offline is unknown.", t.target_path)),
                        Ok(since) if since > now + Duration::minutes(5) => rm.push(format!("The time Syncdeck took {} offline is in the future.", t.target_path)),
                        Ok(since) if now < since + Duration::days(SOAK_DAYS) => rm.push(format!(
                            "Syncdeck took {} offline on {}: remove it from {} ({SOAK_DAYS} days Offline first).",
                            t.target_path,
                            utc_text(since),
                            utc_text(since + Duration::days(SOAK_DAYS))
                        )),
                        Ok(_) => {}
                    },
                }
            }
        }
    }
    p.can_remove_old = rm.is_empty();
    p.remove_blockers = rm;
    p.remove_warnings = warn;
    p.remove_commands = p.remove_targets.iter().map(|t| remove_command(&ns, &t.target_path)).collect();
}

/// Change only from the preview the user confirmed, and only when nothing blocks it.
pub fn check_change(p: &NamespacePlan, kind: NamespaceActionKind, confirmed_fingerprint: &str) -> R<()> {
    let blockers = match kind {
        NamespaceActionKind::AddTarget => &p.add_blockers,
        NamespaceActionKind::BringOnline => &p.online_blockers,
        NamespaceActionKind::TakeOldOffline => &p.offline_blockers,
        NamespaceActionKind::RemoveOldTargets => &p.remove_blockers,
    };
    if let Some(b) = blockers.first() {
        return Err(format!("Nothing was changed: {b}"));
    }
    if p.fingerprint != confirmed_fingerprint {
        return Err("Something changed in the namespace, the share or the DFS Replication check since the preview. Nothing was changed: review the new preview and confirm again.".into());
    }
    Ok(())
}

/// Parameters for `dfsn_apply.ps1`. Values go in as data only.
pub fn change_params(p: &NamespacePlan, kind: NamespaceActionKind) -> serde_json::Value {
    match kind {
        NamespaceActionKind::AddTarget => serde_json::json!({
            "mode": "addTarget", "namespacePath": p.namespace_path, "targetPath": p.new_target_path.trim(),
            "state": p.new_target_state, "shareName": p.share_name, "localPath": p.target_path,
        }),
        NamespaceActionKind::BringOnline => serde_json::json!({
            "mode": "setState", "namespacePath": p.namespace_path, "host": p.computer,
            "targets": [{ "targetPath": p.online_target, "from": OFFLINE, "to": ONLINE }],
        }),
        NamespaceActionKind::TakeOldOffline => serde_json::json!({
            "mode": "setState", "namespacePath": p.namespace_path, "host": p.old_server,
            "targets": p.old_online_targets.iter().map(|t| serde_json::json!({ "targetPath": t, "from": ONLINE, "to": OFFLINE })).collect::<Vec<_>>(),
        }),
        // The script removes a target only while it is Offline with this priority, so the
        // record (taken from the same plan) lets undo re-add it exactly.
        NamespaceActionKind::RemoveOldTargets => serde_json::json!({
            "mode": "removeTargets", "namespacePath": p.namespace_path, "host": p.old_server,
            "targets": p.remove_targets.iter().map(|t| serde_json::json!({ "targetPath": t.target_path, "priorityClass": t.priority_class, "priorityRank": t.priority_rank })).collect::<Vec<_>>(),
        }),
    }
}

/// The record of a change; `done` = target paths the apply script changed.
pub fn record_for(p: &NamespacePlan, kind: NamespaceActionKind, done: &[String], by: String) -> NamespaceAction {
    let was_done = |t: &str| done.iter().any(|d| norm(d) == norm(t));
    let ns = &p.namespace_path;
    let (targets, undo): (Vec<NamespaceActionTarget>, Vec<String>) = match kind {
        NamespaceActionKind::AddTarget => {
            let tp = p.new_target_path.trim().to_string();
            let undo = remove_command(ns, &tp);
            (vec![NamespaceActionTarget { target_path: tp, previous_state: None, new_state: p.new_target_state.clone(), ..Default::default() }], vec![undo])
        }
        NamespaceActionKind::BringOnline => {
            let tp = p.online_target.clone().unwrap_or_default();
            let undo = set_state_command(ns, &tp, OFFLINE);
            (vec![NamespaceActionTarget { target_path: tp, previous_state: Some(OFFLINE.into()), new_state: ONLINE.into(), ..Default::default() }], vec![undo])
        }
        NamespaceActionKind::TakeOldOffline => p
            .old_online_targets
            .iter()
            .filter(|t| was_done(t))
            .map(|t| {
                (NamespaceActionTarget { target_path: t.clone(), previous_state: Some(ONLINE.into()), new_state: OFFLINE.into(), ..Default::default() }, set_state_command(ns, t, ONLINE))
            })
            .unzip(),
        NamespaceActionKind::RemoveOldTargets => p
            .remove_targets
            .iter()
            .filter(|t| was_done(&t.target_path))
            .map(|t| {
                let class = t.priority_class.clone().unwrap_or_default();
                let rank = t.priority_rank.unwrap_or_default();
                let undo = add_back_command(ns, &t.target_path, &class, rank);
                let target = NamespaceActionTarget {
                    target_path: t.target_path.clone(),
                    previous_state: Some(t.state.clone()),
                    new_state: REMOVED.into(),
                    priority_class: Some(class),
                    priority_rank: Some(rank),
                };
                (target, undo)
            })
            .unzip(),
    };
    NamespaceAction {
        kind,
        computer: p.computer.clone(),
        namespace_path: ns.clone(),
        targets,
        fingerprint: p.fingerprint.clone(),
        done_at: now_iso(),
        done_by: by,
        undo_commands: undo,
        ..Default::default()
    }
}

#[derive(Debug, PartialEq)]
pub enum UndoCheck {
    /// Run `dfsn_apply.ps1` with these parameters; the note lists targets skipped.
    Apply(serde_json::Value, Option<String>),
    /// Nothing is left to change: only the record is closed, with this note.
    Nothing(String),
}

fn find<'a>(r: &'a NamespaceReport, tp: &str) -> Option<&'a NamespaceTarget> {
    r.targets.iter().find(|t| norm(&t.target_path) == norm(tp))
}

/// Online targets of the folder other than `tp`.
fn online_others(r: &NamespaceReport, tp: &str) -> usize {
    r.targets.iter().filter(|t| t.online && norm(&t.target_path) != norm(tp)).count()
}

/// Undo rule: the latest active change only, on the server that made it, for the same folder,
/// only targets that still look the way Syncdeck left them, never the last Online target.
pub fn check_undo(actions: &[NamespaceAction], index: usize, r: &NamespaceReport) -> R<UndoCheck> {
    let rec = actions.get(index).ok_or("This change is not recorded.")?;
    if !rec.active() {
        return Err("This change was already undone.".into());
    }
    if actions.iter().skip(index + 1).any(NamespaceAction::active) {
        return Err("Undo the later namespace change first: changes are undone newest first.".into());
    }
    if !same_computer(&rec.computer, &r.computer) {
        return Err(format!("Syncdeck made this change on {}. Undo it there.", rec.computer));
    }
    if norm(&rec.namespace_path) != norm(&r.namespace_path) {
        return Err(format!("The migration's namespace folder changed since this change was made on {}. Undo it by hand.", rec.namespace_path));
    }
    if let Some(e) = &r.error {
        return Err(format!("Nothing was changed: the namespace could not be read: {}", e.message));
    }
    let ns = &rec.namespace_path;
    let first = rec.targets.first().ok_or("This change has no recorded target.")?;
    match rec.kind {
        NamespaceActionKind::AddTarget => {
            let Some(t) = find(r, &first.target_path) else {
                return Ok(UndoCheck::Nothing("The added target was already gone.".into()));
            };
            if !t.state.trim().eq_ignore_ascii_case(&first.new_state) {
                return Err(format!("{} is now {}, not {} as Syncdeck added it. Nothing was changed: change it back or remove it by hand.", t.target_path, t.state, first.new_state));
            }
            if t.online && online_others(r, &t.target_path) == 0 {
                return Err(format!("{} is the only Online target of {ns}. Nothing was changed.", t.target_path));
            }
            Ok(UndoCheck::Apply(serde_json::json!({ "mode": "removeTarget", "namespacePath": ns, "targetPath": t.target_path, "expectedState": t.state.trim() }), None))
        }
        NamespaceActionKind::BringOnline => {
            let Some(t) = find(r, &first.target_path) else {
                return Ok(UndoCheck::Nothing("The target was already gone.".into()));
            };
            if !t.online {
                return Ok(UndoCheck::Nothing("The target was already Offline.".into()));
            }
            if online_others(r, &t.target_path) == 0 {
                return Err(format!("{} is the only Online target of {ns}. Nothing was changed.", t.target_path));
            }
            Ok(UndoCheck::Apply(
                serde_json::json!({ "mode": "setState", "namespacePath": ns, "host": rec.computer, "targets": [{ "targetPath": t.target_path, "from": ONLINE, "to": OFFLINE }] }),
                None,
            ))
        }
        NamespaceActionKind::TakeOldOffline => {
            let (mut back, mut skipped) = (Vec::new(), Vec::new());
            for x in &rec.targets {
                match find(r, &x.target_path) {
                    None => skipped.push(format!("{} is gone", x.target_path)),
                    Some(t) if t.online => skipped.push(format!("{} is already Online", x.target_path)),
                    Some(t) => back.push(t.target_path.clone()),
                }
            }
            let note = (!skipped.is_empty()).then(|| format!("Skipped: {}.", skipped.join("; ")));
            if back.is_empty() {
                return Ok(UndoCheck::Nothing(note.unwrap_or_default()));
            }
            let old_host = target_parts(&back[0]).map(|(h, _)| h).unwrap_or_default();
            let targets: Vec<serde_json::Value> = back.iter().map(|t| serde_json::json!({ "targetPath": t, "from": OFFLINE, "to": ONLINE })).collect();
            Ok(UndoCheck::Apply(serde_json::json!({ "mode": "setState", "namespacePath": ns, "host": old_host, "targets": targets }), note))
        }
        // Re-add each removed target that is still gone, Offline, with its recorded priority.
        NamespaceActionKind::RemoveOldTargets => {
            let (mut back, mut skipped) = (Vec::new(), Vec::new());
            for x in &rec.targets {
                match find(r, &x.target_path) {
                    Some(t) => skipped.push(format!("{} is a target again ({})", x.target_path, if t.state.trim().is_empty() { "unknown state" } else { t.state.trim() })),
                    None => back.push(x),
                }
            }
            let note = (!skipped.is_empty()).then(|| format!("Skipped: {}.", skipped.join("; ")));
            if back.is_empty() {
                return Ok(UndoCheck::Nothing(note.unwrap_or_default()));
            }
            for x in &back {
                let class_ok = x.priority_class.as_deref().is_some_and(known_priority_class);
                let rank_ok = x.priority_rank.is_some_and(|k| (0..=MAX_PRIORITY_RANK).contains(&k));
                if !class_ok || !rank_ok {
                    return Err(format!("The record has no usable referral priority for {}. Nothing was changed: re-add it by hand.", x.target_path));
                }
            }
            let old_host = target_parts(&back[0].target_path).map(|(h, _)| h).unwrap_or_default();
            if same_computer(&old_host, &r.computer) {
                return Err(format!("{} is on this server, not the old one. Nothing was changed.", back[0].target_path));
            }
            let targets: Vec<serde_json::Value> =
                back.iter().map(|x| serde_json::json!({ "targetPath": x.target_path, "priorityClass": x.priority_class, "priorityRank": x.priority_rank })).collect();
            Ok(UndoCheck::Apply(serde_json::json!({ "mode": "addTargets", "namespacePath": ns, "host": old_host, "targets": targets }), note))
        }
    }
}

/// The script for a change or undo: removing old targets and re-adding them live in
/// `dfsn_remove.ps1` (slice 9), everything else in `dfsn_apply.ps1`.
pub fn script_for(params: &serde_json::Value) -> Script {
    match params["mode"].as_str() {
        Some("removeTargets" | "addTargets") => Script::DfsnRemove,
        _ => Script::DfsnApply,
    }
}

/// Output of `dfsn_apply.ps1` and `dfsn_remove.ps1`.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ApplyResult {
    pub ok: bool,
    pub code: Option<String>,
    pub message: String,
    pub user: String,
    /// Target paths changed before it stopped (all of them when ok).
    pub done: Vec<String>,
}

/// The checklist steps (besides the namespace ones) not done from their checks, from the
/// migration's stored checks and the seed job's latest run.
fn not_done(s: &AppState, m: &Migration) -> R<Vec<String>> {
    let seed = crate::migration::SeedFacts::read(&s.store, m)?;
    Ok(crate::migration::checks_not_done(m, &seed))
}

/// Runs the check and builds the plan (blocking). `not_done`: from `not_done`.
fn run_plan(m: &Migration, requested: Option<&str>, not_done: Vec<String>) -> R<(NamespaceReport, NamespacePlan)> {
    let base = report_base(m)?;
    let share = planned_share_name(m);
    let report = run_check(base, share.as_deref());
    let removal = RemovalInputs { not_done, actions: &m.namespace_actions };
    let plan = build_plan(&report, m.dfsr_health.as_ref(), share, requested, &removal, Utc::now());
    Ok((report, plan))
}

/// Stores the check and plan (re-read first, so a save made meanwhile is not lost) and lets
/// `edit` change the action list.
fn store(s: &AppState, id: &str, report: NamespaceReport, plan: NamespacePlan, edit: impl FnOnce(&mut Vec<NamespaceAction>)) -> R<Migration> {
    let mut m = s.store.migration(id)?.ok_or("Migration not found")?;
    m.namespace_report = Some(report);
    m.namespace_plan = Some(plan);
    edit(&mut m.namespace_actions);
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

/// Refreshes the preview after a write (read-only), keeping the typed new target path.
async fn refresh(s: &AppState, id: &str, requested: Option<String>) -> R<Migration> {
    let m = s.store.migration(id)?.ok_or("Migration not found")?;
    let nd = not_done(s, &m)?;
    let (report, plan) = tauri::async_runtime::spawn_blocking(move || run_plan(&m, requested.as_deref(), nd)).await.map_err(|e| e.to_string())??;
    store(s, id, report, plan, |_| {})
}

/// Read-only preview of the namespace changes; stored on the migration with the fresh check.
#[tauri::command]
pub async fn migration_namespace_plan(s: State<'_, AppState>, migration_id: String, new_target_path: Option<String>) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let nd = not_done(&s, &m)?;
    let (report, plan) = tauri::async_runtime::spawn_blocking(move || run_plan(&m, new_target_path.as_deref(), nd)).await.map_err(|e| e.to_string())??;
    store(&s, &migration_id, report, plan, |_| {})
}

/// Makes one confirmed change. Writes: one New-DfsnFolderTarget, Set-DfsnFolderTarget -State on
/// the listed targets, or Remove-DfsnFolderTarget on the old server's Offline targets.
#[tauri::command]
pub async fn migration_namespace_change(s: State<'_, AppState>, migration_id: String, kind: NamespaceActionKind, new_target_path: Option<String>, fingerprint: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let nd = not_done(&s, &m)?;
    let requested = new_target_path.clone();
    let (report, plan, res) = tauri::async_runtime::spawn_blocking(move || -> R<_> {
        let (report, plan) = run_plan(&m, requested.as_deref(), nd)?;
        if let Err(e) = check_change(&plan, kind, &fingerprint) {
            return Ok((report, plan, Err(e)));
        }
        let params = change_params(&plan, kind);
        let res = powershell::run::<ApplyResult>(script_for(&params), &params, DEFAULT_TIMEOUT);
        Ok((report, plan, res))
    })
    .await
    .map_err(|e| e.to_string())??;
    let r = match res {
        Ok(r) => r,
        Err(e) => {
            store(&s, &migration_id, report, plan, |_| {})?;
            return Err(e);
        }
    };
    if r.done.is_empty() {
        log::warn!("namespace change for {migration_id}: refused ({})", r.code.as_deref().unwrap_or("?"));
        store(&s, &migration_id, report, plan, |_| {})?;
        return Err(if r.ok { "The change reported success but changed no target. Check the namespace again.".into() } else { r.message });
    }
    log::info!("namespace change for {migration_id}: {} target(s) changed", r.done.len());
    // Record first, so a failing refresh cannot lose what was changed.
    let rec = record_for(&plan, kind, &r.done, r.user.clone());
    store(&s, &migration_id, report, plan, |a| a.push(rec))?;
    let m = refresh(&s, &migration_id, new_target_path).await?;
    if r.ok {
        Ok(m)
    } else {
        Err(format!("{} The targets that were changed are recorded and can be undone.", r.message))
    }
}

/// Undoes one recorded change (the latest active one). Writes: one Remove-DfsnFolderTarget,
/// Set-DfsnFolderTarget -State on the recorded targets, or New-DfsnFolderTarget (Offline, with
/// the recorded referral priority) for removed targets.
#[tauri::command]
pub async fn migration_namespace_undo(s: State<'_, AppState>, migration_id: String, index: usize) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let nd = not_done(&s, &m)?;
    let requested = m.namespace_plan.as_ref().map(|p| p.new_target_path.clone()).filter(|p| !p.is_empty());
    let actions = m.namespace_actions.clone();
    let re_added = actions.get(index).is_some_and(|a| a.kind == NamespaceActionKind::RemoveOldTargets);
    let req2 = requested.clone();
    let (report, plan, outcome) = tauri::async_runtime::spawn_blocking(move || -> R<_> {
        let (report, plan) = run_plan(&m, req2.as_deref(), nd)?;
        let outcome = match check_undo(&actions, index, &report) {
            Ok(UndoCheck::Apply(params, note)) => powershell::run::<ApplyResult>(script_for(&params), &params, DEFAULT_TIMEOUT).map(|r| (Some(r), note)),
            Ok(UndoCheck::Nothing(note)) => Ok((None, Some(note))),
            Err(e) => Err(e),
        };
        Ok((report, plan, outcome))
    })
    .await
    .map_err(|e| e.to_string())??;
    let (res, note) = match outcome {
        Ok(v) => v,
        Err(e) => {
            store(&s, &migration_id, report, plan, |_| {})?;
            return Err(e);
        }
    };
    let now = now_iso();
    let mut err = None;
    let edit: Box<dyn FnOnce(&mut Vec<NamespaceAction>) + Send> = match res {
        // Nothing left to change: close the record.
        None => Box::new(move |a: &mut Vec<NamespaceAction>| {
            if let Some(x) = a.get_mut(index) {
                x.undone_at = Some(now);
                x.undo_note = note;
            }
        }),
        Some(r) if r.ok => Box::new(move |a: &mut Vec<NamespaceAction>| {
            if let Some(x) = a.get_mut(index) {
                x.undone_at = Some(now);
                x.undone_by = Some(r.user);
                x.undo_note = note;
            }
        }),
        Some(r) if r.code.as_deref() == Some("notFound") && r.done.is_empty() => Box::new(move |a: &mut Vec<NamespaceAction>| {
            if let Some(x) = a.get_mut(index) {
                x.undone_at = Some(now);
                x.undo_note = Some("The target was already gone when you undid the change.".into());
            }
        }),
        Some(r) if r.done.is_empty() => {
            log::warn!("namespace undo for {migration_id}: refused ({})", r.code.as_deref().unwrap_or("?"));
            store(&s, &migration_id, report, plan, |_| {})?;
            return Err(r.message);
        }
        // Part of the targets set back: keep the rest on the record so they can still be undone.
        Some(r) => {
            let how = if re_added { "Added back (Offline)" } else { "Set back Online" };
            err = Some(format!("{} The targets that were set back are no longer on the record; undo again for the rest.", r.message));
            Box::new(move |a: &mut Vec<NamespaceAction>| {
                if let Some(x) = a.get_mut(index) {
                    let back: Vec<String> = x.targets.iter().filter(|t| r.done.iter().any(|d| norm(d) == norm(&t.target_path))).map(|t| t.target_path.clone()).collect();
                    x.targets.retain(|t| !back.iter().any(|b| norm(b) == norm(&t.target_path)));
                    x.undo_commands.retain(|c| !back.iter().any(|b| c.contains(&q(b))));
                    x.undo_note = Some(format!("{how} on {now}: {}.", back.join(", ")));
                }
            })
        }
    };
    log::info!("namespace undo for {migration_id}: done");
    store(&s, &migration_id, report, plan, edit)?;
    let m = refresh(&s, &migration_id, requested).await?;
    match err {
        Some(e) => Err(e),
        None => Ok(m),
    }
}

#[cfg(test)]
mod tests;
