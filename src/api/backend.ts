import type { FolderStat, ItemPage, ItemQuery, Job, JobDraft, Progress, RunFinished, RunKind, RunSummary } from "../lib/types";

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

  onProgress(cb: (p: Progress) => void): Unsubscribe;
  onFinished(cb: (f: RunFinished) => void): Unsubscribe;
}
