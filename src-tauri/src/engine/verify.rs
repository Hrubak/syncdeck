//! Post-copy verification shared by the engines.
//!
//! `run` hashes the copied files on a small worker pool and turns verdicts into `EngineEvent`s
//! on the engine's own thread (`VerifyStarted`, `VerifyProgress`, `Verified`). Each engine
//! supplies the per-file check: robocopy compares xxh3-128 of source and destination
//! (`compare_local`); SharePoint compares QuickXorHash with the value Graph stores.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use xxhash_rust::xxh3::Xxh3;

use super::{EngineEvent, EventSink, VerifyOutcome};

const BUF: usize = 1 << 20;
/// Timestamp tolerance when telling "source changed after the copy" (FAT/exFAT and some NAS
/// file systems store modified times in 2 s steps).
const MTIME_SLACK: Duration = Duration::from_secs(2);

pub const XXH3: &str = "xxh3-128";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub outcome: VerifyOutcome,
    pub message: Option<String>,
}

impl Verdict {
    pub fn matched() -> Self {
        Verdict { outcome: VerifyOutcome::Match, message: None }
    }
    pub fn mismatch(m: impl Into<String>) -> Self {
        Verdict { outcome: VerifyOutcome::Mismatch, message: Some(m.into()) }
    }
    pub fn skipped(m: impl Into<String>) -> Self {
        Verdict { outcome: VerifyOutcome::Skipped, message: Some(m.into()) }
    }
}

/// One copied file. `path` is reported back in `Verified` (same form as `FileCompleted`).
pub struct Target<T> {
    pub path: String,
    pub size: u64,
    pub data: T,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    pub matched: u64,
    pub mismatched: u64,
    pub skipped: u64,
    pub cancelled: bool,
    /// One log line per mismatched or skipped file, with the reason, in completion order.
    pub notes: Vec<String>,
}

impl Tally {
    /// Summary line followed by the per-file notes, for the run log.
    pub fn log_lines(&self, algorithm: &str) -> Vec<String> {
        let mut v = vec![format!(
            "Verified ({algorithm}): {} match · {} mismatch · {} skipped",
            self.matched, self.mismatched, self.skipped
        )];
        v.extend(self.notes.iter().cloned());
        v
    }
}

/// Appends lines to a UTF-16 LE log (robocopy's /UNILOG file, after robocopy has exited).
pub fn append_log(path: &Path, lines: &[String]) -> io::Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(path)?;
    let mut b = Vec::new();
    for l in lines {
        for u in l.encode_utf16().chain("\r\n".encode_utf16()) {
            b.extend_from_slice(&u.to_le_bytes());
        }
    }
    f.write_all(&b)
}

/// Handed to each check: counts bytes read (for progress) and carries the cancel flag.
pub struct Ctx<'a> {
    read: &'a AtomicU64,
    cancel: &'a AtomicBool,
}

impl Ctx<'_> {
    /// Streams a file through `f` in 1 MiB blocks. Stops with `Interrupted` when cancelled.
    pub fn read_file(&self, path: &Path, f: impl FnMut(&[u8])) -> io::Result<()> {
        self.read_from(File::open(path)?, f)
    }

    /// Like `read_file`, for a file the caller opened (e.g. with backup semantics).
    pub fn read_from(&self, mut file: File, mut f: impl FnMut(&[u8])) -> io::Result<()> {
        let mut buf = vec![0u8; BUF];
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let n = file.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            f(&buf[..n]);
            self.read.fetch_add(n as u64, Ordering::Relaxed);
        }
    }

    pub fn xxh3(&self, path: &Path) -> io::Result<u128> {
        let mut h = Xxh3::new();
        self.read_file(path, |b| h.update(b))?;
        Ok(h.digest128())
    }
}

/// Verifies `items` with `check` on up to `threads` workers (1..=8), emitting events into `sink`.
/// `reads_per_file`: how many times `check` reads each file (2 for source + destination), so
/// progress is reported in file bytes.
pub fn run<T: Sync>(
    algorithm: &'static str,
    items: &[Target<T>],
    reads_per_file: u64,
    threads: usize,
    sink: &mut dyn EventSink,
    cancel: &AtomicBool,
    check: impl Fn(&Target<T>, &Ctx) -> Verdict + Sync,
) -> Tally {
    let bytes: u64 = items.iter().map(|t| t.size).sum();
    sink.emit(EngineEvent::VerifyStarted { algorithm, files: items.len() as u64, bytes });
    let work = (bytes as u128) * (reads_per_file.max(1) as u128);
    let read = AtomicU64::new(0);
    let next = AtomicUsize::new(0);
    let mut tally = Tally::default();
    let (tx, rx) = mpsc::channel::<(usize, Verdict)>();

    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, 8).min(items.len().max(1)) {
            let tx = tx.clone();
            let (read, next, check) = (&read, &next, &check);
            scope.spawn(move || {
                let ctx = Ctx { read, cancel };
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let v = check(item, &ctx);
                    if cancel.load(Ordering::Relaxed) || tx.send((i, v)).is_err() {
                        break; // a verdict cut short by cancel is not reported
                    }
                }
            });
        }
        drop(tx);
        let progress = |sink: &mut dyn EventSink| {
            let done = if work == 0 { 0 } else { (read.load(Ordering::Relaxed) as u128 * bytes as u128 / work) as u64 };
            sink.emit(EngineEvent::VerifyProgress { bytes: done.min(bytes) });
        };
        loop {
            if sink.cancelled() {
                cancel.store(true, Ordering::Relaxed);
            }
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok((i, v)) => {
                    match v.outcome {
                        VerifyOutcome::Match => tally.matched += 1,
                        VerifyOutcome::Mismatch => tally.mismatched += 1,
                        VerifyOutcome::Skipped => tally.skipped += 1,
                    }
                    let it = &items[i];
                    if let Some(m) = &v.message {
                        let tag = if v.outcome == VerifyOutcome::Mismatch { "MISMATCH" } else { "Not verified" };
                        tally.notes.push(format!("{tag}: {} ({m})", it.path));
                    }
                    sink.emit(EngineEvent::Verified { path: it.path.clone(), size: it.size, outcome: v.outcome, message: v.message });
                    progress(sink);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => progress(sink),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tally.cancelled = cancel.load(Ordering::Relaxed);
    if !tally.cancelled {
        sink.emit(EngineEvent::VerifyProgress { bytes });
    }
    tally
}

fn mtime(m: &std::fs::Metadata) -> Option<SystemTime> {
    m.modified().ok()
}

fn differ(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).or_else(|_| b.duration_since(a)).map(|d| d > MTIME_SLACK).unwrap_or(true)
}

/// Local/UNC check: xxh3-128 of source and destination.
/// `timestamps_copied`: the copy set the destination's modified time from the source, so a
/// different time now means the source changed after the copy (skipped, not a mismatch).
pub fn compare_local(src: &Path, dst: &Path, timestamps_copied: bool, ctx: &Ctx) -> Verdict {
    let sm = match std::fs::metadata(src) {
        Ok(m) => m,
        Err(e) => return Verdict::skipped(format!("Source can't be read now: {e}")),
    };
    let dm = match std::fs::metadata(dst) {
        Ok(m) => m,
        Err(e) => return Verdict::mismatch(format!("Destination can't be read: {e}")),
    };
    if timestamps_copied {
        if let (Some(a), Some(b)) = (mtime(&sm), mtime(&dm)) {
            if differ(a, b) {
                return Verdict::skipped("Source changed after it was copied");
            }
        }
    }
    if sm.len() != dm.len() {
        return Verdict::mismatch(format!("Size differs: source {} bytes, destination {} bytes", sm.len(), dm.len()));
    }
    let a = match ctx.xxh3(src) {
        Ok(h) => h,
        Err(e) => return Verdict::skipped(format!("Source can't be read now: {e}")),
    };
    let b = match ctx.xxh3(dst) {
        Ok(h) => h,
        Err(e) => return Verdict::mismatch(format!("Destination can't be read: {e}")),
    };
    if a == b {
        Verdict::matched()
    } else {
        Verdict::mismatch(format!("{XXH3} differs: source {a:032x}, destination {b:032x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect {
        events: Vec<EngineEvent>,
    }
    impl EventSink for Collect {
        fn emit(&mut self, ev: EngineEvent) {
            self.events.push(ev);
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn write(p: &Path, data: &[u8]) {
        std::fs::write(p, data).unwrap();
    }

    #[test]
    fn local_match_mismatch_and_missing() {
        let t = tempfile::tempdir().unwrap();
        let (s, d) = (t.path().join("s"), t.path().join("d"));
        std::fs::create_dir_all(&s).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        let big: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        write(&s.join("same.bin"), &big);
        write(&d.join("same.bin"), &big);
        let mut flipped = big.clone();
        flipped[2_500_000] ^= 1;
        write(&s.join("flip.bin"), &big);
        write(&d.join("flip.bin"), &flipped);
        write(&s.join("gone.bin"), b"x");

        let items: Vec<Target<()>> = ["same.bin", "flip.bin", "gone.bin"]
            .iter()
            .map(|n| Target { path: s.join(n).to_string_lossy().into(), size: std::fs::metadata(s.join(n)).unwrap().len(), data: () })
            .collect();
        let mut sink = Collect::default();
        let cancel = AtomicBool::new(false);
        let tally = run(XXH3, &items, 2, 2, &mut sink, &cancel, |t, ctx| {
            let name = Path::new(&t.path).file_name().unwrap();
            compare_local(Path::new(&t.path), &d.join(name), false, ctx)
        });
        assert_eq!((tally.matched, tally.mismatched, tally.skipped, tally.cancelled), (1, 2, 0, false));
        assert_eq!(tally.notes.len(), 2);
        assert!(tally.notes.iter().all(|n| n.starts_with("MISMATCH: ")));
        let lines = tally.log_lines(XXH3);
        assert_eq!(lines[0], "Verified (xxh3-128): 1 match · 2 mismatch · 0 skipped");
        assert_eq!(lines.len(), 3);

        let log = t.path().join("r.log");
        std::fs::write(&log, [0xFF, 0xFE, b'a', 0, b'\r', 0, b'\n', 0]).unwrap();
        append_log(&log, &lines).unwrap();
        let raw = std::fs::read(&log).unwrap();
        let units: Vec<u16> = raw[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let text = String::from_utf16(&units).unwrap();
        assert!(text.starts_with("a\r\nVerified (xxh3-128): 1 match"));
        assert!(text.ends_with(")\r\n"));

        let verdict = |name: &str| {
            sink.events.iter().find_map(|e| match e {
                EngineEvent::Verified { path, outcome, message, .. } if path.ends_with(name) => Some((*outcome, message.clone())),
                _ => None,
            })
        };
        assert_eq!(verdict("same.bin"), Some((VerifyOutcome::Match, None)));
        let (o, m) = verdict("flip.bin").unwrap();
        assert_eq!(o, VerifyOutcome::Mismatch);
        assert!(m.unwrap().starts_with("xxh3-128 differs"));
        assert_eq!(verdict("gone.bin").unwrap().0, VerifyOutcome::Mismatch);
        assert!(matches!(sink.events.first(), Some(EngineEvent::VerifyStarted { files: 3, .. })));
        let total: u64 = items.iter().map(|t| t.size).sum();
        assert_eq!(sink.events.last(), Some(&EngineEvent::VerifyProgress { bytes: total }));
    }

    #[test]
    fn source_changed_after_copy_is_skipped() {
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        write(&a, b"new contents");
        write(&b, b"old contents");
        let old = SystemTime::now() - Duration::from_secs(3600);
        File::options().write(true).open(&b).unwrap().set_modified(old).unwrap();
        let (read, cancel) = (AtomicU64::new(0), AtomicBool::new(false));
        let ctx = Ctx { read: &read, cancel: &cancel };
        assert_eq!(compare_local(&a, &b, true, &ctx).outcome, VerifyOutcome::Skipped);
        assert_eq!(compare_local(&a, &b, false, &ctx).outcome, VerifyOutcome::Mismatch);
    }
}
