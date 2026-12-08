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
        1219 => {
            let server = root.trim_start_matches('\\').split('\\').next().unwrap_or(root);
            format!(r"You already have a connection to {server} with different credentials. Close it (net use \\{server}\... /delete) or sign out, then retry.")
        }
        _ => format!("Could not connect to {root}: Windows error {code}"),
    }
}

pub fn password_target(id: &str) -> String {
    format!("Syncdeck/SMB/{id}/password")
}

pub trait Connector: Send + Sync {
    /// The share opens as the current user, without Syncdeck connecting.
    fn reachable(&self, root: &str) -> bool;
    fn connect(&self, root: &str, user: &str, pass: &str) -> Result<(), u32>;
    fn disconnect(&self, root: &str);
}

/// Ref-counted connections Syncdeck holds, per share root.
pub struct Registry<C: Connector> {
    connector: C,
    /// root -> (guards alive, whether Syncdeck opened the connection)
    held: Mutex<HashMap<String, (usize, bool)>>,
}

/// Keeps one share connected while alive.
pub struct Guard<C: Connector> {
    reg: Arc<Registry<C>>,
    root: String,
}

impl<C: Connector> Registry<C> {
    pub fn new(connector: C) -> Arc<Self> {
        Arc::new(Registry { connector, held: Mutex::new(HashMap::new()) })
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
            // Held across the connect so two runs can't both open the same share.
            let mut held = self.held.lock();
            if let Some(e) = held.get_mut(&root) {
                e.0 += 1;
            } else if self.connector.reachable(&root) {
                held.insert(root.clone(), (1, false));
            } else {
                let pass = password(&cred.id).ok_or_else(|| format!("No saved password for {root}"))?;
                self.connector.connect(&root, &cred.username, &pass).map_err(|c| error_message(c, &root))?;
                held.insert(root.clone(), (1, true));
            }
            drop(held);
            out.push(Guard { reg: self.clone(), root });
        }
        Ok(out)
    }
}

impl<C: Connector> Drop for Guard<C> {
    fn drop(&mut self) {
        let mut held = self.reg.held.lock();
        let Some(e) = held.get_mut(&self.root) else { return };
        e.0 -= 1;
        if e.0 == 0 {
            let created = e.1;
            held.remove(&self.root);
            drop(held);
            if created {
                self.reg.connector.disconnect(&self.root);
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
    fn disconnect(&self, root: &str) {
        use windows_sys::Win32::NetworkManagement::WNet::WNetCancelConnection2W;
        let r: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe { WNetCancelConnection2W(r.as_ptr(), 0, 0) };
        if rc != 0 {
            log::warn!("Closing SMB connection to {root} failed: Windows error {rc}");
        }
    }

    #[cfg(not(windows))]
    fn disconnect(&self, _: &str) {}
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
    }
    impl Connector for Fake {
        fn reachable(&self, _: &str) -> bool {
            self.reachable
        }
        fn connect(&self, _: &str, _: &str, _: &str) -> Result<(), u32> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            self.fail.map_or(Ok(()), Err)
        }
        fn disconnect(&self, _: &str) {
            self.disconnects.fetch_add(1, Ordering::SeqCst);
        }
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
        assert!(error_message(1219, r"\\nas\share").starts_with("You already have a connection to nas with different credentials."));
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
