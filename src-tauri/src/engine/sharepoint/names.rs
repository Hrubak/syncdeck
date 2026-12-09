//! SharePoint / OneDrive naming rules that make an upload fail (or behave badly).
//! Checked during the preview so problems show up before anything is copied.

/// Characters SharePoint rejects. `#` and `%` are allowed (SharePoint Online accepts them;
/// Graph paths are percent-encoded, see `graph::encode_path`).
pub const BAD_CHARS: &[char] = &['"', '*', ':', '<', '>', '?', '|'];
/// Maximum length of the decoded server-relative path, file name included.
pub const MAX_PATH: usize = 400;
/// Largest file SharePoint Online accepts.
pub const MAX_FILE: u64 = 250 * 1024 * 1024 * 1024;

fn reserved(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    let stem = up.split('.').next().unwrap_or("");
    let dev = matches!(stem, "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    dev || up == ".LOCK" || up == "DESKTOP.INI" || up.contains("_VTI_")
}

/// Problem with one path segment, if any.
pub fn check_segment(name: &str, is_file: bool) -> Option<String> {
    if let Some(c) = name.chars().find(|c| BAD_CHARS.contains(c)) {
        return Some(format!("Name contains '{c}', which SharePoint does not allow: {name}"));
    }
    if reserved(name) {
        return Some(format!("Reserved name in SharePoint: {name}"));
    }
    if !is_file && name.eq_ignore_ascii_case("forms") {
        return Some(format!("SharePoint reserves the folder name '{name}' for list forms; rename it"));
    }
    if is_file && name.starts_with("~$") {
        return Some(format!("Names starting with ~$ are blocked by SharePoint: {name}"));
    }
    if name.starts_with(' ') || name.ends_with(' ') || name.ends_with('.') {
        return Some(format!("Leading/trailing space or trailing dot: '{name}'"));
    }
    None
}

/// `base`: decoded server-relative path of the target folder, e.g.
/// "/sites/Projects/Shared Documents/Archive". `rel`: "/"-separated path below it.
pub fn check_path(base: &str, rel: &str, size: Option<u64>) -> Option<String> {
    let segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    for (i, s) in segs.iter().enumerate() {
        if let Some(m) = check_segment(s, size.is_some() && i == segs.len() - 1) {
            return Some(m);
        }
    }
    let full = format!("{}/{}", base.trim_matches('/'), rel.trim_matches('/'));
    let n = full.chars().count();
    if n > MAX_PATH {
        return Some(format!("Path is {n} characters in SharePoint (limit {MAX_PATH})"));
    }
    if let Some(sz) = size {
        if sz > MAX_FILE {
            return Some("File is larger than SharePoint's 250 GB limit".into());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_bad_names() {
        assert!(check_path("/sites/a/Docs", "x/a?b.txt", Some(1)).unwrap().contains('?'));
        assert_eq!(check_path("/sites/a/Docs", "Skill #1/hos#.doc", Some(1)), None);
        assert_eq!(check_path("/sites/a/Docs", "100% done.docx", Some(1)), None);
        assert!(check_path("/sites/a/Docs", "CON.txt", Some(1)).unwrap().contains("Reserved"));
        assert!(check_path("/sites/a/Docs", "LPT1", None).is_some());
        assert!(check_path("/sites/a/Docs", "my_vti_file.txt", Some(1)).is_some());
        assert!(check_path("/sites/a/Docs", "~$report.docx", Some(1)).is_some());
        assert!(check_path("/sites/a/Docs", "dir/desktop.ini", Some(1)).is_some());
        assert!(check_path("/sites/a/Docs", &"a".repeat(390), Some(1)).unwrap().contains("characters"));
        assert_eq!(check_path("/sites/a/Docs", "Projekt Čech/plán (v2).docx", Some(1)), None);
        assert_eq!(check_path("/sites/a/Docs", "CONTRACTS/compiler.txt", Some(1)), None);
        assert_eq!(check_path("/sites/a/Docs", "~$dir/x.txt", Some(1)), None);
        assert!(check_path("/sites/a/Docs", "Kate/Forms", None).unwrap().contains("forms"));
        assert!(check_path("/sites/a/Docs", "FORMS/a.pdf", Some(1)).is_some());
        assert_eq!(check_path("/sites/a/Docs", "x/Forms", Some(1)), None);
        assert_eq!(check_path("/sites/a/Docs", "Forms2/a.pdf", Some(1)), None);
    }
}
