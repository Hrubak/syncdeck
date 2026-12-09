# Troubleshooting

## Sign-in errors (AADSTS)

| Error | Fix |
|---|---|
| `AADSTS7000218` (client_assertion or client_secret required) | App registration → Authentication → **Allow public client flows: Yes**. |
| `AADSTS50011` (redirect URI mismatch) | Add platform **Mobile and desktop applications** with redirect URI `http://localhost`. |
| `AADSTS65001` / `AADSTS90094` (consent required) | An admin selects **Grant admin consent** on the app's API permissions. |
| `AADSTS7000215` (invalid client secret) | The secret is wrong or expired. Create a new one and save it in the connection. Paste the secret's *value*, not its ID. |
| `AADSTS700016` (application not found) | Wrong client ID, or the tenant field points at a different tenant. |
| `AADSTS53003` (blocked by Conditional Access) | A policy blocks the sign-in (device, location, app). Ask your Entra admin. |
| `invalid_grant` during a run | The refresh token expired or was revoked. Open the job's SharePoint picker and sign in again. |

Sign-in times out after 5 minutes. If the browser does not open, check the default browser
setting in Windows.

## Network share errors (1326, 53, 1219)

See [Network credentials → Errors](smb-credentials.md#errors). The most common one is **1219**:
you already have a session to that server under different credentials. Run `net use`, delete
the session for that server (`net use \\server\share /delete`), and retry.

## Access is denied (os error 5) reading the source

A SharePoint job reports **Access is denied (os error 5)** for folders or files whose NTFS
permissions deny the account Syncdeck runs as, even an elevated Domain Admin (HR or payroll
folders often deny everyone but a few people). Don't change the permissions on the source;
turn on **Backup mode: read folders this account is denied** in the job's Copy options instead:
- Syncdeck then reads like `robocopy /B`: it enables the *Back up files and directories*
  privilege (SeBackupPrivilege) for the run and opens folders and files with backup semantics.
  It only reads: no permissions, owners or files on the source change.
- Run Syncdeck **as administrator** (right-click → Run as administrator) with an account that
  has *Back up files and directories* (Administrators and Backup Operators have it by default).
  Without it the run stops at the start with "Backup mode needs Syncdeck run as administrator…"
  and nothing is uploaded.
- For a UNC source the right must apply on the file server as well. Running Syncdeck on the
  file server itself, against the local path, is the reliable setup.
- **Restricted files lose their NTFS restrictions in SharePoint.** Uploaded files take the
  library's (or target folder's) permissions. Check who can open the target folder before the
  first run, or upload restricted folders to a library with matching permissions.

## Access denied (403)

The account (or the app, for app-only) cannot write to the library. Check that:
- the signed-in user has at least *Edit* (Contribute) on the library, or
- the app has `Sites.ReadWrite.All` with admin consent, or a `Sites.Selected` grant with write
  access on that site.

## Names SharePoint rejects

The preview lists these as **Failed** with the reason; they are skipped when the job runs:
- the characters `" * : < > ? | #`
- reserved names: `CON`, `PRN`, `AUX`, `NUL`, `COM0`–`COM9`, `LPT0`–`LPT9` (with any extension),
  `.lock`, `desktop.ini`, and any name containing `_vti_`
- folders named `Forms` (any case, at any depth): SharePoint keeps that name for the library's
  list forms (`Name is reserved for list forms folder`). The folder and everything in it are
  skipped; rename it at the source, e.g. to `Forms (old)`
- file names starting with `~$` (Office owner files; the default filters exclude them already)
- leading or trailing spaces, and trailing dots
- a decoded path over 400 characters, counted from the site path, e.g.
  `/sites/Projects/Shared Documents/…/file.docx`
- files over 250 GB

Rename the items at the source, or exclude them with a filter.

Note: `#` and `%` are allowed; SharePoint Online accepts them and Syncdeck encodes them in
requests. Very old OneDrive sync clients and hand-built links can still trip over them.

## Office files

After an upload, SharePoint writes library metadata into Office files (property promotion and
demotion). Their size and eTag in SharePoint change, even though nobody edited them. A plain
size/date comparison would then re-upload every Office file on every run.

Syncdeck records, for each file it uploads, the SharePoint item ID and the local file's size and
modified date. While the local file still matches that record and the item is still the same, the
file is up to date, whatever its size in SharePoint.

The trade-off: if someone edits that file in SharePoint, Syncdeck does not overwrite the edit
until the local file changes.

## Throttling

SharePoint limits how fast one app or user can send requests. When it answers `429` or `503`,
Syncdeck waits for the time SharePoint asks for (`Retry-After`) and tries again; these waits do not
count against the job's retries. The run log ends with how many requests were throttled.

If a job is throttled a lot, lower **Parallel uploads** in the job (4 is a good start) or schedule
it outside office hours.

## Interrupted uploads

Large files upload in 10 MiB chunks through an upload session. If a run is cancelled or the
network drops, the session is remembered. The next attempt (a retry, or the next run, while the
session is still valid and the local file is unchanged) continues from the last chunk SharePoint
received.

## Mirror deleted something

Mirror deletes items that exist only in SharePoint. They go to the site's **recycle bin**:
SharePoint site → Settings → Site contents → Recycle bin. Items stay there 93 days by default.
Always review the **Extra** list in the preview before the first mirror run.

## The first preview is slow

The first preview of a library reads the whole library with Graph delta (999 items per request),
because Graph cannot list changes for just one folder in SharePoint. Later previews read only the
changes since the last run.

## "has data but no readable tables" at startup

Syncdeck found `syncdeck.db` or `sharepoint.db` (in `%APPDATA%\com.syncdeck.app`) with data
in it but could not read its tables, and stopped rather than set up an empty database over it.

1. Close Syncdeck and anything else that opens these files (scripts, DB browsers, tests).
2. Copy the `.db`, `.db-wal` and `.db-shm` files somewhere safe.
3. Start Syncdeck again. Once nothing else holds the files, it usually opens normally.

If it still stops, the database is damaged. Keep the copies, then move the three files out of the
folder to start with an empty database. Don't open the live database files with other tools
while Syncdeck is running.

## Logs

Each run writes a log at `%APPDATA%\com.syncdeck.app\logs\<job>\<run>.log`, also shown in the
run's detail page. With logging set to *Changed files* or *Verbose*, every uploaded file is listed;
errors are always listed.

## Verification mismatch or skipped files

Only jobs with **Verify after copy** turned on are checked. See [Verify after copy](verification.md).

- **Run failed with "Verification failed: N files differ".** Open the run report, then the
  **Mismatch** tab in Actions. Each row shows the source and destination hashes.
  - Run the job again. If the file is copied again and then matches, the first copy was damaged
    in transit.
  - If the same file mismatches every time, check the destination's disk or share (SMART, NAS
    scrub, event log), and anything that rewrites files after they land, such as antivirus or a
    sync client.
  - Local or UNC job with **Copy attributes & timestamps** off: a source file that changed while
    the job ran also shows as a mismatch. Turn the option on so such files are reported as skipped.
- **Office documents are skipped on a SharePoint job.** Expected. SharePoint writes its library
  properties into Word, Excel, PowerPoint and Visio files after upload, so the stored copy no
  longer matches the local file byte for byte. The run log says so for each file. The upload
  itself succeeded.
- **Other files are skipped on a SharePoint job.** SharePoint hadn't computed the file's QuickXorHash
  yet. This is more likely right after large uploads. The file was uploaded; it just wasn't
  compared. Syncdeck doesn't verify files that are already in sync, so it isn't checked on the
  next run either.
