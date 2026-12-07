//! Streaming parser for robocopy output (see tests/fixtures/FORMAT_NOTES.md).
//!
//! Input is decoded text (the UTF-16 /UNILOG file, or stdout) fed in arbitrary chunks.
//! Segments are split on `\n` (line end, optional preceding `\r`) and on bare `\r`
//! (progress separator: robocopy appends `\r 63%` updates to the file line).
//!
//! Single-threaded runs print a file line when its copy starts, followed by `\r NN%`
//! tokens and a final `\r100%  `. With /MT, lines are written by several threads:
//! a file line may appear before its percentages, percentages can be attached to an
//! unrelated line, and two lines can be glued together. The parser therefore tracks a
//! FIFO of in-flight files and treats the summary table as the authoritative totals.

use std::collections::{HashMap, VecDeque};

use crate::engine::EngineEvent;
use crate::model::{ActionClass, Totals};

#[derive(Debug, Clone)]
struct InFlight {
    path: String,
    size: u64,
    cls: ActionClass,
}

#[derive(Debug, Clone)]
struct ErrorInfo {
    code: u32,
    message: String,
    size: u64,
    cls: Option<ActionClass>,
    operation: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Term {
    /// Segment ended by bare `\r` (more progress or text follows on the same line).
    Cr,
    /// Segment ended by `\n` or `\r\n`.
    Newline,
}

pub struct Parser {
    roots: Vec<String>,
    live: bool,
    buf: String,
    started: bool,
    in_flight: VecDeque<InFlight>,
    /// Was the previous segment a copy-file line (so a following % belongs to it)?
    prev_was_file: bool,
    errored: HashMap<String, ErrorInfo>,
    error_order: Vec<String>,
    awaiting_error_message: Option<String>,
    in_summary: bool,
    summary_rows: Vec<[u64; 6]>,
    fatal: Option<String>,
    /// MT glitch: a file line whose path was split off into the next line.
    dangling: Option<(ActionClass, u64)>,
    pub unknown_labels: u64,
    pub lines: u64,
    events: Vec<EngineEvent>,
}

/// Lower-cased root with trailing backslash, for prefix checks.
pub fn norm_root(p: &str) -> String {
    let mut s = p.trim().to_lowercase().replace('/', "\\");
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    if !s.ends_with('\\') {
        s.push('\\');
    }
    s
}

impl Parser {
    /// `roots`: source and destination roots as passed to robocopy (used to repair glued /MT lines).
    /// `live`: true for a real copy (progress/completion tracking), false for /L listing.
    pub fn new(roots: &[&str], live: bool) -> Self {
        Parser {
            roots: roots.iter().map(|r| norm_root(r)).collect(),
            live,
            buf: String::new(),
            started: false,
            in_flight: VecDeque::new(),
            prev_was_file: false,
            errored: HashMap::new(),
            error_order: Vec::new(),
            awaiting_error_message: None,
            in_summary: false,
            summary_rows: Vec::new(),
            fatal: None,
            dangling: None,
            unknown_labels: 0,
            lines: 0,
            events: Vec::new(),
        }
    }

    /// Feed a chunk of decoded text; returns the events produced so far.
    pub fn feed(&mut self, chunk: &str) -> Vec<EngineEvent> {
        if !self.started {
            self.started = true;
            self.buf.push_str(chunk.strip_prefix('\u{feff}').unwrap_or(chunk));
        } else {
            self.buf.push_str(chunk);
        }
        self.drain(false);
        std::mem::take(&mut self.events)
    }

    /// End of stream: flush, finalize failures, emit the summary.
    pub fn finish(&mut self) -> Vec<EngineEvent> {
        self.drain(true);
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            self.segment(&rest, Term::Newline);
        }
        // Files still in flight completed successfully unless they errored (MT order quirk).
        if self.live {
            while let Some(f) = self.in_flight.pop_front() {
                if !self.errored.contains_key(&f.path) {
                    self.events.push(EngineEvent::FileCompleted { path: f.path, size: f.size });
                }
            }
        }
        for path in std::mem::take(&mut self.error_order) {
            if let Some(e) = self.errored.remove(&path) {
                self.events.push(EngineEvent::Failed {
                    path,
                    size: e.size,
                    cls: e.cls,
                    code: e.code,
                    message: if e.message.is_empty() { e.operation } else { e.message },
                });
            }
        }
        if self.summary_rows.len() >= 3 {
            self.events.push(EngineEvent::Summary {
                dirs: totals(&self.summary_rows[0]),
                files: totals(&self.summary_rows[1]),
                bytes: totals(&self.summary_rows[2]),
            });
        }
        if let Some(f) = self.fatal.take() {
            self.events.push(EngineEvent::Fatal(f));
        }
        std::mem::take(&mut self.events)
    }

    pub fn has_summary(&self) -> bool {
        self.summary_rows.len() >= 3
    }

    fn drain(&mut self, final_: bool) {
        loop {
            let Some(idx) = self.buf.find(['\r', '\n']) else { break };
            let bytes = self.buf.as_bytes();
            let (seg_end, consume, term) = if bytes[idx] == b'\n' {
                (idx, idx + 1, Term::Newline)
            } else if idx + 1 >= bytes.len() {
                if !final_ {
                    break; // can't tell `\r` from `\r\n` yet
                }
                (idx, idx + 1, Term::Newline)
            } else if bytes[idx + 1] == b'\n' {
                (idx, idx + 2, Term::Newline)
            } else {
                (idx, idx + 1, Term::Cr)
            };
            let seg: String = self.buf[..seg_end].to_string();
            self.buf.drain(..consume);
            self.segment(&seg, term);
        }
    }

    fn segment(&mut self, seg: &str, term: Term) {
        if let Some((pct, rest)) = parse_progress(seg) {
            self.on_progress(pct);
            let rest = rest.trim();
            if !rest.is_empty() {
                self.line(rest, term);
            }
            return;
        }
        if seg.trim().is_empty() {
            if term == Term::Newline {
                self.prev_was_file = false;
            }
            return;
        }
        self.line(seg, term);
    }

    fn on_progress(&mut self, pct: f64) {
        if !self.live {
            return;
        }
        // The % belongs to the line just printed if that was a file line, else (MT) to the oldest in-flight file.
        let target = if self.prev_was_file { self.in_flight.len().checked_sub(1) } else if self.in_flight.is_empty() { None } else { Some(0) };
        let Some(i) = target else { return };
        if pct >= 100.0 {
            let f = self.in_flight.remove(i).unwrap();
            if self.errored.remove(&f.path).is_some() {
                self.error_order.retain(|p| p != &f.path); // retry succeeded
            }
            self.events.push(EngineEvent::FileCompleted { path: f.path, size: f.size });
            self.prev_was_file = false;
        } else if self.prev_was_file {
            let f = &self.in_flight[i];
            self.events.push(EngineEvent::FileProgress { path: f.path.clone(), size: f.size, fraction: pct / 100.0 });
        }
    }

    fn line(&mut self, line: &str, _term: Term) {
        self.lines += 1;
        if line.starts_with('\t') {
            self.prev_was_file = false;
            self.tab_line(line);
            return;
        }
        self.prev_was_file = false;
        let t = line.trim();
        if let Some(rest) = parse_error_line(t) {
            self.error_line(rest.0, rest.1);
            return;
        }
        if t.starts_with("ERROR : ") || t.starts_with("ERROR :") {
            if self.fatal.is_none() {
                self.fatal = Some(t.trim_start_matches("ERROR :").trim().to_string());
            }
            return;
        }
        if t.starts_with("ERROR: RETRY LIMIT EXCEEDED") {
            self.events.push(EngineEvent::RetryLimit);
            return;
        }
        if t.starts_with("Waiting ") && t.contains("Retrying") {
            return;
        }
        if t.len() >= 20 && t.chars().all(|c| c == '-') {
            self.in_summary = true;
            return;
        }
        if self.in_summary {
            if let Some(row) = parse_summary_row(t) {
                if self.summary_rows.len() < 3 {
                    self.summary_rows.push(row);
                }
            }
            return;
        }
        if let Some(path) = self.awaiting_error_message.take() {
            if let Some(e) = self.errored.get_mut(&path) {
                e.message = t.to_string();
            } else if self.fatal.is_none() && path.is_empty() {
                self.fatal = Some(t.to_string());
            }
            self.events.push(EngineEvent::ErrorMessage { path, message: t.to_string() });
        }
    }

    fn tab_line(&mut self, line: &str) {
        let parts: Vec<&str> = line.splitn(5, '\t').collect();
        // File line: ["", label, "", size, path]
        if parts.len() == 5 && parts[2].is_empty() {
            let label = parts[1].trim();
            let Ok(size) = parts[3].trim().parse::<u64>() else {
                self.unknown_labels += 1;
                return;
            };
            let mut path = parts[4].trim_end_matches(['\r', ' ']).to_string();
            // /MT: retry chatter from another thread can be glued onto a path.
            for junk in [" Waiting ", " Retrying..."] {
                if let Some(i) = path.find(junk) {
                    path.truncate(i);
                }
            }
            let cls = match label {
                "New File" => Some(ActionClass::New),
                "Newer" => Some(ActionClass::Newer),
                "Older" => Some(ActionClass::Older),
                "Changed" => Some(ActionClass::Changed),
                // Change-time-only difference. Listed (and copied) by default on older
                // robocopy builds such as Server 2019; Windows 11 lists them only with /IM.
                "Modified" => Some(ActionClass::Modified),
                "*EXTRA File" => Some(ActionClass::Extra),
                // Listed only with /IS /IT: unchanged, not an action.
                "Same" | "Tweaked" | "same" | "tweaked" => None,
                _ => {
                    self.unknown_labels += 1;
                    None
                }
            };
            let Some(cls) = cls else { return };
            self.file_line(cls, size, path);
            return;
        }
        // Dir line: ["", "<label> <count>", path]
        if parts.len() >= 3 {
            let head = parts[1].trim();
            let path = parts[2..].join("\t");
            let (label, count) = head.rsplit_once(char::is_whitespace).map(|(l, c)| (l.trim(), c)).unwrap_or(("", head));
            let files = count.trim().parse::<i64>().unwrap_or(0).max(0) as u64;
            match label {
                "New Dir" => {
                    self.events.push(EngineEvent::DirScanned { path: path.clone(), files });
                    self.events.push(EngineEvent::Item { cls: ActionClass::NewDir, path, size: 0 });
                }
                "*EXTRA Dir" => self.events.push(EngineEvent::Item { cls: ActionClass::ExtraDir, path, size: 0 }),
                // Existing source directory header: "<count>	<path>".
                "" => self.events.push(EngineEvent::DirScanned { path, files }),
                _ => self.unknown_labels += 1,
            }
        }
    }

    fn file_line(&mut self, cls: ActionClass, size: u64, path: String) {
        if path.is_empty() {
            self.dangling = Some((cls, size));
            return;
        }
        let mut path = path;
        if let Some(split) = self.second_root(&path) {
            // /MT glitch: two paths glued together. Give the tail to the dangling line.
            let tail = path.split_off(split);
            if let Some((dc, ds)) = self.dangling.take() {
                self.file_line(dc, ds, tail);
            }
        }
        if cls == ActionClass::Extra {
            self.events.push(EngineEvent::Item { cls, path, size });
            return;
        }
        // A repeated line for a file that errored is a retry, not a new action.
        let retry = self.errored.contains_key(&path);
        if !retry {
            self.events.push(EngineEvent::Item { cls, path: path.clone(), size });
        }
        if self.live {
            self.events.push(EngineEvent::FileStarted { path: path.clone(), size, cls });
            self.in_flight.push_back(InFlight { path, size, cls });
            self.prev_was_file = true;
        }
    }

    fn second_root(&self, path: &str) -> Option<usize> {
        let lower = path.to_lowercase();
        if lower.len() != path.len() {
            // Non-ASCII case mapping changed byte offsets; don't try to split.
            return None;
        }
        self.roots.iter().filter_map(|r| lower[1..].find(r.as_str()).map(|i| i + 1)).min()
    }

    fn error_line(&mut self, code: u32, rest: &str) {
        // rest = "<Operation> <path>"; locate the path by a known root.
        let lower = rest.to_lowercase();
        let pos = if lower.len() == rest.len() { self.roots.iter().filter_map(|r| lower.find(r.trim_end_matches('\\'))).min() } else { None };
        let (op, path) = match pos {
            Some(p) => (rest[..p].trim().to_string(), rest[p..].trim().to_string()),
            None => match rest.find(|c: char| c == '\\').and_then(|i| rest[..i].rfind(' ')) {
                Some(sp) => (rest[..sp].trim().to_string(), rest[sp..].trim().to_string()),
                None => (rest.to_string(), String::new()),
            },
        };
        // If this file is in flight it is not completing now.
        let mut size = 0;
        let mut cls = None;
        if let Some(i) = self.in_flight.iter().position(|f| f.path == path) {
            let f = self.in_flight.remove(i).unwrap();
            size = f.size;
            cls = Some(f.cls);
        }
        let is_source_root = op.starts_with("Accessing Source Directory") && self.roots.first().is_some_and(|r| norm_root(&path) == *r);
        if is_source_root || op.starts_with("Accessing Destination Directory") && self.roots.get(1).is_some_and(|r| norm_root(&path) == *r) {
            // Fatal: the root itself is unreachable. Message follows on the next line.
            self.fatal.get_or_insert_with(|| format!("ERROR {code}: {op} {path}"));
        }
        let entry = self.errored.entry(path.clone()).or_insert_with(|| ErrorInfo { code, message: String::new(), size, cls, operation: op.clone() });
        entry.code = code;
        if size > 0 {
            entry.size = size;
            entry.cls = cls;
        }
        if !self.error_order.contains(&path) {
            self.error_order.push(path.clone());
        }
        self.events.push(EngineEvent::Error { path: path.clone(), code, operation: op });
        self.awaiting_error_message = Some(path);
    }

    /// Message text for the first fatal error, if any (also used when no summary was printed).
    pub fn fatal_message(&self) -> Option<String> {
        self.fatal.clone()
    }

    /// Fill in the fatal message with the system message line once known.
    pub fn take_fatal_detail(&mut self) -> Option<String> {
        let f = self.fatal.clone()?;
        let detail = self.errored.values().find(|e| f.contains(&e.operation) && !e.message.is_empty()).map(|e| e.message.clone());
        Some(match detail {
            Some(d) => format!("{f}\n{d}"),
            None => f,
        })
    }
}

fn totals(r: &[u64; 6]) -> Totals {
    Totals { total: r[0], copied: r[1], skipped: r[2], mismatch: r[3], failed: r[4], extras: r[5] }
}

/// `"  63%  "`, `" 10.3%"`, `"100%  Waiting..."` -> (pct, rest)
fn parse_progress(seg: &str) -> Option<(f64, &str)> {
    let s = seg.trim_start();
    let end = s.find('%')?;
    let num = &s[..end];
    if num.is_empty() || num.len() > 6 || !num.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let v: f64 = num.parse().ok()?;
    if !(0.0..=100.0).contains(&v) {
        return None;
    }
    Some((v, &s[end + 1..]))
}

/// `yyyy/MM/dd HH:mm:ss ERROR <code> (0x...) <rest>`
fn parse_error_line(t: &str) -> Option<(u32, &str)> {
    let b = t.as_bytes();
    if b.len() < 26 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'/' || b[7] != b'/' || b[10] != b' ' || b[13] != b':' {
        return None;
    }
    let rest = t[19..].trim_start().strip_prefix("ERROR ")?;
    let (code, rest) = rest.split_once(' ')?;
    let code: u32 = code.parse().ok()?;
    let rest = rest.trim_start();
    let rest = if rest.starts_with("(0x") { rest.split_once(')').map(|(_, r)| r.trim_start()).unwrap_or(rest) } else { rest };
    Some((code, rest))
}

/// `"   Files :        434         51        382         0         1         5"` -> 6 numbers.
/// Labels are localized on non-English Windows, so rows are recognized by shape and order.
fn parse_summary_row(t: &str) -> Option<[u64; 6]> {
    let (_, rest) = t.split_once(" :").or_else(|| t.split_once(':'))?;
    let nums: Vec<u64> = rest.split_whitespace().map(|v| v.parse::<u64>()).collect::<Result<_, _>>().ok()?;
    if nums.len() != 6 {
        return None;
    }
    Some([nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]])
}

/// Streaming UTF-16LE decoder for the /UNILOG file (handles odd bytes and split surrogate pairs).
#[derive(Default)]
pub struct Utf16Decoder {
    pending: Vec<u8>,
}

impl Utf16Decoder {
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let even = self.pending.len() & !1;
        let mut units: Vec<u16> = self.pending[..even].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let mut keep = self.pending[even..].to_vec();
        if let Some(&last) = units.last() {
            if (0xD800..0xDC00).contains(&last) {
                units.pop();
                let mut k = last.to_le_bytes().to_vec();
                k.extend_from_slice(&keep);
                keep = k;
            }
        }
        self.pending = keep;
        String::from_utf16_lossy(&units)
    }
}

/// Decode robocopy stdout: optional FF FE BOM followed by 8-bit text (UTF-8 if valid, else OEM-ish lossy).
pub fn decode_stdout(bytes: &[u8]) -> String {
    let b = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| if c < 0x80 { c as char } else { '?' }).collect(),
    }
}
