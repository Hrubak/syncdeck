//! Local PowerShell runner for fixed, built-in scripts (migration tools).
//!
//! - Only scripts compiled into the app (`Script`) can run; there is no way to pass script text.
//! - Values reach a script as JSON in the `SYNCDECK_PS_PARAMS` environment variable, read with
//!   `ConvertFrom-Json`. Nothing is ever concatenated into script text, so values cannot inject.
//! - `powershell.exe -NoProfile -NonInteractive -EncodedCommand`, no console window.
//! - The script prints one JSON document (`ConvertTo-Json -Depth 5 -Compress`); it is parsed here.
//! - Logs carry the script name, exit code and duration only: never parameters or output.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Environment variable that carries a script's parameters as JSON.
pub const PARAMS_ENV: &str = "SYNCDECK_PS_PARAMS";
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Fixed lines run before every script: no prompts, no progress noise, UTF-8 out, stop on error.
const PREAMBLE: &str = "$ErrorActionPreference = 'Stop'\n\
$ProgressPreference = 'SilentlyContinue'\n\
$WarningPreference = 'SilentlyContinue'\n\
$InformationPreference = 'SilentlyContinue'\n\
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n\
$SyncdeckParams = $null\n\
if ($env:SYNCDECK_PS_PARAMS) { $SyncdeckParams = $env:SYNCDECK_PS_PARAMS | ConvertFrom-Json }\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// RSAT modules for DFSR, DFSN and GroupPolicy.
    Prereqs,
    /// Share + NTFS permission report of a migration's source share (read-only).
    Permissions,
    /// DFS Replication health and backlog of a migration's target folder (read-only).
    Dfsr,
    /// DFS namespace folder targets of a migration's namespace folder (read-only).
    Dfsn,
    /// Group Policy Preferences drive maps that may point at the old server (read-only).
    Gpo,
    /// Old share settings + shares on this server, for the share preview (read-only).
    SharePlan,
    /// Creates or removes one share on this server. Only after a confirm in the UI (share.rs).
    ShareApply,
    /// Adds, removes or sets the state of DFS namespace folder targets. Only after a confirm in
    /// the UI (dfsn/switch.rs).
    DfsnApply,
    /// Removes the old server's Offline namespace folder targets, or re-adds them (undo). Only
    /// after a confirm in the UI (dfsn/switch.rs, slice 9).
    DfsnRemove,
    /// Test only: returns `$SyncdeckParams` unchanged.
    #[cfg(test)]
    Echo,
    /// Test only: sleeps longer than any test timeout.
    #[cfg(test)]
    Sleep,
}

impl Script {
    pub fn name(self) -> &'static str {
        match self {
            Script::Prereqs => "prereqs",
            Script::Permissions => "permissions",
            Script::Dfsr => "dfsr",
            Script::Dfsn => "dfsn",
            Script::Gpo => "gpo",
            Script::SharePlan => "share_plan",
            Script::ShareApply => "share_apply",
            Script::DfsnApply => "dfsn_apply",
            Script::DfsnRemove => "dfsn_remove",
            #[cfg(test)]
            Script::Echo => "echo",
            #[cfg(test)]
            Script::Sleep => "sleep",
        }
    }

    fn body(self) -> &'static str {
        match self {
            Script::Prereqs => include_str!("ps/prereqs.ps1"),
            Script::Permissions => include_str!("ps/permissions.ps1"),
            Script::Dfsr => include_str!("ps/dfsr.ps1"),
            Script::Dfsn => include_str!("ps/dfsn.ps1"),
            Script::Gpo => include_str!("ps/gpo.ps1"),
            Script::SharePlan => include_str!("ps/share_plan.ps1"),
            Script::ShareApply => include_str!("ps/share_apply.ps1"),
            Script::DfsnApply => include_str!("ps/dfsn_apply.ps1"),
            Script::DfsnRemove => include_str!("ps/dfsn_remove.ps1"),
            #[cfg(test)]
            Script::Echo => "$SyncdeckParams | ConvertTo-Json -Depth 5 -Compress",
            #[cfg(test)]
            Script::Sleep => "Start-Sleep -Seconds 30; '{}'",
        }
    }
}

/// `-EncodedCommand` value: base64 of the UTF-16LE script text.
fn encode(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn full_text(script: Script) -> String {
    format!("{PREAMBLE}{}", script.body())
}

/// Runs `script` with `params` and parses its JSON output into `T`.
pub fn run<T: DeserializeOwned>(script: Script, params: &Value, timeout: Duration) -> Result<T, String> {
    let v = run_json(script, params, timeout)?;
    serde_json::from_value(v).map_err(|e| format!("PowerShell {}: unexpected output: {e}", script.name()))
}

pub fn run_json(script: Script, params: &Value, timeout: Duration) -> Result<Value, String> {
    let started = Instant::now();
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand"])
        .arg(encode(&full_text(script)))
        .env(PARAMS_ENV, params.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("Could not start PowerShell: {e}"))?;
    // Drain both pipes on their own threads so a chatty script cannot block on a full pipe.
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let out_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    let err_t = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = err.read_to_end(&mut b);
        b
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                log::warn!("powershell {}: timed out after {:?}", script.name(), timeout);
                return Err(format!("PowerShell {} timed out after {} s", script.name(), timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("PowerShell {}: {e}", script.name())),
        }
    };
    let stdout = String::from_utf8_lossy(&out_t.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_t.join().unwrap_or_default()).into_owned();
    log::info!("powershell {}: exit {:?} in {} ms", script.name(), status.code(), started.elapsed().as_millis());
    if !status.success() {
        let msg = first_error_line(&stderr).unwrap_or_else(|| format!("exit code {:?}", status.code()));
        return Err(format!("PowerShell {} failed: {msg}", script.name()));
    }
    parse_output(&stdout).ok_or_else(|| format!("PowerShell {} returned no JSON", script.name()))
}

/// Whole stdout as JSON, else its last non-empty line (stray output before the result).
fn parse_output(stdout: &str) -> Option<Value> {
    let t = stdout.trim().trim_start_matches('\u{feff}');
    serde_json::from_str(t).ok().or_else(|| t.lines().rev().find(|l| !l.trim().is_empty()).and_then(|l| serde_json::from_str(l.trim()).ok()))
}

fn first_error_line(stderr: &str) -> Option<String> {
    let l = stderr.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(l.chars().take(300).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_utf16le_base64() {
        // "a" -> 61 00 -> "YQA="
        assert_eq!(encode("a"), "YQA=");
    }

    #[test]
    fn scripts_fit_the_command_line() {
        // Windows command lines are limited to 32767 characters.
        for s in [Script::Prereqs, Script::Permissions, Script::Dfsr, Script::Dfsn, Script::Gpo, Script::SharePlan, Script::ShareApply, Script::DfsnApply, Script::DfsnRemove] {
            assert!(encode(&full_text(s)).len() < 30_000, "{} is too long", s.name());
        }
    }

    #[test]
    fn prereqs_script_reports_json_and_never_installs() {
        let s = Script::Prereqs.body();
        assert!(s.contains("ConvertTo-Json -Depth 5"));
        for verb in ["Install-WindowsFeature ", "Add-WindowsCapability "] {
            // Only ever appears inside a string that is returned, never as a command.
            assert!(s.lines().filter(|l| l.contains(verb)).all(|l| l.contains('\'') || l.contains('"')), "{verb} must only be text");
        }
    }

    #[test]
    fn parses_last_json_line() {
        assert_eq!(parse_output("noise\n{\"a\":1}\n"), Some(json!({"a": 1})));
        assert_eq!(parse_output("{\"a\":1}"), Some(json!({"a": 1})));
        assert_eq!(parse_output("nothing"), None);
    }

    #[cfg(windows)]
    #[test]
    fn params_pass_through_verbatim() {
        // Values that would break or inject if they were spliced into script text.
        let p = json!({ "path": r"\\srv\share$\it's; Remove-Item C:\ -WhatIf", "sub": "$(Get-Date) `\"" });
        let back = run_json(Script::Echo, &p, Duration::from_secs(30)).unwrap();
        assert_eq!(back, p);
    }

    #[cfg(windows)]
    #[test]
    fn times_out() {
        let t = Instant::now();
        let r = run_json(Script::Sleep, &json!({}), Duration::from_secs(2));
        assert!(r.unwrap_err().contains("timed out"));
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}
