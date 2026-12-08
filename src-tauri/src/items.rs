//! Compact in-memory store of a run's actions.
//!
//! Million-file runs are the norm, so items are kept in an arena (one `String` buffer +
//! fixed-size entries, ~24 bytes + path per item) rather than as individual objects.
//! The full list lives in memory for the most recent runs only; SQLite keeps just the
//! failed/extra items (see `store.rs`), which is what you need after a restart.

use std::collections::HashMap;

use crate::model::{ActionClass, ActionItem, FolderStat, ItemPage, ItemQuery};

#[derive(Clone, Copy)]
struct Entry {
    off: u64,
    len: u32,
    cls: u8,
    error: u32,
    size: u64,
}

pub struct ItemStore {
    paths: String,
    entries: Vec<Entry>,
    messages: HashMap<u32, String>,
    /// Max items kept in full; beyond it only failed/extra are kept.
    cap: usize,
    pub partial: bool,
    index_by_path: HashMap<String, usize>,
    track_paths: bool,
    roots: [String; 2],
}

impl ItemStore {
    pub fn new(cap: usize, roots: [String; 2]) -> Self {
        ItemStore {
            paths: String::new(),
            entries: Vec::new(),
            messages: HashMap::new(),
            cap,
            partial: false,
            index_by_path: HashMap::new(),
            track_paths: false,
            roots: roots.map(|r| crate::engine::robocopy::parser::norm_root(&r)),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Remember path -> index for items that may later be marked failed (execute runs).
    pub fn enable_path_index(&mut self) {
        self.track_paths = true;
    }

    pub fn push(&mut self, cls: ActionClass, path: &str, size: u64) {
        if self.entries.len() >= self.cap && !cls.always_persist() {
            self.partial = true;
            return;
        }
        let off = self.paths.len() as u64;
        self.paths.push_str(path);
        if self.track_paths && cls.is_copy() {
            self.index_by_path.insert(path.to_string(), self.entries.len());
        }
        self.entries.push(Entry { off, len: path.len() as u32, cls: cls as u8, error: 0, size });
    }

    /// Adds an item with a note (shown in the Actions list), e.g. a verification mismatch.
    pub fn push_with_message(&mut self, cls: ActionClass, path: &str, size: u64, message: &str) {
        let i = self.entries.len();
        self.push(cls, path, size);
        if self.entries.len() > i && !message.is_empty() {
            self.messages.insert(i as u32, message.to_string());
        }
    }

    /// Reclassify an item as failed (or add it if it was never listed).
    pub fn mark_failed(&mut self, path: &str, size: u64, code: u32, message: &str) {
        let idx = match self.index_by_path.get(path) {
            Some(&i) => i,
            None => {
                let i = self.entries.len();
                self.push(ActionClass::Failed, path, size);
                if self.entries.len() == i {
                    return;
                }
                i
            }
        };
        let e = &mut self.entries[idx];
        e.cls = ActionClass::Failed as u8;
        e.error = code;
        if size > 0 {
            e.size = size;
        }
        if !message.is_empty() {
            self.messages.insert(idx as u32, message.to_string());
        }
    }

    fn item(&self, i: usize) -> ActionItem {
        let e = self.entries[i];
        let cls = ActionClass::from_u8(e.cls).unwrap_or(ActionClass::New);
        ActionItem {
            cls,
            path: self.paths[e.off as usize..e.off as usize + e.len as usize].to_string(),
            size: e.size,
            error: if cls == ActionClass::Failed { Some(e.error) } else { None },
            message: self.messages.get(&(i as u32)).cloned(),
        }
    }

    fn path(&self, e: &Entry) -> &str {
        &self.paths[e.off as usize..e.off as usize + e.len as usize]
    }

    pub fn query(&self, q: &ItemQuery) -> ItemPage {
        let mut mask = 0u16;
        for c in &q.classes {
            mask |= 1 << (*c as u8);
        }
        if mask == 0 {
            mask = u16::MAX;
        }
        let needle = q.search.trim().to_lowercase();
        let ascii_needle = needle.is_ascii();
        let mut total = 0usize;
        let mut items = Vec::with_capacity(q.limit.min(2000));
        for (i, e) in self.entries.iter().enumerate() {
            if mask & (1 << e.cls) == 0 {
                continue;
            }
            if !needle.is_empty() {
                let p = self.path(e);
                let hit = if ascii_needle { contains_ascii_ci(p, &needle) } else { p.to_lowercase().contains(&needle) };
                if !hit {
                    continue;
                }
            }
            if total >= q.offset && items.len() < q.limit {
                items.push(self.item(i));
            }
            total += 1;
        }
        ItemPage { total, items, partial: self.partial }
    }

    /// Delta size grouped by the first `depth` path components below the root.
    pub fn folders(&self, depth: usize, limit: usize) -> Vec<FolderStat> {
        let mut agg: HashMap<String, (u64, u64)> = HashMap::new();
        for e in &self.entries {
            let cls = ActionClass::from_u8(e.cls).unwrap_or(ActionClass::New);
            if !cls.is_copy() {
                continue;
            }
            let p = self.path(e);
            let rel = self.relative(p);
            let comps: Vec<&str> = rel.split('\\').collect();
            // last component is the file name
            let n = depth.min(comps.len().saturating_sub(1));
            let key = comps[..n].join("\\");
            let a = agg.entry(key).or_default();
            a.0 += e.size;
            a.1 += 1;
        }
        let mut v: Vec<FolderStat> = agg.into_iter().map(|(folder, (bytes, files))| FolderStat { folder, bytes, files }).collect();
        v.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        v.truncate(limit);
        v
    }

    fn relative<'a>(&self, p: &'a str) -> &'a str {
        for r in &self.roots {
            if p.len() >= r.len() && p.is_char_boundary(r.len()) && p[..r.len()].eq_ignore_ascii_case(r) {
                return &p[r.len()..];
            }
        }
        p
    }

    /// Items worth persisting beyond memory (failed / extra).
    pub fn persistent_items(&self) -> impl Iterator<Item = ActionItem> + '_ {
        self.entries.iter().enumerate().filter(|(_, e)| ActionClass::from_u8(e.cls).is_some_and(|c| c.always_persist())).map(|(i, _)| self.item(i))
    }

    /// Largest not-yet-completed copy items (for destination size polling).
    pub fn largest_copy_items(&self, min_size: u64, limit: usize) -> Vec<(String, u64)> {
        let mut v: Vec<(String, u64)> = self
            .entries
            .iter()
            .filter(|e| e.size >= min_size && ActionClass::from_u8(e.cls).is_some_and(|c| c.is_copy()))
            .map(|e| (self.path(e).to_string(), e.size))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(limit);
        v
    }

    pub fn approx_bytes(&self) -> usize {
        self.paths.capacity() + self.entries.capacity() * std::mem::size_of::<Entry>()
    }

    pub fn from_items(items: Vec<ActionItem>, roots: [String; 2]) -> Self {
        let mut s = ItemStore::new(usize::MAX, roots);
        s.partial = true;
        for it in items {
            let i = s.entries.len();
            s.push(it.cls, &it.path, it.size);
            if let Some(code) = it.error {
                s.entries[i].error = code;
            }
            if let Some(m) = it.message {
                s.messages.insert(i as u32, m);
            }
        }
        s
    }
}

fn contains_ascii_ci(hay: &str, needle_lower: &str) -> bool {
    let h = hay.as_bytes();
    let n = needle_lower.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> [String; 2] {
        [r"C:\src".into(), r"D:\dst".into()]
    }

    #[test]
    fn query_filters_and_pages() {
        let mut s = ItemStore::new(usize::MAX, roots());
        for i in 0..1000 {
            let cls = if i % 10 == 0 { ActionClass::Extra } else { ActionClass::New };
            s.push(cls, &format!(r"C:\src\A{}\f{i}.dwg", i % 3), 100);
        }
        let p = s.query(&ItemQuery { classes: vec![ActionClass::Extra], search: String::new(), offset: 0, limit: 10 });
        assert_eq!(p.total, 100);
        assert_eq!(p.items.len(), 10);
        let p = s.query(&ItemQuery { classes: vec![], search: "a1\\F99".into(), offset: 0, limit: 50 });
        assert!(p.total >= 1);
        assert!(p.items.iter().all(|i| i.path.to_lowercase().contains(r"a1\f99")));
    }

    #[test]
    fn cap_keeps_failed_and_extra() {
        let mut s = ItemStore::new(5, roots());
        for i in 0..10 {
            s.push(ActionClass::New, &format!(r"C:\src\{i}"), 1);
        }
        s.push(ActionClass::Extra, r"D:\dst\x", 1);
        assert!(s.partial);
        assert_eq!(s.len(), 6);
    }

    #[test]
    fn mark_failed_reclassifies() {
        let mut s = ItemStore::new(usize::MAX, roots());
        s.enable_path_index();
        s.push(ActionClass::New, r"C:\src\locked.dwg", 5);
        s.mark_failed(r"C:\src\locked.dwg", 5, 32, "in use");
        let p = s.query(&ItemQuery { classes: vec![ActionClass::Failed], search: String::new(), offset: 0, limit: 5 });
        assert_eq!(p.total, 1);
        assert_eq!(p.items[0].error, Some(32));
        assert_eq!(p.items[0].message.as_deref(), Some("in use"));
    }

    #[test]
    fn folders_group_by_depth() {
        let mut s = ItemStore::new(usize::MAX, roots());
        s.push(ActionClass::New, r"C:\src\P1\CAD\a.dwg", 10);
        s.push(ActionClass::New, r"C:\src\P1\PDF\b.pdf", 5);
        s.push(ActionClass::New, r"C:\src\P2\c.pdf", 1);
        let f = s.folders(1, 10);
        assert_eq!(f[0].folder, "P1");
        assert_eq!(f[0].bytes, 15);
        let f = s.folders(2, 10);
        assert!(f.iter().any(|x| x.folder == r"P1\CAD"));
        assert!(f.iter().any(|x| x.folder == "P2"));
    }
}
