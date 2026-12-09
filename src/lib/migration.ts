// DFS file server migration: seed job preset (mock side) and the cutover checklist.
// The checklist is a pure function of the migration and its linked seed job, shared by the
// real app and the mock backend.

import { defaultDraft, type Job, type JobDraft, type Migration, type MigrationDraft, type RunSummary } from "./types";

/** robocopy exit-code bit for a fatal error (nothing or not everything was copied). */
export const ROBOCOPY_FATAL_BIT = 16;

/** Microsoft's DFSR pre-seed command; shown in the UI next to what the job actually runs. */
export const MS_PRESEED_COMMAND = "robocopy <source> <target> /E /B /COPYALL /R:6 /W:5 /MT:64 /XD DfsrPrivate";

/**
 * Seed job preset. Must match `seed_job_draft` in src-tauri/src/migration.rs (the real app
 * builds the job there; this copy is for the mock backend).
 * Maps to /E /COPY:DATSO /DCOPY:DAT /ZB /MT:64 /R:6 /W:5 /XD DfsrPrivate. Missing vs /COPYALL: U (auditing).
 */
export function seedJobDraft(m: MigrationDraft): JobDraft {
  const d = defaultDraft();
  return {
    ...d,
    name: `${m.name.trim()} — DFSR pre-seed`,
    source: m.sourceShare.trim(),
    destination: m.targetPath.trim(),
    mode: "copy",
    filters: { includeMasks: [], excludeFiles: [], excludeDirs: ["DfsrPrivate"], excludeHidden: false, excludeSystem: false, excludeSystemFolders: false },
    options: { copyAttributes: true, copySecurity: true, backupMode: true, retries: 6, waitSeconds: 5, threads: 64, logLevel: "files", verifyAfterCopy: false, spBackupRead: false },
    schedule: { ...d.schedule, kind: "none", enabled: false },
    sharepoint: null,
  };
}

export type SeedState =
  | { kind: "noJob" }
  | { kind: "jobMissing" }
  | { kind: "neverRun" }
  | { kind: "running" }
  | { kind: "incomplete"; reason: string; run: RunSummary }
  | { kind: "complete"; run: RunSummary };

/**
 * Seed complete = the seed job's last real run (not a preview) has status success or warning,
 * 0 failed files, and an exit code without the fatal bit (16).
 */
export function seedState(m: Pick<Migration, "seedJobId">, job: Job | null | undefined, running = false): SeedState {
  if (!m.seedJobId) return { kind: "noJob" };
  if (!job) return { kind: "jobMissing" };
  if (running) return { kind: "running" };
  const run = job.lastRun;
  if (!run || run.kind !== "execute") return { kind: "neverRun" };
  if (run.status !== "success" && run.status !== "warning") return { kind: "incomplete", reason: `Last run ${run.status}`, run };
  if (run.byClass.failed.files > 0) return { kind: "incomplete", reason: `${run.byClass.failed.files.toLocaleString()} file(s) failed to copy`, run };
  if (run.exitCode != null && (run.exitCode & ROBOCOPY_FATAL_BIT) !== 0) return { kind: "incomplete", reason: `Fatal error (exit code ${run.exitCode})`, run };
  return { kind: "complete", run };
}

/** Things about the linked job that break a clean DFSR pre-seed. The SACL gap is always listed separately. */
export function seedJobWarnings(job: Job | null | undefined): string[] {
  if (!job) return [];
  const w: string[] = [];
  if (job.mode === "mirror") w.push("The seed job is set to Mirror. Pre-seeding must use Copy mode; Mirror deletes files on the target that are not on the source.");
  if (!job.options.copySecurity) w.push("Copy security is off. DFSR will see a hash mismatch on every file and replicate everything again.");
  if (!job.filters.excludeDirs.some((d) => d.toLowerCase() === "dfsrprivate")) w.push("DfsrPrivate is not excluded.");
  if (job.sharepoint) w.push("The seed job targets SharePoint, not a folder on this server.");
  return w;
}

export type StepState = "done" | "todo" | "blocked";

export interface ChecklistStep {
  key: "seed" | "dfsrHealthy" | "shareCreated" | "namespaceOnNewTarget" | "oldTargetRemoved" | "noOldDriveMaps" | "noOldGpoPaths";
  label: string;
  state: StepState;
  /** Manual steps show a tick box ("manual check" until the slice that automates them). */
  manual: boolean;
  /** Derived steps that can be forced on or off: the current override (null = automatic). */
  override?: boolean | null;
  detail?: string;
}

/**
 * "DFSR healthy": the last DFSR check said Healthy, unless the user forced it on or off.
 */
export function dfsrStep(m: Pick<Migration, "dfsrHealth" | "checklist">): ChecklistStep {
  const r = m.dfsrHealth;
  const override = m.checklist.dfsrHealthyOverride ?? null;
  const auto = !!r?.healthy;
  const when = r ? ` (checked ${new Date(r.checkedAt).toLocaleString()})` : "";
  let detail = !r ? "Not checked yet: run the DFS Replication check" : r.healthy ? `Last check: Healthy${when}` : `Last check: Not healthy${when}. ${r.reasons[0] ?? ""}`.trim();
  if (override !== null) detail = `Forced ${override ? "done" : "not done"} by you. ${detail}`;
  return { key: "dfsrHealthy", label: "DFSR healthy", state: (override ?? auto) ? "done" : "todo", manual: false, override, detail };
}

const normPath = (p: string | null | undefined) => (p ?? "").trim().replace(/\\+$/, "").toLowerCase();

/**
 * "Namespace on new target" and "Old target removed": from the last namespace check, unless the
 * user forced them on or off. A check made for another namespace folder or target folder than
 * the migration has now does not count.
 */
export function namespaceSteps(m: Pick<Migration, "namespaceReport" | "namespacePath" | "targetPath" | "checklist">): [ChecklistStep, ChecklistStep] {
  const r = m.namespaceReport;
  const stale = !!r && (normPath(r.namespacePath) !== normPath(m.namespacePath) || normPath(r.targetPath) !== normPath(m.targetPath));
  const when = r ? ` (checked ${new Date(r.checkedAt).toLocaleString()})` : "";
  const notChecked = !m.namespacePath?.trim()
    ? "Set the DFS namespace folder on this migration, then run the namespace check"
    : !r
      ? "Not checked yet: run the DFS Namespace check"
      : "The namespace or target folder changed since the last check: check again";
  const step = (key: "namespaceOnNewTarget" | "oldTargetRemoved", label: string, ok: boolean, reasons: string[], okText: string, override: boolean | null): ChecklistStep => {
    let detail = !r || stale ? notChecked : ok ? `Last check: ${okText}${when}` : `Last check: ${reasons[0] ?? "not done"}${when}`;
    if (override !== null) detail = `Forced ${override ? "done" : "not done"} by you. ${detail}`;
    const auto = !!r && !stale && ok;
    return { key, label, state: (override ?? auto) ? "done" : "todo", manual: false, override, detail };
  };
  return [
    step("namespaceOnNewTarget", "Namespace on new target", !!r?.onNewTarget, r?.newTargetReasons ?? [], "an online target on this server points at the target folder", m.checklist.namespaceOnNewTargetOverride ?? null),
    step("oldTargetRemoved", "Old target removed", !!r?.oldTargetRemoved, r?.oldTargetReasons ?? [], "the old server has no online target", m.checklist.oldTargetRemovedOverride ?? null),
  ];
}

/**
 * "Share created on new server": the last share preview found a share with the planned name on
 * this server at the target folder (created by Syncdeck or already there), unless the user forced
 * it on or off. A preview made for another source share or target folder does not count.
 */
export function shareStep(m: Pick<Migration, "sharePlan" | "sourceShare" | "targetPath" | "checklist">): ChecklistStep {
  const r = m.sharePlan;
  const override = m.checklist.shareCreatedOverride ?? null;
  const stale = !!r && (normPath(r.sourceShare) !== normPath(m.sourceShare) || normPath(r.targetPath) !== normPath(m.targetPath));
  const when = r ? ` (checked ${new Date(r.checkedAt).toLocaleString()})` : "";
  let detail = !r
    ? "Not checked yet: preview the share on this server"
    : stale
      ? "The source share or target folder changed since the last preview: preview again"
      : r.shareReady
        ? `Last check: \\\\${r.computer}\\${r.shareName} points at the target folder${when}`
        : `Last check: ${r.readyReasons[0] ?? "not done"}${when}`;
  if (override !== null) detail = `Forced ${override ? "done" : "not done"} by you. ${detail}`;
  const auto = !!r && !stale && r.shareReady;
  return { key: "shareCreated", label: "Share created on new server", state: (override ?? auto) ? "done" : "todo", manual: false, override, detail };
}

/** Host of a UNC path (\\fs01\Projects -> "fs01"); "" when not UNC. */
export function uncHost(p: string | null | undefined): string {
  const s = (p ?? "").trim().replace(/\//g, "\\");
  return s.startsWith("\\\\") ? (s.slice(2).split("\\").find(Boolean) ?? "") : "";
}

/**
 * "No drive maps to old server": from the last GPO drive map check, unless the user forced it on
 * or off. A check made for another old server or namespace folder than the migration has now
 * does not count.
 */
type GpoStepInput = Pick<Migration, "gpoDriveReport" | "sourceShare" | "namespacePath" | "checklist">;

/** The GPO report was made for another old server or namespace folder than the migration has now. */
function gpoStale(m: GpoStepInput): boolean {
  const r = m.gpoDriveReport;
  return !!r && (uncHost(m.sourceShare).toLowerCase() !== r.oldServer.trim().toLowerCase() || normPath(r.namespacePath) !== normPath(m.namespacePath));
}

export function gpoDriveStep(m: GpoStepInput): ChecklistStep {
  const r = m.gpoDriveReport;
  const override = m.checklist.noOldDriveMapsOverride ?? null;
  const stale = gpoStale(m);
  const when = r ? ` (checked ${new Date(r.checkedAt).toLocaleString()})` : "";
  const warn = r && r.warnings.length > 0 ? ` ${r.warnings.length} map(s) with a variable path to check by hand.` : "";
  let detail = !r
    ? "Not checked yet: run the GPO check"
    : stale
      ? "The source share or namespace folder changed since the last check: check again"
      : r.noOldDriveMaps
        ? `Last check: no enabled GPO drive map points at the old server${when}.${warn}`
        : `Last check: ${r.reasons[0] ?? "not done"}${when}`;
  if (override !== null) detail = `Forced ${override ? "done" : "not done"} by you. ${detail}`;
  const auto = !!r && !stale && r.noOldDriveMaps;
  return { key: "noOldDriveMaps", label: "No drive maps to old server", state: (override ?? auto) ? "done" : "todo", manual: false, override, detail };
}

/**
 * "No redirects/shortcuts to old server": folder redirection and GPP shortcuts from the same GPO
 * check, unless the user forced it on or off. A report from before slice 6 (no `pathsChecked`)
 * or for another old server or namespace folder does not count.
 */
export function gpoPathsStep(m: GpoStepInput): ChecklistStep {
  const r = m.gpoDriveReport;
  const override = m.checklist.noOldGpoPathsOverride ?? null;
  const stale = gpoStale(m);
  const checked = !!r?.pathsChecked;
  const ok = !!r?.noOldGpoPaths;
  const when = r ? ` (checked ${new Date(r.checkedAt).toLocaleString()})` : "";
  const nWarn = r?.pathWarnings?.length ?? 0;
  const warn = nWarn > 0 ? ` ${nWarn} redirect(s)/shortcut(s) with a variable path to check by hand.` : "";
  let detail = !r
    ? "Not checked yet: run the GPO check"
    : stale
      ? "The source share or namespace folder changed since the last check: check again"
      : !checked
        ? "The last GPO check did not cover redirects and shortcuts: check again"
        : ok
          ? `Last check: no enabled folder redirection or shortcut points at the old server${when}.${warn}`
          : `Last check: ${r.pathReasons?.[0] ?? "not done"}${when}`;
  if (override !== null) detail = `Forced ${override ? "done" : "not done"} by you. ${detail}`;
  const auto = !!r && !stale && checked && ok;
  return { key: "noOldGpoPaths", label: "No redirects/shortcuts to old server", state: (override ?? auto) ? "done" : "todo", manual: false, override, detail };
}

export function checklist(m: Migration, job: Job | null | undefined, running = false): { steps: ChecklistStep[]; safeToRemoveOld: boolean; seed: SeedState } {
  const seed = seedState(m, job, running);
  const seedDone = seed.kind === "complete";
  const seedDetail: Record<SeedState["kind"], string> = {
    noJob: "Create the seed job first",
    jobMissing: "The linked seed job was deleted",
    neverRun: "Seed job has not run yet (previews do not count)",
    running: "Seed job is running",
    incomplete: seed.kind === "incomplete" ? seed.reason : "",
    complete: "Last run copied everything",
  };
  const steps: ChecklistStep[] = [
    { key: "seed", label: "Seed complete", state: seedDone ? "done" : "todo", manual: false, detail: seedDetail[seed.kind] },
    dfsrStep(m),
    shareStep(m),
    ...namespaceSteps(m),
    gpoDriveStep(m),
    gpoPathsStep(m),
  ];
  return { steps, safeToRemoveOld: steps.every((s) => s.state === "done"), seed };
}
