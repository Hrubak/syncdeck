# Network credentials (authenticated SMB)

Use a saved network credential when a job's source or destination is a share that your
Windows sign-in can't open:
- a file server in another domain or a workgroup (common during server migrations)
- a NAS share with its own local accounts
- running Syncdeck on a machine that isn't domain-joined

## Add a credential

1. **Settings → Network credentials → Add.**
2. **Share:** `\\server\share`. It applies to every job path under that share, so
   `\\fs01\data\Projects` and `\\FS01\Data\HR` both use the credential for `\\fs01\data`. A
   deeper path or different case is fine: Syncdeck stores the share part, lower-cased.
3. **Username:** `DOMAIN\user`, `SERVER\user` (local account on that server or NAS), or
   `user@domain`.
4. **Password**, then **Save**. To change the username later without retyping the password,
   edit the entry and leave the password blank.
5. **Test** connects, opens the share, and disconnects again.

Once a job's path matches a saved credential, the job editor shows **Using saved credential
DOMAIN\user** under the path.

## How connections are opened and closed

- Before every preview, run (including verification) and path check, Syncdeck connects to the
  job's share(s) with the saved credential. It doesn't map a drive letter.
- **If the share already opens as you** (domain access, or your own `net use`), Syncdeck doesn't
  connect, and it never closes that session.
- **Guest access counts as "already opens".** If a NAS share allows guest or anonymous access,
  Syncdeck sees it as reachable and doesn't sign in with the saved credential, so writes can
  fail with access denied. Turn off guest access on that share (Synology: Control Panel → User
  & Group → Guest disabled, or no guest permission on the shared folder).
- Connections Syncdeck opened are closed when the last run using that share ends, including
  failed and cancelled runs. Two jobs on the same share at once share one connection. If a
  cancelled copy still has files open, Syncdeck retries the disconnect for about 2 seconds.
- **Test** while a job is running on that share reports the running job's connection instead of
  opening a new one.

## Errors

| Message | Cause and fix |
|---|---|
| Wrong username or password for `\\server\share` | Windows error 1326 or 86. Edit the credential and retype the password. Check the account isn't locked or expired. |
| Wrong username or password … the NAS offered guest access instead | Windows error 1272. Many NAS units (Samba-based: Buffalo, older Synology/QNAP) treat an unknown account as a guest, and Windows 11 blocks guest logons. Check the account exists on the NAS and the username matches, e.g. `LS220D0F4\user` or just `user`. |
| Can't reach `\\server\share` | Windows error 53 or 67: the server name doesn't resolve, the share name is wrong, or the firewall blocks SMB (TCP 445). |
| Windows already has a connection to `server` under a different account | Windows error 1219: Windows allows one set of credentials per server per sign-in session. Run `net use` to list sessions, then `net use \\server\share /delete` (or sign out) and retry. Explorer windows open on that server also hold a session. |
| No saved password for `\\server\share` | The password is missing from Credential Manager. Edit the credential and enter it again. |
| Signed in, but `\\server\share` could not be opened | The account authenticated but has no share or NTFS access to that path. |

The 1219 rule also applies across shares: Windows allows one account per server, so Syncdeck
won't save a second credential for the same server with a different username.

## Security

- The password is stored only in Windows Credential Manager (generic credential
  `Syncdeck/SMB/<id>/password`, this Windows user). The share and username are stored in
  Syncdeck's database. Neither the password nor the database entry is written to logs.
- Deleting a credential in Settings also removes its password from Credential Manager.
