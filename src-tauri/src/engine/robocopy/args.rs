//! JobDraft -> robocopy argument vector.

use crate::model::{JobDraft, LogLevel, RunKind, SyncMode};

pub const SYSTEM_FOLDERS: &[&str] = &["$RECYCLE.BIN", "System Volume Information", "RECYCLER", "$WINDOWS.~BT", "Config.Msi"];

/// Normalize a root for robocopy: strip trailing separators (except a drive root),
/// because `"D:\"` would be parsed by the C runtime as an escaped quote.
pub fn clean_root(p: &str) -> String {
    let mut s = p.trim().replace('/', "\\");
    while s.ends_with('\\') && !(s.len() == 3 && s.as_bytes()[1] == b':') {
        s.pop();
    }
    if s.len() == 3 && s.ends_with('\\') {
        s.push('.'); // "D:\." is accepted and avoids the trailing-backslash quote issue
    }
    s
}

/// Arguments (without the program name). `unilog`: path for the UTF-16 log, if any.
pub fn build_args(job: &JobDraft, kind: RunKind, unilog: Option<&str>) -> Vec<String> {
    let f = &job.filters;
    let o = &job.options;
    let mut a: Vec<String> = vec![clean_root(&job.source), clean_root(&job.destination)];
    a.extend(f.include_masks.iter().filter(|m| !m.trim().is_empty()).cloned());
    a.push(if job.mode == SyncMode::Mirror { "/MIR".into() } else { "/E".into() });
    if kind == RunKind::Preview {
        a.push("/L".into());
    }
    a.push(if o.copy_security { "/COPY:DATSO" } else if o.copy_attributes { "/COPY:DAT" } else { "/COPY:D" }.into());
    a.push(if o.copy_attributes { "/DCOPY:DAT" } else { "/DCOPY:T" }.into());
    if o.backup_mode {
        a.push("/ZB".into());
    }
    // /MT interleaves output lines from several threads, which makes per-file listings
    // ambiguous. Previews are about exactness, so listing runs are single-threaded;
    // only the real copy uses /MT.
    if o.threads > 1 && kind == RunKind::Execute {
        a.push(format!("/MT:{}", o.threads.min(128)));
    }
    a.push(format!("/R:{}", o.retries));
    a.push(format!("/W:{}", o.wait_seconds));
    let xa = format!("{}{}", if f.exclude_hidden { "H" } else { "" }, if f.exclude_system { "S" } else { "" });
    if !xa.is_empty() {
        a.push(format!("/XA:{xa}"));
    }
    let xf: Vec<&String> = f.exclude_files.iter().filter(|m| !m.trim().is_empty()).collect();
    if !xf.is_empty() {
        a.push("/XF".into());
        a.extend(xf.into_iter().cloned());
    }
    let mut xd: Vec<String> = f.exclude_dirs.iter().filter(|m| !m.trim().is_empty()).map(|d| clean_root(d)).collect();
    if f.exclude_system_folders {
        xd.extend(SYSTEM_FOLDERS.iter().map(|s| s.to_string()));
    }
    if !xd.is_empty() {
        a.push("/XD".into());
        a.extend(xd);
    }
    // Machine-readable output: exact byte sizes, full paths, no job header.
    a.extend(["/BYTES", "/FP", "/NJH"].map(String::from));
    if o.log_level == LogLevel::Verbose {
        a.push("/V".into());
    }
    if let Some(p) = unilog {
        a.push(format!("/UNILOG:{p}"));
    }
    a
}

pub fn quote(s: &str) -> String {
    if s.is_empty() || s.contains([' ', '\t', '&', '(', ')', '^']) {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

pub fn display(job: &JobDraft, kind: RunKind) -> String {
    let args = build_args(job, kind, None);
    format!("robocopy {}", args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" "))
}

/// Decoded robocopy exit code (bit field, >= 8 means at least one failure, 16 = fatal).
pub fn exit_flags(code: i32) -> Vec<String> {
    if code < 0 {
        return vec!["killed".into()];
    }
    let mut v = Vec::new();
    for (bit, name) in [(1, "files-copied"), (2, "extras"), (4, "mismatches"), (8, "failures"), (16, "fatal")] {
        if code & bit != 0 {
            v.push(name.to_string());
        }
    }
    v
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::*;

    pub fn job() -> JobDraft {
        JobDraft {
            id: None,
            name: "t".into(),
            source: r"\\fs01\Projects\".into(),
            destination: r"E:\".into(),
            mode: SyncMode::Mirror,
            filters: Filters {
                include_masks: vec![],
                exclude_files: vec!["*.dwl2".into(), "*.tmp".into()],
                exclude_dirs: vec![".git".into()],
                exclude_hidden: true,
                exclude_system: false,
                exclude_system_folders: true,
            },
            options: Options { copy_attributes: true, copy_security: false, backup_mode: true, retries: 2, wait_seconds: 5, threads: 16, log_level: LogLevel::Files, verify_after_copy: false, sp_backup_read: false },
            schedule: Schedule { kind: ScheduleKind::None, interval_minutes: 60, daily_time: "22:00".into(), days: vec![], enabled: false },
            sharepoint: None,
        }
    }

    #[test]
    fn roots_are_cleaned() {
        assert_eq!(clean_root(r"\\fs01\Projects\"), r"\\fs01\Projects");
        assert_eq!(clean_root(r"E:\"), r"E:\.");
        assert_eq!(clean_root("D:/Data/"), r"D:\Data");
        assert_eq!(clean_root(r"\\?\C:\very\long\"), r"\\?\C:\very\long");
    }

    #[test]
    fn mirror_preview_args() {
        let a = build_args(&job(), RunKind::Preview, Some(r"C:\logs\r.log"));
        let s = a.join(" ");
        assert_eq!(a[0], r"\\fs01\Projects");
        assert_eq!(a[1], r"E:\.");
        assert!(!s.contains("/MT"), "preview must be single-threaded");
        assert!(build_args(&job(), RunKind::Execute, None).contains(&"/MT:16".to_string()));
        for want in ["/MIR", "/L", "/COPY:DAT", "/ZB", "/R:2", "/W:5", "/XA:H", "/XF *.dwl2 *.tmp", "/XD .git $RECYCLE.BIN", "/BYTES", "/FP", "/NJH", r"/UNILOG:C:\logs\r.log"] {
            assert!(s.contains(want), "missing {want} in {s}");
        }
        assert!(!s.contains("/E "));
    }

    #[test]
    fn copy_execute_args() {
        let mut j = job();
        j.mode = SyncMode::Copy;
        j.options.threads = 1;
        j.options.backup_mode = false;
        j.filters.exclude_hidden = false;
        j.filters.exclude_system_folders = false;
        let s = build_args(&j, RunKind::Execute, None).join(" ");
        assert!(s.contains("/E "));
        assert!(!s.contains("/L "));
        assert!(!s.contains("/MT"));
        assert!(!s.contains("/XA"));
        assert!(!s.contains("/ZB"));
        assert!(s.contains("/XD .git /BYTES"));
    }

    #[test]
    fn unicode_and_long_paths_pass_through() {
        let mut j = job();
        j.source = r"C:\Data\Příliš žluťoučký\日本語 & 🚀".into();
        j.destination = format!(r"\\nas\share\{}", "x".repeat(300));
        let a = build_args(&j, RunKind::Execute, None);
        assert_eq!(a[0], r"C:\Data\Příliš žluťoučký\日本語 & 🚀");
        assert_eq!(a[1].len(), r"\\nas\share\".len() + 300);
        assert!(display(&j, RunKind::Execute).contains("\"C:\\Data\\Příliš žluťoučký\\日本語 & 🚀\""));
    }

    #[test]
    fn exit_codes() {
        assert_eq!(exit_flags(0), Vec::<String>::new());
        assert_eq!(exit_flags(3), vec!["files-copied", "extras"]);
        assert_eq!(exit_flags(11), vec!["files-copied", "extras", "failures"]);
        assert_eq!(exit_flags(16), vec!["fatal"]);
    }
}
