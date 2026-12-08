import type { SmbCredential, SmbCredentialInput, SpNode, SpProfile, SpProfileInput } from "../lib/types";
import type { Migration, MigrationDraft, NamespaceActionKind, PermissionReport, PrereqReport, SharePermissionMode } from "../lib/types";
import type { AppSettings, FolderStat, ItemPage, ItemQuery, Job, JobDraft, Progress, RunFinished, RunKind, RunSummary } from "../lib/types";

export type Unsubscribe = () => void;

/**
 * The UI talks only to this interface. Implementations:
 *  - tauriBackend: Rust engine over Tauri commands/events
 *  - mockBackend: in-browser simulation (dev without Rust, demo data)
 */
export interface Backend {
  readonly kind: "tauri" | "mock";
  listJobs(): Promise<Job[]>;
  getJob(id: string): Promise<Job>;
  saveJob(job: JobDraft): Promise<Job>;
  deleteJob(id: string): Promise<void>;

  startRun(jobId: string, kind: RunKind): Promise<string>;
  cancelRun(runId: string): Promise<void>;
  activeRuns(): Promise<Progress[]>;

  getRun(runId: string): Promise<RunSummary>;
  listRuns(jobId: string | null, limit: number): Promise<RunSummary[]>;
  queryItems(runId: string, q: ItemQuery): Promise<ItemPage>;
  readLog(runId: string, tailBytes: number): Promise<string>;
  /** Delta bytes/files grouped by top-level folders (relative depth) for a run. */
  folderBreakdown(runId: string, depth: number, limit: number): Promise<FolderStat[]>;

  commandLine(job: JobDraft, kind: RunKind): Promise<string>;
  pickFolder(initial?: string): Promise<string | null>;
  validatePath(path: string): Promise<{ exists: boolean; isUnc: boolean; message?: string }>;

  // Saved network share (SMB) credentials
  smbList(): Promise<SmbCredential[]>;
  smbSave(c: SmbCredentialInput): Promise<SmbCredential>;
  smbDelete(id: string): Promise<void>;
  /** Connects with the saved credential and opens the share; resolves with a status line. */
  smbTest(id: string): Promise<string>;

  // SharePoint connections and location picker
  spListProfiles(): Promise<SpProfile[]>;
  spSaveProfile(p: SpProfileInput): Promise<SpProfile>;
  spDeleteProfile(id: string): Promise<void>;
  /** Delegated: opens the browser to sign in. App-only: checks the client secret. */
  spSignIn(profileId: string): Promise<SpProfile>;
  spCancelSignIn(): Promise<void>;
  spSearchSites(profileId: string, query: string): Promise<SpNode[]>;
  spSiteByUrl(profileId: string, url: string): Promise<SpNode>;
  spListDrives(profileId: string, siteId: string): Promise<SpNode[]>;
  spDriveRoot(profileId: string, driveId: string): Promise<SpNode>;
  spListFolders(profileId: string, driveId: string, itemId: string): Promise<SpNode[]>;
  spCreateFolder(profileId: string, driveId: string, parentId: string, name: string): Promise<SpNode>;

  // DFS file server migrations
  listMigrations(): Promise<Migration[]>;
  getMigration(id: string): Promise<Migration>;
  saveMigration(m: MigrationDraft): Promise<Migration>;
  /** Removes the migration record only; its seed job stays. */
  deleteMigration(id: string): Promise<void>;
  /** Creates the DFSR pre-seed job from the migration and links it. */
  createSeedJob(migrationId: string): Promise<Migration>;
  /** RSAT modules (DFSR, DFSN, GroupPolicy) on this machine; read-only. */
  migrationPrereqs(): Promise<PrereqReport>;
  /** Read-only share + NTFS permission report of the migration's source share. */
  migrationPermissions(migrationId: string, includeSubfolders: boolean): Promise<PermissionReport>;
  /** Read-only DFSR health and backlog check; stores the result on the migration and returns it. */
  migrationDfsrHealth(migrationId: string): Promise<Migration>;
  /** Read-only DFS namespace folder target check; stores the result on the migration and returns it. */
  migrationNamespaceCheck(migrationId: string): Promise<Migration>;
  /** Read-only GPO drive map check (maps to the old server); stores the result on the migration and returns it. */
  migrationGpoDriveCheck(migrationId: string): Promise<Migration>;
  /** Read-only preview of the share to create on this server; stores it on the migration. Name null = old share's name. */
  migrationSharePlan(migrationId: string, shareName: string | null, permissionMode: SharePermissionMode): Promise<Migration>;
  /** WRITES: creates the share from the confirmed preview (refused when the preview is stale). */
  migrationShareCreate(migrationId: string, shareName: string, permissionMode: SharePermissionMode, fingerprint: string): Promise<Migration>;
  /** WRITES: removes the share Syncdeck created for this migration (refused when changed or in use). */
  migrationShareRemove(migrationId: string): Promise<Migration>;
  /** Read-only preview of the namespace target changes (runs the namespace check too); stored on the migration. Path null = suggested. */
  migrationNamespacePlan(migrationId: string, newTargetPath: string | null): Promise<Migration>;
  /** WRITES: one confirmed namespace change (refused when the preview is stale or blocked). */
  migrationNamespaceChange(migrationId: string, kind: NamespaceActionKind, newTargetPath: string | null, fingerprint: string): Promise<Migration>;
  /** WRITES: undoes the recorded namespace change at `index` (newest active first; refused when changed since). */
  migrationNamespaceUndo(migrationId: string, index: number): Promise<Migration>;

  // App settings and schedule pause (pause is in memory only; resets on restart)
  getSettings(): Promise<AppSettings>;
  saveSettings(settings: AppSettings): Promise<AppSettings>;
  getSchedulesPaused(): Promise<boolean>;
  setSchedulesPaused(paused: boolean): Promise<void>;
  /** Fires when pause changes from the tray menu or the UI. */
  onSchedulesPaused(cb: (paused: boolean) => void): Unsubscribe;

  onProgress(cb: (p: Progress) => void): Unsubscribe;
  onFinished(cb: (f: RunFinished) => void): Unsubscribe;
}
