# Authenticated SMB Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Jobs reach `\\server\share` paths that need non-logon credentials, using saved per-share credentials connected around each run.

**Architecture:** New `src-tauri/src/smb.rs` holds matching, error mapping, and a ref-counted connection registry over a `Connector` trait (WNet in production, fake in tests). `runs.rs::execute_phases` and `lib.rs::validate_path` acquire RAII guards before touching paths; engines are unchanged. Credentials list lives in the `settings` table under key `smb`; passwords live only in Credential Manager.

**Tech Stack:** Rust (windows-sys WNet), Tauri 2 commands, React/TS (Settings page, JobEditor), mock backend.

**Spec:** `docs/superpowers/specs/2026-12-08-authenticated-smb-design.md`

## Global Constraints
- Password only in Credential Manager at `Syncdeck/SMB/<id>/password`; never in SQLite, logs, events, or error strings.
- serde camelCase; `model.rs` and `src/lib/types.ts` change together.
- Engines (`src-tauri/src/engine/**`) are not modified.
- Connect without a drive letter (`lpLocalName = null`), `CONNECT_TEMPORARY`; disconnect with `fForce = FALSE`.
- Never disconnect a connection Syncdeck did not create.
- Error copy: 1326/86 → "Wrong username or password for {root}"; 53/67 → "Can't reach {root}"; 1219 → "You already have a connection to {server} with different credentials. Close it (net use \\\\{server}\\... /delete) or sign out, then retry."; other → "Could not connect to {root}: Windows error {code}".
- CHANGELOG [Unreleased] entry under "Added".

## Review Focus
1. Path variants (`\\NAS\Share\sub\`, different case, trailing backslash, `\\?\UNC\nas\share\x`) must match the same saved root → test `matches_path_variants` (Task 1).
2. Share already reachable (user's own `net use` or domain access) → Syncdeck must not connect and must not disconnect it → test `already_reachable_is_not_connected_or_closed` (Task 1).
3. Two concurrent runs on the same share → second run's finish must not drop the first's connection → test `refcount_keeps_connection_until_last_guard` (Task 1).
4. Run fails or is cancelled → connection still released (guard `Drop`) → test `guard_drop_disconnects` (Task 1).
5. Credential saved but password missing from Credential Manager → run fails with "No saved password for {root}" before the engine starts → test `missing_password_errors` (Task 1).

---

### Task 1: `smb.rs` core (matching, errors, registry)

**Files:**
- Create: `src-tauri/src/smb.rs` (with `#[cfg(test)] mod tests`)
- Modify: `src-tauri/src/lib.rs` (`mod smb;`), `src-tauri/Cargo.toml` (add `"Win32_NetworkManagement_WNet"` to windows-sys features)

**Interfaces:**
- Produces:
  - `pub fn share_root(path: &str) -> Option<String>` — lower-cased `\\server\share` (strips `\\?\UNC\`, trailing parts); `None` for non-UNC.
  - `pub fn find<'a>(creds: &'a [SmbCredential], path: &str) -> Option<&'a SmbCredential>` — equal `share_root`.
  - `pub fn error_message(code: u32, root: &str) -> String` — copy from Global Constraints.
  - `pub fn password_target(id: &str) -> String` → `"Syncdeck/SMB/{id}/password"`.
  - `pub trait Connector: Send + Sync { fn reachable(&self, root: &str) -> bool; fn connect(&self, root: &str, user: &str, pass: &str) -> Result<(), u32>; fn disconnect(&self, root: &str); }`
  - `pub struct WNetConnector;` (cfg(windows) WNetAddConnection2W / WNetCancelConnection2W; `reachable` = `fs::metadata(root).is_ok()` on a thread with 4 s timeout)
  - `pub struct Registry<C: Connector>` with `pub fn acquire(self: &Arc<Self>, creds: &[SmbCredential], paths: &[&str], password: impl Fn(&str) -> Option<String>) -> Result<Vec<Guard<C>>, String>`; `Guard` decrements on `Drop` and calls `disconnect` at 0 only if Syncdeck connected it.
  - `pub fn global() -> &'static Arc<Registry<WNetConnector>>` (OnceLock).
- Consumes: `SmbCredential` from Task 2 — define it in `model.rs` in this task (`id: String, root: String, username: String, #[serde(default)] has_password: bool`).

- [ ] **Step 1: Write failing tests** with a `FakeConnector` (records calls; configurable `reachable` and connect result):
  - `matches_path_variants`: `share_root` of `\\NAS\Share\sub\`, `\\nas\share`, `\\?\UNC\nas\share\x` all == `\\nas\share`; `share_root("C:\\x") == None`.
  - `error_messages`: 1326 and 1219 produce the exact copy (1219 mentions server `nas`).
  - `already_reachable_is_not_connected_or_closed`: reachable=true → `acquire` Ok, no connect; drop guards → no disconnect.
  - `refcount_keeps_connection_until_last_guard`: two acquires on same root → 1 connect; drop first → 0 disconnects; drop second → 1 disconnect.
  - `guard_drop_disconnects`: single acquire then drop → 1 disconnect.
  - `missing_password_errors`: password closure returns None → Err contains "No saved password for \\\\nas\\share", no connect.
  - `connect_failure_maps_code`: fake returns Err(1326) → Err == `error_message(1326, ..)`; no guard retained.
- [ ] **Step 2: Run** `cd src-tauri; cargo test --lib smb` → FAIL (not defined).
- [ ] **Step 3: Implement** `smb.rs` per Interfaces. Registry state: `Mutex<HashMap<String /*root*/, (usize /*count*/, bool /*created*/)>>`; paths with no matching credential are skipped; dedupe roots within one `acquire` call.
- [ ] **Step 4: Run** `cargo test --lib smb` → PASS; `cargo build` → OK.
- [ ] **Step 5: Commit** `Add SMB connection registry`.

### Task 2: Storage, commands, run hook

**Files:**
- Modify: `src-tauri/src/store.rs` (`smb_credentials()`, `save_smb_credentials()` on settings key `'smb'`), `src-tauri/src/lib.rs` (commands + `validate_path` guard), `src-tauri/src/runs.rs:466` (`execute_phases`), `src-tauri/src/model.rs` (`SmbCredentialInput`)

**Interfaces:**
- Consumes: Task 1 `smb::{find, global, password_target, error_message}`, `SmbCredential`.
- Produces (Tauri commands, registered in `generate_handler!`):
  - `smb_list() -> Vec<SmbCredential>` (`has_password` from `credman::get(..).is_some()`)
  - `smb_save(cred: SmbCredentialInput { id: Option<String>, root: String, username: String, password: Option<String> }) -> SmbCredential` — validates `share_root(root).is_some()` ("Enter a share as \\\\server\\share") and non-empty username; stores normalized root; writes password only when `Some` and non-empty.
  - `smb_delete(id: String)` — removes entry and Credential Manager password.
  - `smb_test(id: String) -> Result<String, String>` — acquire, `fs::metadata(root)`, release; Ok "Connected to {root} as {user}".
- `Store::smb_credentials(&self) -> Vec<SmbCredential>`; `Store::save_smb_credentials(&self, v: &[SmbCredential]) -> R<()>`.

- [ ] **Step 1: Failing test** in `store.rs` tests: `smb_credentials_roundtrip` — save two, read back equal; raw `settings` row JSON does not contain `"password"`.
- [ ] **Step 2: Run** `cargo test --lib store` → FAIL.
- [ ] **Step 3: Implement** store fns, commands (use `spawn_blocking` like `sp_commands::blocking`).
- [ ] **Step 4: Hook** at top of `execute_phases`: `let _smb = match smb::global().acquire(&self.store.smb_credentials(), &[&job.draft.source, &job.draft.destination], |id| credman::get(&smb::password_target(id))) { Ok(g) => g, Err(m) => return EngineOutcome { error: Some(m), ..Default::default() } };` (SharePoint destination is https → no match). Same acquire in `validate_path` (needs `State<AppState>` for the store) held during the metadata check.
- [ ] **Step 5: Run** `cargo test --lib` → PASS; `cargo build` → OK.
- [ ] **Step 6: Commit** `Add SMB credential storage, commands and run hook`.

### Task 3: UI and mock

**Files:**
- Modify: `src/lib/types.ts` (`SmbCredential`, `SmbCredentialInput`), `src/api/backend.ts`, `src/api/tauri.ts`, `src/api/mock.ts`, `src/pages/Settings.tsx`, `src/pages/JobEditor.tsx`
- Create: `src/components/SmbCredentials.tsx`

**Interfaces:**
- Consumes: Task 2 commands. Backend methods: `smbList(): Promise<SmbCredential[]>`, `smbSave(c: SmbCredentialInput): Promise<SmbCredential>`, `smbDelete(id: string): Promise<void>`, `smbTest(id: string): Promise<string>`.
- Mock: in-memory list seeded with one entry (`\\nas01\archive`, `NAS01\syncsvc`); `smbTest` resolves for it, rejects with the 1326 copy for any root containing "bad".

- [ ] **Step 1: Implement** types + backend/tauri/mock bindings.
- [ ] **Step 2: Implement** `SmbCredentials.tsx` (list: share, username, "password saved" badge; add/edit form with password input that is blank on edit = keep; Test shows result inline; Delete confirms) using `components/ui.tsx` primitives; add as a section in `Settings.tsx` titled "Network credentials".
- [ ] **Step 3: JobEditor** — under source/destination inputs, when `smbList()` has an entry whose normalized root prefixes the path (same rule as `share_root`, implemented in `src/lib/smb.ts` `shareRoot(path)`), show "Using saved credential {username}".
- [ ] **Step 4: Run** `npm run build` → OK. Preview (`npm run dev`): add, test (ok + "bad" failure), delete; JobEditor hint appears for `\\nas01\archive\x`.
- [ ] **Step 5: Commit** `Add network credentials UI`.

### Task 4: Docs

**Files:** Create `docs/smb-credentials.md`; Modify `README.md` (User guide line + link), `CHANGELOG.md` ([Unreleased] → Added), `CLAUDE.md` (layout line for `smb.rs`), `docs/troubleshooting.md` (1219 entry).

- [ ] **Step 1: Write** docs: when to use, adding a credential, how connections are opened/closed, error table (1326, 53/67, 1219 with `net use` fix), security note (Credential Manager only).
- [ ] **Step 2: Commit** `Document authenticated SMB`.
