//! Share + NTFS permission report for a migration's source share (read-only).
//!
//! `ps/permissions.ps1` collects raw facts (SIDs, names, AD/local object class, rights masks);
//! this module classifies principals and labels rights so the rules are unit-tested here.
//! Nothing here changes a share or an ACL.

use std::time::Duration;

use tauri::State;

use crate::model::*;
use crate::powershell::{self, Script};
use crate::runs::now_iso;
use crate::{smb_commands, AppState};

type R<T> = Result<T, String>;

/// Subfolders checked at most when "one level of subfolders" is on.
pub const MAX_SUBFOLDERS: u32 = 500;
/// AD lookups and remote CIM can be slow on a big ACL or a far server.
const TIMEOUT: Duration = Duration::from_secs(180);

/// `\\server\share\rest` -> (server, share).
pub fn split_unc(path: &str) -> Option<(String, String)> {
    let p = path.trim().replace('/', r"\");
    let rest = p.strip_prefix(r"\\")?;
    let mut parts = rest.split('\\').filter(|s| !s.is_empty());
    let (server, share) = (parts.next()?, parts.next()?);
    if server == "?" || server == "." {
        return None;
    }
    Some((server.to_string(), share.to_string()))
}

pub fn classify(p: &Principal) -> PrincipalKind {
    let Some(sid) = p.sid.as_deref() else {
        return if p.name.is_some() { PrincipalKind::Unknown } else { PrincipalKind::Orphaned };
    };
    if sid.starts_with("S-1-5-32-") {
        return PrincipalKind::Builtin;
    }
    if !sid.starts_with("S-1-5-21-") {
        return PrincipalKind::WellKnown;
    }
    match (p.ad_class.as_deref(), p.local_class.as_deref()) {
        (Some("group"), _) => PrincipalKind::DomainGroup,
        (Some("user"), _) => PrincipalKind::DomainUser,
        (Some("computer"), _) => PrincipalKind::Computer,
        (_, Some("group")) => PrincipalKind::LocalGroup,
        (_, Some("user")) => PrincipalKind::LocalUser,
        _ if p.name.as_deref().is_none_or(|n| n.starts_with("S-1-")) => PrincipalKind::Orphaned,
        _ => PrincipalKind::Unknown,
    }
}

const FULL: u32 = 0x001F_01FF;
const MODIFY: u32 = 0x0013_01BF;
const READ_EXECUTE: u32 = 0x0012_00A9;
const READ: u32 = 0x0012_0089;
const WRITE: u32 = 0x0010_0116;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_READ: u32 = 0x8000_0000;

/// Explorer-style name for a FileSystemRights mask. Generic bits (on inherit-only entries such
/// as CREATOR OWNER) are expanded first.
pub fn rights_label(mask: i64) -> String {
    let raw = mask as u32;
    let mut m = raw & 0x0FFF_FFFF;
    if raw & GENERIC_ALL != 0 {
        m |= FULL;
    }
    if raw & GENERIC_READ != 0 {
        m |= READ;
    }
    if raw & GENERIC_WRITE != 0 {
        m |= WRITE;
    }
    if raw & GENERIC_EXECUTE != 0 {
        m |= 0x0012_00A0;
    }
    let has = |b: u32| m & b == b;
    let s = if has(FULL) {
        "Full Control"
    } else if has(MODIFY) {
        "Modify"
    } else if has(READ_EXECUTE | WRITE) {
        "Read & Execute, Write"
    } else if has(READ_EXECUTE) {
        "Read & Execute"
    } else if has(READ | WRITE) {
        "Read, Write"
    } else if has(READ) {
        "Read"
    } else if has(WRITE) {
        "Write"
    } else {
        "Special"
    };
    s.to_string()
}

/// Explorer's "Applies to" from InheritanceFlags (1 container, 2 object) and PropagationFlags
/// (1 no-propagate, 2 inherit-only).
pub fn applies_to(inheritance: u32, propagation: u32) -> String {
    let ci = inheritance & 1 != 0;
    let oi = inheritance & 2 != 0;
    let io = propagation & 2 != 0;
    let base = match (ci, oi, io) {
        (false, false, _) => "This folder only",
        (true, true, false) => "This folder, subfolders and files",
        (true, false, false) => "This folder and subfolders",
        (false, true, false) => "This folder and files",
        (true, true, true) => "Subfolders and files only",
        (true, false, true) => "Subfolders only",
        (false, true, true) => "Files only",
    };
    if propagation & 1 != 0 && (ci || oi) {
        format!("{base} (one level)")
    } else {
        base.to_string()
    }
}

fn finish_principal(p: &mut Principal) {
    // PowerShell turns a $null [string] parameter into "".
    p.name = p.name.take().filter(|n| !n.trim().is_empty());
    p.sid = p.sid.take().filter(|n| !n.trim().is_empty());
    p.kind = classify(p);
}

fn finish_folder(f: &mut FolderAcl) {
    if let Some(o) = f.owner.as_mut() {
        finish_principal(o);
    }
    for e in &mut f.entries {
        finish_principal(&mut e.principal);
        e.rights = rights_label(e.mask);
        e.applies_to = applies_to(e.inheritance_flags, e.propagation_flags);
    }
}

/// Classifies every principal and labels every entry of a raw script result.
pub fn finish(mut r: PermissionReport) -> PermissionReport {
    for a in &mut r.share_access {
        finish_principal(&mut a.principal);
    }
    if let Some(f) = r.folder.as_mut() {
        finish_folder(f);
    }
    for f in &mut r.subfolders {
        finish_folder(f);
    }
    r.scanned_at = now_iso();
    r
}

/// Reads the source share's definition, share permissions and NTFS permissions (optionally one
/// level of subfolders). A saved network credential for the share is used for the NTFS part;
/// the share definition is read over CIM as the signed-in user.
#[tauri::command]
pub async fn migration_permissions(s: State<'_, AppState>, migration_id: String, include_subfolders: bool) -> R<PermissionReport> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let path = m.draft.source_share.trim().to_string();
    let (server, share_name) = split_unc(&path).ok_or(r"Source share must be a UNC path like \\oldfs\Projects")?;
    let store = s.store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _smb = smb_commands::acquire(&store, &[path.as_str()])?;
        let params = serde_json::json!({
            "path": path,
            "server": server,
            "shareName": share_name,
            "includeSubfolders": include_subfolders,
            "maxSubfolders": MAX_SUBFOLDERS,
        });
        powershell::run::<PermissionReport>(Script::Permissions, &params, TIMEOUT).map(finish)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(sid: Option<&str>, name: Option<&str>, ad: Option<&str>, local: Option<&str>) -> Principal {
        Principal { sid: sid.map(Into::into), name: name.map(Into::into), ad_class: ad.map(Into::into), local_class: local.map(Into::into), kind: PrincipalKind::Unknown }
    }

    #[test]
    fn splits_unc() {
        assert_eq!(split_unc(r"\\oldfs\Projects\Sub"), Some(("oldfs".into(), "Projects".into())));
        assert_eq!(split_unc(r"\\oldfs.corp.local\Data$"), Some(("oldfs.corp.local".into(), "Data$".into())));
        assert_eq!(split_unc(r"\\oldfs"), None);
        assert_eq!(split_unc(r"D:\Projects"), None);
    }

    #[test]
    fn classifies_principals() {
        let d = "S-1-5-21-1-2-3-1105";
        assert_eq!(classify(&p(Some(d), Some(r"CORP\Projects-RW"), Some("group"), None)), PrincipalKind::DomainGroup);
        assert_eq!(classify(&p(Some(d), Some(r"CORP\jsmith"), Some("user"), None)), PrincipalKind::DomainUser);
        assert_eq!(classify(&p(Some(d), Some(r"CORP\FS01$"), Some("computer"), None)), PrincipalKind::Computer);
        assert_eq!(classify(&p(Some(d), Some(r"OLDFS\Scanners"), None, Some("group"))), PrincipalKind::LocalGroup);
        assert_eq!(classify(&p(Some(d), Some(r"OLDFS\scan"), None, Some("user"))), PrincipalKind::LocalUser);
        assert_eq!(classify(&p(Some(d), None, None, None)), PrincipalKind::Orphaned);
        assert_eq!(classify(&p(Some(d), Some(d), None, None)), PrincipalKind::Orphaned);
        assert_eq!(classify(&p(Some(d), Some(r"CORP\who"), None, None)), PrincipalKind::Unknown);
        assert_eq!(classify(&p(Some("S-1-5-32-544"), Some(r"BUILTIN\Administrators"), None, None)), PrincipalKind::Builtin);
        assert_eq!(classify(&p(Some("S-1-5-18"), Some(r"NT AUTHORITY\SYSTEM"), None, None)), PrincipalKind::WellKnown);
        assert_eq!(classify(&p(Some("S-1-3-0"), Some("CREATOR OWNER"), None, None)), PrincipalKind::WellKnown);
        assert_eq!(classify(&p(None, Some(r"OLDFS\gone"), None, None)), PrincipalKind::Unknown);
    }

    #[test]
    fn labels_rights() {
        assert_eq!(rights_label(0x1F01FF), "Full Control");
        assert_eq!(rights_label(0x1301BF), "Modify");
        assert_eq!(rights_label(0x1200A9), "Read & Execute");
        assert_eq!(rights_label(0x120089), "Read");
        assert_eq!(rights_label(0x100116), "Write");
        assert_eq!(rights_label(0x1201BF), "Read & Execute, Write");
        assert_eq!(rights_label(0x10000000), "Full Control"); // GENERIC_ALL
        assert_eq!(rights_label(-1610612736), "Read & Execute"); // GENERIC_READ | GENERIC_EXECUTE
        assert_eq!(rights_label(0x10000), "Special"); // DELETE only
    }

    #[test]
    fn labels_applies_to() {
        assert_eq!(applies_to(3, 0), "This folder, subfolders and files");
        assert_eq!(applies_to(0, 0), "This folder only");
        assert_eq!(applies_to(3, 2), "Subfolders and files only");
        assert_eq!(applies_to(1, 0), "This folder and subfolders");
        assert_eq!(applies_to(2, 2), "Files only");
        assert_eq!(applies_to(3, 1), "This folder, subfolders and files (one level)");
    }

    #[test]
    fn parses_and_finishes_script_shape() {
        let v = json!({
            "server": "oldfs", "shareName": "Projects",
            "share": { "name": "Projects", "path": "D:\\Shares\\Projects", "description": "" },
            "shareMethod": "Get-SmbShare",
            "shareAccess": [
                { "principal": { "sid": "S-1-1-0", "name": "Everyone", "adClass": null, "localClass": null }, "allow": true, "right": "Full Control" }
            ],
            "shareError": null,
            "folder": {
                "path": "\\\\oldfs\\Projects",
                "owner": { "sid": "S-1-5-32-544", "name": "BUILTIN\\Administrators", "adClass": null, "localClass": null },
                "protected": true,
                "entries": [
                    { "principal": { "sid": "S-1-5-21-1-2-3-1105", "name": "CORP\\Projects-RW", "adClass": "group", "localClass": null },
                      "allow": true, "mask": 1245631, "inherited": false, "inheritanceFlags": 3, "propagationFlags": 0 },
                    { "principal": { "sid": "S-1-5-21-9-9-9-1001", "name": "", "adClass": null, "localClass": null },
                      "allow": true, "mask": 1179817, "inherited": true, "inheritanceFlags": 3, "propagationFlags": 0 }
                ],
                "error": null
            },
            "folderError": null, "includeSubfolders": false, "subfolders": [], "subfoldersScanned": 0, "subfoldersTruncated": false
        });
        let r = finish(serde_json::from_value::<PermissionReport>(v).unwrap());
        let f = r.folder.as_ref().unwrap();
        assert_eq!(f.owner.as_ref().unwrap().kind, PrincipalKind::Builtin);
        assert_eq!(f.entries[0].principal.kind, PrincipalKind::DomainGroup);
        assert_eq!(f.entries[0].rights, "Modify");
        assert_eq!(f.entries[1].principal.kind, PrincipalKind::Orphaned);
        assert_eq!(r.share_access[0].principal.kind, PrincipalKind::WellKnown);
        // Raw class fields stay internal.
        let out = serde_json::to_value(&r).unwrap();
        assert!(out["folder"]["entries"][0]["principal"].get("adClass").is_none());
        assert_eq!(out["folder"]["entries"][0]["principal"]["kind"], "domainGroup");
    }

    #[test]
    fn script_is_read_only() {
        let s = include_str!("ps/permissions.ps1");
        for verb in ["Set-Acl", "New-SmbShare", "Set-SmbShare", "Grant-SmbShareAccess", "Revoke-SmbShareAccess", "Block-SmbShareAccess", "SetAccessRule", "AddAccessRule", "RemoveAccessRule", "SetSecurityDescriptor", "icacls"] {
            assert!(!s.contains(verb), "permissions.ps1 must not contain {verb}");
        }
    }
}
