//! robocopy-backed engine.
//!
//! robocopy is started directly (no shell) with `/UNILOG:<file>`; the log is the only
//! lossless output: piped stdout with `/UNICODE` is a BOM followed by 8-bit console
//! code-page text, which turns Japanese/emoji names into `?`. The log file is tailed
//! while robocopy runs and fed to the streaming parser.
//!
//! With "Verify after copy", the files robocopy reports as copied are hashed (xxh3-128) on
//! both sides once robocopy has exited (see `engine::verify`).

pub mod args;
pub mod parser;

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::verify::{self, Target, Verdict};
use super::{EngineEvent, EngineOutcome, EngineRequest, EventSink, SyncEngine};
use crate::model::{JobDraft, RunKind};
use parser::{decode_stdout, Parser, Utf16Decoder};

#[derive(Default)]
pub struct RobocopyEngine;

#[cfg(windows)]
fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
fn no_window(_: &mut Command) {}

/// Bytes written by the process so far (GetProcessIoCounters.WriteTransferCount).
/// robocopy pre-allocates destination files at full size, so polling destination sizes
/// is useless; the process write counter measures data actually written.
#[cfg(windows)]
fn io_written(child: &std::process::Child) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, IO_COUNTERS};
    let mut c: IO_COUNTERS = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetProcessIoCounters(child.as_raw_handle() as _, &mut c) };
    (ok != 0).then_some(c.WriteTransferCount)
}
#[cfg(not(windows))]
fn io_written(_: &std::process::Child) -> Option<u64> {
    None
}

impl SyncEngine for RobocopyEngine {
    fn name(&self) -> &'static str {
        "robocopy"
    }

    fn command_line(&self, job: &JobDraft, kind: RunKind) -> String {
        args::display(job, kind)
    }

    fn reports_file_progress(&self, job: &JobDraft) -> bool {
        job.options.threads <= 1
    }

    fn run(&self, req: &EngineRequest, sink: &mut dyn EventSink) -> EngineOutcome {
        if req.kind != RunKind::Execute || !req.job.options.verify_after_copy {
            return self.run_copy(req, sink);
        }
        let mut track = Track { inner: sink, copied: Vec::new(), failed: HashSet::new() };
        let mut out = self.run_copy(req, &mut track);
        let Track { inner: sink, copied, failed } = track;
        // Verify what was copied unless the run was cancelled or robocopy hit a fatal error.
        if out.cancelled || out.exit_code.is_none_or(|c| !(0..16).contains(&c)) {
            return out;
        }
        let src_root = parser::norm_root(&args::clean_root(&req.job.source));
        let dst_root = PathBuf::from(args::clean_root(&req.job.destination));
        let mut seen = HashSet::new();
        let items: Vec<Target<Option<PathBuf>>> = copied
            .into_iter()
            .filter(|(p, _)| !failed.contains(p) && seen.insert(p.clone()))
            .map(|(path, size)| {
                let dst = relative_to(&path, &src_root).map(|rel| dst_root.join(rel));
                Target { path, size, data: dst }
            })
            .collect();
        let o = &req.job.options;
        let timestamps_copied = o.copy_attributes || o.copy_security;
        let threads = o.threads.clamp(1, 4) as usize;
        let tally = verify::run(verify::XXH3, &items, 2, threads, sink, &req.cancel, |t, ctx| match &t.data {
            Some(dst) => verify::compare_local(Path::new(&t.path), dst, timestamps_copied, ctx),
            None => Verdict::skipped("Path is outside the source folder"),
        });
        out.cancelled |= tally.cancelled;
        let _ = verify::append_log(&req.log_path, &tally.log_lines(verify::XXH3));
        out
    }
}

/// Forwards events and remembers which files robocopy copied or failed (for verification).
struct Track<'a> {
    inner: &'a mut dyn EventSink,
    copied: Vec<(String, u64)>,
    failed: HashSet<String>,
}

impl EventSink for Track<'_> {
    fn emit(&mut self, ev: EngineEvent) {
        match &ev {
            EngineEvent::FileCompleted { path, size } => self.copied.push((path.clone(), *size)),
            EngineEvent::Failed { path, .. } => {
                self.failed.insert(path.clone());
            }
            _ => {}
        }
        self.inner.emit(ev);
    }
    fn cancelled(&self) -> bool {
        self.inner.cancelled()
    }
}

/// `path` below `root` (a `norm_root`: lower-case, trailing backslash), compared case-insensitively.
fn relative_to<'p>(path: &'p str, root: &str) -> Option<&'p str> {
    let n = root.len();
    let head = path.get(..n)?;
    (head.to_lowercase() == root).then(|| &path[n..])
}

impl RobocopyEngine {
    fn run_copy(&self, req: &EngineRequest, sink: &mut dyn EventSink) -> EngineOutcome {
        let mut out = EngineOutcome::default();
        if let Some(dir) = req.log_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::remove_file(&req.log_path);
        let log = req.log_path.to_string_lossy().to_string();
        let argv = args::build_args(&req.job, req.kind, Some(&log));

        let mut cmd = Command::new("robocopy");
        cmd.args(&argv).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        no_window(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                out.error = Some(format!("Could not start robocopy: {e}"));
                return out;
            }
        };
        // Drain stdout on a thread so the pipe never blocks robocopy.
        let mut stdout = child.stdout.take().unwrap();
        let stdout_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = stdout.read_to_end(&mut v);
            v
        });

        let roots = [args::clean_root(&req.job.source), args::clean_root(&req.job.destination)];
        let mut parser = Parser::new(&[roots[0].as_str(), roots[1].as_str()], req.kind == RunKind::Execute);
        let mut dec = Utf16Decoder::default();
        let mut file: Option<File> = None;
        let mut pos: u64 = 0;
        let mut buf = vec![0u8; 256 * 1024];
        let started = Instant::now();

        let mut pump = |file: &mut Option<File>, pos: &mut u64, parser: &mut Parser, sink: &mut dyn EventSink| {
            if file.is_none() {
                *file = File::open(&req.log_path).ok();
            }
            let Some(f) = file.as_mut() else { return };
            if f.seek(SeekFrom::Start(*pos)).is_err() {
                return;
            }
            loop {
                match f.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        *pos += n as u64;
                        let text = dec.decode(&buf[..n]);
                        for ev in parser.feed(&text) {
                            sink.emit(ev);
                        }
                    }
                }
            }
        };

        let live = req.kind == RunKind::Execute;
        let mut last_io = Instant::now();
        let status = loop {
            pump(&mut file, &mut pos, &mut parser, sink);
            if live && last_io.elapsed() >= Duration::from_millis(300) {
                last_io = Instant::now();
                if let Some(w) = io_written(&child) {
                    // Exclude robocopy's own log writes (UTF-16 log of the listing).
                    sink.emit(EngineEvent::IoWritten(w.saturating_sub(pos)));
                }
            }
            if req.cancel.load(Ordering::Relaxed) || sink.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                out.cancelled = true;
                break None;
            }
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) => std::thread::sleep(Duration::from_millis(if started.elapsed() < Duration::from_secs(2) { 40 } else { 120 })),
                Err(e) => {
                    out.error = Some(format!("Lost track of robocopy: {e}"));
                    let _ = child.kill();
                    break None;
                }
            }
        };
        pump(&mut file, &mut pos, &mut parser, sink);
        let stdout_bytes = stdout_thread.join().unwrap_or_default();

        // Fatal errors (bad switches, missing privilege) can go to stdout only.
        if parser.lines == 0 && !stdout_bytes.is_empty() {
            let text = decode_stdout(&stdout_bytes);
            for ev in parser.feed(&text) {
                sink.emit(ev);
            }
        }
        let fatal_detail = parser.take_fatal_detail();
        let has_summary = parser.has_summary();
        let unknown = parser.unknown_labels;
        for ev in parser.finish() {
            if let EngineEvent::Fatal(_) = ev {
                continue; // reported via outcome.error with detail
            }
            sink.emit(ev);
        }

        if let Some(s) = status {
            let code = s.code().unwrap_or(-1);
            out.exit_code = Some(code);
            out.exit_flags = args::exit_flags(code);
            if code >= 16 || (code < 0 && !out.cancelled) {
                out.error = Some(fatal_detail.clone().unwrap_or_else(|| {
                    let tail = decode_stdout(&stdout_bytes);
                    let first = tail.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("robocopy reported a fatal error").to_string();
                    format!("robocopy exit {code}: {first}")
                }));
            } else if !has_summary && !out.cancelled {
                out.warnings.push("robocopy ended without printing its summary table; totals are computed from the file list.".into());
            }
        }
        if let (None, Some(f)) = (&out.error, &fatal_detail) {
            out.error = Some(f.clone());
        }
        if unknown > 0 {
            out.warnings.push(format!("{unknown} output lines had unrecognized labels (non-English robocopy?). Totals come from the summary table."));
        }
        out
    }
}
