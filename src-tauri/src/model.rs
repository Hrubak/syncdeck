//! Domain types shared with the UI (serde camelCase mirrors src/lib/types.ts).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    Copy,
    Mirror,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunKind {
    Preview,
    Execute,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Running,
    Success,
    Warning,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LogLevel {
    Summary,
    Files,
    Verbose,
}

/// Classification of one action. Discriminants are stable (stored in SQLite).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum ActionClass {
    New = 0,
    Newer = 1,
    Changed = 2,
    Older = 3,
    Extra = 4,
    Failed = 5,
    NewDir = 6,
    ExtraDir = 7,
    /// Same size and timestamp, different NTFS change time (robocopy "Modified").
    /// Compared only with /COPY:...S or ...O (security/owner) or /IM; then copied in full.
    Modified = 8,
    /// Copied, but post-copy verification found different content (or an unreadable destination).
    Mismatch = 9,
}

impl ActionClass {
    pub const ALL: [ActionClass; 10] = [
        ActionClass::New,
        ActionClass::Newer,
        ActionClass::Changed,
        ActionClass::Older,
        ActionClass::Extra,
        ActionClass::Failed,
        ActionClass::NewDir,
        ActionClass::ExtraDir,
        ActionClass::Modified,
        ActionClass::Mismatch,
    ];
    pub fn from_u8(v: u8) -> Option<Self> {
        Self::ALL.get(v as usize).copied()
    }
    /// Files that will be (or were) transferred.
    pub fn is_copy(self) -> bool {
        matches!(self, ActionClass::New | ActionClass::Newer | ActionClass::Changed | ActionClass::Older | ActionClass::Modified)
    }
    pub fn is_dir(self) -> bool {
        matches!(self, ActionClass::NewDir | ActionClass::ExtraDir)
    }
    /// Classes that are always persisted, even for huge runs.
    pub fn always_persist(self) -> bool {
        matches!(self, ActionClass::Extra | ActionClass::Failed | ActionClass::ExtraDir | ActionClass::Mismatch)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Filters {
    pub include_masks: Vec<String>,
    pub exclude_files: Vec<String>,
    pub exclude_dirs: Vec<String>,
    pub exclude_hidden: bool,
    pub exclude_system: bool,
    pub exclude_system_folders: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub copy_attributes: bool,
    pub copy_security: bool,
    pub backup_mode: bool,
    pub retries: u32,
    pub wait_seconds: u32,
    pub threads: u32,
    pub log_level: LogLevel,
    /// After the copy, hash every copied file on both sides and compare (robocopy: xxh3-128;
    /// SharePoint: QuickXorHash against the value Graph stores). Off by default.
    #[serde(default)]
    pub verify_after_copy: bool,
    /// SharePoint jobs only: read the source with SeBackupPrivilege and backup semantics, so
    /// files and folders whose ACLs deny this account can still be read. Read-only; nothing on
    /// the source changes. Separate from `backup_mode` (robocopy /ZB). Off by default.
    #[serde(default)]
    pub sp_backup_read: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ScheduleKind {
    None,
    Interval,
    Daily,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub kind: ScheduleKind,
    pub interval_minutes: u32,
    pub daily_time: String,
    #[serde(default)]
    pub days: Vec<u32>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobDraft {
    /// Only read from the UI; the persisted id lives on `Job`.
    #[serde(default, skip_serializing)]
    pub id: Option<String>,
    pub name: String,
    pub source: String,
    pub destination: String,
    pub mode: SyncMode,
    pub filters: Filters,
    pub options: Options,
    pub schedule: Schedule,
    /// Set when the destination is a SharePoint library folder (Graph engine).
    /// `destination` then holds the folder's web URL, for display.
    #[serde(default)]
    pub sharepoint: Option<SpTarget>,
}

impl JobDraft {
    pub fn is_sharepoint(&self) -> bool {
        self.sharepoint.is_some()
    }
}

/// A SharePoint location: site -> document library (drive) -> folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpTarget {
    /// Connection (auth profile) used to reach the tenant.
    pub profile_id: String,
    pub site_id: String,
    pub site_name: String,
    pub drive_id: String,
    pub drive_name: String,
    /// driveItem id of the target folder ("root" for the library root).
    pub folder_id: String,
    /// Folder path inside the library, "" for the root, "/"-separated.
    pub folder_path: String,
    pub web_url: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SpAuthMode {
    /// Signed-in user (authorization code + PKCE, loopback redirect).
    Delegated,
    /// App-only (client credentials, client secret in Credential Manager).
    ClientCredentials,
}

/// An Entra ID app registration used to reach a tenant. Secrets and tokens are not
/// part of this struct: they live in Windows Credential Manager.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpProfile {
    pub id: String,
    pub label: String,
    pub tenant: String,
    pub client_id: String,
    pub mode: SpAuthMode,
    /// Display only: who signed in (delegated) or "app-only".
    #[serde(default)]
    pub account: Option<String>,
    /// Derived on read: a refresh token or client secret is stored.
    #[serde(default)]
    pub has_credential: bool,
}

/// Saved credentials for one `\\server\share`. The password is not part of this struct:
/// it lives in Windows Credential Manager (`smb::password_target`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SmbCredential {
    pub id: String,
    /// Normalized, lower-case `\\server\share`.
    pub root: String,
    /// `DOMAIN\user`, `NAS\user` or `user@domain`.
    pub username: String,
    /// Derived on read: a password is stored.
    #[serde(default)]
    pub has_password: bool,
}

/// Add/edit form for an `SmbCredential`. `password` None or empty keeps the stored one.
/// `Debug` is written by hand so the password can never end up in a log.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmbCredentialInput {
    pub id: Option<String>,
    pub root: String,
    pub username: String,
    pub password: Option<String>,
}

impl std::fmt::Debug for SmbCredentialInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmbCredentialInput")
            .field("id", &self.id)
            .field("root", &self.root)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpNode {
    pub id: String,
    pub name: String,
    pub web_url: String,
    /// Sites: description or URL; drives: "Document library"; folders: child count.
    pub detail: Option<String>,
    pub has_children: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(flatten)]
    pub draft: JobDraft,
    pub id: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub last_run: Option<RunSummary>,
    #[serde(default)]
    pub last_preview: Option<RunSummary>,
    #[serde(default)]
    pub next_run_at: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClassStat {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClassStats {
    pub new: ClassStat,
    pub newer: ClassStat,
    pub changed: ClassStat,
    pub older: ClassStat,
    pub extra: ClassStat,
    pub failed: ClassStat,
    pub new_dir: ClassStat,
    pub extra_dir: ClassStat,
    #[serde(default)]
    pub modified: ClassStat,
    #[serde(default)]
    pub mismatch: ClassStat,
}

impl ClassStats {
    pub fn get_mut(&mut self, c: ActionClass) -> &mut ClassStat {
        match c {
            ActionClass::New => &mut self.new,
            ActionClass::Newer => &mut self.newer,
            ActionClass::Changed => &mut self.changed,
            ActionClass::Older => &mut self.older,
            ActionClass::Extra => &mut self.extra,
            ActionClass::Failed => &mut self.failed,
            ActionClass::NewDir => &mut self.new_dir,
            ActionClass::ExtraDir => &mut self.extra_dir,
            ActionClass::Modified => &mut self.modified,
            ActionClass::Mismatch => &mut self.mismatch,
        }
    }
    pub fn get(&self, c: ActionClass) -> ClassStat {
        match c {
            ActionClass::New => self.new,
            ActionClass::Newer => self.newer,
            ActionClass::Changed => self.changed,
            ActionClass::Older => self.older,
            ActionClass::Extra => self.extra,
            ActionClass::Failed => self.failed,
            ActionClass::NewDir => self.new_dir,
            ActionClass::ExtraDir => self.extra_dir,
            ActionClass::Modified => self.modified,
            ActionClass::Mismatch => self.mismatch,
        }
    }
    pub fn add(&mut self, c: ActionClass, bytes: u64) {
        let s = self.get_mut(c);
        s.files += 1;
        s.bytes += bytes;
    }
    pub fn copy_totals(&self) -> ClassStat {
        let mut t = ClassStat::default();
        for c in [ActionClass::New, ActionClass::Newer, ActionClass::Changed, ActionClass::Older, ActionClass::Modified] {
            let s = self.get(c);
            t.files += s.files;
            t.bytes += s.bytes;
        }
        t
    }
}

/// One row of robocopy's summary table.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub total: u64,
    pub copied: u64,
    pub skipped: u64,
    pub mismatch: u64,
    pub failed: u64,
    pub extras: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpeedSample {
    pub t: f64,
    pub bps: f64,
    pub bytes: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ItemsStored {
    All,
    Partial,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub id: String,
    pub job_id: String,
    pub job_name: String,
    pub kind: RunKind,
    pub mode: SyncMode,
    pub status: RunStatus,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub duration_sec: f64,
    pub exit_code: Option<i32>,
    pub exit_flags: Vec<String>,
    pub by_class: ClassStats,
    pub dirs: Totals,
    pub files: Totals,
    pub bytes: Totals,
    pub bytes_planned: u64,
    pub bytes_done: u64,
    pub files_planned: u64,
    pub files_done: u64,
    pub avg_bps: f64,
    pub peak_bps: f64,
    pub speed_samples: Vec<SpeedSample>,
    pub items_stored: ItemsStored,
    pub command_line: String,
    pub error: Option<String>,
    pub log_path: Option<String>,
    /// Post-copy verification results; `None` when the job does not verify.
    #[serde(default)]
    pub verify: Option<VerifySummary>,
}

/// Post-copy verification totals (live in `Progress`, final in `RunSummary`).
/// `bytes_*` count file bytes once, though robocopy jobs read each file twice.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VerifySummary {
    /// "xxh3-128" or "quickXorHash".
    pub algorithm: String,
    pub files_total: u64,
    /// Hashes matched.
    pub files_verified: u64,
    /// Hashes differed, or the destination could not be read. Fails the run.
    pub files_mismatched: u64,
    /// Not compared (e.g. SharePoint had no hash yet, source changed or unreadable).
    pub files_skipped: u64,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub duration_sec: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActionItem {
    pub cls: ActionClass,
    pub path: String,
    pub size: u64,
    pub error: Option<u32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemQuery {
    pub classes: Vec<ActionClass>,
    pub search: String,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemPage {
    pub total: usize,
    pub items: Vec<ActionItem>,
    pub partial: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderStat {
    pub folder: String,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ClassCounts {
    pub new: u64,
    pub newer: u64,
    pub changed: u64,
    pub older: u64,
    pub extra: u64,
    pub failed: u64,
    pub new_dir: u64,
    pub extra_dir: u64,
    pub modified: u64,
    pub mismatch: u64,
}

impl ClassCounts {
    pub fn inc(&mut self, c: ActionClass) {
        match c {
            ActionClass::New => self.new += 1,
            ActionClass::Newer => self.newer += 1,
            ActionClass::Changed => self.changed += 1,
            ActionClass::Older => self.older += 1,
            ActionClass::Extra => self.extra += 1,
            ActionClass::Failed => self.failed += 1,
            ActionClass::NewDir => self.new_dir += 1,
            ActionClass::ExtraDir => self.extra_dir += 1,
            ActionClass::Modified => self.modified += 1,
            ActionClass::Mismatch => self.mismatch += 1,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub run_id: String,
    pub job_id: String,
    pub kind: RunKind,
    pub phase: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub current_file: String,
    pub current_file_size: u64,
    pub current_file_pct: f64,
    pub bps: f64,
    pub eta_sec: Option<f64>,
    pub elapsed_sec: f64,
    pub counts: ClassCounts,
    pub failed: u64,
    pub samples: Vec<SpeedSample>,
    /// Scan feedback: source folders and files compared so far, and the folder being compared.
    pub dirs_scanned: u64,
    pub files_scanned: u64,
    pub current_dir: String,
    /// Folder/file totals of the last completed run with the same command line, if any:
    /// lets the UI show scan progress as a percentage.
    pub expected_dirs: Option<u64>,
    pub expected_files: Option<u64>,
    /// Set once post-copy verification starts.
    pub verify: Option<VerifySummary>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunFinished {
    pub run_id: String,
    pub job_id: String,
    pub summary: RunSummary,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathInfo {
    pub exists: bool,
    pub is_unc: bool,
    pub message: Option<String>,
}

/// App-wide preferences (stored in the `settings` table). Mirrors `AppSettings` in types.ts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    /// Closing the window hides it to the tray; schedules keep running.
    pub run_in_background: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings { run_in_background: true }
    }
}

/// Overrides of the cutover checklist. Every step is derived: "Seed complete" from the linked
/// job's last run, "DFSR healthy" from the last DFSR check, "Share created on new server" from
/// the last share preview, "Namespace on new target" and "Old
/// target removed" from the last namespace check, "No drive maps to old server" and "No
/// redirects/shortcuts to old server" from the last GPO check (see `checklist` in
/// src/lib/migration.ts).
/// Each override is None (follow the check) or Some(v) (forced on or off by the user).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "ChecklistStored")]
pub struct MigrationChecklist {
    pub dfsr_healthy_override: Option<bool>,
    pub share_created_override: Option<bool>,
    pub namespace_on_new_target_override: Option<bool>,
    pub old_target_removed_override: Option<bool>,
    pub no_old_drive_maps_override: Option<bool>,
    pub no_old_gpo_paths_override: Option<bool>,
}

/// Stored shape, including the earlier manual ticks (`dfsrHealthy` from slices 1-2,
/// `namespaceOnNewTarget` and `oldTargetRemoved` from slices 1-3). A tick becomes a forced "on"
/// so nothing un-ticks after an upgrade; an unticked box becomes "follow the check".
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ChecklistStored {
    dfsr_healthy_override: Option<bool>,
    share_created_override: Option<bool>,
    namespace_on_new_target_override: Option<bool>,
    old_target_removed_override: Option<bool>,
    no_old_drive_maps_override: Option<bool>,
    no_old_gpo_paths_override: Option<bool>,
    dfsr_healthy: bool,
    namespace_on_new_target: bool,
    old_target_removed: bool,
}

impl From<ChecklistStored> for MigrationChecklist {
    fn from(s: ChecklistStored) -> Self {
        let tick = |v: bool| if v { Some(true) } else { None };
        MigrationChecklist {
            dfsr_healthy_override: s.dfsr_healthy_override.or(tick(s.dfsr_healthy)),
            share_created_override: s.share_created_override,
            namespace_on_new_target_override: s.namespace_on_new_target_override.or(tick(s.namespace_on_new_target)),
            old_target_removed_override: s.old_target_removed_override.or(tick(s.old_target_removed)),
            no_old_drive_maps_override: s.no_old_drive_maps_override,
            no_old_gpo_paths_override: s.no_old_gpo_paths_override,
        }
    }
}

/// What the UI edits. Mirrors `MigrationDraft` in types.ts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationDraft {
    /// Only read from the UI; the persisted id lives on `Migration`.
    #[serde(default, skip_serializing)]
    pub id: Option<String>,
    pub name: String,
    /// Old file server share, UNC (\oldfs\Projects).
    pub source_share: String,
    /// Folder on this (new) server that becomes the replicated folder.
    pub target_path: String,
    /// DFS namespace folder (\corp.local\files\Projects). Read by the namespace check.
    #[serde(default)]
    pub namespace_path: Option<String>,
    /// Ordinary job that pre-seeds the target.
    #[serde(default)]
    pub seed_job_id: Option<String>,
    #[serde(default)]
    pub checklist: MigrationChecklist,
}

/// A file server migration (DFS based). Not a job type: it links one.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Migration {
    #[serde(flatten)]
    pub draft: MigrationDraft,
    pub id: String,
    pub created_at: String,
    pub updated_at: String,
    /// Last DFSR health check (slice 3). Written only by `dfsr::migration_dfsr_health`;
    /// `save_migration` keeps it.
    #[serde(default)]
    pub dfsr_health: Option<DfsrReport>,
    /// Last DFS namespace check (slice 4). Written only by `dfsn::migration_namespace_check`;
    /// `save_migration` keeps it.
    #[serde(default)]
    pub namespace_report: Option<NamespaceReport>,
    /// Last GPO check: drive maps (slice 5), shortcuts and folder redirection (slice 6). Written
    /// only by `gpo::migration_gpo_drive_check`; `save_migration` keeps it.
    #[serde(default)]
    pub gpo_drive_report: Option<GpoDriveReport>,
    /// Last share preview (slice 7, read-only). Written only by `share.rs`; `save_migration` keeps it.
    #[serde(default)]
    pub share_plan: Option<SharePlan>,
    /// The share Syncdeck created for this migration (slice 7). Rollback reads only this record.
    /// Written only by `share.rs`; `save_migration` keeps it.
    #[serde(default)]
    pub share_action: Option<ShareAction>,
    /// Last namespace change preview (slice 8, read-only). Written only by `dfsn::switch`;
    /// `save_migration` keeps it.
    #[serde(default)]
    pub namespace_plan: Option<NamespacePlan>,
    /// Namespace target changes Syncdeck made (slice 8), oldest first. Undo reads only this list.
    /// Written only by `dfsn::switch`; `save_migration` keeps it.
    #[serde(default)]
    pub namespace_actions: Vec<NamespaceAction>,
}

// ---- Namespace target changes (migration slice 8). Mirrors types.ts. ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NamespaceActionKind {
    /// Added `\\this server\share` as a folder target.
    #[default]
    AddTarget,
    /// Set an Offline target on this server Online.
    BringOnline,
    /// Set the old server's Online target(s) Offline.
    TakeOldOffline,
    /// Removed the old server's Offline target(s) from the folder (slice 9).
    RemoveOldTargets,
}

/// One target a change touched, and its state before and after.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceActionTarget {
    pub target_path: String,
    /// None for a target Syncdeck added.
    pub previous_state: Option<String>,
    /// "Removed" for a target Syncdeck removed.
    pub new_state: String,
    /// Removed targets only: the referral priority read right before removal, exactly as
    /// Get-DfsnFolderTarget returned it, so undo re-adds the target as it was.
    pub priority_class: Option<String>,
    pub priority_rank: Option<i64>,
}

/// An old-server target the preview would remove (slice 9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemovableTarget {
    pub target_path: String,
    pub state: String,
    pub priority_class: Option<String>,
    pub priority_rank: Option<i64>,
    /// When Syncdeck took it offline (its active take-offline record), else None (by hand).
    pub offline_since: Option<String>,
}

/// A namespace change Syncdeck made. Undo touches only these targets, and only if they still
/// look the way Syncdeck left them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceAction {
    pub kind: NamespaceActionKind,
    /// The server Syncdeck ran on.
    pub computer: String,
    pub namespace_path: String,
    pub targets: Vec<NamespaceActionTarget>,
    /// The preview it applied.
    pub fingerprint: String,
    pub done_at: String,
    /// Windows account that made the change (DOMAIN\user).
    pub done_by: String,
    /// What undo would run, for display.
    pub undo_commands: Vec<String>,
    pub undone_at: Option<String>,
    pub undone_by: Option<String>,
    /// Set when undo found nothing left to change, or skipped a target.
    pub undo_note: Option<String>,
}

impl NamespaceAction {
    /// Made and not undone.
    pub fn active(&self) -> bool {
        self.undone_at.is_none()
    }
}

/// Raw from ps/dfsn.ps1 when a share name was given: that share on this server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlannedShare {
    pub name: String,
    pub path: Option<String>,
    pub error: Option<String>,
}

/// Preview of the namespace changes: built by `dfsn::switch::build_plan` from a fresh namespace
/// check (stored as `Migration.namespace_report` at the same time). Read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespacePlan {
    pub computer: String,
    pub namespace_path: String,
    pub old_server: String,
    pub target_path: String,
    /// The share on this server: Syncdeck's share record, else the last share preview that found it.
    pub share_name: Option<String>,
    /// `checked_at` of the namespace check this plan was built from.
    pub report_checked_at: String,
    // Add the new target.
    /// Matches the old target's naming style (short name or FQDN).
    pub suggested_target_path: String,
    /// What would be added (the suggestion, or the path the user typed).
    pub new_target_path: String,
    /// Online or Offline.
    pub new_target_state: String,
    pub new_target_state_reason: String,
    pub can_add: bool,
    pub add_blockers: Vec<String>,
    pub add_command: String,
    // Bring an Offline target on this server Online.
    pub online_target: Option<String>,
    pub can_bring_online: bool,
    pub online_blockers: Vec<String>,
    pub online_command: String,
    // Take the old server's target(s) offline.
    pub old_online_targets: Vec<String>,
    pub can_take_old_offline: bool,
    pub offline_blockers: Vec<String>,
    pub offline_commands: Vec<String>,
    // Remove the old server's Offline target(s) (slice 9).
    pub remove_targets: Vec<RemovableTarget>,
    pub can_remove_old: bool,
    pub remove_blockers: Vec<String>,
    /// Allowed, but worth reading first (a target taken offline by hand: no soak time known).
    pub remove_warnings: Vec<String>,
    pub remove_commands: Vec<String>,
    pub notes: Vec<String>,
    /// Changes when anything a change depends on changes; a change refuses a stale preview.
    pub fingerprint: String,
    pub checked_at: String,
}

// ---- Share on the new server (migration slice 7). Mirrors types.ts. ----

/// Where the new share's permissions come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SharePermissionMode {
    /// The old share's allow entries that resolve on this server.
    #[default]
    Copy,
    /// One entry: Authenticated Users, Full Control (NTFS does the rest).
    AuthenticatedUsers,
}

/// A share permission level `New-SmbShare` can grant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShareRight {
    #[default]
    Read,
    Change,
    Full,
}

/// One share permission entry as read (old share, or an existing share on this server).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareAccessRaw {
    /// Name as the server lists it (CORP\Projects-RW, Everyone, OLDFS\Scanners).
    pub account: String,
    /// The account's SID as resolved on this server; None when it does not resolve here.
    pub sid: Option<String>,
    /// Full, Change, Read or Custom.
    pub right: String,
    pub allow: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareGrant {
    pub account: String,
    /// Resolved again to a local name by the apply script (works on non-English Windows).
    pub sid: Option<String>,
    pub right: ShareRight,
}

/// An old share entry that is not copied, and why.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SkippedGrant {
    pub account: String,
    pub right: String,
    pub reason: String,
}

/// Settings of a share (old share, or one on this server).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareSettings {
    pub name: String,
    pub path: Option<String>,
    pub description: Option<String>,
    /// AccessBased or Unrestricted; None when not readable (Win32_Share on older servers).
    pub folder_enumeration_mode: Option<String>,
    /// Manual, Documents, Programs, None, BranchCache; None when not readable.
    pub caching_mode: Option<String>,
}

/// A share on this server with the planned name or on the target folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExistingShare {
    #[serde(flatten)]
    pub settings: ShareSettings,
    pub access: Vec<ShareAccessRaw>,
    /// Connected users (Get-SmbShare CurrentUsers); None when not readable.
    pub current_users: Option<i64>,
    /// Open files under the share's path (Get-SmbOpenFile); None when not readable.
    pub open_files: Option<i64>,
}

/// Preview of the share to create on this server: result of ps/share_plan.ps1 (read-only) plus
/// what `share::finish` works out. Stored on the migration; drives the "Share created" step.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SharePlan {
    /// This server's computer name.
    pub computer: String,
    /// The migration's source share and target folder when the preview ran.
    pub source_share: String,
    pub target_path: String,
    /// Requested name and permission mode.
    pub share_name: String,
    pub permission_mode: SharePermissionMode,
    /// PowerShell itself failed or timed out: nothing below was read.
    pub error: Option<String>,
    // Raw from the script:
    pub elevated: bool,
    pub target_exists: bool,
    pub source: Option<ShareSettings>,
    /// "Get-SmbShare" or "Win32_Share".
    pub source_method: Option<String>,
    pub source_error: Option<String>,
    pub source_access: Vec<ShareAccessRaw>,
    pub existing: Vec<ExistingShare>,
    pub existing_error: Option<String>,
    // Set by `share::finish`:
    pub description: Option<String>,
    pub folder_enumeration_mode: String,
    pub caching_mode: String,
    pub grants: Vec<ShareGrant>,
    pub skipped: Vec<SkippedGrant>,
    /// Things worth knowing that do not block (defaults used, settings not copied).
    pub notes: Vec<String>,
    /// Why the share cannot be created now; empty = can create.
    pub blockers: Vec<String>,
    pub can_create: bool,
    /// A share with this name already exists on this server at the target folder.
    pub share_ready: bool,
    pub ready_reasons: Vec<String>,
    /// The PowerShell the apply script runs, for display (values go in as data, not as text).
    pub command: String,
    /// Changes when anything the create depends on changes; create refuses a stale preview.
    pub fingerprint: String,
    pub checked_at: String,
}

/// What Syncdeck created on this server for the migration. Rollback removes only this share.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareAction {
    pub computer: String,
    pub share_name: String,
    pub path: String,
    pub description: Option<String>,
    pub folder_enumeration_mode: String,
    pub caching_mode: String,
    pub permission_mode: SharePermissionMode,
    pub grants: Vec<ShareGrant>,
    /// The preview it applied.
    pub fingerprint: String,
    pub created_at: String,
    /// Windows account that ran the create (DOMAIN\user).
    pub created_by: String,
    pub removed_at: Option<String>,
    pub removed_by: Option<String>,
    /// Set when the share was already gone at rollback.
    pub remove_note: Option<String>,
}

impl ShareAction {
    /// Created and not rolled back.
    pub fn active(&self) -> bool {
        self.removed_at.is_none()
    }
}

// ---- DFSR health report (migration slice 3). Mirrors types.ts. ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DfsrErrorCode {
    /// The DFSR PowerShell module (RSAT-DFS-Mgmt-Con) is not installed.
    ModuleMissing,
    /// Memberships could not be read (not domain-joined, no DC, rights).
    QueryFailed,
    /// No replicated folder on this server has the migration's target path.
    NoReplicatedFolder,
    /// PowerShell itself failed or timed out.
    #[default]
    ScriptFailed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DfsrError {
    pub code: DfsrErrorCode,
    pub message: String,
}

/// `DfsrReplicatedFolderInfo.State` (root\MicrosoftDFS): 0..=5.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DfsrState {
    Uninitialized,
    Initialized,
    InitialSync,
    AutoRecovery,
    Normal,
    InError,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DfsrMemberRole {
    /// This (new) server.
    This,
    /// The migration's old server.
    Old,
    #[default]
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DfsrMember {
    pub computer: String,
    pub content_path: Option<String>,
    pub enabled: bool,
    pub read_only: bool,
    pub primary_member: bool,
    /// Set by `dfsr::finish`.
    pub role: DfsrMemberRole,
}

/// A DFSR connection between the old server and this one (AD configuration).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DfsrConnection {
    pub source: String,
    pub destination: String,
    pub found: bool,
    pub enabled: Option<bool>,
    pub error: Option<String>,
}

/// Backlog from `source` to `destination`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DfsrBacklog {
    pub source: String,
    pub destination: String,
    /// Raw: the full count from Get-DfsrBacklog's verbose message, when it printed one.
    pub verbose_count: Option<u64>,
    /// Raw: records the cmdlet returned (it returns at most 100).
    pub records: u64,
    /// Up to 10 backlogged paths.
    pub sample: Vec<String>,
    pub error: Option<String>,
    /// Set by `dfsr::finish`. None when the backlog could not be read.
    pub count: Option<u64>,
    /// The count is a lower bound (100 records, no verbose count).
    pub count_at_least: bool,
}

/// Result of ps/dfsr.ps1 plus the verdict from `dfsr::finish`. Read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DfsrReport {
    /// This server's computer name.
    pub computer: String,
    /// Old server as written in the migration's source share.
    pub old_server: String,
    /// Fatal: nothing past this could be read.
    pub error: Option<DfsrError>,
    pub group_name: Option<String>,
    pub folder_name: Option<String>,
    pub domain: Option<String>,
    /// Content paths of this server's memberships (shown when none matched).
    pub local_paths: Vec<String>,
    pub members: Vec<DfsrMember>,
    /// Member name the script matched to the old server; None when it is not a member.
    pub old_member: Option<String>,
    /// TCP 135 answered on the old server. None when not checked.
    pub old_reachable: Option<bool>,
    /// DFSR service on this server (Running, Stopped, NotInstalled).
    pub service_status: Option<String>,
    pub state_code: Option<i64>,
    pub state_error: Option<String>,
    pub connections: Vec<DfsrConnection>,
    pub backlog: Vec<DfsrBacklog>,
    // Set by `dfsr::finish`:
    pub state: DfsrState,
    /// None when the state does not tell (auto recovery, in error, unknown).
    pub initial_sync_done: Option<bool>,
    pub threshold: u64,
    pub healthy: bool,
    pub reasons: Vec<String>,
    pub checked_at: String,
}

// ---- DFS namespace folder targets (migration slice 4). Mirrors types.ts. ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NamespaceErrorCode {
    /// The DFSN PowerShell module (RSAT-DFS-Mgmt-Con) is not installed.
    ModuleMissing,
    /// The path is a namespace root, not a folder with targets.
    NotAFolder,
    /// The folder or its targets could not be read (not found, no DC, rights).
    QueryFailed,
    /// PowerShell itself failed or timed out.
    #[default]
    ScriptFailed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceError {
    pub code: NamespaceErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceTarget {
    /// Raw: `\\host\share[\sub]`.
    pub target_path: String,
    /// Raw: Online or Offline.
    pub state: String,
    pub priority_class: Option<String>,
    pub priority_rank: Option<i64>,
    /// Raw, targets on this server only: the local path of the share (Get-SmbShare).
    pub share_path: Option<String>,
    pub share_error: Option<String>,
    // Set by `dfsn::finish`:
    pub host: String,
    /// The old server here means the migration's source share host.
    pub role: DfsrMemberRole,
    pub online: bool,
    /// Targets on this server: share path plus any subfolder of the target.
    pub local_path: Option<String>,
}

/// Result of ps/dfsn.ps1 plus the verdicts from `dfsn::finish`. Read-only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamespaceReport {
    /// This server's computer name.
    pub computer: String,
    pub namespace_path: String,
    /// The migration's source share host and target folder when the check ran.
    pub old_server: String,
    pub target_path: String,
    /// Fatal: nothing past this could be read.
    pub error: Option<NamespaceError>,
    /// Raw: the folder's state (Online, Offline).
    pub folder_state: Option<String>,
    pub targets: Vec<NamespaceTarget>,
    /// Raw: this server's DNS name (fs02.corp.local), when it resolves.
    pub computer_fqdn: Option<String>,
    /// Raw: the share a change would point at, when the check was asked about one (slice 8).
    pub planned_share: Option<PlannedShare>,
    // Set by `dfsn::finish`:
    /// An online target on this server points at the target folder.
    pub on_new_target: bool,
    pub new_target_reasons: Vec<String>,
    /// No online target on the old server.
    pub old_target_removed: bool,
    pub old_target_reasons: Vec<String>,
    pub checked_at: String,
}

// ---- GPO drive maps (migration slice 5). Mirrors types.ts. ----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpoErrorCode {
    /// The GroupPolicy PowerShell module (GPMC / RSAT) is not installed.
    ModuleMissing,
    /// The domain's SYSVOL Policies folder could not be opened.
    SysvolUnreachable,
    /// The GPOs could not be listed (not domain-joined, no DC, rights).
    QueryFailed,
    /// PowerShell itself failed or timed out.
    #[default]
    ScriptFailed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoError {
    pub code: GpoErrorCode,
    pub message: String,
}

/// Where a drive map, shortcut or folder redirection points, relative to the migration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpoMapClass {
    /// Host is the old server: blocks unless disabled.
    OldServer,
    /// Under the migration's namespace folder: fine.
    Namespace,
    /// Contains a %VARIABLE%: not resolved, warning only.
    Unresolved,
    /// Anything else: dropped by `gpo::finish`.
    #[default]
    Other,
}

/// A GPO link (Get-GPOReport `LinksTo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoLink {
    pub som_path: String,
    pub som_name: String,
    pub enabled: bool,
    pub enforced: bool,
}

/// One `<Drive>` item of a GPO's Drives.xml.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoDriveMap {
    pub uid: String,
    /// Drive letter without colon; empty = first available.
    pub letter: String,
    /// C (create), R (replace), U (update), D (delete).
    pub action: String,
    pub path: String,
    pub label: String,
    /// The item, or a collection it sits in, is disabled.
    pub disabled: bool,
    /// The item or its collection has item-level targeting (not evaluated).
    pub item_level_targeting: bool,
    // Set by `gpo::finish`:
    pub host: String,
    pub class: GpoMapClass,
    pub blocks: bool,
}

/// One `<Shortcut>` item of a GPO's Shortcuts.xml (user or computer side).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoShortcut {
    pub uid: String,
    /// The item's name in GPMC.
    pub name: String,
    /// "user" or "machine".
    pub side: String,
    /// C (create), R (replace), U (update), D (delete).
    pub action: String,
    /// FILESYSTEM, URL or SHELL. Only FILESYSTEM targets count.
    pub target_type: String,
    pub target_path: String,
    /// Where the shortcut is created (`%DesktopDir%\App`).
    pub shortcut_path: String,
    /// The item, or a collection it sits in, is disabled.
    pub disabled: bool,
    /// The item or its collection has item-level targeting (not evaluated).
    pub item_level_targeting: bool,
    // Set by `gpo::finish`:
    pub host: String,
    pub class: GpoMapClass,
    pub blocks: bool,
}

/// One folder redirection to a path, per folder and security group (set by `gpo::finish` from
/// fdeploy1.ini or fdeploy.ini). Follow-parent, local-profile, home-directory and "not
/// configured" entries are not listed: they have no path of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoRedirect {
    /// Folder name (Documents, Desktop, AppData\Roaming...), or the raw id when unknown.
    pub folder: String,
    /// KNOWNFOLDERID (fdeploy1.ini) or the folder key (fdeploy.ini).
    pub folder_id: String,
    /// Security group the redirection applies to.
    pub sid: String,
    /// Group name, when the script could resolve the SID.
    pub group: Option<String>,
    pub path: String,
    /// Raw redirection flags (MS-GPFR).
    pub flags: u32,
    pub host: String,
    pub class: GpoMapClass,
    pub blocks: bool,
}

/// A GPO with at least one drive map, shortcut or redirection worth showing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoDrives {
    pub name: String,
    pub id: String,
    /// GpoStatus: AllSettingsEnabled, UserSettingsDisabled, ComputerSettingsDisabled, AllSettingsDisabled.
    pub status: String,
    pub links: Vec<GpoLink>,
    /// Get-GPOReport failed, so the links are unknown.
    pub links_error: Option<String>,
    /// Drives.xml exists but could not be read.
    pub read_error: Option<String>,
    /// Shortcuts.xml or the folder redirection file exists but could not be read.
    pub path_errors: Vec<String>,
    pub maps: Vec<GpoDriveMap>,
    pub shortcuts: Vec<GpoShortcut>,
    /// Raw: fdeploy1.ini or fdeploy.ini, whichever the GPO has (clients prefer fdeploy1.ini).
    pub redirect_file: Option<String>,
    /// Raw: that file's text, only when it may hold a candidate path. Parsed by `gpo::finish`.
    #[serde(skip_serializing)]
    pub redirect_text: Option<String>,
    /// Raw: SID -> DOMAIN\group, for the SIDs in `redirect_text`. Used by `gpo::finish`.
    #[serde(skip_serializing)]
    pub sid_names: BTreeMap<String, String>,
    // Set by `gpo::finish`:
    pub redirects: Vec<GpoRedirect>,
    /// User settings disabled (UserSettingsDisabled or AllSettingsDisabled): its maps,
    /// user shortcuts and redirections never apply.
    pub user_disabled: bool,
    /// Computer settings disabled: its machine shortcuts never apply.
    pub machine_disabled: bool,
}

/// Result of ps/gpo.ps1 plus the verdicts from `gpo::finish`. Read-only. Holds two checklist
/// steps: drive maps (`no_old_drive_maps`) and shortcuts plus folder redirection
/// (`no_old_gpo_paths`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpoDriveReport {
    /// This server's computer name.
    pub computer: String,
    pub domain: Option<String>,
    /// The migration's source share host and namespace folder when the check ran.
    pub old_server: String,
    pub namespace_path: String,
    /// Fatal: nothing past this could be read.
    pub error: Option<GpoError>,
    /// Raw: GPOs listed, and how many of them have a Drives.xml, a Shortcuts.xml, a redirection file.
    pub gpo_count: u64,
    pub drive_gpo_count: u64,
    pub shortcut_gpo_count: u64,
    pub redirect_gpo_count: u64,
    /// GPOs with a path to the old server, the namespace, an unresolved path, or a read error.
    pub gpos: Vec<GpoDrives>,
    // Set by `gpo::finish`:
    /// No enabled map points at the old server and every Drives.xml was read.
    pub no_old_drive_maps: bool,
    pub reasons: Vec<String>,
    /// Enabled maps with an unresolved %VARIABLE% path.
    pub warnings: Vec<String>,
    /// The report covers shortcuts and folder redirection. False on a report stored by slice 5.
    pub paths_checked: bool,
    /// No enabled shortcut or redirection points at the old server, and every file was read.
    pub no_old_gpo_paths: bool,
    pub path_reasons: Vec<String>,
    /// Enabled shortcuts and redirections with an unresolved %VARIABLE% path.
    pub path_warnings: Vec<String>,
    pub checked_at: String,
}

/// One PowerShell module the migration tools need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrereqModule {
    pub name: String,
    pub installed: bool,
    #[serde(default)]
    pub version: Option<String>,
}

/// Result of the prerequisites script (ps/prereqs.ps1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrereqReport {
    pub is_server: bool,
    #[serde(default)]
    pub os_caption: Option<String>,
    pub modules: Vec<PrereqModule>,
    /// Line to run (elevated) for the missing modules; None when all are installed.
    #[serde(default)]
    pub install_command: Option<String>,
}

// ---- Share + NTFS permission report (migration slice 2). Mirrors types.ts. ----

/// What a principal is. Set by `permissions::classify` from the script's raw facts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrincipalKind {
    /// DOMAIN\Group: what permissions should be granted to.
    DomainGroup,
    DomainUser,
    /// Computer account in AD.
    Computer,
    /// Group local to the source server: its SID does not exist on the new server.
    LocalGroup,
    /// User local to the source server: its SID does not exist on the new server.
    LocalUser,
    /// BUILTIN\Administrators, BUILTIN\Users, ...: same SID on every machine.
    Builtin,
    /// SYSTEM, CREATOR OWNER, Everyone, Authenticated Users, NT SERVICE\..., ...
    WellKnown,
    /// SID that no longer resolves to an account (deleted user or group, old domain).
    Orphaned,
    /// Resolved to a name, but the account type could not be read (AD not reachable).
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Principal {
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Raw from the script: AD objectClass (group, user, computer).
    #[serde(default, skip_serializing)]
    pub ad_class: Option<String>,
    /// Raw from the script: local account class on the source server (group, user).
    #[serde(default, skip_serializing)]
    pub local_class: Option<String>,
    #[serde(default)]
    pub kind: PrincipalKind,
}

/// One NTFS access rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AclEntry {
    pub principal: Principal,
    pub allow: bool,
    /// FileSystemRights as a signed 32-bit value (generic bits make it negative).
    pub mask: i64,
    pub inherited: bool,
    pub inheritance_flags: u32,
    pub propagation_flags: u32,
    /// "Full Control", "Modify", "Read & Execute", ... (set in Rust).
    #[serde(default)]
    pub rights: String,
    /// "This folder, subfolders and files", ... (set in Rust).
    #[serde(default)]
    pub applies_to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderAcl {
    pub path: String,
    #[serde(default)]
    pub owner: Option<Principal>,
    /// Inheritance disabled on this folder.
    pub protected: bool,
    /// For subfolders: explicit (non-inherited) entries only.
    #[serde(default)]
    pub entries: Vec<AclEntry>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareInfo {
    pub name: String,
    /// Local path on the source server.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareAccessEntry {
    pub principal: Principal,
    pub allow: bool,
    /// "Full Control", "Change", "Read" or "Custom".
    pub right: String,
}

/// Result of ps/permissions.ps1 for a migration's source share. Read-only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionReport {
    pub server: String,
    pub share_name: String,
    #[serde(default)]
    pub share: Option<ShareInfo>,
    /// "Get-SmbShare" or "Win32_Share" (older servers).
    #[serde(default)]
    pub share_method: Option<String>,
    #[serde(default)]
    pub share_access: Vec<ShareAccessEntry>,
    #[serde(default)]
    pub share_error: Option<String>,
    #[serde(default)]
    pub folder: Option<FolderAcl>,
    #[serde(default)]
    pub folder_error: Option<String>,
    #[serde(default)]
    pub include_subfolders: bool,
    /// First-level subfolders whose permissions differ from what they inherit.
    #[serde(default)]
    pub subfolders: Vec<FolderAcl>,
    #[serde(default)]
    pub subfolders_scanned: u32,
    #[serde(default)]
    pub subfolders_truncated: bool,
    #[serde(default)]
    pub scanned_at: String,
}
