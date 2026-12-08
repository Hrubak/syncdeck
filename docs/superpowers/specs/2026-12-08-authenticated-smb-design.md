# Authenticated SMB — design (short)

## Intent
Jobs must reach `\\server\share` paths that need credentials other than the signed-in user
(cross-domain/workgroup file servers during migrations, NAS shares) for preview, run, verify
and scheduled runs, without a manual `net use`.

## Goals / non-goals
- Goals: saved per-share credentials; auto-connect around every run; clear errors; password only in Credential Manager.
- Non-goals: drive letters, server-wide `\\server` entries, NFS, service mode, migration helper.
- Anti-goal: closing or clobbering an SMB session the user opened themselves.

## Approaches
1. **Saved per-share credentials + `WNetAddConnection2W` around each run (picked).** Scoped, reversible, errors surfaced per run.
2. `cmdkey`-style domain credential: simpler, but server-wide, persists outside Syncdeck, same 1219 failure with less control.
3. Per-job credentials: duplicates passwords across jobs.

## Design
- `SmbCredential { id, root, username }` in SQLite (`smb_credentials` setting/table); password in Credential Manager at `Syncdeck/SMB/<id>/password`. Never logged.
- `src-tauri/src/smb.rs`: `find(root list, path)` = longest case-insensitive `\\server\share` prefix match; `connect` (`WNetAddConnection2W`, no local name, temporary); ref-counted guard; disconnect only connections Syncdeck created, when the count hits 0. Error mapping: 1326 bad credentials, 53/67 unreachable, 1219 conflicting session (tell user to drop their `net use`), 86 bad password.
- `runs.rs` acquires guards for source and destination before calling the engine (engine-agnostic; engines unchanged).
- Tauri commands: list / save / delete / test. Mock mirrors them.
- UI: Settings → "Network credentials" list (share, username, write-only password, Test, Delete). JobEditor shows "Using saved credential DOMAIN\user" under a matching UNC path.
- Docs: `docs/smb-credentials.md`, README user guide line, CHANGELOG [Unreleased].

## Acceptance
- Add/test/delete credential; password absent from SQLite and logs.
- Job on protected share previews, runs, verifies, and runs on schedule without manual `net use`.
- Syncdeck's own connection removed after run; user's pre-existing connection untouched.
- Unit tests: prefix matching, error mapping. Manual test against a real protected share (user).

## Left to the builder
Storage shape (settings JSON vs table), exact component layout matching Settings page style.
