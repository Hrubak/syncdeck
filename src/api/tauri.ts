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
    onProgress: (cb) => sub<Progress>("run-progress", cb),
    onFinished: (cb) => sub<RunFinished>("run-finished", cb),
  };
}
