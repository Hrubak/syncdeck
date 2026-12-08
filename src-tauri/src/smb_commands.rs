//! Tauri commands for saved SMB (network share) credentials. Passwords go straight to
//! Credential Manager and are never returned, stored in SQLite or logged.

use std::sync::Arc;

use tauri::State;

use crate::engine::sharepoint::credman;
use crate::model::{SmbCredential, SmbCredentialInput};
use crate::smb::{self, Connector};
use crate::store::Store;
use crate::AppState;

type R<T> = Result<T, String>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn with_flags(mut v: Vec<SmbCredential>) -> Vec<SmbCredential> {
    for c in &mut v {
        c.has_password = credman::get(&smb::password_target(&c.id)).is_some();
    }
    v
}

/// Acquires connections for `paths` using the saved credentials (used by runs and path checks).
pub fn acquire(store: &Store, paths: &[&str]) -> R<Vec<smb::Guard<smb::WNetConnector>>> {
    smb::global().acquire(&store.smb_credentials(), paths, |id| credman::get(&smb::password_target(id)))
}

#[tauri::command]
pub async fn smb_list(s: State<'_, AppState>) -> R<Vec<SmbCredential>> {
    let store = s.store.clone();
    blocking(move || Ok(with_flags(store.smb_credentials()))).await
}

#[tauri::command]
pub async fn smb_save(s: State<'_, AppState>, cred: SmbCredentialInput) -> R<SmbCredential> {
    let store: Arc<Store> = s.store.clone();
    blocking(move || {
        let root = smb::share_root(&cred.root).ok_or(r"Enter a share as \\server\share")?;
        let username = cred.username.trim().to_string();
        if username.is_empty() {
            return Err("Username is required".into());
        }
        let mut all = store.smb_credentials();
        if all.iter().any(|c| c.root == root && Some(&c.id) != cred.id.as_ref()) {
            return Err(format!("{root} already has a saved credential"));
        }
        if let Some(m) = smb::server_conflict(&all, &root, &username, cred.id.as_deref()) {
            return Err(m);
        }
        let (id, is_new) = match &cred.id {
            Some(id) if all.iter().any(|c| &c.id == id) => (id.clone(), false),
            _ => (format!("smb_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]), true),
        };
        if let Some(p) = cred.password.as_deref().filter(|p| !p.is_empty()) {
            credman::set(&smb::password_target(&id), p)?;
        }
        let saved = SmbCredential { id: id.clone(), root, username, has_password: false };
        match all.iter_mut().find(|c| c.id == id) {
            Some(c) => *c = saved.clone(),
            None => all.push(saved.clone()),
        }
        if let Err(e) = store.save_smb_credentials(&all) {
            // Don't leave a password behind for an entry that was never saved.
            if is_new {
                credman::delete(&smb::password_target(&id));
            }
            return Err(e);
        }
        Ok(with_flags(vec![saved]).remove(0))
    })
    .await
}

#[tauri::command]
pub async fn smb_delete(s: State<'_, AppState>, id: String) -> R<()> {
    let store = s.store.clone();
    blocking(move || {
        let all: Vec<SmbCredential> = store.smb_credentials().into_iter().filter(|c| c.id != id).collect();
        store.save_smb_credentials(&all)?;
        credman::delete(&smb::password_target(&id));
        Ok(())
    })
    .await
}

/// Connects with the saved credential, opens the share, and releases it again.
#[tauri::command]
pub async fn smb_test(s: State<'_, AppState>, id: String) -> R<String> {
    let store = s.store.clone();
    blocking(move || {
        let all = store.smb_credentials();
        let c = all.iter().find(|c| c.id == id).ok_or("Credential not found")?.clone();
        match smb::global().holds(&c.root) {
            Some(true) => return Ok(format!("Connected to {} as {} (in use by a running job)", c.root, c.username)),
            Some(false) => return Ok(format!("{} is in use by a running job and opens as the signed-in Windows user; the saved credential isn't needed right now.", c.root)),
            None => {}
        }
        if smb::WNetConnector.reachable(&c.root) {
            return Ok(format!("{} already opens as the signed-in Windows user; the saved credential isn't needed right now.", c.root));
        }
        let guards = acquire(&store, &[c.root.as_str()])?;
        let ok = smb::WNetConnector.reachable(&c.root);
        drop(guards);
        if ok {
            Ok(format!("Connected to {} as {}", c.root, c.username))
        } else {
            Err(format!("Signed in, but {} could not be opened. Check the share name and the account's share permissions.", c.root))
        }
    })
    .await
}
