# File server migrations (DFS)

Use **Migrations** to move a share from an old Windows file server to a new one that is joined to
the same DFS Replication group and namespace. Syncdeck pre-seeds the new server and tracks the
cutover. It does not create replication groups or namespaces, and it does not change GPOs.

Run Syncdeck **on the new (target) server**, for example over ScreenConnect. Everything runs
locally on that server: there is no agent and no PowerShell remoting.

## Before you start

- The new server needs the RSAT tools for DFS and Group Policy. The **Prerequisites** card checks
  for the `DFSR`, `DFSN` and `GroupPolicy` PowerShell modules and shows the command for whatever
  is missing. Run that command yourself in an elevated PowerShell. Syncdeck never installs
  anything.
  - Windows Server: `Install-WindowsFeature RSAT-DFS-Mgmt-Con, GPMC`
  - Windows client: `Add-WindowsCapability -Online -Name Rsat.FileServices.Tools~~~~0.0.1.0`
    and `Add-WindowsCapability -Online -Name Rsat.GroupPolicy.Management.Tools~~~~0.0.1.0`
- If the old server is in another domain or a workgroup, add a network credential for its share
  under **Settings → Network credentials** first. See [Network credentials](smb-credentials.md).
- Run Syncdeck elevated (as administrator). Backup mode (`/ZB`) needs the backup privilege to read
  files your account has no rights to.

## Steps

1. **Migrations → New migration.** Enter:
   - **Source share**: the share on the old server, as a UNC path (`\\fs01\Projects`).
   - **Target folder**: the folder on this server that becomes the replicated folder
     (`D:\Shares\Projects`).
   - **DFS namespace folder** (optional): for example `\\corp.local\files\Projects`. The
     **DFS Namespace** check reads its targets, and the **GPO Paths** check treats drive maps,
     shortcuts and redirections below it as fine.
2. **Create seed job.** This makes an ordinary job named `<migration> — DFSR pre-seed` and links
   it. You can open, preview and run it like any other job.
3. **Run seed.** Preview first if you want to see what it will copy. Only a real run counts for
   the checklist.
4. Set up or finish DFS Replication for the folder in DFS Management. Then work through the
   checklist.
5. **Share on this server**: preview the share for the target folder, then create it (needs
   Syncdeck running as administrator). See [Share on this server](#share-on-this-server).
6. **Switch the namespace**: once DFS Replication is healthy, add this server's share as a
   namespace folder target, bring it online, then take the old target offline. Once every
   checklist step is done and the old target has been Offline for 7 days, remove it. See
   [Switch the namespace](#switch-the-namespace).

## The seed job

Microsoft's guidance for pre-seeding DFSR is:

```
robocopy <source> <target> /E /B /COPYALL /R:6 /W:5 /MT:64 /XD DfsrPrivate
```

The seed job runs:

```
robocopy <source> <target> /E /COPY:DATSO /DCOPY:DAT /ZB /MT:64 /R:6 /W:5 /XD DfsrPrivate
```

| Guidance | Seed job | Notes |
|---|---|---|
| `/E` | One-way copy | Never use Mirror for a seed. The migration page warns if the job is switched to Mirror. |
| `/COPYALL` | `/COPY:DATSO /DCOPY:DAT` | Data, attributes, timestamps, permissions and owner. **Not auditing (`U`)**, see below. |
| `/B` | `/ZB` | Backup mode, restartable when possible. |
| `/R:6 /W:5 /MT:64` | same | |
| `/XD DfsrPrivate` | same | |

Permissions must be copied. DFSR compares a hash that includes each file's security, so a copy
without permissions makes every file look different and DFSR replicates everything again.

### Auditing entries (SACLs) are not copied

The job model can't express the `U` (auditing) part of `/COPYALL`, so auditing entries stay
behind. The seed still runs. If a share uses auditing on files or folders, DFSR may treat those
items as different and replicate them again after the seed. A perfect pre-seed for such shares
needs a later change to the copy engine. Shares without auditing entries are not affected.

## Permissions report

The **Permissions** card reads the source share and its NTFS permissions so you can plan the
share and groups on the new server. It is read-only: nothing is changed on either server.
Click **Scan permissions**; tick **Include first-level subfolders** to also check the folders
directly under the share (up to 500).

It shows:

- **Share**: the share name, its local path on the old server, its description, and the share
  permissions (Full Control, Change, Read).
- **NTFS permissions** on the source folder: owner, whether inheritance is disabled, and every
  access rule with its rights (Full Control, Modify, Read & Execute, Read, Write, ...), Allow or
  Deny, where it applies (this folder, subfolders and files, ...), and whether it is inherited.
- **First-level subfolders** (optional): only the subfolders whose permissions differ from what
  they inherit, with their explicit rules. Folders that just inherit are counted, not listed.

Every principal gets a type:

| Type | Meaning |
|---|---|
| **AD group** | A domain group. Grant access through these. |
| **User** | An individual domain user. Called out: better granted through a group. |
| **Computer** | A computer account in AD. Called out. |
| **Local group / Local user** | An account local to the old server. Called out: its SID does not exist on the new server, so these rules break after the move. |
| **Orphaned SID** | The account no longer exists (deleted, or from a retired domain). Called out: usually safe to clean up. |
| **Unknown type** | The name resolved but AD could not be asked (this server is not domain-joined or no DC answered). Called out. |
| **Built-in / System** | `BUILTIN\Administrators`, `SYSTEM`, `CREATOR OWNER`, `Everyone`: the same on every server. Shown, not called out. |

A summary at the top counts AD groups and lists every called-out principal.

### What it needs

- The share definition and share permissions are read with `Get-SmbShare` /
  `Get-SmbShareAccess` over a CIM session (WinRM, falling back to DCOM) to the old server, as
  the account Syncdeck runs as. That account must be an administrator on the old server. Servers
  without the SMB share CIM class (2008 R2) are read through `Win32_Share`. A saved network
  credential is **not** used for this part.
- The NTFS permissions are read over the UNC path with `Get-Acl`. A saved network credential for
  the share is used here.
- AD group/user types come from an LDAP lookup by SID, so this server must be domain-joined.
  Accounts local to the old server are looked up over the same CIM session.

### When something can't be read

Each part fails on its own with a message on the card; the rest still shows.

- **Server does not answer on SMB (TCP 445)**: name, DNS or firewall. Both parts fail within a
  few seconds.
- **No WinRM or DCOM access**: the share part fails; the NTFS part still runs. Enable WinRM on
  the old server (`Enable-PSRemoting`) or run Syncdeck as an administrator of it. Without this,
  accounts local to the old server show as orphaned SIDs.
- **Share not found**: the share name in the source UNC path doesn't exist on that server.
- **Folder not reachable or access denied**: check the path and your rights, or add a network
  credential.

## DFS Replication check

The **DFS Replication** card checks whether the target folder is replicating cleanly with the
old server. It is read-only: it never changes a replication group, folder, membership,
connection or schedule, and it does not fix anything. Click **Check DFS Replication**. The
result is saved on the migration and drives the **DFSR healthy** checklist step.

It shows:

- **Replicated folder**: the replication group and replicated folder whose content path on this
  server is the migration's **Target folder** (compared case-insensitively, ignoring a trailing
  `\`).
- **Members** of that folder: this server, the old server (matched by the host name in the
  **Source share**, first DNS label) and any other members, with content path and whether the
  membership is enabled, read-only or primary.
- **This server's state**: Uninitialized, Initialized, Initial sync, Auto recovery, Normal or In
  error (`DfsrReplicatedFolderInfo.State`), whether initial sync has finished, and the DFSR
  service status.
- **Connections** old server → this server and back, enabled or disabled (or missing).
- **Backlog** in both directions as a file count, with up to 10 example paths. A large backlog
  is summarised ("… and 12,421 more"), never listed in full.

### Verdict

**Healthy** when all of these hold, otherwise **Not healthy** with every reason listed:

- The DFSR service on this server is running and its membership is enabled.
- State is **Normal**, so initial sync has finished.
- The old server is a member of the folder and both connections exist and are enabled.
- The backlog is **50 files or fewer** in each direction (a fixed limit).

Initial sync counts as finished when the state is Normal, and as not finished in Uninitialized,
Initialized and Initial sync. Auto recovery and In error don't say either way (and aren't
Healthy).

### How it reads the data

- Memberships and connections come from AD with `Get-DfsrMembership` and `Get-DfsrConnection`,
  so this server must be domain-joined.
- The state comes from WMI on this server (`root\MicrosoftDFS`, `DfsrReplicatedFolderInfo`).
- The backlog comes from `Get-DfsrBacklog`, which contacts both servers over RPC. The cmdlet
  returns at most 100 files; the full count is only in its verbose output
  (`… Count: 2400`), which Syncdeck reads. If that line is missing and 100 files came back,
  the count is shown as "at least 100".
- Before the backlog is read, Syncdeck checks that the old server answers on **TCP 135** (RPC
  endpoint mapper), so an unreachable server fails in seconds.

### When something can't be read

- **DFSR module missing**: install `RSAT-DFS-Mgmt-Con` (see the **Prerequisites** card).
- **No replicated folder matches the target path**: the card lists the replicated folders this
  server is a member of. Check the target folder, or finish the replication setup in DFS
  Management.
- **Memberships can't be read**: this server is not domain-joined, no domain controller
  answered, or the account has no rights.
- **Old server unreachable** (TCP 135): name, DNS or firewall. Group, members, state and
  connections still show; the backlog is not read.
- **Backlog can't be read**: usually rights on the old server or its DFSR service is stopped.
  The cmdlet's error is shown for that direction.

If the source share uses a DNS alias rather than the old server's real name, the old server is
not matched to a member and the check reports it as not a member.

### Not tested against real DFSR yet

The check has been run only on a machine without the DFSR module ("module missing"). Reading a
real replication group (memberships, WMI state, connections, `Get-DfsrBacklog` and its verbose
count) has been checked against Microsoft's documentation but **not yet against a live
replication group**. The verbose count is read from English text; a server with another display
language may show "at least 100" instead of the exact count.

## Share on this server

The **Share on this server** card creates the share for the migration's target folder on this
(new) server. It is the first step that changes anything, so it works in three separate parts,
and each write needs its own confirm.

1. **Preview** (read-only). Reads the old share and this server's shares, then shows:
   - the share to create: `\\<this server>\<name>` on the target folder;
   - the old share's **description**, **access-based enumeration** and **caching mode** (offline
     files), which are copied. Everything else stays at the Windows defaults: encryption off, no
     concurrent user limit, no continuous availability;
   - the **share permissions** to grant, and the old entries that are **not copied**, with why;
   - any share on this server that already has the name or the target folder;
   - the exact `New-SmbShare` command that runs on confirm.
2. **Create share…** opens a confirm panel that repeats the name, folder, permissions and
   settings. On **Create share** Syncdeck runs the preview again and refuses if anything changed
   since the one you confirmed, then creates the share with one `New-SmbShare`. It records what it
   created (name, folder, permissions, settings, when, by which Windows account).
3. **Remove share…** (rollback) appears once Syncdeck has created a share. It removes **only that
   share**, and only when it still points at the same folder, on the server that created it,
   with nobody connected and no file open. The folder and its files stay.

### Share name and permissions

- **Share name**: defaults to the old share's name, so namespace targets keep the same share
  name. Up to 80 characters, none of `\ / [ ] : | < > + = ; , ? * "`; a trailing `$` hides the
  share. Changing the name or the permission choice needs a new preview before creating.
- **Copy the old share's permissions** (default): every *allow* entry with Full, Change or Read
  that resolves on this server. Not copied, and listed: *deny* entries, custom rights, accounts
  local to the old server (`FS01\Scanners`), orphaned SIDs and accounts that don't resolve on
  this server. An account listed twice gets its highest right. Built-in and well-known accounts
  are granted by SID, so they work on any Windows language.
- **Authenticated Users: Full Control**: one share entry; the NTFS permissions (copied by the
  seed job with `/COPY:DATSO`) decide who can do what. Use it when the old share's permissions
  can't be read or copied.

NTFS permissions are never changed by this card.

### When it refuses

- A share with the same name already exists on this server (at any folder), or the target
  folder is already shared under another name. To use an existing share on the target folder,
  set the share name to that share's name and preview again: the checklist step then counts it
  as done, with nothing to create.
- The target folder does not exist (run the seed job first) or is not a local path.
- The old share could not be read (with **Copy**), or none of its permissions can be copied.
- Syncdeck is not running as administrator. Close it and start it with **Run as administrator**;
  Syncdeck never elevates itself.
- **Remove**: the share now points at another folder, someone is connected or has a file open,
  the open files can't be read, or the share was created on another server. If the share is
  already gone, the record is closed and nothing else happens.

### How it reads and writes

- Preview: `Get-SmbShare` and `Get-SmbShareAccess` on the old server over CIM (WinRM, else
  DCOM), or `Win32_Share` on servers older than Windows Server 2012 (which don't report ABE or
  caching: the defaults are used and the preview says so). On this server: `Get-SmbShare`,
  `Get-SmbShareAccess`, `Get-SmbOpenFile`.
- Create: `New-SmbShare` with `-FullAccess`, `-ChangeAccess` and `-ReadAccess`. Remove:
  `Remove-SmbShare` for the recorded share only. Both scripts check again right before writing.
  Values go to PowerShell as data, never as script text.

### Not tested against a real server yet

Create and remove have been tested only against the demo backend and with unit tests. **They
have not run on a real server yet.** Try them on a lab server first.

## DFS Namespace check

The **DFS Namespace** card reads the folder targets of the migration's **DFS namespace folder**.
It is read-only: it never changes a namespace, folder, target or share. Set the namespace folder
on the migration (**Edit**) first; the button is disabled without it.

It shows each target (`\\server\share`), whose server it is (this server, the old server, other),
its state (Online/Offline) and referral priority, and for targets on this server the local
folder the share points at.

### Verdicts

- **On the new target** when the namespace folder is online and at least one target on this
  server is **Online** and its share resolves to the migration's **target folder** (a target
  with a subfolder, `\\fs02\Data\Projects`, resolves to the share's path plus `Projects`). A
  target that points at another folder does not count: users would get the wrong data.
- **Old target removed** when the old server (the host in the source share) has no **Online**
  target. Offline or removed both count.

A check made for another namespace folder or target folder than the migration has now does not
count: the checklist asks you to check again.

### How it reads the data

- `Get-DfsnFolder` and `Get-DfsnFolderTarget` (DFSN module, same RSAT feature as DFSR).
- `Get-SmbShare` on this server for the share of each target on this server.
- Server names compare on the first DNS label, so `FS02` and `fs02.corp.local` match. A DNS
  alias (CNAME) in a target path or the source share is not resolved, so that target shows as
  "other".
- What the namespace is configured to do is not what clients already cached. Clients keep a
  referral until its cache time runs out; check one with `dfsutil /pktinfo` (or
  `dfsutil cache referral flush` to refresh it) on a client.

### When something can't be read

- **DFSN module missing**: install `RSAT-DFS-Mgmt-Con` (see the **Prerequisites** card).
- **Namespace root, not a folder**: the path is the root (`\\corp.local\files`). Set it to the
  folder under the root that points at the share. Root targets are not checked.
- **Folder can't be read**: the path does not exist, this server can't reach a domain controller
  or the namespace server, or the account has no rights.
- **No share on this server**: a target names this server but the share does not exist here.

### Not tested against a real namespace yet

The check has been run only on a machine without the DFSN module ("module missing"). Reading a
real namespace has been checked against Microsoft's documentation but **not yet against a live
namespace**.

## Switch the namespace

The **Switch the namespace** card points the migration's **DFS namespace folder** at this server.
It is the second step that changes anything. The preview only reads; each change and each undo
has its own confirm. It needs the share on this server (see
[Share on this server](#share-on-this-server)) and an account with rights on the namespace
(Domain Admins, or delegated management of the namespace). It does not need administrator rights
on this server.

1. **Preview changes** (read-only) runs the namespace check (the **DFS Namespace** card updates
   too) and reads the share on this server, then shows four changes with the exact PowerShell:
   1. **Add target**: `\\<this server>\<share>` as a folder target. The path follows the old
      target's style: `\\fs02.corp.local\Projects` when the old target uses a DNS name, else
      `\\FS02\Projects`. You can edit it (it must still be this server and the share). It is
      added **Online** only when the last **DFS Replication** check is Healthy and at most 24
      hours old; otherwise **Offline**. Referral priority stays at the default.
   2. **Bring online**: shown when a target on this server is Offline. Same DFS Replication rule.
   3. **Take old offline**: sets every **Online** target of the old server **Offline** in one
      action (for example `\\FS01\Projects` and `\\fs01.corp.local\Projects`). Allowed only when the
      check shows a target on this server **Online** on the target folder. The old targets stay
      in the namespace: undo sets them back Online.
   4. **Remove old target**: removes every **Offline** target of the old server from the folder
      in one action. Allowed only when all of these hold, from fresh checks:
      - every checklist step is done **from its own check**, which is the
        **Safe to remove old server** state with no **Force done** (an override never counts);
      - the new target is **Online** on the target folder, and no old target is still Online;
      - each old target has been **Offline for 7 days**, counted from when Syncdeck took it
        offline. A target taken offline by hand has no such record: removal is allowed, with a
        warning to make sure clients have used the new target for at least 7 days;
      - each target's referral priority could be read (it is recorded for undo).

      Undo adds each removed target back **Offline** with the referral priority it had. Then
      undo the take-offline to bring it back Online.
2. Each button opens a confirm panel with the PowerShell that runs. On confirm Syncdeck runs the
   preview again and refuses if anything changed since the one you confirmed (a target, the
   share, or the DFS Replication check getting older than 24 hours). Then it makes the change and
   records it: which targets, their state before and after, when and by which Windows account.
3. **Undo** sits on the newest change that is not undone yet: changes are undone newest first,
   so the new target can't be removed while the old one is still offline. Undo changes only the
   recorded targets and only if they still look the way Syncdeck left them; it never leaves the
   folder without an Online target. If the targets are already back (changed by hand), the record
   is closed and nothing else happens.

The checklist steps **Namespace on new target** and **Old target removed** still follow the
namespace check, which runs again after every change. **Force done** never unlocks a change: the
gates use fresh checks only.

Clients keep the old referral until their referral cache expires (the folder's referral TTL,
1800 seconds by default). To switch a client sooner, run `dfsutil cache referral flush` on that
client. Syncdeck never changes clients.

### When it refuses

- **Add target**: no share yet (create it first), the share points at another folder, the path
  is not this server or not the share, or this server already has a target with that share.
- **Bring online**: the DFS Replication check is not Healthy, missing, or older than 24 hours
  (check again), or the target's share points at another folder.
- **Take old offline**: the new target is not Online on the target folder yet, or the old server
  has no Online target.
- **Remove old target**: a checklist step is not done from its check (the card lists which), an
  old target is still Online, the new target is not Online, Syncdeck took the target offline
  less than 7 days ago (the card shows from when it can be removed), or its referral priority
  can't be read (remove it by hand if you must).
- **Any change**: the namespace can't be read, something changed since the preview, or
  **access denied**: the account Syncdeck runs as has no rights on the namespace. Syncdeck never
  tries another account; start it as an account that has the rights.
- **Undo**: a later change is not undone yet, the change was made on another server or for
  another namespace folder (undo it by hand), the target changed state since, or it would leave
  the folder with no Online target. Undo of a removal skips a target that is already back (added
  by hand).

### What it never does

Remove an Online target or a target on another server, change referral priority (except when
undo re-adds a removed target with its recorded priority), change namespace and folder settings,
touch the old server or its share, shares, NTFS permissions or DFS Replication, or flush client
caches. Removing the old share and decommissioning the old server stay manual.

### How it writes

`ps/dfsn_apply.ps1`: `New-DfsnFolderTarget`, `Remove-DfsnFolderTarget` (undo of an add only) and
`Set-DfsnFolderTarget -State` (nothing else). `ps/dfsn_remove.ps1` (removing old targets and its
undo): `Remove-DfsnFolderTarget` on Offline targets of the old server whose referral priority
still matches the preview, and `New-DfsnFolderTarget -State Offline` with the recorded
`-ReferralPriorityClass` / `-ReferralPriorityRank` for undo. Both scripts read the folder and its
targets again right before writing, check every target before the first write, and stop on any
difference. Values go to PowerShell as data, never as script text.

### Not tested against a real namespace yet

The changes have been tested only against the demo backend and with unit tests. **They have not
run against a real namespace yet.** Try them in a lab namespace first.

## GPO Paths check

The **GPO Paths** card looks for GPO settings that still point at the old server: Group Policy
Preferences **drive maps**, GPP **shortcuts** (user and computer side) and **folder
redirection**. It is read-only: it never changes a GPO, a link or a file in SYSVOL. It needs no
namespace folder, but uses it when set. One run feeds two checklist steps: **No drive maps to old
server** and **No redirects/shortcuts to old server**.

For every GPO in the domain it reads all three and shows the items that matter, grouped by GPO:
the GPO's name, status and links, then one row per item: what it is (drive letter, shortcut
name, redirected folder), action (Create, Replace, Update, Delete), path, what it points at, and
notes (item disabled, user or computer settings disabled, item-level targeting, label, where a
shortcut is created, which security group a redirection applies to).

### What each item counts as

| Points at | When | Blocks the step |
|---|---|---|
| **Old server** | The path's server is the old server (the host in the source share). | Yes, unless the item is disabled or the GPO's user settings are disabled. |
| **Namespace** | The path is the migration's namespace folder or below it. | No. This is what you want. |
| **Variable path** | The path has a `%VARIABLE%`, for example `\\%HOMESERVER%\Home`. | No, but it is listed as a warning: check it by hand. |
| anything else | Another server or share. | Not shown. |

A map whose server is the old server counts as **Old server** even with a variable further down
the path (`\\fs01\Home$\%USERNAME%`). The step is done when no enabled map points at the old
server and every GPO's drive maps could be read.

- A **disabled item**, or an item inside a disabled collection, is shown but does not block.
- A GPO with **user settings disabled** (or all settings disabled) is shown but does not block.
- A GPO that is **not linked** still blocks: it can be linked again. Remove the map or disable it.
- **Item-level targeting** is shown, not evaluated: a targeted map to the old server blocks.

### Shortcuts and folder redirection

Same rules as drive maps, with these differences:

- **Shortcuts** count only when the target is a file system path. Shortcuts to a URL or a shell
  object are ignored. User shortcuts follow the GPO's user settings; **computer shortcuts follow
  its computer settings** (a GPO with computer settings disabled does not block them).
- **Folder redirection** lists each redirected folder per security group ("everyone" or the
  group name). Folders that follow their parent (Pictures under Documents), that go back to the
  local profile, or that go to the user's home directory are ignored: they have no path of their
  own. Redirection is a user setting, so a GPO with user settings disabled does not block.
- **Local paths** are ignored for both: `C:\...`, or a path that starts with a variable that is
  always local, such as `%ProgramFiles%`, `%USERPROFILE%` or `%DesktopDir%`. Other variables
  (`%LOGONSERVER%`, `%HOMESHARE%`, `\\%HOMESERVER%\...`) are warnings.

The step is done when no enabled shortcut or redirection points at the old server and every
GPO's shortcut and redirection files could be read.

A check made for another old server or namespace folder than the migration has now does not
count: the checklist asks you to check again. So does a check made before shortcuts and
redirection were added (it covered drive maps only).

### How it reads the data

- `Get-GPO -All` lists the GPOs (GroupPolicy module, GPMC).
- Each GPO's files are read straight from `\\<domain>\SYSVOL\<domain>\Policies\{GUID}\`. No GPO
  report is built for most GPOs:
  - `User\Preferences\Drives\Drives.xml` (drive maps);
  - `User\Preferences\Shortcuts\Shortcuts.xml` and `Machine\Preferences\Shortcuts\Shortcuts.xml`;
  - `User\Documents & Settings\fdeploy1.ini`, or `fdeploy.ini` when there is no `fdeploy1.ini`
    (the same order Windows clients use, per Microsoft's MS-GPFR specification).
- `Get-GPOReport -ReportType Xml` runs only for GPOs with a relevant item, one at a time, to read
  their links. Security group SIDs in a redirection are resolved to names on this server.
- Server names compare on the first DNS label, so `FS01` and `fs01.corp.local` match. IP
  addresses compare whole. DNS aliases (CNAMEs) and variables are not resolved.
- The check can take up to two minutes in a large domain.

Not checked: logon scripts (`net use`), drive maps users made themselves (persistent mappings on
clients), the AD home folder (`homeDirectory`) of user accounts, and shortcuts users made
themselves.

### When something can't be read

- **GroupPolicy module missing**: install `GPMC` (see the **Prerequisites** card).
- **SYSVOL unreachable**: this server can't open `\\<domain>\SYSVOL`. Check DNS and that a domain
  controller is reachable.
- **GPOs can't be listed**: this server is not domain-joined, no domain controller answered, or
  the account has no rights. Run Syncdeck as a domain account.
- **One GPO's drive maps can't be read**: shown on that GPO and blocks the drive map step,
  because it may hold a map to the old server.
- **One GPO's shortcuts or redirection can't be read**: shown on that GPO and blocks the
  redirects/shortcuts step only.
- **Links can't be read**: the GPO shows "links unknown"; its items still count.

### Not tested against a real domain yet

The check has been run only on a machine without the GroupPolicy module ("module missing").
Reading real GPOs has been checked against Microsoft's documentation but **not yet against a live
domain**. The home-directory redirection is recognised by a path starting with `%HOMESHARE%`;
that encoding is not in Microsoft's specification and has not been confirmed on a real GPO.

## Cutover checklist

| Step | How it is checked |
|---|---|
| **Seed complete** | Automatic. The seed job's last real run (not a preview) finished with *Success* or *Warnings*, 0 failed files, and no fatal error (robocopy exit code bit 16). |
| **DFSR healthy** | Automatic: done when the last **DFS Replication** check said **Healthy**. Run the check again after changes; the step follows the last result. The **From last check / Force done / Force not done** menu overrides it. A tick from an earlier version becomes **Force done**. |
| **Share created on new server** | Automatic: done when the last share **preview** found a share with the planned name on this server pointing at the target folder (created by Syncdeck or already there). Same override menu. Existing migrations show it as not done until you preview the share. |
| **Namespace on new target** | Automatic: done when the last **DFS Namespace** check found an online target on this server pointing at the target folder. Same override menu. A tick from an earlier version becomes **Force done**. |
| **Old target removed** | Automatic: done when the last **DFS Namespace** check found no online target on the old server. Same override menu. A tick from an earlier version becomes **Force done**. |
| **No drive maps to old server** | Automatic: done when the last **GPO Paths** check found no enabled drive map to the old server. Same override menu. Migrations made before this step show it as not done until you run the check. |
| **No redirects/shortcuts to old server** | Automatic: done when the last **GPO Paths** check found no enabled folder redirection or shortcut to the old server. Same override menu. A GPO check made before this step shows it as not done until you check again. |

When all seven are done, the page shows **Safe to remove old server**.

Deleting a migration only removes the migration record. The seed job and its history stay.

## Coming later

Removing the old share and decommissioning the old server stay manual for now. The old target
can be removed from the **Switch the namespace** card (see
[Switch the namespace](#switch-the-namespace)).
