import { create } from "zustand";
import type { Update } from "@tauri-apps/plugin-updater";

/**
 * In-app updates from GitHub Releases (tauri-plugin-updater).
 * The app reads latest.json from the newest release, verifies the installer's signature
 * against the public key built into tauri.conf.json, and runs the NSIS installer in
 * passive mode. Checks run at startup and every 6 hours; installing is always a user click
 * and is refused while a sync is running.
 */

export type UpdateStatus = "idle" | "checking" | "uptodate" | "available" | "downloading" | "installing" | "error" | "unsupported";

interface UpdaterState {
  status: UpdateStatus;
  current: string;
  version: string | null;
  notes: string | null;
  date: string | null;
  downloaded: number;
  total: number | null;
  error: string | null;
  lastChecked: number | null;
  dialogOpen: boolean;
  check(manual?: boolean): Promise<void>;
  install(): Promise<void>;
  openDialog(open: boolean): void;
}

const inTauri = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
let pending: Update | null = null;

export const useUpdater = create<UpdaterState>((set, get) => ({
  status: inTauri ? "idle" : "unsupported",
  current: "",
  version: null,
  notes: null,
  date: null,
  downloaded: 0,
  total: null,
  error: null,
  lastChecked: null,
  dialogOpen: false,

  async check(manual = false) {
    if (!inTauri) {
      if (manual) set({ dialogOpen: true });
      return;
    }
    const busy = get().status;
    if (busy === "checking" || busy === "downloading" || busy === "installing") return;
    set({ status: "checking", error: null, ...(manual ? { dialogOpen: true } : {}) });
    try {
      const { check } = await import("@tauri-apps/plugin-updater");
      const u = await check({ timeout: 20_000 });
      pending = u;
      if (u) {
        set({ status: "available", version: u.version, notes: u.body ?? null, date: u.date ?? null, current: u.currentVersion, lastChecked: Date.now() });
      } else {
        set({ status: "uptodate", version: null, notes: null, date: null, lastChecked: Date.now() });
      }
    } catch (e) {
      // Background checks fail quietly (offline, GitHub rate limit); the dialog shows the reason.
      set({ status: "error", error: String(e), lastChecked: Date.now() });
    }
  },

  async install() {
    if (!pending || get().status !== "available") return;
    set({ status: "downloading", downloaded: 0, total: null, error: null });
    try {
      await pending.downloadAndInstall((ev) => {
        if (ev.event === "Started") set({ total: ev.data.contentLength ?? null });
        else if (ev.event === "Progress") set((s) => ({ downloaded: s.downloaded + ev.data.chunkLength }));
        else if (ev.event === "Finished") set({ status: "installing" });
      });
      // On Windows the installer closes the app itself; relaunch covers the other cases.
      const { relaunch } = await import("@tauri-apps/plugin-process");
      await relaunch();
    } catch (e) {
      set({ status: "available", error: `Update failed: ${String(e)}` });
    }
  },

  openDialog(open) {
    set({ dialogOpen: open });
  },
}));

let started = false;
/** Startup check (after the UI settles) and a re-check every 6 hours. */
export function startUpdateChecks() {
  if (started || !inTauri) return;
  started = true;
  import("@tauri-apps/api/app").then(({ getVersion }) => getVersion().then((v) => useUpdater.setState({ current: v })));
  setTimeout(() => useUpdater.getState().check(), 8_000);
  setInterval(() => useUpdater.getState().check(), 6 * 60 * 60 * 1000);
}
