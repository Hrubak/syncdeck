//! Authenticated SMB: saved per-share credentials, connected (without a drive letter)
//! around runs and path checks. Sits above the engines: robocopy and the SharePoint
//! engine just see a reachable UNC path. Passwords live only in Credential Manager.
//!
//! A connection is opened only when the share is not already reachable as the current
//! user, and closed only by the last `Guard` for it, so a session the user opened
//! themselves (`net use`, Explorer) is never touched.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;

use crate::model::SmbCredential;

/// Lower-case `\\server\share` for a UNC path (also `\\?\UNC\server\share\...`);
/// `None` for anything else.
pub fn share_root(path: &str) -> Option<String> {
    let p = path.trim().replace('/', r"\");
    let lower = p.to_lowercase();
    let rest = if lower.starts_with(r"\\?\unc\") {
        &p[8..]
    } else {
        p.strip_prefix(r"\\")?
    };
    let mut parts = rest.split('\\').filter(|s| !s.is_empty());
    let (server, share) = (parts.next()?, parts.next()?);
    if server == "?" || server == "." {
        return None;
    }
    Some(format!(r"\\{server}\{share}").to_lowercase())
}

/// The saved credential whose share contains `path`.
pub fn find<'a>(creds: &'a [SmbCredential], path: &str) -> Option<&'a SmbCredential> {
    let root = share_root(path)?;
    creds.iter().find(|c| share_root(&c.root).as_deref() == Some(root.as_str()))
}

/// Plain-language message for a WNet error code.
pub fn error_message(code: u32, root: &str) -> String {
    match code {
        1326 | 86 => format!("Wrong username or password for {root}"),
        53 | 67 => format!("Can't reach {root}"),
        // ERROR_SMB_GUEST_LOGON_BLOCKED: Samba NAS fell back to guest for an unknown account.
        1272 => format!("Wrong username or password for {root}: the NAS offered guest access instead, which Windows blocks. Check that the account exists on the NAS and the username is spelled as the NAS shows it."),
        1219 => {
            let server = root.trim_start_matches('\\').split('\\').next().unwrap_or(root);
            format!(r"Windows already has a connection to {server} under a different account (yours, or another saved credential). Close it (net use \\{server}\... /delete) or sign out, then retry.")
        }
        _ => format!("Could not connect to {root}: Windows error {code}"),
    }
}

/// Server part of a normalized root (`\\nas\share` -> `nas`).
pub fn server_of(root: &str) -> String {
    root.trim_start_matches('\\').split('\\').next().unwrap_or("").to_lowercase()
}

/// Windows allows one account per server per sign-in session (else error 1219). Returns a
/// message when saving `username` for `root` would clash with another saved credential.
pub fn server_conflict(creds: &[SmbCredential], root: &str, username: &str, editing: Option<&str>) -> Option<String> {
    let server = server_of(&share_root(root)?);
    creds
        .iter()
        .filter(|c| Some(c.id.as_str()) != editing && server_of(&c.root) == server && !c.username.eq_ignore_ascii_case(username.trim()))
        .map(|c| format!("Windows allows one account per server: {} already uses {} for {}. Use the same account.", server, c.username, c.root))
        .next()
}

pub fn password_target(id: &str) -> String {
    format!("Syncdeck/SMB/{id}/password")
}

pub trait Connector: Send + Sync {
    /// The share opens as the current user, without Syncdeck connecting.
    fn reachable(&self, root: &str) -> bool;
    fn connect(&self, root: &str, user: &str, pass: &str) -> Result<(), u32>;
    fn disconnect(&self, root: &str) -> Result<(), u32>;
}

/// ERROR_OPEN_FILES: a just-cancelled copy may still have handles open for a moment.
const ERROR_OPEN_FILES: u32 = 2401;
const DISCONNECT_TRIES: usize = 5;
#[cfg(not(test))]
const DISCONNECT_WAIT: std::time::Duration = std::time::Duration::from_millis(400);
#[cfg(test)]
const DISCONNECT_WAIT: std::time::Duration = std::time::Duration::from_millis(1);

/// Ref-counted connections Syncdeck holds, per share root.
///
/// Locking: `held` is only ever held briefly (never across network calls). Connecting and
/// disconnecting one root is serialized by that root's `slots` lock, so a slow or dead
/// server never blocks runs on other shares. Order is always slot -> held.
pub struct Registry<C: Connector> {
    connector: C,
    /// root -> (guards alive, whether Syncdeck opened the connection)
    held: Mutex<HashMap<String, (usize, bool)>>,
    slots: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// Keeps one share connected while alive.
pub struct Guard<C: Connector> {
    reg: Arc<Registry<C>>,
    root: String,
}

impl<C: Connector> Registry<C> {
    pub fn new(connector: C) -> Arc<Self> {
        Arc::new(Registry { connector, held: Mutex::new(HashMap::new()), slots: Mutex::new(HashMap::new()) })
    }

    /// For the share containing `path`: `Some(opened_by_syncdeck)` while a run or check holds it.
    pub fn holds(&self, path: &str) -> Option<bool> {
        let root = share_root(path)?;
        self.held.lock().get(&root).map(|e| e.1)
    }

    fn slot(&self, root: &str) -> Arc<Mutex<()>> {
        self.slots.lock().entry(root.to_string()).or_default().clone()
    }

    /// Connects every share in `paths` that has a saved credential. Paths without one are
    /// left alone. On error, nothing acquired by this call stays held.
    pub fn acquire(self: &Arc<Self>, creds: &[SmbCredential], paths: &[&str], password: impl Fn(&str) -> Option<String>) -> Result<Vec<Guard<C>>, String> {
        let mut out: Vec<Guard<C>> = Vec::new();
        for path in paths {
            let Some(cred) = find(creds, path) else { continue };
            let Some(root) = share_root(&cred.root) else { continue };
            if out.iter().any(|g| g.root == root) {
                continue;
            }
            // Only one acquire/release of this root at a time; other roots proceed.
            let slot = self.slot(&root);
            let _connecting = slot.lock();
            let server_held = {
                let mut held = self.held.lock();
                if let Some(e) = held.get_mut(&root) {
                    e.0 += 1;
                    drop(held);
                    out.push(Guard { reg: self.clone(), root });
                    continue;
                }
                let server = server_of(&root);
                held.iter().any(|(r, e)| e.1 && server_of(r) == server)
            };
            // A share that opens only through a session Syncdeck holds on the same server
            // must get its own connection, or releasing that session would cut it off.
            let created = if !server_held && self.connector.reachable(&root) {
                false
            } else {
                let pass = password(&cred.id).ok_or_else(|| format!("No saved password for {root}"))?;
                self.connector.connect(&root, &cred.username, &pass).map_err(|c| error_message(c, &root))?;
                true
            };
            self.held.lock().insert(root.clone(), (1, created));
            out.push(Guard { reg: self.clone(), root });
        }
        Ok(out)
    }
}

impl<C: Connector> Drop for Guard<C> {
    fn drop(&mut self) {
        // Serialize with acquires of this root so a new run can't see the share as
        // reachable through the connection that is about to close.
        let slot = self.reg.slot(&self.root);
        let _busy = slot.lock();
        let mut held = self.reg.held.lock();
        let Some(e) = held.get_mut(&self.root) else { return };
        e.0 -= 1;
        if e.0 == 0 {
            let created = e.1;
            held.remove(&self.root);
            drop(held);
            if created {
                for attempt in 1..=DISCONNECT_TRIES {
                    match self.reg.connector.disconnect(&self.root) {
                        Err(ERROR_OPEN_FILES) if attempt < DISCONNECT_TRIES => std::thread::sleep(DISCONNECT_WAIT),
                        Err(rc) => {
                            log::warn!("Closing SMB connection to {} failed: Windows error {rc}", self.root);
                            break;
                        }
                        Ok(()) => break,
                    }
                }
            }
        }
    }
}

/// Production connector: WNet, no drive letter.
pub struct WNetConnector;

impl Connector for WNetConnector {
    fn reachable(&self, root: &str) -> bool {
        // Unreachable servers can hang; give up after 4 s.
        let (tx, rx) = std::sync::mpsc::channel();
        let r = root.to_string();
        std::thread::spawn(move || {
            let _ = tx.send(std::fs::metadata(&r).is_ok());
        });
        rx.recv_timeout(std::time::Duration::from_secs(4)).unwrap_or(false)
    }

    #[cfg(windows)]
    fn connect(&self, root: &str, user: &str, pass: &str) -> Result<(), u32> {
        use windows_sys::Win32::NetworkManagement::WNet::{WNetAddConnection2W, CONNECT_TEMPORARY, NETRESOURCEW, RESOURCETYPE_DISK};
        let w = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (remote, u, p) = (w(root), w(user), w(pass));
        let mut nr: NETRESOURCEW = unsafe { std::mem::zeroed() };
        nr.dwType = RESOURCETYPE_DISK;
        nr.lpRemoteName = remote.as_ptr() as *mut u16;
        let rc = unsafe { WNetAddConnection2W(&nr, p.as_ptr(), u.as_ptr(), CONNECT_TEMPORARY) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    #[cfg(not(windows))]
    fn connect(&self, _: &str, _: &str, _: &str) -> Result<(), u32> {
        Err(50)
    }

    #[cfg(windows)]
    fn disconnect(&self, root: &str) -> Result<(), u32> {
        use windows_sys::Win32::NetworkManagement::WNet::WNetCancelConnection2W;
        let r: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe { WNetCancelConnection2W(r.as_ptr(), 0, 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    #[cfg(not(windows))]
    fn disconnect(&self, _: &str) -> Result<(), u32> {
        Ok(())
    }
}

/// The app-wide registry.
pub fn global() -> &'static Arc<Registry<WNetConnector>> {
    static G: OnceLock<Arc<Registry<WNetConnector>>> = OnceLock::new();
    G.get_or_init(|| Registry::new(WNetConnector))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Fake {
        reachable: bool,
        fail: Option<u32>,
        connects: AtomicUsize,
        disconnects: AtomicUsize,
        /// Roots connected through this fake: like Windows, a session makes every share
        /// on that server reachable.
        live: Mutex<Vec<String>>,
        /// Disconnect attempts that fail with 2401 (files still open) before one succeeds.
        busy: AtomicUsize,
    }
    impl Connector for Fake {
        fn reachable(&self, root: &str) -> bool {
            self.reachable || self.live.lock().iter().any(|r| server_of(r) == server_of(root))
        }
        fn connect(&self, root: &str, _: &str, _: &str) -> Result<(), u32> {
            if root.contains("slow") {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            self.connects.fetch_add(1, Ordering::SeqCst);
            self.fail.map_or(Ok(()), Err)?;
            self.live.lock().push(root.to_string());
            Ok(())
        }
        fn disconnect(&self, root: &str) -> Result<(), u32> {
            self.disconnects.fetch_add(1, Ordering::SeqCst);
            if self.busy.load(Ordering::SeqCst) > 0 {
                self.busy.fetch_sub(1, Ordering::SeqCst);
                return Err(2401);
            }
            self.live.lock().retain(|r| r != root);
            Ok(())
        }
    }

    fn c(id: &str, root: &str, user: &str) -> SmbCredential {
        SmbCredential { id: id.into(), root: root.into(), username: user.into(), has_password: true }
    }

    #[test]
    fn slow_connect_does_not_block_other_shares() {
        let r = Registry::new(Fake::default());
        let creds = vec![c("s", r"\\slow\a", "u"), c("f", r"\\fast\b", "u")];
        let (r2, c2) = (r.clone(), creds.clone());
        let t = std::thread::spawn(move || r2.acquire(&c2, &[r"\\slow\a"], pw).map(|g| g.len()));
        std::thread::sleep(std::time::Duration::from_millis(60));
        let start = std::time::Instant::now();
        let g = r.acquire(&creds, &[r"\\fast\b"], pw).unwrap();
        assert!(start.elapsed() < std::time::Duration::from_millis(200), "waited {:?} behind another share", start.elapsed());
        drop(g);
        assert_eq!(t.join().unwrap(), Ok(1));
    }

    #[test]
    fn same_server_second_share_connects_explicitly() {
        let r = Registry::new(Fake::default());
        let creds = vec![c("a", r"\\nas\a", r"NAS\x"), c("b", r"\\nas\b", r"NAS\x")];
        let ga = r.acquire(&creds, &[r"\\nas\a"], pw).unwrap();
        let gb = r.acquire(&creds, &[r"\\nas\b"], pw).unwrap();
        // b must not ride on a's session: dropping a would pull it out from under b.
        assert_eq!(r.connector.connects.load(Ordering::SeqCst), 2);
        drop(ga);
        drop(gb);
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 2);
    }

    /// Live check against a real share. Opt-in, never in CI:
    /// `$env:SYNCDECK_SMB_TEST_ROOT='\\nas\share'; $env:SYNCDECK_SMB_TEST_USER='NAS\user';
    /// $env:SYNCDECK_SMB_TEST_PASS=...; cargo test --lib live_share -- --ignored --nocapture`
    /// If the share already opens as you, it checks that Syncdeck leaves your session alone
    /// (no password needed); otherwise it connects with USER/PASS and disconnects again.
    #[test]
    #[ignore]
    fn live_share() {
        let Ok(root) = std::env::var("SYNCDECK_SMB_TEST_ROOT") else { return eprintln!("SYNCDECK_SMB_TEST_ROOT not set") };
        let user = std::env::var("SYNCDECK_SMB_TEST_USER").unwrap_or_else(|_| "unused".into());
        let creds = vec![c("live", &share_root(&root).expect("UNC share"), &user)];
        let r = Registry::new(WNetConnector);
        let before = WNetConnector.reachable(&creds[0].root);
        eprintln!("{} reachable before: {before}", creds[0].root);
        let g = r.acquire(&creds, &[root.as_str()], |_| std::env::var("SYNCDECK_SMB_TEST_PASS").ok()).expect("acquire");
        assert!(WNetConnector.reachable(&creds[0].root), "share should open while held");
        assert_eq!(r.holds(&root), Some(!before), "Syncdeck connects only when the share wasn't already reachable");
        drop(g);
        assert_eq!(r.holds(&root), None);
        if before {
            assert!(WNetConnector.reachable(&creds[0].root), "your own session must survive");
        }
        eprintln!("ok: {}", if before { "already reachable, left alone" } else { "connected and released" });
    }

    #[test]
    fn input_debug_redacts_password() {
        let i = crate::model::SmbCredentialInput { id: None, root: r"\\nas\share".into(), username: "u".into(), password: Some("s3cret-value".into()) };
        let d = format!("{i:?}");
        assert!(!d.contains("s3cret-value"), "{d}");
        assert!(d.contains("u"));
    }

    #[test]
    fn disconnect_retries_while_files_open() {
        let r = Registry::new(Fake { busy: AtomicUsize::new(2), ..Default::default() });
        drop(r.acquire(&cred(), &[P], pw).unwrap());
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 3);
        assert!(r.connector.live.lock().is_empty());
    }

    #[test]
    fn holds_reports_running_connection() {
        let r = Registry::new(Fake::default());
        assert_eq!(r.holds(r"\\nas\share"), None);
        let g = r.acquire(&cred(), &[P], pw).unwrap();
        assert_eq!(r.holds(r"\\NAS\Share\x"), Some(true));
        drop(g);
        assert_eq!(r.holds(r"\\nas\share"), None);
    }

    #[test]
    fn one_account_per_server() {
        let creds = vec![c("a", r"\\nas\a", r"NAS\x")];
        assert!(server_conflict(&creds, r"\\NAS\b", r"NAS\y", None).unwrap().contains(r"NAS\x"));
        assert_eq!(server_conflict(&creds, r"\\nas\b", r"nas\X", None), None);
        assert_eq!(server_conflict(&creds, r"\\nas\a", r"NAS\y", Some("a")), None);
        assert_eq!(server_conflict(&creds, r"\\other\a", r"NAS\y", None), None);
    }

    fn cred() -> Vec<SmbCredential> {
        vec![SmbCredential { id: "a".into(), root: r"\\nas\share".into(), username: r"NAS\sync".into(), has_password: true }]
    }
    fn pw(_: &str) -> Option<String> {
        Some("x".into())
    }
    const P: &str = r"\\NAS\Share\sub";

    #[test]
    fn matches_path_variants() {
        for p in [r"\\NAS\Share\sub\", r"\\nas\share", r"\\?\UNC\nas\share\x", r"\\nas\SHARE\"] {
            assert_eq!(share_root(p).as_deref(), Some(r"\\nas\share"), "{p}");
        }
        assert_eq!(share_root(r"C:\x"), None);
        assert_eq!(share_root(r"\\nas"), None);
        assert_eq!(share_root("https://x.sharepoint.com/a"), None);
        assert!(find(&cred(), r"\\nas\share2\x").is_none());
        assert!(find(&cred(), P).is_some());
    }

    #[test]
    fn error_messages() {
        assert_eq!(error_message(1326, r"\\nas\share"), r"Wrong username or password for \\nas\share");
        assert_eq!(error_message(53, r"\\nas\share"), r"Can't reach \\nas\share");
        // Samba NAS maps an unknown account to guest; Windows then blocks the guest logon.
        assert!(error_message(1272, r"\\nas\share").starts_with(r"Wrong username or password for \\nas\share: the NAS offered guest access instead"));
        assert!(error_message(1219, r"\\nas\share").starts_with("Windows already has a connection to nas under a different account"));
        assert_eq!(error_message(5, r"\\nas\share"), r"Could not connect to \\nas\share: Windows error 5");
    }

    #[test]
    fn already_reachable_is_not_connected_or_closed() {
        let r = Registry::new(Fake { reachable: true, ..Default::default() });
        let g = r.acquire(&cred(), &[P], pw).unwrap();
        drop(g);
        assert_eq!(r.connector.connects.load(Ordering::SeqCst), 0);
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn refcount_keeps_connection_until_last_guard() {
        let r = Registry::new(Fake::default());
        let a = r.acquire(&cred(), &[P], pw).unwrap();
        let b = r.acquire(&cred(), &[P], pw).unwrap();
        assert_eq!(r.connector.connects.load(Ordering::SeqCst), 1);
        drop(a);
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 0);
        drop(b);
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn guard_drop_disconnects() {
        let r = Registry::new(Fake::default());
        // Source and destination on the same share: one connection.
        let g = r.acquire(&cred(), &[P, r"\\nas\share\other", r"D:\local"], pw).unwrap();
        assert_eq!(g.len(), 1);
        drop(g);
        assert_eq!(r.connector.connects.load(Ordering::SeqCst), 1);
        assert_eq!(r.connector.disconnects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn missing_password_errors() {
        let r = Registry::new(Fake::default());
        let e = r.acquire(&cred(), &[P], |_| None).err().unwrap();
        assert_eq!(e, r"No saved password for \\nas\share");
        assert_eq!(r.connector.connects.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn connect_failure_maps_code() {
        let r = Registry::new(Fake { fail: Some(1326), ..Default::default() });
        let e = r.acquire(&cred(), &[P], pw).err().unwrap();
        assert_eq!(e, error_message(1326, r"\\nas\share"));
        assert!(r.held.lock().is_empty());
    }
}
