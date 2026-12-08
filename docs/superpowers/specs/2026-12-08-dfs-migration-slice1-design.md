# DFS file server migration — slice 1 design

Date: 2026-12-08. Status: approved.

## Intent

Syncdeck runs on the new (target) Windows file server, reached over ScreenConnect, and helps
move a share from the old file server to the new one in a DFS environment. VM moves are out
(Datto/Carbonite). Slice 1 lays the base: a migration record, a linked DFSR pre-seed job, a
cutover checklist and a local PowerShell runner with an RSAT prerequisite check.

Roadmap (one slice per session, read-only before writes): 1 this; 2 share/NTFS permission
report; 3 DFSR health; 4 namespace targets; 5 GPO drive-map report; 6 writes with preview +
rollback. Never: creating DFSR groups/namespaces, modifying GPOs.

## Goals

- New **Migration** entity with its own SQLite table, route and nav item (not a job type).
  Fields: `name`, `sourceShare` (UNC), `targetPath`, `seedJobId?`, `namespacePath?`,
  `checklist` (manual ticks), timestamps.
- **Create seed job**: an ordinary robocopy job pre-filled for DFSR pre-seeding, linked back.
- **Checklist**: Seed complete (derived) → DFSR healthy (manual until slice 3) → Namespace on
  new target (manual until slice 4) → Old target removed (manual) → "Safe to remove old server".
- **PowerShell runner** (Rust) + **prerequisite check** for the DFSR, DFSN, GroupPolicy modules.
- Mock backend support for `npm run dev`.

## Non-goals / anti-goals

- No engine changes (`src-tauri/src/engine/` untouched). No installing features. No writes to
  DFS, shares, ACLs or GPOs. No user-built PowerShell command strings. No secrets in logs.

## Approaches considered

1. **Migration as its own entity linking an ordinary job (chosen).** Reuses the whole run/
   history/verify pipeline; the migration only reads the job's last run.
2. Migration as a new job type: would push migration concepts into the engine/router. Rejected.
3. Seed copy run by the migration itself via PowerShell robocopy: duplicates the engine. Rejected.

## Seed job preset

Microsoft guidance: `robocopy /E /B /COPYALL /R:6 /W:5 /MT:64 /XD DfsrPrivate`.

| Flag | Job model | Result |
|---|---|---|
| `/E` | mode = copy | `/E` |
| `/COPYALL` (DATSOU) | copySecurity + copyAttributes | `/COPY:DATSO /DCOPY:DAT` — **no `U` (auditing/SACL)** |
| `/B` | backupMode | `/ZB` (restartable with backup fallback; acceptable) |
| `/R:6 /W:5 /MT:64` | retries 6, wait 5, threads 64 | same |
| `/XD DfsrPrivate` | excludeDirs `["DfsrPrivate"]` | same |

Other preset values: no schedule, verify off, logLevel files, no hidden/system exclusions.
Name: `<migration name> — DFSR pre-seed`. Source = `sourceShare`, destination = `targetPath`.

**SACL gap**: documented and shown as a warning on the migration page; it does not block the
seed job. Shares that use auditing need a later engine change for a perfect pre-seed.
**Mirror warning**: if the linked job is later switched to Mirror, the migration page warns.

## Seed complete rule

Linked job's `lastRun` (execute kind only; previews never count) has status `success` or
`warning`, `byClass.failed.files == 0`, and `exitCode` does not have bit 16 (fatal) set.
Missing job → "Seed job not found". Pure function in `src/lib/migration.ts`.

"Safe to remove old server" = all four steps satisfied (seed derived, others ticked).

## PowerShell runner

`src-tauri/src/powershell.rs`:
- Scripts are fixed files under `src-tauri/src/ps/*.ps1`, embedded with `include_str!`, chosen
  by an enum. Run as `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass
  -EncodedCommand <base64 UTF-16LE>`, `CREATE_NO_WINDOW`.
- Parameters: serialized to JSON and passed in env var `SYNCDECK_PS_PARAMS`; scripts read it
  with `ConvertFrom-Json`. No value is ever concatenated into the script text.
- Output: script ends with `ConvertTo-Json -Depth 5 -Compress`; runner parses stdout as JSON.
- Timeout (default 60 s) kills the process. Errors carry stderr trimmed; logs only script name,
  duration and exit code.

**Prerequisites script** returns `{ isServer, osCaption, modules: [{name, installed, version}],
installCommand }`. Server: `Install-WindowsFeature RSAT-DFS-Mgmt-Con, GPMC`. Client:
`Add-WindowsCapability -Online -Name Rsat.FileServices.Tools~~~~0.0.1.0` and
`Rsat.GroupPolicy.Management.Tools~~~~0.0.1.0` (only the missing ones).

## Storage and API

Table `migrations (id TEXT PRIMARY KEY, json TEXT NOT NULL, created_at, updated_at)` like jobs.
Commands: `list_migrations`, `get_migration`, `save_migration`, `delete_migration`,
`create_seed_job(migrationId)`, `migration_prereqs`. Deleting a migration leaves its job.
`model.rs` ↔ `types.ts`: `Migration`, `MigrationDraft`, `MigrationChecklist`, `PrereqReport`.

## UI

- Sidebar: "Migrations" nav item → `/migrations` (list + "New migration").
- `/migrations/new`, `/migrations/:id/edit`: form (name, source UNC, target path, namespace path).
- `/migrations/:id`: details, seed job card (create/open/run), SACL warning, checklist, RSAT card.

## Left to the builder

Layout details, mock data, exact copy text.
