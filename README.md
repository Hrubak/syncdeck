# Syncdeck

[![Latest release](https://img.shields.io/github/v/release/Hrubak/syncdeck)](https://github.com/Hrubak/syncdeck/releases/latest)

A Windows desktop console for large file migrations and recurring syncs: multi-terabyte shares, millions of files, local disks, UNC paths, or SharePoint Online. Syncdeck runs **robocopy** underneath for local and UNC destinations and uploads to **SharePoint** through Microsoft Graph. On top it adds what neither has: saved jobs, an exact dry-run preview with charts, live progress graphs, and a run history.

**create a job → set options and filters → preview the delta → execute with live graphs → review the history**

![Dry-run preview](docs/screenshots/3-dry-run-preview-dark.jpg)

## Install

1. Download `Syncdeck_<version>_x64-setup.exe` from the [latest release](https://github.com/Hrubak/syncdeck/releases/latest). An `.msi` is there too, for managed deployment.
2. Run it. No admin rights are needed for a per-user install.

**Requirements:** Windows 10, Windows 11, or Windows Server 2019 or later, x64. The setup installs Microsoft Edge WebView2 if it is missing. Robocopy ships with Windows. SharePoint destinations also need an Entra ID app registration in the tenant: see [SharePoint setup](docs/sharepoint-setup.md).

**Updates.** Syncdeck checks this repository's releases shortly after it starts and every 6 hours. A new version shows **Update available** in the sidebar and installs with one click. Every update is signature-checked before it runs. Version 0.1.0 had no updater, so install 0.2.0 or later once by hand.

## Features

- **Jobs.** Each job is a named source and destination with saved settings:
  - **Mode:** copy (`/E`) or mirror (`/MIR`, which deletes extras, with a warning).
  - **Filters:** include masks, excluded extensions such as `*.dwl2` or `~$*`, excluded folders, and hidden/system files.
  - **Copy options:** NTFS permissions, backup mode (`/ZB`), retries, and multi-threading (`/MT`).
  - **Schedule:** run every N minutes or daily at a set time.
  - The job editor shows the exact command line as you edit (robocopy, or the SharePoint engine's equivalent).
- **Exact dry runs.** The preview runs robocopy with `/L` and the job's own arguments, so it shows the delta the real run will copy:
  - every file classified as new, newer, changed, older, modified or extra
  - bytes per class, the largest folders by change, and a searchable list of every action (millions of rows)
  - folders and files checked, the check rate, and an estimate of the time left, based on the last scan of the same job
  - for SharePoint destinations: the same classes, worked out from the library's Graph delta, plus every name or path SharePoint would reject
- **Live runs.** Throughput and cumulative-bytes charts, the current file, files/bytes done, ETA, and live counters for copied, extra and failed files. Runs can be cancelled.
- **Verify after copy** (per job, off by default). After the copy, every copied file is hashed on both sides and compared: xxh3-128 for local and UNC destinations, SharePoint's own QuickXorHash for SharePoint (nothing is downloaded). The run report shows verified, mismatched and skipped files, and a mismatch fails the run. See [Verify after copy](docs/verification.md) for the performance cost.
- **History.** Every run keeps its totals, its speed curve, its decoded exit code and its full log. Failed and deleted items are always kept.
- **SharePoint destinations.** Upload a local or UNC folder to a SharePoint Online document library folder, through Microsoft Graph, with the same preview, live graphs and history:
  - sign in as a user (browser) or app-only (client secret); tokens and secrets stay in Windows Credential Manager
  - up to 8 parallel uploads in resumable 10 MiB chunks, automatic waits when SharePoint throttles, modified and created dates preserved
  - Office files that SharePoint rewrites after upload are not re-uploaded on every run
  - optional **backup mode** (like `robocopy /B`, read-only) for folders whose NTFS permissions deny the account; needs Syncdeck run as administrator, and uploaded files take the library's permissions. See [Troubleshooting](docs/troubleshooting.md#access-is-denied-os-error-5-reading-the-source)
  - see [SharePoint setup](docs/sharepoint-setup.md)
- **Background mode.** Closing the window keeps Syncdeck in the system tray, so scheduled jobs keep running. The tray menu has Open, Pause schedules and Exit. Starting Syncdeck again brings the running copy forward instead of starting a second scheduler.
- **Light and dark themes**, following the system setting by default.

## User guide

1. **New job.** Name it, pick the source folder, and pick the destination:
   - a local or UNC folder with the folder button (a share that needs another account: add it under **Settings → Network credentials** first, see [Network credentials](docs/smb-credentials.md)), or
   - a SharePoint folder with the cloud button: choose or add a connection, sign in, then site → library → folder. First time? Follow [SharePoint setup](docs/sharepoint-setup.md).
2. **Mode.** *One-way copy* never deletes. *Mirror* also deletes what exists only in the destination (for SharePoint, into the site recycle bin).
3. **Filters and options.** Exclude lock and temp files, folders, hidden and system files. The command card shows exactly what will run.
   - **Verify after copy** hashes every copied file afterwards and compares source with destination. Local and UNC jobs read each copied byte twice more, so runs take longer. A mismatch marks the run **Failed** and lists the file under **Mismatch** in the report. See [Verify after copy](docs/verification.md).
4. **Save & preview.** Nothing is copied. Check the classes (new, newer, changed, older, extra) and the **Failed** list: for SharePoint it shows names SharePoint would reject.
5. **Execute sync.** Watch throughput, ETA and the current file live. A preview less than 30 minutes old is reused as the plan.
6. **Schedule** the job if it should repeat. Closing the window keeps Syncdeck running in the tray, and schedules keep firing. To quit, use **Exit** in the tray menu.
   - **Pause schedules** (tray menu or **Settings**) stops scheduled jobs from starting. Manual runs still work. A banner shows while paused, and the pause resets when Syncdeck restarts.
   - **Exit while a sync is running** asks first, then cancels the sync before quitting.
   - To make closing the window quit instead, turn off **Settings → Run in background when window is closed**.
7. **History** keeps every run's totals, speed curve, failed items and log.
8. **Migrations** (DFS file server moves): on the new server, add a migration, click **Create seed job**, run it, preview and create the share on this server (run Syncdeck as administrator), switch the namespace to the new target (add it, bring it online, take the old target offline), then work through the cutover checklist. See [File server migrations](docs/migration.md).

More: [File server migrations](docs/migration.md) · [SharePoint setup](docs/sharepoint-setup.md) · [Network credentials](docs/smb-credentials.md) · [Verify after copy](docs/verification.md) · [Authentication and stored credentials](docs/auth.md) · [Troubleshooting](docs/troubleshooting.md) · [Changelog](CHANGELOG.md)

## Tips

- **Copying from a NAS (Synology, QNAP, …): turn off "Copy NTFS permissions & owner"** unless the destination must inherit the NAS's permissions.
  - With that option on, robocopy compares each file's change time as well. A NAS never reports the same change time as the Windows copy, so every file shows as *Modified* and is copied in full on every run.
  - In one real 11 TB share, this made 1.2 million identical files look changed.
  - Without the option, files take their permissions from the destination folder.
- **Check the extras before running a mirror.** The preview lists every file and folder that the mirror will delete.
- **Can't see the tray icon?** Windows 11 puts new tray icons in the overflow (the `^` arrow). Drag Syncdeck's icon onto the taskbar to keep it in view. Clicking the icon opens the window.
- **Backup mode (`/ZB`) needs elevation.** Run Syncdeck as Administrator, or as a member of Backup Operators, for those jobs. See the known limitations.

## Screenshots

These were captured from the app running the real robocopy engine. The job copies a 60,003-file, 5.7 GB tree, and the dry run predicted exactly the bytes and files that were then copied.

| Screen | Dark | Light |
|---|---|---|
| Dashboard | ![](docs/screenshots/1-dashboard-dark.jpg) | ![](docs/screenshots/1-dashboard-light.jpg) |
| Job editor | ![](docs/screenshots/2-job-editor-dark.jpg) | ![](docs/screenshots/2-job-editor-light.jpg) |
| Dry-run preview | ![](docs/screenshots/3-dry-run-preview-dark.jpg) | ![](docs/screenshots/3-dry-run-preview-light.jpg) |
| Live run | ![](docs/screenshots/4-live-run-dark.jpg) | ![](docs/screenshots/4-live-run-light.jpg) |
| Run report | ![](docs/screenshots/5-run-report-dark.jpg) | ![](docs/screenshots/5-run-report-light.jpg) |
| Job detail | ![](docs/screenshots/6-job-detail-dark.jpg) | ![](docs/screenshots/6-job-detail-light.jpg) |
| History | ![](docs/screenshots/7-history-dark.jpg) | ![](docs/screenshots/7-history-light.jpg) |

## Known limitations

- **Backup mode (`/ZB`) usually needs elevation.** It relies on SeBackupPrivilege, which a normal, filtered admin token does not hold. Without it, robocopy exits with code 16 ("You do not have the Backup and Restore Files user rights"), and Syncdeck shows the run as failed.
- **Live progress precision:**
  - **Single-threaded runs** use robocopy's own per-file percentage, so progress is exact.
  - **Multi-threaded runs (`/MT`):** robocopy prints no per-file percentage. Syncdeck uses the robocopy process's I/O write counter instead, minus its own log writes. That counter tracks the bytes actually written, including partway through a file.
  - **Server-side copy offload** (ODX or SMB copy-chunk between shares on the same server): the data never passes through the process, so progress advances once per completed file.
- **Item lists for `/MT` runs are best-effort.** Robocopy interleaves its output lines, and Syncdeck repairs them heuristically. Occasionally a path gets the wrong size. Totals and failure counts come from robocopy's summary table and are exact.
- **Excluded files in the destination are never deleted**, even by a mirror. Robocopy still counts them in its Extras column. Syncdeck lists only the extras that will be deleted and explains the difference.
- **Localized robocopy:** the summary table is recognized in any language. Per-file labels (`New File`, `Newer`, …) are matched in English, and unrecognized labels are reported as a warning on the run.
- **SharePoint is upload-only.** A SharePoint folder can be a destination, not a source: no download or two-way sync yet.
- **Edits made in SharePoint are kept** while the local file is unchanged since Syncdeck uploaded it, so Office files rewritten by SharePoint aren't re-uploaded every run. Change the local file to push it again. See [Troubleshooting](docs/troubleshooting.md#office-files).
- **The first SharePoint preview reads the whole library**, not only the target folder (Graph delta works on the library root). Later previews read only the changes.
- **Junctions and symbolic links in a SharePoint job's source are not followed.**
- **Verification can read the destination from cache.** Right after a copy, Windows or the SMB client may still hold the destination's data in memory, so verification proves the right bytes were written, not that the disk or NAS stored them. Files already in sync are never verified. See [Verify after copy](docs/verification.md#caveat-the-destination-read-can-come-from-cache).
- **Network credentials aren't used for shares that already open as you**, including guest-readable NAS shares. Turn off guest access on a share that needs the saved account. See [Network credentials](docs/smb-credentials.md).
- **Schedules run only while Syncdeck is running**, either with the window open or in the tray. Syncdeck doesn't start with Windows, so after a sign-out or reboot it has to be started again. Daily runs missed while it wasn't running, or while schedules were paused, are not caught up. An overdue interval job runs shortly after the app starts or schedules resume.

---

## Development

Stack: a Rust engine in a Tauri 2 shell, a React + TypeScript UI, Recharts and SQLite.

```powershell
npm install
npm run tauri dev        # desktop app with the real engines
npm run dev              # UI only, in a browser, on simulated demo data
npm run tauri build      # installer under src-tauri/target/release/bundle
cd src-tauri; cargo test --lib  # unit tests (fast)
cd src-tauri; cargo test        # also the robocopy end-to-end test (builds C:\SyncTest, slow)
```

The UI picks its backend automatically. Inside Tauri it uses the Rust engine. In a plain browser it uses `src/api/mock.ts`, a deterministic simulation with jobs of up to 1.25M virtual files. To force demo data inside the app, set `localStorage.syncdeck.forceMock = "1"`.

### Architecture

```
src/                         React UI
  api/backend.ts             Backend interface (the only thing pages talk to)
  api/tauri.ts | mock.ts     Rust engine over invoke/events | in-browser simulation
  pages/                     Dashboard, JobEditor, Preview, LiveRun, RunDetail, JobDetail, History, Settings
  lib/updater.ts             update checks and install (tauri-plugin-updater)
src-tauri/src/
  engine/mod.rs              SyncEngine trait + EngineEvent stream (engine-agnostic)
  engine/router.rs           picks the engine per job: SharePoint destination -> Graph, else robocopy
  engine/sharepoint/         Graph engine: auth (PKCE / client credentials), credman (Credential
                             Manager), graph (REST + throttling), state (sharepoint.db: delta cache,
                             upload records, resumable sessions), local (filtered scan), names (rules)
  engine/robocopy/args.rs    JobDraft -> robocopy arguments
  engine/robocopy/parser.rs  streaming output parser (tested against captured fixtures)
  engine/robocopy/mod.rs     process runner: spawns robocopy, tails /UNILOG, feeds the parser
  runs.rs                    orchestration, live progress (4 Hz), speed samples, persistence
  items.rs                   compact in-memory action lists (1M+ rows, ~24 B + path each)
  store.rs                   SQLite: jobs, run summaries, failed/extra items, app settings
  scheduler.rs               interval/daily schedules (skips while paused)
  tray.rs                    tray icon and menu, close-to-tray, pause, exit (cancels active runs)
  engine/verify.rs           post-copy verification: worker pool, Verify* events, xxh3-128 local compare
  engine/sharepoint/quickxor.rs  QuickXorHash (SharePoint's file hash) for SharePoint verification
  sp_commands.rs             Tauri commands for SharePoint connections and the picker
```

**Swapping the engine.** `EngineRouter` chooses the engine per job; robocopy is the default, and SharePoint destinations use the Graph engine. A new engine only has to implement `SyncEngine::run`. It emits `EngineEvent`s (`Item`, `DirScanned`, `FileStarted`, `FileProgress`, `FileCompleted`, `Failed`, `Summary`) and honours the cancel flag. Nothing above `engine/` knows about robocopy.

### How a run works

- **Preview** (robocopy jobs) runs robocopy with `/L` and exactly the job's arguments. Each listed action is classified as one of: new, newer, changed, older, modified (change time only), extra, new dir, extra dir.
  - Robocopy prints one header per source folder, with its file count. Syncdeck turns these into live scan progress.
  - When an earlier run used the same command line, its totals give an approximate percentage.
- **Execute** needs a plan total for the percentage and the ETA.
  - It reuses a preview that is less than 30 minutes old and newer than the last edit to the job.
  - Otherwise it first runs a list-only scan (the "Building copy plan" phase), then copies.
- **SharePoint jobs** use the same phases:
  - **Library state:** a Graph delta of the library root, cached in `sharepoint.db`. Delta does not return parent paths on SharePoint, so paths are rebuilt from parent ids.
  - **Classify:** the local scan applies the job's filters like robocopy. Each file is compared with the cache and with Syncdeck's upload records (item id plus the local size and date at upload), then checked against SharePoint's naming rules.
  - **Execute:** new folders first, then files through upload sessions (10 MiB chunks, resumable across retries and runs), then the dates, then the upload record. A mirror deletes extras last, into the site recycle bin.
  - The engine reports a robocopy-style exit code, so history and status work the same.
- **Exit codes** are decoded bitwise: 1 copied, 2 extras, 4 mismatches, 8 failures, 16 fatal. Below 8 is success, 8–15 is success with warnings (some files failed), and 16 means the run failed.

### Why the output is read from `/UNILOG`

Robocopy's piped stdout is not UTF-16, even with `/UNICODE`. It writes a BOM followed by 8-bit console-codepage text, so Japanese and emoji names turn into `?` (see `src-tauri/tests/fixtures/FORMAT_NOTES.md`).

So the engine starts robocopy directly, without a shell, which also avoids quoting problems with `&`, `%` and `^`. It passes `/UNILOG:<file>` and reads that UTF-16 log while robocopy runs. The log is lossless and doubles as the per-run log shown in the app. It is stored as `%APPDATA%\com.syncdeck.app\logs\<job>\<run>.log`.

### Storing million-file runs

Full per-file action lists are **not** written to the database. Instead:

- **Recent runs:** the full lists of the last 4 runs stay in memory, in a compact arena, and are paged to the UI on demand. The UI virtualizes the list and fetches only the visible pages.
- **Failed, extra and extra-dir items are always saved** to SQLite in one batched transaction. After a restart, older runs show these items only, and the UI says so.
- **Very large runs:** above 5M items in one run, only the failed and extra items are kept in memory too, and the run is marked partial.
- **Run summaries are always saved:** totals, per-class stats and speed samples.

### Releases

1. Move the `[Unreleased]` entries in `CHANGELOG.md` under a new version heading with today's date (and add user-visible changes there as they land, not at release time).
2. Bump `version` in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`, then commit.
3. Push a matching tag:
   ```powershell
   git tag v0.4.0; git push origin v0.4.0
   ```
4. `.github/workflows/release.yml` then runs on `windows-latest`. It checks that the tag matches the version and runs the tests. Then it builds and signs the installers and publishes the release, including the `.sig` files and `latest.json`. Installed copies read that file to find updates.

**The signing key.** The private key lives outside the repo, in `%USERPROFILE%\.tauri\syncdeck-updater.key`, and as the `TAURI_SIGNING_PRIVATE_KEY` repository secret. Back the file up. If it is lost, installed copies can no longer verify new releases, and every copy must be reinstalled by hand. The matching public key is in `src-tauri/tauri.conf.json`.

### Live SharePoint test

`src-tauri/tests/sharepoint_live.rs` runs a saved SharePoint job against a real tenant (ignored by default). It snapshots the app's databases into `%TEMP%\syncdeck-live\` with `VACUUM INTO` and works only on that copy, so it never writes to the app's data; tokens come from Credential Manager as in the app.

```powershell
$env:SYNCDECK_LIVE_JOB = "job_..."; $env:SYNCDECK_LIVE_KIND = "preview"   # or "execute"
$env:SYNCDECK_LIVE_FRESH = "1"          # take a new snapshot first
$env:SYNCDECK_LIVE_MODE = "mirror"      # optional: override the job's mode
$env:SYNCDECK_LIVE_CANCEL_AT = "8388608" # optional: cancel after N bytes (resume test)
cd src-tauri; cargo test --test sharepoint_live -- --ignored --nocapture
```

Do not point tests or tools at `%APPDATA%\com.syncdeck.app\*.db` while the app (or `tauri dev`) is running.

### Test data

`scripts/make-test-tree.ps1` builds `C:\SyncTest` (3.8 GB, 434 files) with:

- two 1.5 GB files
- hidden and system files, `*.dwl2` files, and `.git` and `~snapshot` folders
- Czech, Japanese and emoji names, and a 340-character path
- a destination that already holds newer, older, changed and extra files

The raw robocopy output captured from this tree is in `src-tauri/tests/fixtures/`.
