//! Tauri commands for SharePoint connections and the location picker.
//! Everything that talks to Entra ID or Graph runs on a blocking thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Deserialize;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::engine::sharepoint::{auth, credman, SharePointEngine};
use crate::model::{SpAuthMode, SpNode, SpProfile};
use crate::AppState;

type R<T> = Result<T, String>;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpProfileInput {
    pub id: Option<String>,
    pub label: String,
    pub tenant: String,
    pub client_id: String,
    pub mode: SpAuthMode,
    /// Client credentials only; stored in Credential Manager, never in the database.
    pub client_secret: Option<String>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> R<T> + Send + 'static) -> R<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn engine(s: &State<'_, AppState>) -> Arc<SharePointEngine> {
    s.sp.clone()
}

#[tauri::command]
pub async fn sp_list_profiles(s: State<'_, AppState>) -> R<Vec<SpProfile>> {
    let sp = engine(&s);
    blocking(move || {
        let mut v = sp.state.profiles()?;
        for p in &mut v {
            p.has_credential = auth::has_credential(p);
        }
        Ok(v)
    })
    .await
}

#[tauri::command]
pub async fn sp_save_profile(s: State<'_, AppState>, profile: SpProfileInput) -> R<SpProfile> {
    let sp = engine(&s);
    blocking(move || {
        if profile.client_id.trim().is_empty() {
            return Err("Application (client) ID is required".into());
        }
        if profile.mode == SpAuthMode::ClientCredentials && profile.tenant.trim().is_empty() {
            return Err("App-only connections need the tenant ID or domain".into());
        }
        let existing = match &profile.id {
            Some(id) => sp.state.profile(id)?,
            None => None,
        };
        let id = existing.as_ref().map(|p| p.id.clone()).unwrap_or_else(|| format!("sp_{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
        // A different tenant, app or mode invalidates the stored sign-in.
        let same_app = existing.as_ref().is_some_and(|e| e.tenant == profile.tenant.trim() && e.client_id == profile.client_id.trim() && e.mode == profile.mode);
        if !same_app {
            credman::delete(&credman::refresh_target(&id));
        }
        let mut p = SpProfile {
            id: id.clone(),
            label: if profile.label.trim().is_empty() { profile.tenant.trim().to_string() } else { profile.label.trim().to_string() },
            tenant: profile.tenant.trim().to_string(),
            client_id: profile.client_id.trim().to_string(),
            mode: profile.mode,
            account: if same_app { existing.and_then(|e| e.account) } else { None },
            has_credential: false,
        };
        if let Some(secret) = profile.client_secret.filter(|s| !s.trim().is_empty()) {
            credman::set(&credman::secret_target(&id), secret.trim())?;
        }
        sp.tokens.invalidate(&id);
        sp.state.save_profile(&p)?;
        p.has_credential = auth::has_credential(&p);
        Ok(p)
    })
    .await
}

#[tauri::command]
pub async fn sp_delete_profile(s: State<'_, AppState>, id: String) -> R<()> {
    let sp = engine(&s);
    let in_use = s.store.jobs()?.iter().any(|j| j.draft.sharepoint.as_ref().is_some_and(|t| t.profile_id == id));
    if in_use {
        return Err("A job still uses this connection.".into());
    }
    blocking(move || {
        auth::forget(&id);
        sp.tokens.invalidate(&id);
        sp.state.delete_profile(&id)
    })
    .await
}

/// Interactive sign-in (delegated) or a credential check (app-only). Returns the
/// updated profile with `account` filled in.
#[tauri::command]
pub async fn sp_sign_in(app: AppHandle, s: State<'_, AppState>, profile_id: String) -> R<SpProfile> {
    let sp = engine(&s);
    let cancel = s.sign_in_cancel.clone();
    cancel.store(false, Ordering::Relaxed);
    blocking(move || {
        let mut p = sp.profile(&profile_id)?;
        let g = sp.graph(&profile_id)?;
        match p.mode {
            SpAuthMode::Delegated => {
                let open = |url: &str| app.opener().open_url(url, None::<&str>).map_err(|e| format!("Could not open the browser: {e}"));
                let (at, exp) = auth::sign_in_delegated(&g.http, &p, &open, &cancel)?;
                sp.tokens.put(&p.id, &at, exp);
                p.account = Some(g.me().map_err(|e| e.to_string())?);
            }
            SpAuthMode::ClientCredentials => {
                let (at, exp) = auth::check_app(&g.http, &p)?;
                sp.tokens.put(&p.id, &at, exp);
                p.account = Some("app-only".into());
            }
        }
        sp.state.save_profile(&p)?;
        p.has_credential = true;
        Ok(p)
    })
    .await
}

#[tauri::command]
pub fn sp_cancel_sign_in(s: State<'_, AppState>) {
    s.sign_in_cancel.store(true, Ordering::Relaxed);
}

fn graph_call<T: Send + 'static>(sp: Arc<SharePointEngine>, profile_id: String, f: impl FnOnce(&crate::engine::sharepoint::graph::Graph) -> Result<T, crate::engine::sharepoint::graph::GraphError> + Send + 'static) -> impl std::future::Future<Output = R<T>> {
    blocking(move || {
        let g = sp.graph(&profile_id)?;
        f(&g).map_err(|e| e.to_string())
    })
}

#[tauri::command]
pub async fn sp_search_sites(s: State<'_, AppState>, profile_id: String, query: String) -> R<Vec<SpNode>> {
    graph_call(engine(&s), profile_id, move |g| g.search_sites(&query)).await
}

#[tauri::command]
pub async fn sp_site_by_url(s: State<'_, AppState>, profile_id: String, url: String) -> R<SpNode> {
    graph_call(engine(&s), profile_id, move |g| g.site_by_url(&url)).await
}

#[tauri::command]
pub async fn sp_list_drives(s: State<'_, AppState>, profile_id: String, site_id: String) -> R<Vec<SpNode>> {
    graph_call(engine(&s), profile_id, move |g| g.drives(&site_id)).await
}

/// The library's root folder as a picker node (real item id, web URL).
#[tauri::command]
pub async fn sp_drive_root(s: State<'_, AppState>, profile_id: String, drive_id: String) -> R<SpNode> {
    graph_call(engine(&s), profile_id, move |g| {
        let v = g.root(&drive_id)?;
        let n = v["folder"]["childCount"].as_u64().unwrap_or(0);
        Ok(SpNode { id: v["id"].as_str().unwrap_or("root").into(), name: v["name"].as_str().unwrap_or("root").into(), web_url: v["webUrl"].as_str().unwrap_or_default().into(), detail: None, has_children: n > 0 })
    })
    .await
}

#[tauri::command]
pub async fn sp_list_folders(s: State<'_, AppState>, profile_id: String, drive_id: String, item_id: String) -> R<Vec<SpNode>> {
    graph_call(engine(&s), profile_id, move |g| g.folders(&drive_id, &item_id)).await
}

#[tauri::command]
pub async fn sp_create_folder(s: State<'_, AppState>, profile_id: String, drive_id: String, parent_id: String, name: String) -> R<SpNode> {
    if let Some(m) = crate::engine::sharepoint::names::check_segment(name.trim(), false) {
        return Err(m);
    }
    graph_call(engine(&s), profile_id, move |g| {
        let v = g.create_folder(&drive_id, &parent_id, name.trim())?;
        Ok(SpNode { id: v["id"].as_str().unwrap_or_default().into(), name: v["name"].as_str().unwrap_or_default().into(), web_url: v["webUrl"].as_str().unwrap_or_default().into(), detail: Some("0 items".into()), has_children: false })
    })
    .await
}

pub fn new_cancel() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}
