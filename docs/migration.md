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
   - **DFS namespace folder** (optional): for example `\\corp.local\files\Projects`. Later
     versions use it to show namespace targets.
2. **Create seed job.** This makes an ordinary job named `<migration> — DFSR pre-seed` and links
   it. You can open, preview and run it like any other job.
3. **Run seed.** Preview first if you want to see what it will copy. Only a real run counts for
   the checklist.
4. Set up or finish DFS Replication for the folder in DFS Management. Then work through the
   checklist.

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

## Cutover checklist

| Step | How it is checked |
|---|---|
| **Seed complete** | Automatic. The seed job's last real run (not a preview) finished with *Success* or *Warnings*, 0 failed files, and no fatal error (robocopy exit code bit 16). |
| **DFSR healthy** | Manual tick for now: backlog near zero and initial sync finished (`Get-DfsrBacklog`, DFS Management). |
| **Namespace on new target** | Manual tick for now: the namespace folder has an enabled target on this server. |
| **Old target removed** | Manual tick: the old server's target is disabled or removed from the namespace. |

When all four are done, the page shows **Safe to remove old server**.

Deleting a migration only removes the migration record. The seed job and its history stay.

## Coming later

Read-only reports first, then writes with preview and rollback: DFSR health and backlog,
namespace targets, GPO drive-map report, and finally recreating the share, applying permissions
and switching namespace targets.
