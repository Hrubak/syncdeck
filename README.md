# Syncdeck

A desktop sync console for large local/UNC migrations (multi-TB, millions of files). It gives you robocopy's reliability through a job-based workflow:

**create job → set options/filters → dry-run preview with charts → execute with live graphs → history**

Tech: Rust engine + Tauri 2 shell, React + TypeScript UI, Recharts, SQLite.

## Screenshots

Captured from the desktop app running the real robocopy engine. The job copies a 60,003-file, 5.7 GB tree; the dry-run predicted exactly the bytes and files that were then copied.

| Screen | Dark | Light |
|---|---|---|
| Dashboard | ![](docs/screenshots/1-dashboard-dark.jpg) | ![](docs/screenshots/1-dashboard-light.jpg) |
| Job editor | ![](docs/screenshots/2-job-editor-dark.jpg) | ![](docs/screenshots/2-job-editor-light.jpg) |
| Dry-run preview | ![](docs/screenshots/3-dry-run-preview-dark.jpg) | ![](docs/screenshots/3-dry-run-preview-light.jpg) |
| Live run | ![](docs/screenshots/4-live-run-dark.jpg) | ![](docs/screenshots/4-live-run-light.jpg) |
| Run report | ![](docs/screenshots/5-run-report-dark.jpg) | ![](docs/screenshots/5-run-report-light.jpg) |
| Job detail | ![](docs/screenshots/6-job-detail-dark.jpg) | ![](docs/screenshots/6-job-detail-light.jpg) |
| History | ![](docs/screenshots/7-history-dark.jpg) | ![](docs/screenshots/7-history-light.jpg) |

## Run it

```powershell
npm install
npm run tauri dev        # desktop app with the real robocopy engine
npm run dev              # UI only, in a browser, on simulated demo data
npm run tauri build      # installer under src-tauri/target/release/bundle
cd src-tauri; cargo test # args, parser (real fixtures), items, scheduler
```

The UI picks its backend automatically. Inside Tauri it uses the Rust engine. In a plain browser it uses `src/api/mock.ts`, a deterministic simulation with jobs of up to 1.25M virtual files. To force demo data inside the app, set `localStorage.syncdeck.forceMock = "1"`.

## Updates and releases
Installed copies update themselves from this repo's GitHub Releases (`tauri-plugin-updater`).
- **In the app.** Syncdeck checks `releases/latest/download/latest.json` about 8 s after start and every 6 hours. A newer version shows **Update available** in the sidebar, with its release notes and an **Install and restart** button. Click the version number in the sidebar footer to check by hand. Installing is refused while a sync is running, because the installer closes the app.
- **Integrity.** Every installer is signed. The app verifies the signature against the public key in `src-tauri/tauri.conf.json` before running the installer (NSIS, passive mode).
- **Publishing a release.** Bump `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`, commit, then push a matching tag:
  ```powershell
  git tag v0.3.0; git push origin v0.3.0
  ```
  `.github/workflows/release.yml` checks that the tag matches the version, runs the tests, builds on `windows-latest`, signs the build with the `TAURI_SIGNING_PRIVATE_KEY` repository secret, and publishes the release with the installers, `.sig` files and `latest.json`.
- **Signing key.** The private key lives outside the repo, in `%USERPROFILE%\.tauri\syncdeck-updater.key`, and as the repository secret. Back it up. If it is lost, installed copies can no longer verify new releases and must be reinstalled by hand.
- Version 0.1.0 had no updater. Install 0.2.0 once by hand; later versions arrive through the app.
- The repo must be public for the app to read releases without credentials.

## Architecture

```
src/                         React UI
  api/backend.ts             Backend interface (the only thing pages talk to)
  api/tauri.ts | mock.ts     Rust engine over invoke/events | in-browser simulation
  pages/                     Dashboard, JobEditor, Preview, LiveRun, RunDetail, JobDetail, History
src-tauri/src/
  engine/mod.rs              SyncEngine trait + EngineEvent stream (engine-agnostic)
  engine/robocopy/args.rs    JobDraft -> robocopy arguments
  engine/robocopy/parser.rs  streaming output parser (tested against captured fixtures)
  engine/robocopy/mod.rs     process runner: spawns robocopy, tails /UNILOG, feeds parser
  runs.rs                    orchestration, live progress (4 Hz), speed samples, persistence
  items.rs                   compact in-memory action lists (1M+ rows, ~24 B + path each)
  store.rs                   SQLite: jobs, run summaries, failed/extra items
  scheduler.rs               interval/daily schedules
```

**Swapping the engine.** A pure-Rust copier only has to implement `SyncEngine::run` and emit `EngineEvent`s (`Item`, `FileStarted`, `FileProgress`, `FileCompleted`, `Failed`, `Summary`) while honouring the cancel flag. Nothing above `engine/` knows about robocopy.

### How a run works
- **Preview** runs robocopy with `/L` using exactly the job's arguments, so the delta shown is the delta that will be copied. Every listed action is classified as new, newer, changed, older, extra, new dir or extra dir.
- **Execute** needs a plan total for % and ETA. It reuses a preview that is less than 30 min old and newer than the last job edit. Otherwise it runs a list-only scan first (the "Building copy plan" phase) and then copies.
- **Exit codes** are decoded bitwise (1 copied, 2 extras, 4 mismatches, 8 failures, 16 fatal). Below 8 is success, 8–15 is success with warnings (some files failed), and 16 means the run failed.

### Output capture: why `/UNILOG`
Robocopy's piped stdout is not UTF-16, even with `/UNICODE`. It writes a BOM followed by 8-bit console-codepage text, so Japanese and emoji names become `?` (see `src-tauri/tests/fixtures/FORMAT_NOTES.md`). The engine therefore starts robocopy directly, with no shell and so no quoting issues with `&`, `%` or `^`, and passes `/UNILOG:<file>`. It then tails that UTF-16 log while robocopy runs. The log is lossless and doubles as the per-run log you see in the app, stored in `%APPDATA%\com.syncdeck.app\logs\<job>\<run>.log`.

### Storage of million-file runs
Full per-file action lists are **not** written to the database. Instead:
- The last 4 runs' full lists are kept in memory in a compact arena and paged to the UI on demand. The UI virtualizes the list and only fetches visible pages.
- **Failed, extra and extra-dir items are always persisted** to SQLite in one batched transaction. After a restart, older runs show those, and the UI says so.
- Above 5M items in one run, only failed/extra items are kept in memory too, and the run is marked partial.
- Run summaries (totals, per-class stats, speed samples) are always persisted.

## Known limitations
- **Backup mode (`/ZB`) usually needs elevation.** It uses SeBackupPrivilege, which a normal, filtered admin token does not hold. Run Syncdeck as Administrator, or as a Backup Operators member, for `/ZB` jobs. Without it, robocopy exits 16 with "You do not have the Backup and Restore Files user rights", which the app surfaces as a failed run.
- **Live progress precision:**
  - **Single-threaded** (`threads = 1`): progress uses robocopy's own per-file `%`, so it is exact.
  - **Multi-threaded** (`/MT`): robocopy prints no per-file %, so progress is not robocopy's own percentage. The fallback is the robocopy process's I/O write counter (`GetProcessIoCounters`), minus its own log writes. That counter tracks bytes actually written, mid-file too.
  - **Why not destination size:** polling the destination file size was tried and rejected. Robocopy pre-allocates every destination file at full size before writing, so a 1.5 GB file reads as 1.5 GB after 300 ms. This was verified on Windows 11.
  - **Server-side copy offload** (ODX / SMB copy-chunk between shares on the same server): data never passes through the process. Progress then advances per completed file only.
  - **`/ZB` restartable mode:** progress percentages are reported per restart chunk, which can make them less smooth.
- **`/MT` item lists are best-effort.** Interleaved lines are repaired heuristically, but a path can occasionally be attributed to the wrong size. Totals and failure counts come from robocopy's summary table and are exact.
- **Excluded files in the destination are not deleted (by design).** Robocopy still counts them in its Extras column, but a mirror never removes files that match an exclude filter. The run views list only the deletable extras and add a note explaining the difference.
- **Localized robocopy:** summary rows are recognized by shape, so they work in any language. Per-file labels (`New File`, `Newer`, …) are matched in English. Unrecognized labels are counted and reported as a warning on the run.
- **Schedules** run only while the app is open. Daily slots missed while the app was closed are not caught up. An overdue interval job runs shortly after start.

## Test data
`scripts/make-test-tree.ps1` builds `C:\SyncTest` (3.8 GB, 434 files). The tree includes two 1.5 GB files, hidden/system files, `*.dwl2`, `.git` and `~snapshot` dirs, Czech, Japanese and emoji names, a 340-char path, and a destination with newer, older, changed and extra files. The raw robocopy outputs captured from it live in `src-tauri/tests/fixtures/`.
