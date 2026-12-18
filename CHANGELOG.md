# Changelog

All notable changes to Syncdeck are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed
- Opening the log of a very large run no longer loads the whole log file into memory.

## [0.6.4] - 2026-12-18

### Added
- **Remove old target** (fourth step of the Switch the namespace card, the third kind of
  write): removes every **Offline** target of the old server from the namespace folder in one
  action. Allowed only when every checklist step is done from its own check (Force done never
  counts), the new target is Online, no old target is still Online, and Syncdeck took each
  old target offline at least 7 days ago. A target taken offline by hand shows a warning
  instead (Syncdeck can't tell for how long). Each target's referral priority is recorded, and
  **Undo** adds it back Offline with that priority; a target already added back by hand is
  skipped. Never removes an Online target or one on another server. Referral priority,
  namespace settings, the old share and the old server stay manual.

### Fixed
- Jobs whose source folder is inside the destination can no longer be saved (a mirror would have deleted everything else in the destination).
- A drive root (e.g. `D:\`) as the source no longer gets past the "destination inside source" check.

## [0.6.3] - 2026-12-09

### Changed
- SharePoint jobs now upload files and folders with `#` in their names (e.g. `Skill #1.doc`) instead of failing them with error 123. SharePoint Online accepts `#` and `%`.

## [0.6.2] - 2026-12-09

### Fixed
- SharePoint runs no longer look hung before the first upload. New folders are now created in parallel (the job's thread count, parents before children), and the live run shows "Creating SharePoint folders: x of N" (and the library read and scan) until the first file starts. Subfolders of a folder that could not be created are skipped instead of each failing in turn.

## [0.6.1] - 2026-12-09

### Added
- **Backup mode for SharePoint jobs** (per job, off by default; Copy options). Reads the source
  the way `robocopy /B` does: the run enables the *Back up files and directories* privilege and
  lists folders and opens files with backup semantics, so folders whose NTFS permissions deny
  even an administrator (HR records and the like) upload instead of failing with "Access is
  denied (os error 5)". Read-only: no permissions or owners change on the source. Needs
  Syncdeck run as administrator by an account with that right; otherwise the run stops before
  it starts. Restricted files then take the SharePoint library's permissions. Separate from the
  robocopy jobs' backup mode (`/ZB`), which is unchanged.

## [0.6.0] - 2026-12-09

### Added
- **Migrations** (new page in the sidebar) for moving a share from an old Windows file server
  to a new one with DFS Replication. Run Syncdeck on the new server. A migration records the
  source share, the target folder and an optional DFS namespace folder.
  - **Create seed job** makes an ordinary robocopy job set up for DFSR pre-seeding
    (`/E /COPY:DATSO /DCOPY:DAT /ZB /MT:64 /R:6 /W:5 /XD DfsrPrivate`), linked to the migration.
  - **Cutover checklist**: Seed complete (from the seed job's last real run) → DFSR healthy →
    Share created on new server → Namespace on new target → Old target removed → No drive maps to old server → No
    redirects/shortcuts to old server → **Safe to remove old server**. Every step
    after the seed follows its check, with **Force done / Force not done** to override it.
  - Warns when the seed job is switched to Mirror or stops copying security, and that auditing
    entries (SACLs) are not copied.
  - **Prerequisites** check for the DFSR, DFSN and GroupPolicy PowerShell modules (RSAT). Shows
    the install command for what is missing; never installs anything.
  - **Permissions** report on a migration (read-only): the source share's name, local path and
    share permissions, and the NTFS permissions on the source folder, optionally with the
    first-level subfolders whose permissions differ from what they inherit. AD groups are marked
    as the principals to grant access to; individual users, computer accounts, accounts local to
    the old server and orphaned SIDs are called out. Shows each principal's rights (Full Control,
    Modify, Read & Execute, ...) and where they apply. An unreachable server or share shows a
    clear error instead of failing the page.
  - **DFS Replication** check on a migration (read-only): finds the replicated folder whose path
    on this server is the target folder and shows its replication group, members (this server,
    the old server, others), this server's state (Normal, Initial sync, In error, ...), whether
    initial sync has finished, both connections with the old server (enabled or disabled) and the
    backlog in both directions as a file count with a few example files. Gives a **Healthy** /
    **Not healthy** verdict with reasons (Healthy: state Normal, initial sync done, connections
    enabled, backlog of 50 files or fewer each way). Clear errors when the DFSR module is
    missing, no replicated folder matches, the old server is unreachable (TCP 135 check) or the
    backlog can't be read. Never changes DFSR configuration.
  - The **DFSR healthy** checklist step now follows the last DFS Replication check, with
    **Force done / Force not done** to override it. An earlier manual tick becomes Force done.
  - **DFS Namespace** check on a migration (read-only): lists the folder targets of the
    migration's namespace folder with their server (this, old, other), state and referral
    priority, and where each target on this server points locally. **On the new target** needs an
    online target on this server whose share resolves to the migration's target folder; a share
    pointing at another folder does not count. **Old target removed** needs no online target on
    the old server. Clear errors when the DFSN module is missing, the path is a namespace root or
    the folder can't be read. Never changes a namespace or share.
  - The **Namespace on new target** and **Old target removed** checklist steps now follow the last
    DFS Namespace check, with Force done / Force not done. Earlier manual ticks become Force done.
  - **GPO Drive Maps** check on a migration (read-only): reads the Group Policy Preferences drive
    maps of every GPO in the domain and lists those that point at the old server, at the
    namespace folder, or at a path with a `%VARIABLE%`, with each GPO's status and links and each
    map's letter, action, disabled flag and item-level targeting. An enabled map to the old
    server blocks; a disabled item or a GPO with user settings disabled does not; a variable path
    is a warning. Clear errors when the GroupPolicy module is missing, SYSVOL can't be reached or
    the GPOs can't be listed. Never changes a GPO.
  - New fifth checklist step **No drive maps to old server**, from the last GPO drive map check,
    with Force done / Force not done. **Safe to remove old server** now needs all five steps;
    existing migrations show the new step as not done until the check runs.
  - The GPO card is now **GPO Paths** and also reads **GPP shortcuts** (user and computer) and
    **folder redirection** (`fdeploy1.ini`, else `fdeploy.ini`) in the same pass. Shortcuts count
    only for file system targets (URL and shell shortcuts are ignored); redirections to the local
    profile, the home directory or a parent folder are ignored. Same rules as drive maps: old
    server blocks, namespace is fine, a `%VARIABLE%` path is a warning; local paths such as
    `%ProgramFiles%\...` are ignored. Redirections show the folder and the security group.
    A GPO with computer settings disabled does not block its computer shortcuts.
  - New sixth checklist step **No redirects/shortcuts to old server**, with Force done / Force
    not done. **Safe to remove old server** now needs all six steps; a GPO check made before this
    version asks you to check again.
  - **Share on this server** card: the first step of a migration that changes anything. A
    read-only **preview** reads the old share (description, share permissions, access-based
    enumeration, caching mode) and the shares on this server, then shows the share to create on
    the target folder, the permissions to grant, what is not copied and why (deny and custom
    entries, accounts local to the old server, orphaned SIDs, accounts that don't resolve here),
    and the exact PowerShell. The share name is editable (default: the old name). Permissions
    are copied from the old share, or set to **Authenticated Users: Full Control**.
    **Create share** asks you to confirm, reads everything again and refuses if anything changed
    since the preview, if a share with that name or folder already exists, or if Syncdeck is not
    running as administrator. **Remove share** (rollback) removes only the share Syncdeck created,
    only if it still points at the same folder and nobody is connected or has a file open.
    NTFS permissions and namespace targets are never changed by this card.
  - **Switch the namespace** card: the second step that changes anything. A read-only
    **preview** reads the namespace folder and the share on this server, then offers three
    changes, each with the exact PowerShell and its own confirm: **Add target** (this server's
    share as a folder target, named like the old target: short name or DNS name, editable),
    **Bring online**, and **Take old offline** (every Online target of the old server in one
    action). A new target is added Online only when the last DFS Replication check is Healthy
    and at most 24 hours old, otherwise Offline. Adding needs the share to exist on the target
    folder (checked live); taking the old target offline needs a fresh check showing the new
    target Online on the target folder. Checklist overrides never unlock a change. Each change
    reads everything again and refuses if anything changed since the preview. **Undo** works
    newest first and only on targets that still look the way Syncdeck left them, never leaving
    the folder without an Online target. Access denied shows a clear error. After each change
    the card reminds you that clients keep cached referrals (`dfsutil cache referral flush`).
    Removing the old target, referral priority, namespace settings and anything on the old
    server stay manual.
  - New checklist step **Share created on new server** (third of seven), done when the last
    preview found a share with that name on the target folder, created by Syncdeck or already
    there. Force done / Force not done override it. **Safe to remove old server** now needs all
    seven steps; existing migrations show the new step as not done until you preview the share.
  - See [File server migrations](docs/migration.md).

### Fixed
- SharePoint: the preview now flags folders named `Forms`, which SharePoint refuses, and any
  folder with a name or path SharePoint rejects. They are listed as **Failed** before the run
  instead of failing with `400 invalidRequest` while folders are created.

## [0.5.0] - 2026-12-08

### Added
- **Network credentials** (Settings). Save a username and password for a `\\server\share` that
  your Windows sign-in can't open: another domain, a workgroup server, a NAS. Syncdeck connects
  with it before every preview, run, verification and path check, and disconnects afterwards.
  Shares that already open as you are left alone. **Test** checks a credential, and the job
  editor shows when a path uses one. Passwords are kept only in Windows Credential Manager. See
  [Network credentials](docs/smb-credentials.md).

## [0.4.0] - 2026-12-07

### Added
- **Background mode.** Closing the window keeps Syncdeck running in the system tray, so scheduled
  jobs keep firing. Clicking the tray icon opens the window again.
  - Tray menu: **Open Syncdeck**, **Pause schedules**, **Exit**.
  - **Pause schedules** stops scheduled jobs from starting. It is also on the new Settings page,
    a banner with **Resume** shows while paused, and the pause resets when Syncdeck restarts.
  - **Exit** while a sync is running asks first, then cancels the sync and quits.
  - New **Settings** page with "Run in background when window is closed" (on by default). Turn it
    off to make closing the window quit Syncdeck.
- Starting Syncdeck while it is already running brings the running window forward, so schedules
  never run twice.
- **Verify after copy** (per job, off by default). After a successful copy, every copied file is
  hashed and compared with its destination:
  - local and UNC destinations: xxh3-128 of source and destination
  - SharePoint destinations: local QuickXorHash against the hash SharePoint stores. Nothing is
    downloaded. A file whose hash SharePoint hasn't filled in yet, even after one re-fetch, is
    skipped. Office documents (Word, Excel, PowerPoint, Visio) that SharePoint rewrote after the
    upload to add its library properties are also skipped instead of reported as a mismatch.
  - The run log lists every mismatched or skipped file with the reason.
  - The live run view shows verification progress, and the run report gains a Verification card
    with verified, mismatched and skipped counts.
  - A mismatch marks the run **Failed** and lists the file under the new **Mismatch** class in
    Actions. See [docs/verification.md](docs/verification.md) for the performance cost and the
    destination-cache caveat.

### Fixed
- Actions list: messages without a Windows error code no longer show an empty "ERROR :" prefix.

### Changed
- README: SharePoint is covered in the overview, features, known limitations and how a run works.

## [0.3.0] - 2026-12-07

### Added
- **SharePoint destinations.** A job can upload a local or UNC folder to a SharePoint Online
  document library folder, through Microsoft Graph. Robocopy stays the engine for local and UNC
  destinations; the engine is picked per job.
  - **Connections:** Entra ID app registrations, either a signed-in user (browser sign-in) or
    app-only (client secret). Refresh tokens and secrets are kept in Windows Credential Manager.
  - **Picker:** choose connection, site (search or paste a URL), library and folder; create a
    folder in place.
  - **Preview:** reads the library's changes with Graph delta, classifies each file as new, newer,
    changed or older like a robocopy dry run, and flags names SharePoint rejects
    (`" * : < > ? | #`, reserved names such as `CON` or `desktop.ini`, `~$` files, paths over
    400 characters, files over 250 GB).
  - **Upload:** up to 8 files in parallel, 10 MiB chunks through resumable upload sessions,
    automatic waits when SharePoint throttles, and modified/created dates preserved.
  - **Office files** are not re-uploaded every run after SharePoint rewrites them: Syncdeck
    remembers the item it uploaded and the local file's size and date.
  - **Mirror** deletes extras to the site's recycle bin.
  - Live progress, charts, history and logs work as for robocopy jobs.
- `CHANGELOG.md`, a User guide section in the README, and longer topics in `docs/`.

### Fixed
- **Jobs, history and SharePoint connections could be lost on restart.** Syncdeck never wrote its
  data into the main `.db` files: every row stayed in the `-wal` files, because the app is
  usually stopped without closing them. If a restart then read the files out of step (here, the
  dev restart while a second process had the databases open), Syncdeck took them for new
  databases and created empty tables over the data. Now:
  - At startup Syncdeck copies the `-wal` into the main file, so the `.db` files hold the data.
  - If a database has data but no readable tables, Syncdeck stops with an error naming the file
    instead of setting up an empty database, and leaves the files untouched for recovery.

### Changed
- The sidebar footer shows the author under the version.
- During parallel transfers, the live "current file" follows a file that is still moving instead
  of staying on one that already finished at 100%.
- The run log says when an interrupted SharePoint upload resumes, and at which byte.

## [0.2.0] - 2026-12-07

### Added
- Saved robocopy jobs: copy or mirror, filters, copy options, retries, multi-threading, schedules.
- Exact dry-run previews (`/L`) with per-class totals, largest folders and a searchable action list,
  plus live scan feedback for long dry runs.
- Live runs with throughput and cumulative-bytes charts, ETA and cancellation.
- Run history with totals, speed curves, decoded exit codes and full logs.
- In-app updates from GitHub releases, signature-checked.
- Robocopy "Modified" files (change time only) are classified and explained, and the job editor
  warns that copying permissions from a NAS re-copies every file.

[Unreleased]: https://github.com/Hrubak/syncdeck/compare/v0.6.3...HEAD
[0.6.3]: https://github.com/Hrubak/syncdeck/compare/v0.6.2...v0.6.3
[0.6.2]: https://github.com/Hrubak/syncdeck/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/Hrubak/syncdeck/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/Hrubak/syncdeck/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/Hrubak/syncdeck/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/Hrubak/syncdeck/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/Hrubak/syncdeck/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Hrubak/syncdeck/releases/tag/v0.2.0
