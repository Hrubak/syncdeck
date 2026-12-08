//! Sync engine abstraction. The app talks to `SyncEngine`; `router::EngineRouter` picks
//! the implementation per job: robocopy for local/UNC paths (the default), the Graph
//! engine for SharePoint destinations. Another engine only has to emit `EngineEvent`s
//! and honor the cancel flag.

pub mod robocopy;
pub mod router;
pub mod sharepoint;
pub mod verify;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::model::{ActionClass, JobDraft, RunKind, Totals};

/// Everything an engine reports while running. Order matters per file:
/// `Item` (classified) -> `FileStarted` -> `FileProgress`* -> `FileCompleted` | `Failed`.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    /// A classified action (listed in preview, or discovered while executing).
    Item { cls: ActionClass, path: String, size: u64 },
    /// Execute: the copy of this file started.
    FileStarted { path: String, size: u64, cls: ActionClass },
    /// Execute: engine-reported progress of an in-flight file (0..1).
    FileProgress { path: String, size: u64, fraction: f64 },
    /// Execute: file copied successfully.
    FileCompleted { path: String, size: u64 },
    /// An error occurred (the engine may retry).
    Error { path: String, code: u32, operation: String },
    /// System message text for the preceding error.
    ErrorMessage { path: String, message: String },
    /// Retries for a file were exhausted.
    RetryLimit,
    /// Final failure for a path (after retries). `cls` is the intended action, if known.
    Failed { path: String, size: u64, cls: Option<ActionClass>, code: u32, message: String },
    /// Execute: cumulative data bytes written by the engine so far (live throughput
    /// fallback when per-file progress is not reported, e.g. robocopy /MT).
    IoWritten(u64),
    /// A source folder was compared; `files` is the number of source files in it
    /// (after filters). Summed over a run these equal the engine's Dirs/Files totals,
    /// so they give live "how much has been checked" feedback during long scans.
    DirScanned { path: String, files: u64 },
    /// Engine totals (authoritative counts).
    Summary { dirs: Totals, files: Totals, bytes: Totals },
    /// The run could not proceed.
    Fatal(String),
    /// Execute: post-copy verification of `files` copied files (`bytes` of file data) begins.
    VerifyStarted { algorithm: &'static str, files: u64, bytes: u64 },
    /// Execute: cumulative file bytes verified so far.
    VerifyProgress { bytes: u64 },
    /// Execute: verdict for one copied file (`path` as in `FileCompleted`).
    Verified { path: String, size: u64, outcome: VerifyOutcome, message: Option<String> },
}

/// Result of verifying one copied file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyOutcome {
    /// Source and destination hashes are equal.
    Match,
    /// Hashes differ, or the destination is missing or unreadable. Fails the run.
    Mismatch,
    /// Not compared (no remote hash, source changed or unreadable). Does not fail the run.
    Skipped,
}

pub trait EventSink: Send {
    fn emit(&mut self, ev: EngineEvent);
    /// Lets the engine poll whether to stop.
    fn cancelled(&self) -> bool;
}

pub struct EngineRequest {
    pub job: JobDraft,
    pub kind: RunKind,
    /// Where the engine writes its raw log.
    pub log_path: PathBuf,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Default)]
pub struct EngineOutcome {
    pub exit_code: Option<i32>,
    pub exit_flags: Vec<String>,
    pub cancelled: bool,
    /// Fatal error (nothing or not everything could run).
    pub error: Option<String>,
    /// Non-fatal diagnostics (e.g. unrecognized output lines).
    pub warnings: Vec<String>,
}

pub trait SyncEngine: Send + Sync {
    fn name(&self) -> &'static str;
    /// Human-readable command line (for display and logs).
    fn command_line(&self, job: &JobDraft, kind: RunKind) -> String;
    /// Run synchronously on the calling thread, emitting events into `sink`.
    fn run(&self, req: &EngineRequest, sink: &mut dyn EventSink) -> EngineOutcome;
    /// Whether per-file progress percentages are expected for this job.
    fn reports_file_progress(&self, job: &JobDraft) -> bool;
}
