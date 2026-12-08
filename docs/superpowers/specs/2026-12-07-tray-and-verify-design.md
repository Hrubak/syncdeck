# Tray mode and post-copy verification: design

Date: 2026-12-07. Approved in chat. Two features, two branches: `feat/tray-mode` first, then `feat/verify-after-copy`.

## Why
- Scheduled jobs must keep running when the window is closed. Today closing the window exits the process, which stops the Rust scheduler.
- Some jobs need proof that the destination matches the source after a copy.

## 1. Tray / background mode (`feat/tray-mode`)

**Goals**
- Tray icon with the menu Open, Pause schedules (check item), Exit. Left-click on the icon opens the window.
- App setting "Run in background when window is closed", on by default. When on, closing the window hides it. When off, closing exits (the same path as tray Exit).
- Single instance: a second launch focuses the existing window, so two schedulers never run at once.
- Pause schedules is held in memory only and resets on restart. While paused, the scheduler starts nothing. The UI shows a banner with a Resume button, and the tray check item stays in step with it.
- Exit while a run is active shows a warning. If confirmed, it cancels the active runs, waits up to 15 s for them to record as cancelled, then exits.

**Non-goals:** starting with Windows, minimise-to-tray, notifications.

**How**
- `Cargo.toml`: tauri feature `tray-icon`, plus `tauri-plugin-single-instance = "2"`, registered first.
- New `src-tauri/src/tray.rs`: tray build, menu events, `show_main`, `request_exit`.
- `store.rs`: a `settings` key/value table (key TEXT PK, json TEXT). `AppSettings { runInBackground: bool }` sits in `model.rs` and `types.ts`, with serde defaults.
- `scheduler::spawn` takes `Arc<AtomicBool>` paused. `AppState` holds `paused`.
- Commands: `get_settings`, `save_settings`, `get_schedules_paused`, `set_schedules_paused`. Event `schedules-paused` (bool) is emitted on every change from the tray or the UI.
- `RunManager::cancel_all()` and `active_count()`.
- UI: a Settings page (`/settings`, sidebar link) and a `PausedBanner` above `<Main/>`. The backend interface, `tauri.ts` and `mock.ts` gain the four methods plus `onSchedulesPaused`.

## 2. Verify after copy (`feat/verify-after-copy`), for the next branch
- Per-job `verifyAfterCopy` (off by default). Only files copied in this run are verified, not files already in sync.
- Robocopy: xxh3-128 (`xxhash-rust`) of source and destination after the copy, with progress events. Caveat to document: the destination read may come from the OS or SMB cache.
- SharePoint: local QuickXorHash compared with Graph `file.hashes.quickXorHash` from the upload response. If the hash is missing, re-fetch the item once. If it is still missing, the file is skipped (not a failure). No downloads.
- Report: verified, mismatch and skipped counts. A mismatch makes the run Failed and lists the file in Actions.
