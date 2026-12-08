//! GPO settings that still point at a migration's old server (read-only): GPP drive maps (slice
//! 5), GPP shortcuts and folder redirection (slice 6).
//!
//! `ps/gpo.ps1` lists the domain's GPOs, reads each one's Drives.xml, Shortcuts.xml (user and
//! computer) and fdeploy1.ini / fdeploy.ini from SYSVOL, and returns the raw items of GPOs with a
//! candidate path (plus links from Get-GPOReport for those GPOs only). `finish` here parses the
//! redirection file and classifies each path, unit-tested:
//! - host is the old server (first DNS label; IP addresses compared whole) -> old server, blocks;
//! - under the migration's namespace folder -> namespace, fine;
//! - contains a `%VARIABLE%` -> unresolved, warning only;
//! - anything else -> dropped.
//! Shortcuts and redirections also drop local paths (`C:\...`, `%ProgramFiles%\...`) and
//! shortcuts whose target is a URL or shell object. A disabled item, or a GPO with that side's
//! settings disabled, is shown but does not block. Item-level targeting is shown, not evaluated.
//! The last result is stored on the migration and drives two checklist steps: "No drive maps to
//! old server" and "No redirects/shortcuts to old server". Nothing here changes a GPO.

use std::net::IpAddr;
use std::time::Duration;

use tauri::State;

use crate::dfsr::same_computer;
use crate::model::*;
use crate::permissions::split_unc;
use crate::powershell::{self, Script};
use crate::runs::now_iso;
use crate::AppState;

type R<T> = Result<T, String>;

/// Get-GPO -All plus one file read per GPO can be slow in a big domain.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Lower-case, `/` as `\`, no trailing `\`: for comparing Windows paths.
fn norm(p: &str) -> String {
    p.trim().replace('/', r"\").trim_end_matches('\\').to_ascii_lowercase()
}

/// `\\host\share\...` -> "host"; empty when not a UNC path.
fn unc_host(path: &str) -> String {
    let p = path.trim().replace('/', r"\");
    p.strip_prefix(r"\\").and_then(|r| r.split('\\').find(|s| !s.is_empty())).unwrap_or("").to_string()
}

/// Same computer by first DNS label (`dfsr::same_computer`), but IP addresses compare whole:
/// `10.0.0.5` and `10.0.0.6` share the first "label".
fn host_is(host: &str, server: &str) -> bool {
    let ip = |s: &str| s.trim().parse::<IpAddr>().is_ok();
    if ip(host) || ip(server) {
        return !host.trim().is_empty() && host.trim().eq_ignore_ascii_case(server.trim());
    }
    same_computer(host, server)
}

fn classify(path: &str, host: &str, old: &str, ns: &str) -> GpoMapClass {
    let p = norm(path);
    let n = norm(ns);
    if !host.contains('%') && host_is(host, old) {
        GpoMapClass::OldServer
    } else if !n.is_empty() && (p == n || p.starts_with(&format!(r"{n}\"))) {
        GpoMapClass::Namespace
    } else if path.contains('%') {
        GpoMapClass::Unresolved
    } else {
        GpoMapClass::Other
    }
}

/// Variables that always expand to a folder on the client (Windows and GPP names), lower-case.
/// A shortcut or redirection under one of them is local, not on a server.
const LOCAL_VARS: &[&str] = &[
    "allusersprofile", "appdata", "commonprogramfiles", "commonprogramfiles(x86)", "localappdata", "programdata",
    "programfiles", "programfiles(x86)", "programw6432", "public", "systemdrive", "systemroot", "temp", "tmp",
    "userprofile", "windir", "appdatadir", "commonappdatadir", "commondesktopdir", "commonfavoritesdir",
    "commonfilesdir", "commonprogramsdir", "commonstartmenudir", "commonstartupdir", "desktopdir", "favoritesdir",
    "localappdatadir", "mydocumentsdir", "mypicturesdir", "profiledir", "programfilesdir", "programsdir",
    "quicklaunchdir", "recentdocumentsdir", "sendtodir", "startmenudir", "startupdir", "systemdir", "templatesdir",
    "windowsdir",
];

/// `C:\...`, or starts with a variable from `LOCAL_VARS`.
fn is_local(path: &str) -> bool {
    let p = path.trim();
    let b = p.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return true;
    }
    p.strip_prefix('%').and_then(|r| r.split_once('%')).is_some_and(|(v, _)| LOCAL_VARS.contains(&v.to_ascii_lowercase().as_str()))
}

fn user_disabled(status: &str) -> bool {
    let s = status.trim();
    s.eq_ignore_ascii_case("UserSettingsDisabled") || s.eq_ignore_ascii_case("AllSettingsDisabled")
}

fn machine_disabled(status: &str) -> bool {
    let s = status.trim();
    s.eq_ignore_ascii_case("ComputerSettingsDisabled") || s.eq_ignore_ascii_case("AllSettingsDisabled")
}

fn drive(m: &GpoDriveMap) -> String {
    if m.letter.trim().is_empty() { "the first free letter".to_string() } else { format!("{}:", m.letter.trim().trim_end_matches(':')) }
}

// ---- Folder redirection files (MS-GPFR). Both are UTF-16LE INI files in
// <gpo>\User\Documents & Settings\. ----

/// Well-known user profile folders (MS-GPFR 1.9).
const KNOWN_FOLDERS: &[(&str, &str)] = &[
    ("{3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}", r"AppData\Roaming"),
    ("{56784854-C6CB-462B-8169-88E350ACB882}", "Contacts"),
    ("{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}", "Desktop"),
    ("{FDD39AD0-238F-46AF-ADB4-6C85480369C7}", "Documents"),
    ("{374DE290-123F-4565-9164-39C4925E467B}", "Downloads"),
    ("{1777F761-68AD-4D8A-87BD-30B759FA33DD}", "Favorites"),
    ("{BFB9D5E0-C6A9-404C-B2B2-AE6DB6AF4968}", "Links"),
    ("{4BD8D571-6D19-48D3-BE97-422220080E43}", "Music"),
    ("{33E28130-4E1E-4676-835A-98395C3BC3BB}", "Pictures"),
    ("{4C5C32FF-BB9D-43B0-B5B4-2D72E54EAAA4}", "Saved Games"),
    ("{7D1D3A04-DEBB-4115-95CF-2F29DA2920DA}", "Searches"),
    ("{625B53C3-AB48-4EC1-BA1F-A1EF4146FC19}", "Start Menu"),
    ("{18989B1D-99B5-455B-841C-AB7C74E4DDFC}", "Videos"),
];

/// Redirection flags (MS-GPFR 2.2.1.1, 2.2.2.2.1) that mean "no path of its own".
const FOLLOW_PARENT: u32 = 0x2;
const NOT_SPECIFIED: u32 = 0x4;
const REDIRECT_TO_LOCAL: u32 = 0x2000;

type Ini = Vec<(String, Vec<(String, String)>)>;

/// Sections in file order, with their `key=value` lines. Lines starting with `;` are comments.
fn parse_ini(text: &str) -> Ini {
    let mut out: Ini = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with(';') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            out.push((name.trim().to_string(), Vec::new()));
        } else if let (Some((k, v)), Some(sec)) = (l.split_once('='), out.last_mut()) {
            sec.1.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    out
}

fn ini_get<'a>(kv: &'a [(String, String)], key: &str) -> Option<&'a str> {
    kv.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
}

fn hex(v: &str) -> Option<u32> {
    let t = v.trim();
    u32::from_str_radix(t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t), 16).ok()
}

fn folder_name(id: &str) -> String {
    KNOWN_FOLDERS.iter().find(|(g, _)| g.eq_ignore_ascii_case(id.trim())).map(|(_, n)| n.to_string()).unwrap_or_else(|| id.trim().to_string())
}

/// "Redirect to the user's home directory". Not in MS-GPFR: GPMC writes the home folder as
/// `%HOMESHARE%%HOMEPATH%` (not verified against a live domain).
fn is_home_dir(path: &str) -> bool {
    path.trim().to_ascii_lowercase().starts_with("%homeshare%")
}

/// Redirections to a path of their own, from fdeploy1.ini (`[{KNOWNFOLDERID}_SID]` sections with
/// `Flags` and `FullPath`) or fdeploy.ini (`[FolderStatus]` flags plus `[Folder]` SID=path lines).
fn parse_redirects(file: &str, text: &str) -> Vec<GpoRedirect> {
    let ini = parse_ini(text);
    let row = |id: &str, sid: &str, path: &str, flags: u32| GpoRedirect {
        folder: folder_name(id),
        folder_id: id.trim().to_string(),
        sid: sid.trim().to_ascii_uppercase(),
        path: path.trim().to_string(),
        flags,
        ..Default::default()
    };
    let mut out = Vec::new();
    if file.trim().eq_ignore_ascii_case("fdeploy.ini") {
        let status = ini.iter().find(|(n, _)| n.eq_ignore_ascii_case("FolderStatus")).map(|s| s.1.as_slice()).unwrap_or(&[]);
        for (folder, v) in status {
            let flags = hex(v).unwrap_or(0);
            if flags & (FOLLOW_PARENT | NOT_SPECIFIED) != 0 {
                continue;
            }
            if let Some((_, kv)) = ini.iter().find(|(n, _)| n.eq_ignore_ascii_case(folder)) {
                out.extend(kv.iter().map(|(sid, path)| row(folder, sid, path, flags)));
            }
        }
    } else {
        for (name, kv) in &ini {
            let Some((id, sid)) = name.split_once('_').filter(|(id, _)| id.starts_with('{')) else { continue };
            let flags = ini_get(kv, "Flags").and_then(hex).unwrap_or(0);
            if flags & (FOLLOW_PARENT | NOT_SPECIFIED | REDIRECT_TO_LOCAL) != 0 {
                continue;
            }
            if let Some(path) = ini_get(kv, "FullPath") {
                out.push(row(id, sid, path, flags));
            }
        }
    }
    out.retain(|r| !r.path.is_empty() && !is_home_dir(&r.path));
    out
}

/// " for DOMAIN\group" unless the redirection applies to everyone.
fn for_group(r: &GpoRedirect) -> String {
    if r.sid == "S-1-1-0" { String::new() } else { format!(" for {}", r.group.as_deref().unwrap_or(&r.sid)) }
}

fn side_word(s: &GpoShortcut) -> &'static str {
    if s.side.eq_ignore_ascii_case("machine") { "computer" } else { "user" }
}

const UNRESOLVED: &str = "the variable is not resolved, check it by hand.";

/// Classifies maps, shortcuts and redirections, drops the ones that do not matter and gives both
/// verdicts. `old_server` and `namespace_path` must be set.
pub fn finish(mut r: GpoDriveReport) -> GpoDriveReport {
    r.reasons.clear();
    r.warnings.clear();
    r.path_reasons.clear();
    r.path_warnings.clear();
    r.paths_checked = true;
    if let Some(e) = &r.error {
        r.gpos.clear();
        r.reasons.push(e.message.clone());
        r.path_reasons.push(e.message.clone());
        r.no_old_drive_maps = false;
        r.no_old_gpo_paths = false;
        r.checked_at = now_iso();
        return r;
    }
    let (old, ns) = (r.old_server.clone(), r.namespace_path.clone());
    let path_class = |path: &str, host: &str| if is_local(path) { GpoMapClass::Other } else { classify(path, host, &old, &ns) };
    for g in &mut r.gpos {
        g.user_disabled = user_disabled(&g.status);
        g.machine_disabled = machine_disabled(&g.status);
        for m in &mut g.maps {
            m.host = unc_host(&m.path);
            m.class = classify(&m.path, &m.host, &old, &ns);
            m.blocks = m.class == GpoMapClass::OldServer && !m.disabled && !g.user_disabled;
        }
        g.maps.retain(|m| m.class != GpoMapClass::Other);

        for s in &mut g.shortcuts {
            let side_off = if s.side.eq_ignore_ascii_case("machine") { g.machine_disabled } else { g.user_disabled };
            // A missing targetType counts as a file system target.
            let fs = s.target_type.trim().is_empty() || s.target_type.trim().eq_ignore_ascii_case("FILESYSTEM");
            s.host = unc_host(&s.target_path);
            s.class = if fs { path_class(&s.target_path, &s.host) } else { GpoMapClass::Other };
            s.blocks = s.class == GpoMapClass::OldServer && !s.disabled && !side_off;
        }
        g.shortcuts.retain(|s| s.class != GpoMapClass::Other);

        let text = g.redirect_text.take();
        let names = std::mem::take(&mut g.sid_names);
        g.redirects = match (&g.redirect_file, text) {
            (Some(file), Some(text)) => parse_redirects(file, &text),
            _ => Vec::new(),
        };
        for d in &mut g.redirects {
            d.group = names.iter().find(|(k, _)| k.eq_ignore_ascii_case(&d.sid)).map(|(_, v)| v.clone()).or_else(|| (d.sid == "S-1-1-0").then(|| "Everyone".to_string()));
            d.host = unc_host(&d.path);
            d.class = path_class(&d.path, &d.host);
            d.blocks = d.class == GpoMapClass::OldServer && !g.user_disabled;
        }
        g.redirects.retain(|d| d.class != GpoMapClass::Other);
    }
    r.gpos.retain(|g| !g.maps.is_empty() || !g.shortcuts.is_empty() || !g.redirects.is_empty() || g.read_error.is_some() || !g.path_errors.is_empty());
    for g in &r.gpos {
        if let Some(e) = &g.read_error {
            r.reasons.push(e.clone());
        }
        for m in &g.maps {
            if m.blocks {
                r.reasons.push(format!("GPO \"{}\" maps {} to {}.", g.name, drive(m), m.path.trim()));
            } else if m.class == GpoMapClass::Unresolved && !m.disabled && !g.user_disabled {
                r.warnings.push(format!("GPO \"{}\" maps {} to {}: {UNRESOLVED}", g.name, drive(m), m.path.trim()));
            }
        }
        r.path_reasons.extend(g.path_errors.iter().cloned());
        for d in &g.redirects {
            let what = format!("GPO \"{}\" redirects {}{} to {}", g.name, d.folder, for_group(d), d.path);
            if d.blocks {
                r.path_reasons.push(format!("{what}."));
            } else if d.class == GpoMapClass::Unresolved && !g.user_disabled {
                r.path_warnings.push(format!("{what}: {UNRESOLVED}"));
            }
        }
        for s in &g.shortcuts {
            let side_off = if s.side.eq_ignore_ascii_case("machine") { g.machine_disabled } else { g.user_disabled };
            let what = format!("GPO \"{}\" has a {} shortcut \"{}\" to {}", g.name, side_word(s), s.name.trim(), s.target_path.trim());
            if s.blocks {
                r.path_reasons.push(format!("{what}."));
            } else if s.class == GpoMapClass::Unresolved && !s.disabled && !side_off {
                r.path_warnings.push(format!("{what}: {UNRESOLVED}"));
            }
        }
    }
    r.no_old_drive_maps = r.reasons.is_empty();
    r.no_old_gpo_paths = r.path_reasons.is_empty();
    r.checked_at = now_iso();
    r
}

/// Report for a failed run (PowerShell error or timeout), so the stored result reflects it.
fn failed(base: GpoDriveReport, msg: String) -> GpoDriveReport {
    finish(GpoDriveReport { error: Some(GpoError { code: GpoErrorCode::ScriptFailed, message: msg }), ..base })
}

/// Runs the GPO drive map check for a migration, stores the result on it and returns the migration.
#[tauri::command]
pub async fn migration_gpo_drive_check(s: State<'_, AppState>, migration_id: String) -> R<Migration> {
    let m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    let (old_server, _) = split_unc(&m.draft.source_share).ok_or(r"Source share must be a UNC path like \\oldfs\Projects")?;
    let ns = m.draft.namespace_path.as_deref().map(str::trim).unwrap_or("").to_string();
    let base = GpoDriveReport {
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
        old_server,
        namespace_path: ns,
        ..Default::default()
    };
    let report = tauri::async_runtime::spawn_blocking(move || {
        let params = serde_json::json!({ "oldServer": base.old_server, "namespacePath": base.namespace_path });
        match powershell::run::<GpoDriveReport>(Script::Gpo, &params, TIMEOUT) {
            // The script reports raw facts only; the migration's side comes from `base`.
            Ok(raw) => finish(GpoDriveReport { old_server: base.old_server.clone(), namespace_path: base.namespace_path.clone(), ..raw }),
            Err(e) => failed(base, e),
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    // Re-read so a save made while the check ran is not lost.
    let mut m = s.store.migration(&migration_id)?.ok_or("Migration not found")?;
    m.gpo_drive_report = Some(report);
    m.updated_at = now_iso();
    s.store.save_migration(&m)?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(letter: &str, path: &str) -> serde_json::Value {
        json!({ "uid": format!("{{{letter}}}"), "letter": letter, "action": "U", "path": path, "label": "", "disabled": false, "itemLevelTargeting": false })
    }

    /// Clean domain: maps through the namespace, one to another server, nothing on FS01.
    fn raw() -> serde_json::Value {
        json!({
            "computer": "FS02", "domain": "corp.local", "oldServer": "fs01", "namespacePath": "\\\\corp.local\\files\\Projects\\",
            "error": null, "gpoCount": 40, "driveGpoCount": 3,
            "gpos": [
                { "name": "Drive maps - Staff", "id": "1", "status": "AllSettingsEnabled",
                  "links": [{ "somPath": "corp.local/Staff", "somName": "Staff", "enabled": true, "enforced": false }],
                  "maps": [map("P", "\\\\corp.local\\files\\Projects"), map("S", "\\\\corp.local\\files\\Projects\\Sales"), map("X", "\\\\APP01\\Data")] },
                { "name": "Printers and apps", "id": "2", "status": "AllSettingsEnabled", "links": [], "maps": [map("Q", "\\\\app01\\Tools")] }
            ]
        })
    }

    fn run(v: serde_json::Value) -> GpoDriveReport {
        finish(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn namespace_only_is_clean() {
        let r = run(raw());
        assert!(r.no_old_drive_maps, "{:?}", r.reasons);
        assert!(r.warnings.is_empty());
        // The other-server maps and the GPO with only those are dropped.
        assert_eq!(r.gpos.len(), 1);
        assert_eq!(r.gpos[0].maps.iter().map(|m| m.class).collect::<Vec<_>>(), [GpoMapClass::Namespace, GpoMapClass::Namespace]);
        assert_eq!(r.gpos[0].maps[0].host, "corp.local");
    }

    #[test]
    fn old_server_map_blocks_by_short_or_fqdn_name() {
        let mut v = raw();
        v["gpos"][0]["maps"].as_array_mut().unwrap().push(map("H", "\\\\FS01.corp.local\\Home$\\%USERNAME%"));
        v["gpos"][1]["maps"].as_array_mut().unwrap().push(map("", "//fs01/Projects"));
        let r = run(v);
        assert!(!r.no_old_drive_maps);
        assert_eq!(
            r.reasons,
            [r#"GPO "Drive maps - Staff" maps H: to \\FS01.corp.local\Home$\%USERNAME%."#, r#"GPO "Printers and apps" maps the first free letter to //fs01/Projects."#]
        );
        assert!(r.gpos[0].maps[2].blocks && r.gpos[0].maps[2].class == GpoMapClass::OldServer);
        // A variable under the old server is still the old server, not a warning.
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn similar_host_names_do_not_match() {
        for path in ["\\\\fs010\\x", "\\\\fs01x.corp.local\\x", "\\\\xfs01\\x", "D:\\fs01\\x"] {
            let mut v = raw();
            v["gpos"][0]["maps"] = json!([map("Z", path)]);
            assert!(run(v).no_old_drive_maps, "{path}");
        }
    }

    #[test]
    fn ip_addresses_compare_whole() {
        assert!(host_is("10.0.0.5", "10.0.0.5"));
        assert!(!host_is("10.0.0.6", "10.0.0.5"));
        assert!(!host_is("10", "10.0.0.5"));
        assert!(host_is("FS01", "fs01.corp.local"));
        assert!(!host_is("", ""));
    }

    #[test]
    fn disabled_item_or_gpo_shows_but_does_not_block() {
        let mut v = raw();
        let mut off = map("H", "\\\\fs01\\Home");
        off["disabled"] = json!(true);
        v["gpos"][0]["maps"].as_array_mut().unwrap().push(off);
        v["gpos"][1]["maps"].as_array_mut().unwrap().push(map("K", "\\\\fs01\\Keys"));
        for status in ["UserSettingsDisabled", "AllSettingsDisabled"] {
            v["gpos"][1]["status"] = json!(status);
            let r = run(v.clone());
            assert!(r.no_old_drive_maps, "{status}: {:?}", r.reasons);
            assert_eq!(r.gpos.len(), 2);
            assert!(r.gpos[1].user_disabled);
            assert!(r.gpos.iter().flat_map(|g| &g.maps).filter(|m| m.class == GpoMapClass::OldServer).all(|m| !m.blocks));
        }
        // Computer settings disabled does not stop user drive maps.
        v["gpos"][1]["status"] = json!("ComputerSettingsDisabled");
        assert!(!run(v).no_old_drive_maps);
    }

    #[test]
    fn variable_path_is_a_warning_only() {
        let mut v = raw();
        v["gpos"][1]["maps"].as_array_mut().unwrap().push(map("H", "\\\\%HOMESERVER%\\Home\\%USERNAME%"));
        let r = run(v);
        assert!(r.no_old_drive_maps);
        assert_eq!(r.gpos[1].maps[0].class, GpoMapClass::Unresolved);
        assert_eq!(r.warnings, [r#"GPO "Printers and apps" maps H: to \\%HOMESERVER%\Home\%USERNAME%: the variable is not resolved, check it by hand."#]);
    }

    #[test]
    fn variable_under_namespace_is_namespace() {
        let mut v = raw();
        v["gpos"][0]["maps"] = json!([map("H", "\\\\corp.local\\files\\Projects\\%USERNAME%")]);
        let r = run(v);
        assert_eq!(r.gpos[0].maps[0].class, GpoMapClass::Namespace);
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn namespace_needs_a_folder_boundary_and_a_path() {
        assert_eq!(classify(r"\\corp.local\files\ProjectsOld", "corp.local", "fs01", r"\\corp.local\files\Projects"), GpoMapClass::Other);
        assert_eq!(classify(r"\\corp.local\files", "corp.local", "fs01", r"\\corp.local\files\Projects"), GpoMapClass::Other);
        assert_eq!(classify(r"\\corp.local\files\Projects", "corp.local", "fs01", ""), GpoMapClass::Other);
    }

    #[test]
    fn unreadable_drives_xml_blocks() {
        let mut v = raw();
        v["gpos"].as_array_mut().unwrap().push(json!({ "name": "Locked", "id": "3", "status": "AllSettingsEnabled", "readError": "Could not read the drive maps of Locked: Access is denied." }));
        let r = run(v);
        assert!(!r.no_old_drive_maps);
        assert_eq!(r.reasons, ["Could not read the drive maps of Locked: Access is denied."]);
        assert!(r.gpos.iter().any(|g| g.name == "Locked"));
    }

    #[test]
    fn fatal_errors_fail_the_step() {
        for (code, want) in [("moduleMissing", GpoErrorCode::ModuleMissing), ("sysvolUnreachable", GpoErrorCode::SysvolUnreachable), ("queryFailed", GpoErrorCode::QueryFailed), ("scriptFailed", GpoErrorCode::ScriptFailed)] {
            let r = run(json!({ "computer": "FS02", "oldServer": "fs01", "namespacePath": "", "error": { "code": code, "message": "boom" } }));
            assert_eq!(r.error.as_ref().unwrap().code, want);
            assert!(!r.no_old_drive_maps);
            assert_eq!(r.reasons, ["boom"]);
        }
        let base = GpoDriveReport { computer: "FS02".into(), old_server: "fs01".into(), ..Default::default() };
        let f = failed(base, "PowerShell gpo timed out after 120 s".into());
        assert_eq!(f.error.unwrap().code, GpoErrorCode::ScriptFailed);
        assert!(!f.no_old_drive_maps);
    }

    #[test]
    fn stored_report_roundtrips() {
        let r = run(raw());
        let back: GpoDriveReport = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn checklist_override_loads_and_old_rows_still_load() {
        let c: MigrationChecklist = serde_json::from_value(json!({ "noOldDriveMapsOverride": false })).unwrap();
        assert_eq!(c.no_old_drive_maps_override, Some(false));
        let c: MigrationChecklist = serde_json::from_value(json!({ "dfsrHealthyOverride": true, "oldTargetRemoved": true })).unwrap();
        assert_eq!(c.no_old_drive_maps_override, None);
        assert_eq!(c.old_target_removed_override, Some(true));
        // A migration stored before slice 5 has no gpoDriveReport.
        let m: Migration = serde_json::from_value(json!({ "id": "mig_1", "name": "x", "sourceShare": "\\\\fs01\\x", "targetPath": "D:\\x", "createdAt": "a", "updatedAt": "a" })).unwrap();
        assert!(m.gpo_drive_report.is_none());
    }

    // ---- Slice 6: shortcuts and folder redirection ----

    const FDEPLOY1: &str = "\u{feff}[version]\r\nversion=100\r\n\r\n[Folder_Redirection]\r\n\
{FDD39AD0-238F-46AF-ADB4-6C85480369C7}=S-1-1-0;\r\n\
{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}=S-1-5-21-1-2-3-1105;\r\n\
\r\n[{FDD39AD0-238F-46AF-ADB4-6C85480369C7}_S-1-1-0]\r\nFlags=1211\r\nFullPath=\\\\FS01\\Users$\\%USERNAME%\\Documents\r\n\
[{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}_s-1-5-21-1-2-3-1105]\r\nFlags=1211\r\nFullPath=\\\\corp.local\\files\\Projects\\Desktops\\%USERNAME%\r\n\
[{33E28130-4E1E-4676-835A-98395C3BC3BB}_S-1-1-0]\r\nFlags=2\r\nParentFolder={FDD39AD0-238F-46AF-ADB4-6C85480369C7}\r\nRelativePath=Pictures\r\n\
[{1777F761-68AD-4D8A-87BD-30B759FA33DD}_S-1-1-0]\r\nFlags=2001\r\n\
[{3EB685DB-65F9-4CF6-A03A-E3EF65729F3D}_S-1-1-0]\r\nFlags=1211\r\nFullPath=%HOMESHARE%%HOMEPATH%\\AppData\r\n\
[{4BD8D571-6D19-48D3-BE97-422220080E43}_S-1-1-0]\r\nFlags=1211\r\nFullPath=\\\\app01\\Music\r\n\
[{374DE290-123F-4565-9164-39C4925E467B}_S-1-1-0]\r\nFlags=1211\r\nFullPath=\\\\%HOMESERVER%\\Downloads\\%USERNAME%\r\n";

    const FDEPLOY0: &str = "[FolderStatus]\nMy Documents=11\nMy Pictures=2\nDesktop=11\nStart Menu=4\n\
[My Documents]\nS-1-1-0=\\\\fs01\\Users$\\%USERNAME%\\My Documents\ns-1-5-21-1-2-3-1105=\\\\corp.local\\files\\Projects\\Docs\n\
[My Pictures]\nS-1-1-0=\\\\fs01\\Pics\n[Desktop]\nS-1-1-0=%USERPROFILE%\\Desktop\n[Start Menu]\nS-1-1-0=\\\\fs01\\Start\n";

    fn shortcut(name: &str, side: &str, ty: &str, target: &str) -> serde_json::Value {
        json!({ "uid": format!("{{{name}}}"), "name": name, "side": side, "action": "U", "targetType": ty, "targetPath": target,
                "shortcutPath": format!("%DesktopDir%\\{name}"), "disabled": false, "itemLevelTargeting": false })
    }

    fn redirect_gpo(file: &str, text: &str) -> serde_json::Value {
        json!({ "name": "Folder redirection", "id": "9", "status": "AllSettingsEnabled", "links": [], "redirectFile": file, "redirectText": text,
                "sidNames": { "S-1-5-21-1-2-3-1105": "CORP\\Sales" } })
    }

    fn with_gpo(g: serde_json::Value) -> serde_json::Value {
        let mut v = raw();
        v["gpos"].as_array_mut().unwrap().push(g);
        v
    }

    #[test]
    fn fdeploy1_lists_only_redirects_to_a_path() {
        let d = parse_redirects("fdeploy1.ini", FDEPLOY1);
        // Pictures (follow parent), Favorites (local profile) and AppData (home directory) have no path.
        assert_eq!(d.iter().map(|d| d.folder.as_str()).collect::<Vec<_>>(), ["Documents", "Desktop", "Music", "Downloads"]);
        assert_eq!(d[0].path, r"\\FS01\Users$\%USERNAME%\Documents");
        assert_eq!((d[0].sid.as_str(), d[0].flags), ("S-1-1-0", 0x1211));
        assert_eq!(d[1].sid, "S-1-5-21-1-2-3-1105");
        assert_eq!(d[1].folder_id, "{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}");
    }

    #[test]
    fn fdeploy0_follows_folder_status() {
        let d = parse_redirects("fdeploy.ini", FDEPLOY0);
        // My Pictures follows its parent and Start Menu is not configured: their sections are ignored.
        assert_eq!(
            d.iter().map(|d| (d.folder.as_str(), d.sid.as_str())).collect::<Vec<_>>(),
            [("My Documents", "S-1-1-0"), ("My Documents", "S-1-5-21-1-2-3-1105"), ("Desktop", "S-1-1-0")]
        );
    }

    #[test]
    fn redirect_to_old_server_blocks_the_path_step_only() {
        let r = run(with_gpo(redirect_gpo("fdeploy1.ini", FDEPLOY1)));
        assert!(r.paths_checked);
        assert!(r.no_old_drive_maps);
        assert!(!r.no_old_gpo_paths);
        assert_eq!(r.path_reasons, [r#"GPO "Folder redirection" redirects Documents to \\FS01\Users$\%USERNAME%\Documents."#]);
        assert_eq!(r.path_warnings, [r#"GPO "Folder redirection" redirects Downloads to \\%HOMESERVER%\Downloads\%USERNAME%: the variable is not resolved, check it by hand."#]);
        let g = r.gpos.iter().find(|g| g.id == "9").unwrap();
        // Music on another server is dropped; the namespace one stays, with its group name.
        assert_eq!(g.redirects.iter().map(|d| d.class).collect::<Vec<_>>(), [GpoMapClass::OldServer, GpoMapClass::Namespace, GpoMapClass::Unresolved]);
        assert_eq!(g.redirects[0].group.as_deref(), Some("Everyone"));
        assert_eq!(g.redirects[1].group.as_deref(), Some(r"CORP\Sales"));
        assert!(g.redirect_text.is_none() && g.sid_names.is_empty());
    }

    #[test]
    fn redirect_for_a_group_names_it() {
        let text = "[{FDD39AD0-238F-46AF-ADB4-6C85480369C7}_S-1-5-21-1-2-3-1105]\nFlags=1211\nFullPath=\\\\fs01\\Sales\\%USERNAME%\n\
[{B4BFCC3A-DB2C-424C-B029-7FE99A87C641}_S-1-5-21-1-2-3-9999]\nFlags=1211\nFullPath=\\\\fs01\\Desk\n";
        let r = run(with_gpo(redirect_gpo("fdeploy1.ini", text)));
        assert_eq!(
            r.path_reasons,
            [r#"GPO "Folder redirection" redirects Documents for CORP\Sales to \\fs01\Sales\%USERNAME%."#, r#"GPO "Folder redirection" redirects Desktop for S-1-5-21-1-2-3-9999 to \\fs01\Desk."#]
        );
    }

    #[test]
    fn redirect_in_user_disabled_gpo_does_not_block() {
        let mut g = redirect_gpo("fdeploy.ini", FDEPLOY0);
        g["status"] = json!("UserSettingsDisabled");
        let r = run(with_gpo(g));
        assert!(r.no_old_gpo_paths, "{:?}", r.path_reasons);
        assert!(r.gpos.iter().find(|g| g.id == "9").unwrap().redirects.iter().any(|d| d.class == GpoMapClass::OldServer && !d.blocks));
        // Computer settings disabled does not stop folder redirection.
        let mut g = redirect_gpo("fdeploy.ini", FDEPLOY0);
        g["status"] = json!("ComputerSettingsDisabled");
        assert!(!run(with_gpo(g)).no_old_gpo_paths);
    }

    #[test]
    fn shortcuts_count_only_file_system_targets() {
        let mut v = raw();
        v["gpos"][1]["shortcuts"] = json!([
            shortcut("App", "user", "FILESYSTEM", "\\\\fs01\\Apps\\app.exe"),
            shortcut("Intranet", "user", "URL", "http://fs01/intranet"),
            shortcut("Share", "user", "SHELL", "\\\\fs01\\Projects"),
            shortcut("Old", "user", "", "\\\\FS01.corp.local\\Old"),
            shortcut("Local", "user", "FILESYSTEM", "%ProgramFiles%\\App\\app.exe"),
            shortcut("C drive", "user", "FILESYSTEM", "C:\\Tools\\x.exe"),
            shortcut("Elsewhere", "user", "FILESYSTEM", "\\\\app01\\Tools\\x.exe"),
            shortcut("Logon", "user", "FILESYSTEM", "%LOGONSERVER%\\NETLOGON\\x.cmd"),
            shortcut("Projects", "machine", "FILESYSTEM", "\\\\corp.local\\files\\Projects")
        ]);
        let r = run(v);
        assert!(r.no_old_drive_maps);
        assert!(!r.no_old_gpo_paths);
        let s = &r.gpos[1].shortcuts;
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["App", "Old", "Logon", "Projects"]);
        assert_eq!(
            r.path_reasons,
            [r#"GPO "Printers and apps" has a user shortcut "App" to \\fs01\Apps\app.exe."#, r#"GPO "Printers and apps" has a user shortcut "Old" to \\FS01.corp.local\Old."#]
        );
        assert_eq!(r.path_warnings, [r#"GPO "Printers and apps" has a user shortcut "Logon" to %LOGONSERVER%\NETLOGON\x.cmd: the variable is not resolved, check it by hand."#]);
    }

    #[test]
    fn machine_shortcut_follows_computer_settings() {
        let mut v = raw();
        v["gpos"][1]["shortcuts"] = json!([shortcut("Tools", "machine", "FILESYSTEM", "\\\\fs01\\Tools")]);
        let r = run(v.clone());
        assert_eq!(r.path_reasons, [r#"GPO "Printers and apps" has a computer shortcut "Tools" to \\fs01\Tools."#]);
        v["gpos"][1]["status"] = json!("ComputerSettingsDisabled");
        let r = run(v.clone());
        assert!(r.no_old_gpo_paths && r.gpos[1].machine_disabled && !r.gpos[1].shortcuts[0].blocks);
        // User settings disabled does not stop computer shortcuts.
        v["gpos"][1]["status"] = json!("UserSettingsDisabled");
        assert!(!run(v).no_old_gpo_paths);
    }

    #[test]
    fn disabled_shortcut_shows_but_does_not_block() {
        let mut v = raw();
        let mut s = shortcut("App", "user", "FILESYSTEM", "\\\\fs01\\Apps\\app.exe");
        s["disabled"] = json!(true);
        let mut w = shortcut("Home", "user", "FILESYSTEM", "\\\\%HOMESERVER%\\x");
        w["disabled"] = json!(true);
        v["gpos"][1]["shortcuts"] = json!([s, w]);
        let r = run(v);
        assert!(r.no_old_gpo_paths && r.path_warnings.is_empty());
        assert_eq!(r.gpos[1].shortcuts.len(), 2);
    }

    #[test]
    fn read_errors_block_their_own_step() {
        let r = run(with_gpo(json!({ "name": "Locked", "id": "3", "status": "AllSettingsEnabled",
            "pathErrors": ["Could not read the user shortcuts of Locked: Access is denied."] })));
        assert!(r.no_old_drive_maps);
        assert!(!r.no_old_gpo_paths);
        assert_eq!(r.path_reasons, ["Could not read the user shortcuts of Locked: Access is denied."]);
        // A Drives.xml read error blocks only the drive map step.
        let r = run(with_gpo(json!({ "name": "Locked", "id": "3", "status": "AllSettingsEnabled", "readError": "x" })));
        assert!(!r.no_old_drive_maps && r.no_old_gpo_paths);
    }

    #[test]
    fn fatal_error_fails_both_steps() {
        let r = run(json!({ "computer": "FS02", "oldServer": "fs01", "error": { "code": "moduleMissing", "message": "boom" } }));
        assert!(!r.no_old_drive_maps && !r.no_old_gpo_paths && r.paths_checked);
        assert_eq!(r.path_reasons, ["boom"]);
    }

    #[test]
    fn local_paths() {
        for p in [r"C:\x", r"%ProgramFiles%\x", r"%programfiles(x86)%\x", r"%DesktopDir%\x", r"%USERPROFILE%\Desktop"] {
            assert!(is_local(p), "{p}");
        }
        for p in [r"\\fs01\x", r"%LOGONSERVER%\x", r"%HOMESHARE%\x", "%", ""] {
            assert!(!is_local(p), "{p}");
        }
    }

    #[test]
    fn slice5_report_still_loads_and_paths_roundtrip() {
        // Stored by slice 5: no path fields. Loads as "paths not checked".
        let old: GpoDriveReport = serde_json::from_value(json!({ "computer": "FS02", "oldServer": "fs01", "namespacePath": "", "noOldDriveMaps": true,
            "gpos": [{ "name": "a", "id": "1", "status": "AllSettingsEnabled", "maps": [] }], "checkedAt": "t" })).unwrap();
        assert!(old.no_old_drive_maps && !old.paths_checked && !old.no_old_gpo_paths);
        assert!(old.gpos[0].shortcuts.is_empty() && old.gpos[0].redirects.is_empty());
        let mut v = with_gpo(redirect_gpo("fdeploy1.ini", FDEPLOY1));
        v["gpos"][1]["shortcuts"] = json!([shortcut("App", "machine", "FILESYSTEM", "\\\\fs01\\Apps\\app.exe")]);
        let r = run(v);
        let s = serde_json::to_string(&r).unwrap();
        assert!(!s.contains("redirectText") && !s.contains("sidNames"));
        let back: GpoDriveReport = serde_json::from_str(&s).unwrap();
        assert_eq!(back, r);
        let c: MigrationChecklist = serde_json::from_value(json!({ "noOldDriveMapsOverride": true, "noOldGpoPathsOverride": false })).unwrap();
        assert_eq!((c.no_old_drive_maps_override, c.no_old_gpo_paths_override), (Some(true), Some(false)));
    }

    #[test]
    fn unc_host_parses() {
        assert_eq!(unc_host(r"\\FS01\Projects"), "FS01");
        assert_eq!(unc_host("//fs01.corp.local/x"), "fs01.corp.local");
        assert_eq!(unc_host(r"D:\x"), "");
    }

    /// Runs the real script on this machine. Expect a clean fatal error where GPMC or a domain is absent.
    #[cfg(windows)]
    #[test]
    #[ignore = "runs PowerShell; cargo test --lib -- --ignored gpo_script_runs_here"]
    fn gpo_script_runs_here() {
        let v = powershell::run_json(Script::Gpo, &json!({ "oldServer": "fs01.corp.invalid", "namespacePath": r"\\corp.invalid\files\Nope" }), TIMEOUT).unwrap();
        println!("{v}");
        let r = finish(GpoDriveReport { old_server: "fs01.corp.invalid".into(), ..serde_json::from_value(v).unwrap() });
        println!("{r:?}");
        assert!(r.error.is_some() || r.gpo_count > 0);
    }

    #[test]
    fn script_is_read_only() {
        let s = include_str!("ps/gpo.ps1").to_ascii_lowercase();
        for verb in [
            "Set-GP", "New-GPO", "New-GPLink", "Remove-GP", "Copy-GPO", "Rename-GPO", "Import-GPO", "Restore-GPO", "Backup-GPO", "Invoke-GPUpdate",
            "Set-Content", "Out-File", "New-Item", "Add-Content", "Invoke-CimMethod",
            "Set-Item", "Remove-Item", "Move-Item", "Copy-Item", "Rename-Item", "Clear-Content", "Set-Acl", "WriteAll", "]::Write", "]::Delete",
            "]::Move", "]::Copy", "OpenWrite", "Create(", "AppendAll",
        ] {
            assert!(!s.contains(&verb.to_ascii_lowercase()), "gpo.ps1 must not contain {verb}");
        }
        assert!(!s.contains("get-gporeport -all"), "Get-GPOReport must run per GPO");
    }
}
