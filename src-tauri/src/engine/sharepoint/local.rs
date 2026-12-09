//! Local source scan with the job's filters, matching robocopy semantics:
//! include masks and /XF masks match file names, /XD matches folder names or full
//! paths, /XA:H and /XA:S apply to files. Junctions and symlinked folders are not
//! followed (robocopy would; following them risks loops and duplicate uploads).
//!
//! Backup mode (job option `spBackupRead`) reads the way `robocopy /B` does: the run holds
//! SeBackupPrivilege ([`BackupPrivilege`]) and every folder listing and file open uses
//! `FILE_FLAG_BACKUP_SEMANTICS`, so NTFS ACLs that deny this account don't block reading.
//! Read-only: nothing here writes, takes ownership or touches ACLs on the source.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use crate::engine::robocopy::args::{clean_root, SYSTEM_FOLDERS};
use crate::model::Filters;

#[derive(Debug, Clone)]
pub struct LocalFile {
    /// "/"-separated path below the source root.
    pub rel: String,
    pub size: u64,
    /// Unix seconds.
    pub mtime: i64,
    pub ctime: i64,
}

/// Case-insensitive wildcard match (`*`, `?`), as robocopy does.
pub fn wildcard(mask: &str, name: &str) -> bool {
    let m: Vec<char> = mask.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut mi, mut ni, mut star, mut mark) = (0usize, 0usize, None::<usize>, 0usize);
    while ni < n.len() {
        if mi < m.len() && (m[mi] == '?' || m[mi] == n[ni]) {
            mi += 1;
            ni += 1;
        } else if mi < m.len() && m[mi] == '*' {
            star = Some(mi);
            mi += 1;
            mark = ni;
        } else if let Some(s) = star {
            mi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while mi < m.len() && m[mi] == '*' {
        mi += 1;
    }
    // robocopy treats "*.*" as "everything", including names without a dot
    mi == m.len() || mask == "*.*"
}

pub struct Matcher {
    include: Vec<String>,
    xf: Vec<String>,
    xd_names: Vec<String>,
    xd_paths: Vec<String>,
    hidden: bool,
    system: bool,
}

impl Matcher {
    pub fn new(f: &Filters) -> Self {
        let mut xd_names = Vec::new();
        let mut xd_paths = Vec::new();
        for d in f.exclude_dirs.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
            if d.contains('\\') || d.contains('/') || d.contains(':') {
                xd_paths.push(clean_root(d).to_lowercase());
            } else {
                xd_names.push(d.to_string());
            }
        }
        if f.exclude_system_folders {
            xd_names.extend(SYSTEM_FOLDERS.iter().map(|s| s.to_string()));
        }
        Matcher {
            include: f.include_masks.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            xf: f.exclude_files.iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            xd_names,
            xd_paths,
            hidden: f.exclude_hidden,
            system: f.exclude_system,
        }
    }

    pub fn file_included(&self, name: &str) -> bool {
        (self.include.is_empty() || self.include.iter().any(|m| wildcard(m, name))) && !self.xf.iter().any(|m| wildcard(m, name))
    }

    /// `full`: the folder's local path (for full-path /XD entries), if known.
    pub fn dir_included(&self, name: &str, full: Option<&Path>) -> bool {
        if self.xd_names.iter().any(|m| wildcard(m, name)) {
            return false;
        }
        if let Some(p) = full {
            let p = clean_root(&p.to_string_lossy()).to_lowercase();
            if self.xd_paths.iter().any(|x| *x == p) {
                return false;
            }
        }
        true
    }

    fn attrs_ok(&self, attrs: u32) -> bool {
        const HIDDEN: u32 = 0x2;
        const SYSTEM: u32 = 0x4;
        !(self.hidden && attrs & HIDDEN != 0) && !(self.system && attrs & SYSTEM != 0)
    }
}

#[cfg(windows)]
fn attributes(m: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes()
}
#[cfg(not(windows))]
fn attributes(_: &std::fs::Metadata) -> u32 {
    0
}

fn secs(t: std::io::Result<std::time::SystemTime>) -> i64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Shown when backup mode is on but the privilege can't be enabled.
pub const BACKUP_PRIVILEGE_MISSING: &str = "Backup mode needs Syncdeck run as administrator by an account with the 'Back up files and directories' right";

/// `CreateFileW` flag: open with backup intent (with SeBackupPrivilege held, read access is
/// granted regardless of the ACL). Also required to open a directory handle.
#[cfg(windows)]
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// (runs holding the privilege, whether we enabled it). Concurrent backup-mode runs share it.
static BACKUP_HOLDERS: Mutex<(usize, bool)> = Mutex::new((0, false));

/// SeBackupPrivilege enabled on the process token while at least one guard lives. When the last
/// guard drops, the privilege goes back to disabled, unless it was already enabled before.
pub struct BackupPrivilege(());

impl BackupPrivilege {
    pub fn acquire() -> Result<Self, String> {
        let mut h = BACKUP_HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        if h.0 == 0 {
            h.1 = set_backup_privilege(true).map_err(|e| format!("{BACKUP_PRIVILEGE_MISSING} (Windows: {e})."))?;
        }
        h.0 += 1;
        Ok(BackupPrivilege(()))
    }
}

impl Drop for BackupPrivilege {
    fn drop(&mut self) {
        let mut h = BACKUP_HOLDERS.lock().unwrap_or_else(|e| e.into_inner());
        h.0 = h.0.saturating_sub(1);
        if h.0 == 0 && h.1 {
            let _ = set_backup_privilege(false);
            h.1 = false;
        }
    }
}

/// Enables or disables SeBackupPrivilege on the process token. Ok(true) when the state changed.
/// Fails with ERROR_NOT_ALL_ASSIGNED (1300) when the token doesn't hold the privilege
/// (not elevated, or the account lacks "Back up files and directories").
#[cfg(windows)]
fn set_backup_privilege(enable: bool) -> io::Result<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, LUID};
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let name: Vec<u16> = "SeBackupPrivilege\0".encode_utf16().collect();
    // SAFETY: plain Win32 calls with valid, live pointers; the token handle is closed below.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let mut luid = LUID { LowPart: 0, HighPart: 0 };
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) == 0 {
                return Err(io::Error::last_os_error());
            }
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: if enable { SE_PRIVILEGE_ENABLED } else { 0 } }] };
            let mut prev: TOKEN_PRIVILEGES = std::mem::zeroed();
            let mut len = 0u32;
            if AdjustTokenPrivileges(token, 0, &tp, std::mem::size_of::<TOKEN_PRIVILEGES>() as u32, &mut prev, &mut len) == 0 {
                return Err(io::Error::last_os_error());
            }
            if GetLastError() == ERROR_NOT_ALL_ASSIGNED {
                return Err(io::Error::from_raw_os_error(ERROR_NOT_ALL_ASSIGNED as i32));
            }
            // PreviousState lists only the privileges this call changed.
            Ok(prev.PrivilegeCount > 0)
        })();
        CloseHandle(token);
        result
    }
}
#[cfg(not(windows))]
fn set_backup_privilege(_enable: bool) -> io::Result<bool> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "backup mode is Windows-only"))
}

/// Opens a source file read-only; in backup mode with backup semantics.
pub fn open_source(path: &Path, backup: bool) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(windows)]
    if backup {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    #[cfg(not(windows))]
    let _ = backup;
    o.open(path)
}

/// One folder entry, whichever way it was listed.
struct Entry {
    name: String,
    is_dir: bool,
    /// Symlink or junction (name-surrogate reparse point): never followed.
    is_link: bool,
    attrs: u32,
    size: u64,
    mtime: i64,
    ctime: i64,
}

fn list_dir(dir: &Path, backup: bool) -> io::Result<Vec<Entry>> {
    #[cfg(windows)]
    if backup {
        return list_dir_backup(dir);
    }
    let _ = backup;
    let mut out = Vec::new();
    for ent in std::fs::read_dir(dir)?.flatten() {
        let Ok(ft) = ent.file_type() else { continue };
        let name = ent.file_name().to_string_lossy().into_owned();
        if ft.is_symlink() || ft.is_dir() {
            out.push(Entry { name, is_dir: ft.is_dir(), is_link: ft.is_symlink(), attrs: 0, size: 0, mtime: 0, ctime: 0 });
            continue;
        }
        let Ok(md) = ent.metadata() else { continue };
        out.push(Entry { name, is_dir: false, is_link: false, attrs: attributes(&md), size: md.len(), mtime: secs(md.modified()), ctime: secs(md.created()) });
    }
    Ok(out)
}

/// Lists a folder through a handle opened with backup semantics (FILE_OPEN_FOR_BACKUP_INTENT),
/// so a folder whose ACL denies listing can be read while SeBackupPrivilege is enabled.
#[cfg(windows)]
fn list_dir_backup(dir: &Path) -> io::Result<Vec<Entry>> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_MORE_FILES};
    use windows_sys::Win32::Storage::FileSystem::{FileFullDirectoryInfo, FileFullDirectoryRestartInfo, GetFileInformationByHandleEx, FILE_FULL_DIR_INFO};

    const FILE_LIST_DIRECTORY: u32 = 0x0001;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const ATTR_DIRECTORY: u32 = 0x10;
    const ATTR_REPARSE_POINT: u32 = 0x400;
    const NAME_SURROGATE: u32 = 0x2000_0000;

    let h = OpenOptions::new().access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir)?;
    let mut buf = vec![0u64; 8 * 1024]; // 64 KiB, 8-byte aligned like the entries
    let mut out = Vec::new();
    let mut first = true;
    loop {
        let class = if first { FileFullDirectoryRestartInfo } else { FileFullDirectoryInfo };
        first = false;
        // SAFETY: the buffer is valid for its whole length and the handle is open.
        let ok = unsafe { GetFileInformationByHandleEx(h.as_raw_handle() as _, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) };
        if ok == 0 {
            // SAFETY: no Win32 call in between.
            let e = unsafe { GetLastError() };
            if e == ERROR_NO_MORE_FILES {
                break;
            }
            return Err(io::Error::from_raw_os_error(e as i32));
        }
        let base = buf.as_ptr() as *const u8;
        let mut off = 0usize;
        loop {
            // SAFETY: the system wrote a chain of FILE_FULL_DIR_INFO records (8-byte aligned)
            // into `buf`; NextEntryOffset and FileNameLength stay inside what it wrote.
            let (info, name) = unsafe {
                let p = base.add(off) as *const FILE_FULL_DIR_INFO;
                let name = std::slice::from_raw_parts(std::ptr::addr_of!((*p).FileName) as *const u16, (*p).FileNameLength as usize / 2);
                (&*p, std::ffi::OsString::from_wide(name).to_string_lossy().into_owned())
            };
            if name != "." && name != ".." {
                let attrs = info.FileAttributes;
                // For reparse points, EaSize holds the reparse tag.
                let is_link = attrs & ATTR_REPARSE_POINT != 0 && info.EaSize & NAME_SURROGATE != 0;
                out.push(Entry {
                    name,
                    is_dir: attrs & ATTR_DIRECTORY != 0,
                    is_link,
                    attrs,
                    size: info.EndOfFile.max(0) as u64,
                    mtime: filetime_secs(info.LastWriteTime),
                    ctime: filetime_secs(info.CreationTime),
                });
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            off += info.NextEntryOffset as usize;
        }
    }
    Ok(out)
}

/// FILETIME (100 ns since 1601) to Unix seconds; 0 before 1970, like `secs`.
#[cfg(windows)]
fn filetime_secs(t: i64) -> i64 {
    const EPOCH_DIFF: i64 = 116_444_736_000_000_000;
    if t < EPOCH_DIFF {
        0
    } else {
        (t - EPOCH_DIFF) / 10_000_000
    }
}

pub enum ScanEvent<'a> {
    /// A folder was listed: its rel path and the included files directly in it.
    Dir { rel: &'a str, files: &'a [LocalFile] },
    /// A folder could not be read.
    Error { path: String, message: String },
}

/// Walk `root` depth-first (sorted, like robocopy), calling `on` per folder. `backup`: list
/// folders with backup semantics (the caller holds a [`BackupPrivilege`]).
/// Returns false if cancelled.
pub fn scan(root: &Path, m: &Matcher, backup: bool, cancel: &dyn Fn() -> bool, on: &mut dyn FnMut(ScanEvent)) -> bool {
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        if cancel() {
            return false;
        }
        let entries = match list_dir(&dir, backup) {
            Ok(r) => r,
            Err(e) => {
                on(ScanEvent::Error { path: dir.to_string_lossy().into_owned(), message: e.to_string() });
                continue;
            }
        };
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for ent in entries {
            if ent.is_link {
                continue;
            }
            let name = ent.name;
            let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ent.is_dir {
                let full = dir.join(&name);
                if m.dir_included(&name, Some(&full)) {
                    subdirs.push((full, child_rel));
                }
            } else if m.file_included(&name) {
                if !m.attrs_ok(ent.attrs) {
                    continue;
                }
                files.push(LocalFile { rel: child_rel, size: ent.size, mtime: ent.mtime, ctime: ent.ctime });
            }
        }
        files.sort_by(|a, b| a.rel.to_lowercase().cmp(&b.rel.to_lowercase()));
        on(ScanEvent::Dir { rel: &rel, files: &files });
        subdirs.sort_by(|a, b| b.1.to_lowercase().cmp(&a.1.to_lowercase()));
        stack.extend(subdirs);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Filters;

    #[test]
    fn wildcards() {
        assert!(wildcard("*.dwl2", "Plan.DWL2"));
        assert!(wildcard("~$*", "~$report.docx"));
        assert!(wildcard("*.*", "README"));
        assert!(wildcard("a?c", "abc"));
        assert!(!wildcard("*.dwl", "x.dwl2"));
        assert!(wildcard("*", ""));
    }

    #[test]
    fn scan_applies_filters() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        std::fs::create_dir_all(r.join("A/.git")).unwrap();
        std::fs::create_dir_all(r.join("B")).unwrap();
        std::fs::write(r.join("A/keep.txt"), "x").unwrap();
        std::fs::write(r.join("A/lock.dwl2"), "x").unwrap();
        std::fs::write(r.join("A/.git/obj"), "x").unwrap();
        std::fs::write(r.join("B/z.txt"), "xyz").unwrap();
        let f = Filters { include_masks: vec![], exclude_files: vec!["*.dwl2".into()], exclude_dirs: vec![".git".into(), r.join("B").to_string_lossy().into()], exclude_hidden: false, exclude_system: false, exclude_system_folders: true };
        let m = Matcher::new(&f);
        let mut got = Vec::new();
        let mut dirs = Vec::new();
        scan(r, &m, false, &|| false, &mut |ev| {
            if let ScanEvent::Dir { rel, files } = ev {
                dirs.push(rel.to_string());
                got.extend(files.iter().map(|f| f.rel.clone()));
            }
        });
        assert_eq!(got, vec!["A/keep.txt"]);
        assert_eq!(dirs, vec!["", "A"]);
    }

    /// The backup-semantics listing must see exactly what the normal listing sees.
    #[cfg(windows)]
    #[test]
    fn backup_listing_matches_std() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        std::fs::create_dir_all(r.join("Sub")).unwrap();
        std::fs::write(r.join("a.txt"), "hello").unwrap();
        std::fs::write(r.join("Größe ü.bin"), vec![7u8; 70_000]).unwrap();
        for i in 0..400 {
            std::fs::write(r.join(format!("many-{i:03}-{}.txt", "x".repeat(60))), "x").unwrap();
        }
        let key = |e: &Entry| (e.name.clone(), e.is_dir, e.is_link, if e.is_dir { 0 } else { e.size }, if e.is_dir { 0 } else { e.mtime }, if e.is_dir { 0 } else { e.ctime });
        let mut a: Vec<_> = list_dir(r, false).unwrap().iter().map(key).collect();
        let mut b: Vec<_> = list_dir(r, true).unwrap().iter().map(key).collect();
        a.sort();
        b.sort();
        assert_eq!(a.len(), 403);
        assert_eq!(a, b);
        assert_eq!(open_source(&r.join("a.txt"), true).and_then(|mut f| { let mut s = String::new(); std::io::Read::read_to_string(&mut f, &mut s).map(|_| s) }).unwrap(), "hello");
    }

    /// With the privilege, a folder and file whose ACLs deny this account are still read.
    /// Skips itself when not elevated (the privilege can't be enabled). The deny entries go
    /// on a temp folder this test creates and are removed again, also when an assert fails.
    /// They deny only read-data/list (RD), not READ_CONTROL, so icacls can still undo them.
    #[cfg(windows)]
    #[test]
    fn backup_mode_reads_denied_folder() {
        // Probe only: the privilege must be off while the deny entries are checked, since
        // with it enabled even a plain listing can get through.
        match BackupPrivilege::acquire() {
            Ok(g) => drop(g),
            Err(e) => {
                assert!(e.starts_with(BACKUP_PRIVILEGE_MISSING), "{e}");
                eprintln!("skipped: not elevated ({e})");
                return;
            }
        }
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("HR");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("secret.txt");
        std::fs::write(&file, "payroll").unwrap();
        let icacls = |args: &[&str]| {
            let o = std::process::Command::new("icacls").args(args).output().unwrap();
            assert!(o.status.success(), "icacls {args:?}: {}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        };
        let (d, f) = (dir.to_string_lossy().into_owned(), file.to_string_lossy().into_owned());
        /// Removes the Everyone deny entries when dropped (file first, then folder).
        struct Undo(Vec<String>);
        impl Drop for Undo {
            fn drop(&mut self) {
                for p in self.0.iter().rev() {
                    let _ = std::process::Command::new("icacls").args([p.as_str(), "/remove:d", "*S-1-1-0"]).output();
                }
            }
        }
        let mut undo = Undo(Vec::new());
        undo.0.push(d.clone());
        icacls(&[&d, "/deny", "*S-1-1-0:(RD)"]);
        undo.0.push(f.clone());
        icacls(&[&f, "/deny", "*S-1-1-0:(RD)"]);
        let normal_list = std::fs::read_dir(&dir).map(|r| r.count());
        let normal_open = File::open(&file).map(|_| ());
        let guard = BackupPrivilege::acquire().unwrap();
        let mut seen = Vec::new();
        let none = Filters { include_masks: vec![], exclude_files: vec![], exclude_dirs: vec![], exclude_hidden: false, exclude_system: false, exclude_system_folders: false };
        scan(t.path(), &Matcher::new(&none), true, &|| false, &mut |ev| {
            if let ScanEvent::Dir { files, .. } = ev {
                seen.extend(files.iter().map(|f| f.rel.clone()));
            }
        });
        let mut content = String::new();
        let read = open_source(&file, true).and_then(|mut h| std::io::Read::read_to_string(&mut h, &mut content));
        drop(undo);
        drop(guard);
        assert!(normal_list.is_err(), "the folder deny did not take effect: {normal_list:?}");
        assert!(normal_open.is_err(), "the file deny did not take effect");
        assert_eq!(seen, vec!["HR/secret.txt"]);
        read.unwrap();
        assert_eq!(content, "payroll");
    }
}
