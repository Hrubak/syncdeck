//! Group Policy Preferences drive maps that still point at a migration's old server (read-only).
//!
//! `ps/gpo.ps1` lists the domain's GPOs, reads each one's `User\Preferences\Drives\Drives.xml`
//! from SYSVOL and returns the raw maps of GPOs with a candidate map (plus links from
//! Get-GPOReport for those GPOs only). `finish` here classifies each map, unit-tested:
//! - host is the old server (first DNS label; IP addresses compared whole) -> old server, blocks;
//! - under the migration's namespace folder -> namespace, fine;
//! - contains a `%VARIABLE%` -> unresolved, warning only;
//! - anything else -> dropped.
//! A disabled item, or a GPO with user settings disabled, is shown but does not block. Item-level
//! targeting is shown, not evaluated. The last result is stored on the migration and drives the
//! "No drive maps to old server" checklist step. Nothing here changes a GPO.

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

fn user_disabled(status: &str) -> bool {
    let s = status.trim();
    s.eq_ignore_ascii_case("UserSettingsDisabled") || s.eq_ignore_ascii_case("AllSettingsDisabled")
}

fn drive(m: &GpoDriveMap) -> String {
    if m.letter.trim().is_empty() { "the first free letter".to_string() } else { format!("{}:", m.letter.trim().trim_end_matches(':')) }
}

/// Classifies the maps, drops the ones that do not matter and gives the verdict.
/// `old_server` and `namespace_path` must be set.
pub fn finish(mut r: GpoDriveReport) -> GpoDriveReport {
    r.reasons.clear();
    r.warnings.clear();
    if let Some(e) = &r.error {
        r.gpos.clear();
        r.reasons.push(e.message.clone());
        r.no_old_drive_maps = false;
        r.checked_at = now_iso();
        return r;
    }
    let (old, ns) = (r.old_server.clone(), r.namespace_path.clone());
    for g in &mut r.gpos {
        g.user_disabled = user_disabled(&g.status);
        for m in &mut g.maps {
            m.host = unc_host(&m.path);
            m.class = classify(&m.path, &m.host, &old, &ns);
            m.blocks = m.class == GpoMapClass::OldServer && !m.disabled && !g.user_disabled;
        }
        g.maps.retain(|m| m.class != GpoMapClass::Other);
    }
    r.gpos.retain(|g| !g.maps.is_empty() || g.read_error.is_some());
    for g in &r.gpos {
        if let Some(e) = &g.read_error {
            r.reasons.push(e.clone());
        }
        for m in &g.maps {
            if m.blocks {
                r.reasons.push(format!("GPO \"{}\" maps {} to {}.", g.name, drive(m), m.path.trim()));
            } else if m.class == GpoMapClass::Unresolved && !m.disabled && !g.user_disabled {
                r.warnings.push(format!("GPO \"{}\" maps {} to {}: the variable is not resolved, check it by hand.", g.name, drive(m), m.path.trim()));
            }
        }
    }
    r.no_old_drive_maps = r.reasons.is_empty();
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
        ] {
            assert!(!s.contains(&verb.to_ascii_lowercase()), "gpo.ps1 must not contain {verb}");
        }
        assert!(!s.contains("get-gporeport -all"), "Get-GPOReport must run per GPO");
    }
}
