# Syncdeck

Windows desktop sync console. Tauri 2 (Rust) + React/TypeScript (Vite, Tailwind 4, Recharts, zustand), SQLite.

## Layout
- `src/` UI. Pages talk only to `api/backend.ts`; `api/tauri.ts` = Rust, `api/mock.ts` = in-browser demo (used by `npm run dev`).
- `src-tauri/src/engine/` `SyncEngine` trait; `router.rs` picks per job: robocopy (local/UNC, default) or `sharepoint/` (Graph upload).
- `src-tauri/src/runs.rs` orchestration/progress; `store.rs` jobs+runs+settings DB; `sp_commands.rs` SharePoint Tauri commands.
- `engine/sharepoint/local.rs` scan + backup mode (job option `spBackupRead`, separate from robocopy `backupMode`): ref-counted `BackupPrivilege` (SeBackupPrivilege), `open_source` / backup listing with FILE_FLAG_BACKUP_SEMANTICS; read-only. Every SharePoint source read goes through it.
- `engine/verify.rs` post-copy verification (both engines call `verify::run`; events `VerifyStarted/VerifyProgress/Verified`, class `Mismatch`=9); `engine/sharepoint/quickxor.rs` QuickXorHash.
- `src-tauri/src/smb.rs` saved SMB credentials: ref-counted WNet connections (no drive letter) acquired in `runs.rs::execute_phases` and `validate_path`; never closes a share that was already reachable. Commands in `smb_commands.rs`; list in settings key `smb`, passwords in credman `Syncdeck/SMB/<id>/password`.
- `src-tauri/src/tray.rs` tray menu, close-to-tray (setting `runInBackground`), pause (in-memory `AppState.paused`, event `schedules-paused`), exit. Single-instance plugin is registered first.
- `src-tauri/src/migration.rs` DFS migrations (table `migrations`, seed job preset `seed_job_draft` mirrored in `src/lib/migration.ts`, which also holds the checklist logic). `powershell.rs` runs only built-in `src-tauri/src/ps/*.ps1` scripts; values go in as JSON via env `SYNCDECK_PS_PARAMS`, never spliced into script text.
- `src-tauri/src/permissions.rs` + `ps/permissions.ps1` read-only share/NTFS report for a migration's source share; the script returns raw facts (SIDs, AD/local class, masks), Rust classifies principals and labels rights (unit-tested). UI: `components/PermissionsCard.tsx`, rules in `src/lib/permissions.ts`.
- `src-tauri/src/dfsr.rs` + `ps/dfsr.ps1` read-only DFSR health/backlog of a migration's target folder (Get-only cmdlets; test forbids Set-/New-/Remove-/Add-/Update-Dfs*). Rust `finish` sets state, roles, backlog count (verbose `Count:` beats the 100-record cap) and verdict (threshold 50). Result stored on `Migration.dfsrHealth`; checklist step derived in `src/lib/migration.ts` with `checklist.dfsrHealthyOverride`. UI: `components/DfsrCard.tsx`.
- `src-tauri/src/dfsn.rs` + `ps/dfsn.ps1` read-only DFS namespace folder targets of `Migration.namespacePath` (Get-only; test forbids DFSN/SMB share writes). Script also reads `Get-SmbShare` path for targets on this server; Rust `finish` sets roles, local path and two verdicts (`onNewTarget` needs Online + share path == targetPath; `oldTargetRemoved` = no Online old target). Stored on `Migration.namespaceReport`; steps in `src/lib/migration.ts` (`namespaceSteps`, ignores a report for another namespace/target path) with `checklist.namespaceOnNewTargetOverride` / `oldTargetRemovedOverride` (legacy ticks load as override true). UI: `components/NamespaceCard.tsx`.
- `src-tauri/src/gpo.rs` + `ps/gpo.ps1` read-only GPO paths in one pass (`Get-GPO -All`; from SYSVOL: Drives.xml, User+Machine Shortcuts.xml, `fdeploy1.ini` else `fdeploy.ini` (UTF-16, MS-GPFR); `Get-GPOReport` only for GPOs with a candidate; test forbids GPO writes and file writes). Script prefilters broadly and returns raw fdeploy text (+ SID names); Rust `finish` parses fdeploy (skips follow-parent/local/not-specified/`%HOMESHARE%`), classifies each map/shortcut/redirect (oldServer blocks unless item or that side's settings disabled, namespace ok, `%VAR%` = warning, other dropped; shortcuts/redirects also drop non-FILESYSTEM and local paths; IPs compared whole) and sets two verdicts: `noOldDriveMaps` (reasons/warnings) and `noOldGpoPaths` (pathReasons/pathWarnings, `pathsChecked` false on slice 5 reports). Timeout 120 s. Stored on `Migration.gpoDriveReport` (records oldServer + namespacePath for the stale check); steps `noOldDriveMaps` / `noOldGpoPaths` in `src/lib/migration.ts` (`gpoDriveStep`, `gpoPathsStep`) with `checklist.noOldDriveMapsOverride` / `noOldGpoPathsOverride`. UI: `components/GpoDrivesCard.tsx` ("GPO Paths").
- `src-tauri/src/share.rs` (+ tests in `share/tests.rs`) slice 7, FIRST WRITE: `ps/share_plan.ps1` read-only preview (old share settings/ACL, this server's shares with the name or target path); `finish` builds grants (flags deny/custom/old-server-local/orphaned/unresolved), blockers, `shareReady` (name + path match) and a fingerprint. `ps/share_apply.ps1` mode create (`New-SmbShare` only, after a fresh plan matches the confirmed fingerprint) / remove (`Remove-SmbShare`, only the recorded `Migration.shareAction`, same path, not in use). Test allow-lists the apply script's cmdlets. Step `shareCreated` (`shareStep` in `src/lib/migration.ts`) with `checklist.shareCreatedOverride`. UI: `components/ShareCard.tsx`. Never run the apply script on a dev PC.
- `src-tauri/src/dfsn/switch.rs` (+ `switch/tests.rs`) slice 8, SECOND WRITE: preview = `dfsn.ps1` (also reads `shareName` on this server + `computerFqdn`) + `build_plan` (add target named like the old one, Online only if DFSR Healthy and <= 24 h; bring online; take every Online old target offline only when `onNewTarget`; one fingerprint). `ps/dfsn_apply.ps1` modes addTarget / removeTarget / setState (`New-/Remove-/Set-DfsnFolderTarget -State` only; test allow-lists it). Record `Migration.namespaceActions`; undo newest active only, same server + folder, target unchanged, never the last Online target. Stored plan `Migration.namespacePlan`; no new checklist step. UI: `components/NamespaceSwitchCard.tsx` (confirm panels in `components/confirm.tsx`). Never run the apply script on a dev PC.
- `docs/` user docs (SharePoint setup, auth, troubleshooting). `CHANGELOG.md` Keep a Changelog.

## Commands
- `npm run dev` UI on mock data (launch.json "web", port 1420)
- `npm run build` type-check + bundle
- `npm run tauri dev` real app
- `cd src-tauri; cargo test --lib` unit tests (fast). `cargo test` also runs the e2e robocopy test (builds C:\SyncTest, slow).

## Conventions
- serde camelCase; `model.rs` mirrors `src/lib/types.ts`: change both.
- Engines emit `EngineEvent`s only; nothing above `engine/` knows which engine ran.
- Secrets/tokens only in Windows Credential Manager (`engine/sharepoint/credman.rs`), never in SQLite or logs.
- Update `CHANGELOG.md` [Unreleased] with every user-visible change.

## Do not touch
- Updater signing key/pubkey in `tauri.conf.json`; release workflow version checks.
- `src-tauri/tests/fixtures/` (captured robocopy output).
