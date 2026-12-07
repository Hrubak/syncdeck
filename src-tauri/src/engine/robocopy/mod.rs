//! robocopy-backed engine.
//!
//! robocopy is started directly (no shell) with `/UNILOG:<file>`; the log is the only
//! lossless output: piped stdout with `/UNICODE` is a BOM followed by 8-bit console
//! code-page text, which turns Japanese/emoji names into `?`. The log file is tailed
//! while robocopy runs and fed to the streaming parser.

pub mod args;
pub mod parser;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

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
