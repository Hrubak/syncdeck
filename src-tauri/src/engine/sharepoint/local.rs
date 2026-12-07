//! Local source scan with the job's filters, matching robocopy semantics:
//! include masks and /XF masks match file names, /XD matches folder names or full
//! paths, /XA:H and /XA:S apply to files. Junctions and symlinked folders are not
//! followed (robocopy would; following them risks loops and duplicate uploads).

use std::path::{Path, PathBuf};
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

pub enum ScanEvent<'a> {
    /// A folder was listed: its rel path and the included files directly in it.
    Dir { rel: &'a str, files: &'a [LocalFile] },
    /// A folder could not be read.
    Error { path: String, message: String },
}

/// Walk `root` depth-first (sorted, like robocopy), calling `on` per folder.
/// Returns false if cancelled.
pub fn scan(root: &Path, m: &Matcher, cancel: &dyn Fn() -> bool, on: &mut dyn FnMut(ScanEvent)) -> bool {
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        if cancel() {
            return false;
        }
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(e) => {
                on(ScanEvent::Error { path: dir.to_string_lossy().into_owned(), message: e.to_string() });
                continue;
            }
        };
        let mut files = Vec::new();
        let mut subdirs = Vec::new();
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            let Ok(ft) = ent.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let child_rel = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() {
                let full = ent.path();
                if m.dir_included(&name, Some(&full)) {
                    subdirs.push((full, child_rel));
                }
            } else if m.file_included(&name) {
                let Ok(md) = ent.metadata() else { continue };
                if !m.attrs_ok(attributes(&md)) {
                    continue;
                }
                files.push(LocalFile { rel: child_rel, size: md.len(), mtime: secs(md.modified()), ctime: secs(md.created()) });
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
        scan(r, &m, &|| false, &mut |ev| {
            if let ScanEvent::Dir { rel, files } = ev {
                dirs.push(rel.to_string());
                got.extend(files.iter().map(|f| f.rel.clone()));
            }
        });
        assert_eq!(got, vec!["A/keep.txt"]);
        assert_eq!(dirs, vec!["", "A"]);
    }
}
