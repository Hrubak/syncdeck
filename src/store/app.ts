import { create } from "zustand";
import { api } from "../api";
import type { Job, Progress, RunFinished } from "../lib/types";

interface AppState {
  theme: "dark" | "light";
  jobs: Job[];
  loaded: boolean;
  /** Live progress keyed by runId */
  live: Record<string, Progress>;
  /** Most recent finished event per job, for toasts/redirects */
  lastFinished: RunFinished | null;
  /** Schedules paused from the tray or Settings (in memory in the backend). */
  schedulesPaused: boolean;
  toggleTheme(): void;
  refreshJobs(): Promise<void>;
}

export const useApp = create<AppState>((set, get) => ({
  theme: document.documentElement.classList.contains("dark") ? "dark" : "light",
  jobs: [],
  loaded: false,
  live: {},
  lastFinished: null,
  schedulesPaused: false,
  toggleTheme() {
    const next = get().theme === "dark" ? "light" : "dark";
    document.documentElement.classList.toggle("dark", next === "dark");
    localStorage.setItem("syncdeck.theme", next);
    set({ theme: next });
  },
  async refreshJobs() {
    const jobs = await api.listJobs();
    set({ jobs, loaded: true });
  },
}));

let wired = false;
const finishedRuns = new Set<string>();
export function wireEvents() {
  if (wired) return;
  wired = true;
  api.activeRuns().then((runs) => {
    const live: Record<string, Progress> = {};
    runs.forEach((p) => (live[p.runId] = p));
    useApp.setState({ live });
  });
  api.getSchedulesPaused().then((schedulesPaused) => useApp.setState({ schedulesPaused }));
  api.onSchedulesPaused((schedulesPaused) => useApp.setState({ schedulesPaused }));
  api.onProgress((p) => {
    if (finishedRuns.has(p.runId)) return; // late event after completion
    useApp.setState((s) => ({ live: { ...s.live, [p.runId]: p } }));
  });
  api.onFinished((f) => {
    finishedRuns.add(f.runId);
    useApp.setState((s) => {
      const live = { ...s.live };
      delete live[f.runId];
      return { live, lastFinished: f };
    });
    useApp.getState().refreshJobs();
  });
}

export function liveForJob(live: Record<string, Progress>, jobId: string): Progress | undefined {
  return Object.values(live).find((p) => p.jobId === jobId);
}
