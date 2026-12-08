import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import type { Backend, Unsubscribe } from "./backend";
import type { Progress, RunFinished } from "../lib/types";

function sub<T>(event: string, cb: (p: T) => void): Unsubscribe {
  let un: (() => void) | null = null;
  let dead = false;
  listen<T>(event, (e) => cb(e.payload)).then((u) => {
    if (dead) u();
    else un = u;
  });
  return () => {
    dead = true;
    un?.();
  };
}

export function createTauriBackend(): Backend {
  return {
    kind: "tauri",
    listJobs: () => invoke("list_jobs"),
    getJob: (id) => invoke("get_job", { id }),
    saveJob: (job) => invoke("save_job", { job }),
    deleteJob: (id) => invoke("delete_job", { id }),
    startRun: (jobId, kind) => invoke("start_run", { jobId, kind }),
    cancelRun: (runId) => invoke("cancel_run", { runId }),
    activeRuns: () => invoke("active_runs"),
    getRun: (runId) => invoke("get_run", { runId }),
    listRuns: (jobId, limit) => invoke("list_runs", { jobId, limit }),
    queryItems: (runId, q) => invoke("query_items", { runId, query: q }),
    folderBreakdown: (runId, depth, limit) => invoke("folder_breakdown", { runId, depth, limit }),
    readLog: (runId, tailBytes) => invoke("read_log", { runId, tailBytes }),
    commandLine: (job, kind) => invoke("command_line", { job, kind }),
    validatePath: (path) => invoke("validate_path", { path }),
    async pickFolder(initial) {
      const r = await open({ directory: true, multiple: false, defaultPath: initial || undefined });
      return typeof r === "string" ? r : null;
    },
    spListProfiles: () => invoke("sp_list_profiles"),
    spSaveProfile: (profile) => invoke("sp_save_profile", { profile }),
    spDeleteProfile: (id) => invoke("sp_delete_profile", { id }),
    smbList: () => invoke("smb_list"),
    smbSave: (cred) => invoke("smb_save", { cred }),
    smbDelete: (id) => invoke("smb_delete", { id }),
    smbTest: (id) => invoke("smb_test", { id }),
    spSignIn: (profileId) => invoke("sp_sign_in", { profileId }),
    spCancelSignIn: () => invoke("sp_cancel_sign_in"),
    spSearchSites: (profileId, query) => invoke("sp_search_sites", { profileId, query }),
    spSiteByUrl: (profileId, url) => invoke("sp_site_by_url", { profileId, url }),
    spListDrives: (profileId, siteId) => invoke("sp_list_drives", { profileId, siteId }),
    spDriveRoot: (profileId, driveId) => invoke("sp_drive_root", { profileId, driveId }),
    spListFolders: (profileId, driveId, itemId) => invoke("sp_list_folders", { profileId, driveId, itemId }),
    spCreateFolder: (profileId, driveId, parentId, name) => invoke("sp_create_folder", { profileId, driveId, parentId, name }),
    listMigrations: () => invoke("list_migrations"),
    getMigration: (id) => invoke("get_migration", { id }),
    saveMigration: (migration) => invoke("save_migration", { migration }),
    deleteMigration: (id) => invoke("delete_migration", { id }),
    createSeedJob: (migrationId) => invoke("create_seed_job", { migrationId }),
    migrationPrereqs: () => invoke("migration_prereqs"),
    migrationPermissions: (migrationId, includeSubfolders) => invoke("migration_permissions", { migrationId, includeSubfolders }),
    migrationDfsrHealth: (migrationId) => invoke("migration_dfsr_health", { migrationId }),
    migrationNamespaceCheck: (migrationId) => invoke("migration_namespace_check", { migrationId }),
    migrationGpoDriveCheck: (migrationId) => invoke("migration_gpo_drive_check", { migrationId }),
    migrationSharePlan: (migrationId, shareName, permissionMode) => invoke("migration_share_plan", { migrationId, shareName, permissionMode }),
    migrationShareCreate: (migrationId, shareName, permissionMode, fingerprint) => invoke("migration_share_create", { migrationId, shareName, permissionMode, fingerprint }),
    migrationShareRemove: (migrationId) => invoke("migration_share_remove", { migrationId }),
    migrationNamespacePlan: (migrationId, newTargetPath) => invoke("migration_namespace_plan", { migrationId, newTargetPath }),
    migrationNamespaceChange: (migrationId, kind, newTargetPath, fingerprint) => invoke("migration_namespace_change", { migrationId, kind, newTargetPath, fingerprint }),
    migrationNamespaceUndo: (migrationId, index) => invoke("migration_namespace_undo", { migrationId, index }),
    getSettings: () => invoke("get_settings"),
    saveSettings: (settings) => invoke("save_settings", { settings }),
    getSchedulesPaused: () => invoke("get_schedules_paused"),
    setSchedulesPaused: (paused) => invoke("set_schedules_paused", { paused }),
    onSchedulesPaused: (cb) => sub<boolean>("schedules-paused", cb),
    onProgress: (cb) => sub<Progress>("run-progress", cb),
    onFinished: (cb) => sub<RunFinished>("run-finished", cb),
  };
}
