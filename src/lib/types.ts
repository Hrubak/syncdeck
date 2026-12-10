// Shared domain types. Mirrors src-tauri/src/model.rs (serde camelCase).

export type SyncMode = "copy" | "mirror";
export type RunKind = "preview" | "execute";
export type RunStatus = "running" | "success" | "warning" | "failed" | "cancelled";
export type LogLevel = "summary" | "files" | "verbose";

/** Classification of a single action, as reported by the engine. */
export type ActionClass =
  | "new"
  | "newer"
  | "changed"
  | "older"
  | "extra"
  | "failed"
  | "newDir"
  | "extraDir"
  | "modified"
  /** Copied, but post-copy verification found different content. */
  | "mismatch";

export const FILE_CLASSES: ActionClass[] = ["new", "newer", "changed", "modified", "older", "extra", "failed"];

export interface Filters {
  /** Include masks, e.g. ["*.*"] or ["*.rvt", "*.dwg"]. Empty = all files. */
  includeMasks: string[];
  /** File masks to exclude (robocopy /XF), e.g. ["*.dwl2", "*.tmp"]. */
  excludeFiles: string[];
  /** Directory names or paths to exclude (/XD). */
  excludeDirs: string[];
  excludeHidden: boolean;
  excludeSystem: boolean;
  /** Excludes $RECYCLE.BIN, System Volume Information, etc. */
  excludeSystemFolders: boolean;
}

export interface Options {
  copyAttributes: boolean;
  copySecurity: boolean;
  /** Backup mode (/ZB): restartable, falls back to backup privilege for locked/ACL-denied files. Usually needs elevation. */
  backupMode: boolean;
  retries: number;
  waitSeconds: number;
  threads: number;
  logLevel: LogLevel;
  /** Hash each copied file on both sides after the copy (robocopy: xxh3-128; SharePoint: quickXorHash). */
  verifyAfterCopy: boolean;
  /** SharePoint jobs only: read the source with the backup privilege (like robocopy /B), read-only. Separate from backupMode. */
  spBackupRead?: boolean;
}

export type ScheduleKind = "none" | "interval" | "daily";

export interface Schedule {
  kind: ScheduleKind;
  intervalMinutes: number;
  /** "HH:MM" local time */
  dailyTime: string;
  /** Days of week for daily schedules, 0 = Sunday. Empty = every day. */
  days: number[];
  enabled: boolean;
}

export interface JobDraft {
  id?: string;
  name: string;
  source: string;
  destination: string;
  mode: SyncMode;
  filters: Filters;
  options: Options;
  schedule: Schedule;
  /** Set when the destination is a SharePoint library folder (Graph engine). `destination` then holds its web URL. */
  sharepoint?: SpTarget | null;
}

/** A SharePoint location: site -> document library -> folder. */
export interface SpTarget {
  profileId: string;
  siteId: string;
  siteName: string;
  driveId: string;
  driveName: string;
  /** driveItem id of the folder (the library root's real id for the root). */
  folderId: string;
  /** Path inside the library, "" for the root. */
  folderPath: string;
  webUrl: string;
}

export type SpAuthMode = "delegated" | "clientCredentials";

/** An Entra ID app registration used to reach a tenant. Secrets/tokens live in Windows Credential Manager. */
export interface SpProfile {
  id: string;
  label: string;
  tenant: string;
  clientId: string;
  mode: SpAuthMode;
  account?: string | null;
  hasCredential: boolean;
}

/** Saved credentials for one \\server\share. The password lives only in Windows Credential Manager. */
export interface SmbCredential {
  id: string;
  /** Normalized, lower-case \\server\share. */
  root: string;
  username: string;
  hasPassword: boolean;
}

export interface SmbCredentialInput {
  id?: string;
  root: string;
  username: string;
  /** Empty or omitted keeps the stored password. */
  password?: string;
}

export interface SpProfileInput {
  id?: string;
  label: string;
  tenant: string;
  clientId: string;
  mode: SpAuthMode;
  clientSecret?: string;
}

/** A row in the SharePoint picker: a site, a library or a folder. */
export interface SpNode {
  id: string;
  name: string;
  webUrl: string;
  detail?: string | null;
  hasChildren: boolean;
}

export interface Job extends JobDraft {
  id: string;
  createdAt: string;
  updatedAt: string;
  lastRun?: RunSummary | null;
  lastPreview?: RunSummary | null;
  nextRunAt?: string | null;
}

export interface ClassStat {
  files: number;
  bytes: number;
}

export type ClassStats = Record<ActionClass, ClassStat>;

export interface Totals {
  total: number;
  copied: number;
  skipped: number;
  mismatch: number;
  failed: number;
  extras: number;
}

export interface SpeedSample {
  /** seconds since run start */
  t: number;
  /** bytes/second */
  bps: number;
  /** cumulative bytes done */
  bytes: number;
}

export interface RunSummary {
  id: string;
  jobId: string;
  jobName: string;
  kind: RunKind;
  mode: SyncMode;
  status: RunStatus;
  startedAt: string;
  endedAt?: string | null;
  durationSec: number;
  exitCode?: number | null;
  /** Decoded robocopy exit-code bits, e.g. ["files-copied", "extras", "failures"] */
  exitFlags: string[];
  byClass: ClassStats;
  dirs: Totals;
  files: Totals;
  bytes: Totals;
  bytesPlanned: number;
  bytesDone: number;
  filesPlanned: number;
  filesDone: number;
  avgBps: number;
  peakBps: number;
  speedSamples: SpeedSample[];
  /** "all": every action is queryable. "partial": only failed/extra items were kept. */
  itemsStored: "all" | "partial";
  commandLine: string;
  error?: string | null;
  logPath?: string | null;
  /** Post-copy verification; absent when the job does not verify. */
  verify?: VerifySummary | null;
}

/** Post-copy verification totals. Bytes count file data once. */
export interface VerifySummary {
  algorithm: string;
  filesTotal: number;
  /** Hashes matched */
  filesVerified: number;
  /** Hashes differed or destination unreadable (fails the run) */
  filesMismatched: number;
  /** Not compared (no SharePoint hash yet, source changed or unreadable) */
  filesSkipped: number;
  bytesTotal: number;
  bytesDone: number;
  durationSec: number;
}

export interface ActionItem {
  cls: ActionClass;
  path: string;
  size: number;
  /** Windows error code for failed items */
  error?: number | null;
  message?: string | null;
}

export interface ItemQuery {
  classes: ActionClass[];
  search: string;
  offset: number;
  limit: number;
}

export interface ItemPage {
  total: number;
  items: ActionItem[];
  partial: boolean;
}

export interface Progress {
  runId: string;
  jobId: string;
  kind: RunKind;
  phase: "starting" | "scanning" | "copying" | "verifying" | "finishing";
  bytesDone: number;
  bytesTotal: number;
  filesDone: number;
  filesTotal: number;
  currentFile: string;
  currentFileSize: number;
  currentFilePct: number;
  bps: number;
  etaSec: number | null;
  elapsedSec: number;
  counts: Record<ActionClass, number>;
  failed: number;
  samples: SpeedSample[];
  /** Scan feedback: source folders/files compared so far and the folder being compared. */
  dirsScanned: number;
  filesScanned: number;
  currentDir: string;
  /** Totals of the last completed run with the same command line (for a scan %), if any. */
  expectedDirs: number | null;
  expectedFiles: number | null;
  /** Set once post-copy verification starts. */
  verify?: VerifySummary | null;
}

export interface RunFinished {
  runId: string;
  jobId: string;
  summary: RunSummary;
}

export const emptyClassStats = (): ClassStats => ({
  new: { files: 0, bytes: 0 },
  newer: { files: 0, bytes: 0 },
  changed: { files: 0, bytes: 0 },
  older: { files: 0, bytes: 0 },
  extra: { files: 0, bytes: 0 },
  failed: { files: 0, bytes: 0 },
  newDir: { files: 0, bytes: 0 },
  extraDir: { files: 0, bytes: 0 },
  modified: { files: 0, bytes: 0 },
  mismatch: { files: 0, bytes: 0 },
});

export const emptyTotals = (): Totals => ({ total: 0, copied: 0, skipped: 0, mismatch: 0, failed: 0, extras: 0 });

export const defaultDraft = (): JobDraft => ({
  name: "",
  source: "",
  destination: "",
  mode: "copy",
  filters: {
    includeMasks: [],
    excludeFiles: ["*.dwl", "*.dwl2", "~$*", "*.tmp"],
    excludeDirs: [],
    excludeHidden: true,
    excludeSystem: true,
    excludeSystemFolders: true,
  },
  options: {
    copyAttributes: true,
    copySecurity: false,
    backupMode: false,
    retries: 2,
    waitSeconds: 5,
    threads: 16,
    logLevel: "files",
    verifyAfterCopy: false,
    spBackupRead: false,
  },
  schedule: { kind: "none", intervalMinutes: 60, dailyTime: "22:00", days: [], enabled: false },
  sharepoint: null,
});

export interface FolderStat {
  folder: string;
  bytes: number;
  files: number;
}

/** App-wide preferences. Mirrors `AppSettings` in model.rs. */
export interface AppSettings {
  /** Closing the window hides it to the tray; schedules keep running. */
  runInBackground: boolean;
}

// ---- DFS file server migrations. Mirrors the migration types in model.rs. ----

/**
 * Overrides of the derived checklist steps (lib/migration.ts). null: follow the last check;
 * true/false: forced by the user. Older manual ticks load as a forced "on".
 */
export interface MigrationChecklist {
  dfsrHealthyOverride?: boolean | null;
  shareCreatedOverride?: boolean | null;
  namespaceOnNewTargetOverride?: boolean | null;
  oldTargetRemovedOverride?: boolean | null;
  noOldDriveMapsOverride?: boolean | null;
  noOldGpoPathsOverride?: boolean | null;
}

export interface MigrationDraft {
  id?: string;
  name: string;
  /** Old file server share, UNC (\oldfs\Projects). */
  sourceShare: string;
  /** Folder on this (new) server that becomes the replicated folder. */
  targetPath: string;
  /** DFS namespace folder (\corp.local\files\Projects). Read by the namespace check. */
  namespacePath?: string | null;
  /** Ordinary job that pre-seeds the target. */
  seedJobId?: string | null;
  checklist: MigrationChecklist;
}

export interface Migration extends MigrationDraft {
  id: string;
  createdAt: string;
  updatedAt: string;
  /** Last DFSR health check; written only by the check itself, kept on save. */
  dfsrHealth?: DfsrReport | null;
  /** Last DFS namespace check; written only by the check itself, kept on save. */
  namespaceReport?: NamespaceReport | null;
  /** Last GPO check (drive maps, shortcuts, folder redirection); written only by the check itself, kept on save. */
  gpoDriveReport?: GpoDriveReport | null;
  /** Last share preview (read-only); written only by the preview/create/remove commands, kept on save. */
  sharePlan?: SharePlan | null;
  /** The share Syncdeck created for this migration; rollback removes only this one. */
  shareAction?: ShareAction | null;
  /** Last namespace change preview (read-only); written only by the namespace change commands, kept on save. */
  namespacePlan?: NamespacePlan | null;
  /** Namespace target changes Syncdeck made, oldest first; undo reads only this list. */
  namespaceActions?: NamespaceAction[];
}

// ---- Namespace target changes (slices 8 and 9). Mirrors model.rs. ----

export type NamespaceActionKind = "addTarget" | "bringOnline" | "takeOldOffline" | "removeOldTargets";

export interface NamespaceActionTarget {
  targetPath: string;
  /** null for a target Syncdeck added. */
  previousState?: string | null;
  /** "Removed" for a target Syncdeck removed. */
  newState: string;
  /** Removed targets only: referral priority as read right before removal (undo re-adds it). */
  priorityClass?: string | null;
  priorityRank?: number | null;
}

/** An old-server target the preview would remove (slice 9). */
export interface RemovableTarget {
  targetPath: string;
  state: string;
  priorityClass?: string | null;
  priorityRank?: number | null;
  /** When Syncdeck took it offline; null = taken offline by hand (time unknown). */
  offlineSince?: string | null;
}

export interface NamespaceAction {
  kind: NamespaceActionKind;
  /** The server Syncdeck ran on. */
  computer: string;
  namespacePath: string;
  targets: NamespaceActionTarget[];
  fingerprint: string;
  doneAt: string;
  doneBy: string;
  /** What undo would run, for display. */
  undoCommands: string[];
  undoneAt?: string | null;
  undoneBy?: string | null;
  undoNote?: string | null;
}

export interface PlannedShare {
  name: string;
  path?: string | null;
  error?: string | null;
}

export interface NamespacePlan {
  computer: string;
  namespacePath: string;
  oldServer: string;
  targetPath: string;
  shareName?: string | null;
  reportCheckedAt: string;
  /** Matches the old target's naming style (short name or DNS name). */
  suggestedTargetPath: string;
  newTargetPath: string;
  /** "Online" or "Offline". */
  newTargetState: string;
  newTargetStateReason: string;
  canAdd: boolean;
  addBlockers: string[];
  addCommand: string;
  onlineTarget?: string | null;
  canBringOnline: boolean;
  onlineBlockers: string[];
  onlineCommand: string;
  oldOnlineTargets: string[];
  canTakeOldOffline: boolean;
  offlineBlockers: string[];
  offlineCommands: string[];
  /** Slice 9: remove the old server's Offline target(s). */
  removeTargets: RemovableTarget[];
  canRemoveOld: boolean;
  removeBlockers: string[];
  /** Allowed, but read first (a target taken offline by hand). */
  removeWarnings: string[];
  removeCommands: string[];
  notes: string[];
  fingerprint: string;
  checkedAt: string;
}

// ---- Share on the new server (slice 7). Mirrors model.rs. ----

export type SharePermissionMode = "copy" | "authenticatedUsers";
export type ShareRight = "read" | "change" | "full";

export interface ShareAccessRaw {
  account: string;
  /** SID as resolved on this server; null when it does not resolve here. */
  sid?: string | null;
  /** Full, Change, Read or Custom. */
  right: string;
  allow: boolean;
}

export interface ShareGrant {
  account: string;
  sid?: string | null;
  right: ShareRight;
}

export interface SkippedGrant {
  account: string;
  right: string;
  reason: string;
}

export interface ShareSettings {
  name: string;
  path?: string | null;
  description?: string | null;
  folderEnumerationMode?: string | null;
  cachingMode?: string | null;
}

export interface ExistingShare extends ShareSettings {
  access: ShareAccessRaw[];
  currentUsers?: number | null;
  openFiles?: number | null;
}

export interface SharePlan {
  computer: string;
  sourceShare: string;
  targetPath: string;
  shareName: string;
  permissionMode: SharePermissionMode;
  /** PowerShell failed: nothing was read. */
  error?: string | null;
  elevated: boolean;
  targetExists: boolean;
  source?: ShareSettings | null;
  sourceMethod?: string | null;
  sourceError?: string | null;
  sourceAccess: ShareAccessRaw[];
  existing: ExistingShare[];
  existingError?: string | null;
  description?: string | null;
  folderEnumerationMode: string;
  cachingMode: string;
  grants: ShareGrant[];
  skipped: SkippedGrant[];
  notes: string[];
  /** Why the share cannot be created now; empty = can create. */
  blockers: string[];
  canCreate: boolean;
  /** A share with this name exists on this server at the target folder. */
  shareReady: boolean;
  readyReasons: string[];
  /** What the apply script runs, for display. */
  command: string;
  /** Passed back on create; the server refuses when the preview is stale. */
  fingerprint: string;
  checkedAt: string;
}

export interface ShareAction {
  computer: string;
  shareName: string;
  path: string;
  description?: string | null;
  folderEnumerationMode: string;
  cachingMode: string;
  permissionMode: SharePermissionMode;
  grants: ShareGrant[];
  fingerprint: string;
  createdAt: string;
  createdBy: string;
  removedAt?: string | null;
  removedBy?: string | null;
  removeNote?: string | null;
}

// ---- GPO drive maps (slice 5), shortcuts and folder redirection (slice 6). Mirrors model.rs. ----

export type GpoErrorCode = "moduleMissing" | "sysvolUnreachable" | "queryFailed" | "scriptFailed";
/** oldServer blocks unless disabled; namespace is fine; unresolved (%VAR%) is a warning. */
export type GpoMapClass = "oldServer" | "namespace" | "unresolved" | "other";

export interface GpoLink {
  somPath: string;
  somName: string;
  enabled: boolean;
  enforced: boolean;
}

export interface GpoDriveMap {
  uid: string;
  /** Without colon; empty = first available. */
  letter: string;
  /** C (create), R (replace), U (update), D (delete). */
  action: string;
  path: string;
  label: string;
  /** The item, or a collection it sits in, is disabled. */
  disabled: boolean;
  /** Item-level targeting present (not evaluated). */
  itemLevelTargeting: boolean;
  host: string;
  class: GpoMapClass;
  blocks: boolean;
}

/** A GPP shortcut (user or computer side). Only FILESYSTEM targets are classified. */
export interface GpoShortcut {
  uid: string;
  name: string;
  side: "user" | "machine";
  action: string;
  /** FILESYSTEM, URL or SHELL. */
  targetType: string;
  targetPath: string;
  shortcutPath: string;
  disabled: boolean;
  itemLevelTargeting: boolean;
  host: string;
  class: GpoMapClass;
  blocks: boolean;
}

/** A folder redirection to a path, per folder and security group. */
export interface GpoRedirect {
  /** Documents, Desktop, AppData\Roaming... */
  folder: string;
  folderId: string;
  sid: string;
  /** DOMAIN\group, when resolved. */
  group?: string | null;
  path: string;
  flags: number;
  host: string;
  class: GpoMapClass;
  blocks: boolean;
}

export interface GpoDrives {
  name: string;
  id: string;
  /** GpoStatus, e.g. AllSettingsEnabled, UserSettingsDisabled. */
  status: string;
  links: GpoLink[];
  linksError?: string | null;
  /** Drives.xml could not be read. */
  readError?: string | null;
  /** Shortcuts.xml or the folder redirection file could not be read. Missing on slice 5 reports. */
  pathErrors?: string[];
  maps: GpoDriveMap[];
  shortcuts?: GpoShortcut[];
  /** fdeploy1.ini or fdeploy.ini. */
  redirectFile?: string | null;
  redirects?: GpoRedirect[];
  /** User settings disabled: its maps, user shortcuts and redirections never apply. */
  userDisabled: boolean;
  /** Computer settings disabled: its computer shortcuts never apply. */
  machineDisabled?: boolean;
}

export interface GpoDriveReport {
  computer: string;
  domain?: string | null;
  oldServer: string;
  namespacePath: string;
  error?: { code: GpoErrorCode; message: string } | null;
  gpoCount: number;
  driveGpoCount: number;
  shortcutGpoCount?: number;
  redirectGpoCount?: number;
  gpos: GpoDrives[];
  noOldDriveMaps: boolean;
  reasons: string[];
  warnings: string[];
  /** The report covers shortcuts and folder redirection (false/missing on slice 5 reports). */
  pathsChecked?: boolean;
  noOldGpoPaths?: boolean;
  pathReasons?: string[];
  pathWarnings?: string[];
  checkedAt: string;
}

// ---- DFS namespace folder targets (migration slice 4). Mirrors model.rs. ----

export type NamespaceErrorCode = "moduleMissing" | "notAFolder" | "queryFailed" | "scriptFailed";

export interface NamespaceTarget {
  /** \host\share[\sub] */
  targetPath: string;
  /** Online or Offline. */
  state: string;
  priorityClass?: string | null;
  priorityRank?: number | null;
  /** Targets on this server: the local path of the share. */
  sharePath?: string | null;
  shareError?: string | null;
  host: string;
  /** "old" = the migration's source share host. */
  role: DfsrMemberRole;
  online: boolean;
  /** Targets on this server: share path plus any subfolder of the target. */
  localPath?: string | null;
}

export interface NamespaceReport {
  computer: string;
  namespacePath: string;
  oldServer: string;
  targetPath: string;
  error?: { code: NamespaceErrorCode; message: string } | null;
  folderState?: string | null;
  targets: NamespaceTarget[];
  /** This server's DNS name, when it resolves. */
  computerFqdn?: string | null;
  /** The share a namespace change would point at (slice 8 preview only). */
  plannedShare?: PlannedShare | null;
  onNewTarget: boolean;
  newTargetReasons: string[];
  oldTargetRemoved: boolean;
  oldTargetReasons: string[];
  checkedAt: string;
}

// ---- DFSR health report (migration slice 3). Mirrors model.rs. ----

export type DfsrErrorCode = "moduleMissing" | "queryFailed" | "noReplicatedFolder" | "scriptFailed";
export type DfsrState = "uninitialized" | "initialized" | "initialSync" | "autoRecovery" | "normal" | "inError" | "unknown";
export type DfsrMemberRole = "this" | "old" | "other";

export interface DfsrMember {
  computer: string;
  contentPath?: string | null;
  enabled: boolean;
  readOnly: boolean;
  primaryMember: boolean;
  role: DfsrMemberRole;
}

export interface DfsrConnection {
  source: string;
  destination: string;
  found: boolean;
  enabled?: boolean | null;
  error?: string | null;
}

export interface DfsrBacklog {
  source: string;
  destination: string;
  verboseCount?: number | null;
  records: number;
  /** Up to 10 backlogged paths. */
  sample: string[];
  error?: string | null;
  /** null when the backlog could not be read. */
  count?: number | null;
  /** Count is a lower bound (Get-DfsrBacklog returns at most 100 records). */
  countAtLeast: boolean;
}

export interface DfsrReport {
  computer: string;
  oldServer: string;
  error?: { code: DfsrErrorCode; message: string } | null;
  groupName?: string | null;
  folderName?: string | null;
  domain?: string | null;
  localPaths: string[];
  members: DfsrMember[];
  oldMember?: string | null;
  oldReachable?: boolean | null;
  serviceStatus?: string | null;
  stateCode?: number | null;
  stateError?: string | null;
  connections: DfsrConnection[];
  backlog: DfsrBacklog[];
  state: DfsrState;
  initialSyncDone?: boolean | null;
  threshold: number;
  healthy: boolean;
  reasons: string[];
  checkedAt: string;
}

export interface PrereqModule {
  name: string;
  installed: boolean;
  version?: string | null;
}

export interface PrereqReport {
  isServer: boolean;
  osCaption?: string | null;
  modules: PrereqModule[];
  /** Line to run (elevated) for the missing modules; null when all are installed. */
  installCommand?: string | null;
}

// ---- Share + NTFS permission report (migration slice 2). Mirrors model.rs. ----

export type PrincipalKind = "domainGroup" | "domainUser" | "computer" | "localGroup" | "localUser" | "builtin" | "wellKnown" | "orphaned" | "unknown";

export interface Principal {
  sid?: string | null;
  name?: string | null;
  kind: PrincipalKind;
}

export interface AclEntry {
  principal: Principal;
  allow: boolean;
  /** FileSystemRights as a signed 32-bit value. */
  mask: number;
  inherited: boolean;
  inheritanceFlags: number;
  propagationFlags: number;
  /** "Full Control", "Modify", "Read & Execute", ... */
  rights: string;
  /** "This folder, subfolders and files", ... */
  appliesTo: string;
}

export interface FolderAcl {
  path: string;
  owner?: Principal | null;
  /** Inheritance disabled on this folder. */
  protected: boolean;
  /** For subfolders: explicit (non-inherited) entries only. */
  entries: AclEntry[];
  error?: string | null;
}

export interface ShareInfo {
  name: string;
  /** Local path on the source server. */
  path?: string | null;
  description?: string | null;
}

export interface ShareAccessEntry {
  principal: Principal;
  allow: boolean;
  /** "Full Control", "Change", "Read" or "Custom". */
  right: string;
}

export interface PermissionReport {
  server: string;
  shareName: string;
  share?: ShareInfo | null;
  shareMethod?: string | null;
  shareAccess: ShareAccessEntry[];
  shareError?: string | null;
  folder?: FolderAcl | null;
  folderError?: string | null;
  includeSubfolders: boolean;
  /** First-level subfolders whose permissions differ from what they inherit. */
  subfolders: FolderAcl[];
  subfoldersScanned: number;
  subfoldersTruncated: boolean;
  scannedAt: string;
}
