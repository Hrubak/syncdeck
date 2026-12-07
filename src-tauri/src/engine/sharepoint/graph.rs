//! Minimal Microsoft Graph client (raw REST over blocking reqwest).
//!
//! Every request goes through `send`, which handles:
//!   * throttling: 429 / 503 / 509 honour `Retry-After`, else exponential backoff
//!   * transient failures (5xx, network) up to `retries` extra attempts
//!   * one silent token refresh on 401
//!   * cancellation while waiting

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::StatusCode;
use serde_json::{json, Value};

use super::auth::Tokens;
use crate::model::{SpNode, SpProfile};

pub const GRAPH: &str = "https://graph.microsoft.com/v1.0";

/// Path segments: encode everything except unreserved characters.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub fn encode_path(rel: &str) -> String {
    rel.split('/').filter(|s| !s.is_empty()).map(|s| utf8_percent_encode(s, SEGMENT).to_string()).collect::<Vec<_>>().join("/")
}

pub fn encode_query(q: &str) -> String {
    utf8_percent_encode(q, NON_ALPHANUMERIC).to_string()
}

#[derive(Debug, Clone)]
pub struct GraphError {
    pub status: Option<u16>,
    pub code: String,
    pub message: String,
}

impl GraphError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        GraphError { status: None, code: code.into(), message: message.into() }
    }
    pub fn cancelled() -> Self {
        Self::new("cancelled", "Cancelled")
    }
    pub fn is_cancelled(&self) -> bool {
        self.code == "cancelled"
    }
    /// A Windows-style error number for the run's failure list.
    pub fn win_code(&self) -> u32 {
        match self.status {
            Some(401) | Some(403) => 5,     // access denied
            Some(404) => 3,                 // path not found
            Some(409) | Some(423) => 32,    // in use / locked
            Some(413) | Some(507) => 112,   // disk full / quota
            Some(400) => 123,               // invalid name
            Some(s) => s as u32,
            None if self.code == "invalidName" => 123,
            None => 1460,                   // timeout / network
        }
    }
}

impl std::fmt::Display for GraphError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.status {
            Some(s) => write!(f, "{} ({} {})", self.message, s, self.code),
            None => write!(f, "{}", self.message),
        }
    }
}

pub type GResult<T> = Result<T, GraphError>;

#[derive(Clone)]
pub struct Graph {
    pub http: Client,
    pub profile: SpProfile,
    tokens: Arc<Tokens>,
    pub retries: u32,
    pub cancel: Option<Arc<AtomicBool>>,
    /// Throttling events seen (for the run log).
    pub throttled: Arc<std::sync::atomic::AtomicU64>,
}

pub struct UploadSession {
    pub url: String,
    pub expires: Option<String>,
}

pub enum ChunkResult {
    /// More bytes expected; first missing byte.
    Next(u64),
    Done(Value),
}

fn http_client() -> Client {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .user_agent(concat!("ISV|Syncdeck|Syncdeck/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

impl Graph {
    pub fn new(profile: SpProfile, tokens: Arc<Tokens>) -> Self {
        Graph { http: http_client(), profile, tokens, retries: 3, cancel: None, throttled: Arc::new(Default::default()) }
    }

    fn cancelled(&self) -> bool {
        self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed))
    }

    fn wait(&self, d: Duration) -> GResult<()> {
        let end = std::time::Instant::now() + d;
        while std::time::Instant::now() < end {
            if self.cancelled() {
                return Err(GraphError::cancelled());
            }
            std::thread::sleep(Duration::from_millis(200).min(end - std::time::Instant::now()));
        }
        Ok(())
    }

    /// Send with retries. `build` is called per attempt with the bearer token
    /// (`None` for pre-authenticated upload URLs, which reject an Authorization header).
    pub fn send(&self, auth: bool, build: &dyn Fn(&Client, Option<&str>) -> RequestBuilder) -> GResult<Response> {
        let mut attempt = 0u32;
        let mut throttles = 0u32;
        let mut refreshed = false;
        loop {
            if self.cancelled() {
                return Err(GraphError::cancelled());
            }
            let token = if auth { Some(self.tokens.access_token(&self.http, &self.profile).map_err(|e| GraphError::new("auth", e))?) } else { None };
            let res = build(&self.http, token.as_deref()).send();
            match res {
                Ok(r) if r.status().is_success() => return Ok(r),
                Ok(r) => {
                    let status = r.status();
                    let retry_after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
                    if status == StatusCode::UNAUTHORIZED && auth && !refreshed {
                        refreshed = true;
                        self.tokens.invalidate(&self.profile.id);
                        continue;
                    }
                    let throttle = matches!(status.as_u16(), 429 | 503 | 509);
                    let transient = throttle || matches!(status.as_u16(), 500 | 502 | 504);
                    if throttle && throttles < 12 {
                        throttles += 1;
                        self.throttled.fetch_add(1, Ordering::Relaxed);
                        let secs = retry_after.unwrap_or_else(|| (2u64 << throttles.min(5)).min(120));
                        self.wait(Duration::from_secs(secs.max(1)))?;
                        continue;
                    }
                    if transient && attempt < self.retries {
                        attempt += 1;
                        self.wait(Duration::from_secs(retry_after.unwrap_or(2u64 << attempt.min(5))))?;
                        continue;
                    }
                    return Err(error_from(r));
                }
                Err(e) => {
                    if attempt < self.retries {
                        attempt += 1;
                        self.wait(Duration::from_secs(2u64 << attempt.min(5)))?;
                        continue;
                    }
                    return Err(GraphError::new("network", format!("Network error: {e}")));
                }
            }
        }
    }

    pub fn get(&self, url: &str) -> GResult<Value> {
        let url = if url.starts_with("https://") { url.to_string() } else { format!("{GRAPH}{url}") };
        let r = self.send(true, &|c, t| c.get(&url).bearer_auth(t.unwrap_or_default()))?;
        r.json().map_err(|e| GraphError::new("parse", format!("Unexpected Graph response: {e}")))
    }

    fn get_all(&self, first: &str, max: usize) -> GResult<Vec<Value>> {
        let mut out = Vec::new();
        let mut next = Some(first.to_string());
        while let Some(u) = next.take() {
            let v = self.get(&u)?;
            if let Some(a) = v["value"].as_array() {
                out.extend(a.iter().cloned());
            }
            if out.len() >= max {
                break;
            }
            next = v["@odata.nextLink"].as_str().map(String::from);
        }
        Ok(out)
    }

    pub fn me(&self) -> GResult<String> {
        let v = self.get("/me?$select=userPrincipalName,displayName")?;
        Ok(v["userPrincipalName"].as_str().or(v["displayName"].as_str()).unwrap_or("signed in").to_string())
    }

    pub fn search_sites(&self, q: &str) -> GResult<Vec<SpNode>> {
        let q = if q.trim().is_empty() { "*".to_string() } else { q.trim().to_string() };
        let v = self.get_all(&format!("/sites?search={}&$select=id,displayName,name,webUrl,description&$top=100", encode_query(&q)), 200)?;
        Ok(v.iter().filter(|s| s["id"].is_string()).map(site_node).collect())
    }

    /// Resolve a pasted SharePoint URL to a site (the URL may point deeper, into a library).
    pub fn site_by_url(&self, url: &str) -> GResult<SpNode> {
        let u = reqwest::Url::parse(url.trim()).map_err(|_| GraphError::new("badUrl", "Not a valid URL"))?;
        let host = u.host_str().ok_or_else(|| GraphError::new("badUrl", "URL has no host"))?.to_string();
        let segs: Vec<String> = u.path_segments().map(|s| s.filter(|x| !x.is_empty()).map(|x| percent_encoding::percent_decode_str(x).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default();
        let site_path = match segs.first().map(|s| s.to_lowercase()) {
            Some(s) if (s == "sites" || s == "teams") && segs.len() >= 2 => format!("/{}/{}", segs[0], segs[1]),
            _ => String::new(),
        };
        let path = if site_path.is_empty() { format!("/sites/{host}") } else { format!("/sites/{host}:{}", encode_server_path(&site_path)) };
        let v = self.get(&format!("{path}?$select=id,displayName,name,webUrl,description"))?;
        Ok(site_node(&v))
    }

    pub fn drives(&self, site_id: &str) -> GResult<Vec<SpNode>> {
        let v = self.get_all(&format!("/sites/{site_id}/drives?$select=id,name,webUrl,driveType,description"), 500)?;
        Ok(v.iter()
            .filter(|d| d["driveType"].as_str() == Some("documentLibrary"))
            .map(|d| SpNode {
                id: d["id"].as_str().unwrap_or_default().into(),
                name: d["name"].as_str().unwrap_or_default().into(),
                web_url: d["webUrl"].as_str().unwrap_or_default().into(),
                detail: d["description"].as_str().filter(|s| !s.is_empty()).map(String::from).or(Some("Document library".into())),
                has_children: true,
            })
            .collect())
    }

    pub fn root(&self, drive_id: &str) -> GResult<Value> {
        self.get(&format!("/drives/{drive_id}/root?$select=id,name,webUrl,folder"))
    }

    pub fn item(&self, drive_id: &str, item_id: &str) -> GResult<Value> {
        self.get(&format!("/drives/{drive_id}/items/{item_id}?$select=id,name,webUrl,folder,file,size,parentReference,fileSystemInfo,eTag,cTag"))
    }

    /// Sub-folders of a folder (for the picker).
    pub fn folders(&self, drive_id: &str, item_id: &str) -> GResult<Vec<SpNode>> {
        let v = self.get_all(&format!("/drives/{drive_id}/items/{item_id}/children?$select=id,name,webUrl,folder&$top=999"), 20_000)?;
        let mut out: Vec<SpNode> = v
            .iter()
            .filter(|i| i["folder"].is_object())
            .map(|i| {
                let n = i["folder"]["childCount"].as_u64().unwrap_or(0);
                SpNode {
                    id: i["id"].as_str().unwrap_or_default().into(),
                    name: i["name"].as_str().unwrap_or_default().into(),
                    web_url: i["webUrl"].as_str().unwrap_or_default().into(),
                    detail: Some(format!("{n} item{}", if n == 1 { "" } else { "s" })),
                    has_children: n > 0,
                }
            })
            .collect();
        out.sort_by_key(|n| n.name.to_lowercase());
        Ok(out)
    }

    /// Create a folder under `parent_id` (picker "New folder").
    pub fn create_folder(&self, drive_id: &str, parent_id: &str, name: &str) -> GResult<Value> {
        let url = format!("{GRAPH}/drives/{drive_id}/items/{parent_id}/children");
        let body = json!({ "name": name, "folder": {}, "@microsoft.graph.conflictBehavior": "fail" });
        let r = self.send(true, &|c, t| c.post(&url).bearer_auth(t.unwrap_or_default()).json(&body))?;
        r.json().map_err(|e| GraphError::new("parse", e.to_string()))
    }

    /// Create folder `name` in `parent_rel` (a path below `base_id`, "" for base itself).
    pub fn create_folder_at(&self, drive_id: &str, base_id: &str, parent_rel: &str, name: &str) -> GResult<Value> {
        let url = if parent_rel.trim_matches('/').is_empty() {
            format!("{GRAPH}/drives/{drive_id}/items/{base_id}/children")
        } else {
            format!("{GRAPH}/drives/{drive_id}/items/{base_id}:/{}:/children", encode_path(parent_rel))
        };
        let body = json!({ "name": name, "folder": {}, "@microsoft.graph.conflictBehavior": "fail" });
        let r = self.send(true, &|c, t| c.post(&url).bearer_auth(t.unwrap_or_default()).json(&body))?;
        r.json().map_err(|e| GraphError::new("parse", e.to_string()))
    }

    /// One page of drive-root delta. `url`: a nextLink/deltaLink, or None to start over.
    pub fn delta_page(&self, drive_id: &str, url: Option<&str>) -> GResult<Value> {
        let u = match url {
            Some(u) => u.to_string(),
            None => format!("{GRAPH}/drives/{drive_id}/root/delta?$select=id,name,parentReference,file,folder,size,fileSystemInfo,eTag,cTag,deleted,root&$top=999"),
        };
        let r = self.send(true, &|c, t| c.get(&u).bearer_auth(t.unwrap_or_default()))?;
        r.json().map_err(|e| GraphError::new("parse", e.to_string()))
    }

    pub fn create_upload_session(&self, drive_id: &str, parent_id: &str, rel: &str, mtime: &str, ctime: &str) -> GResult<UploadSession> {
        let url = format!("{GRAPH}/drives/{drive_id}/items/{parent_id}:/{}:/createUploadSession", encode_path(rel));
        let body = json!({ "item": {
            "@microsoft.graph.conflictBehavior": "replace",
            "fileSystemInfo": { "lastModifiedDateTime": mtime, "createdDateTime": ctime }
        }});
        let r = self.send(true, &|c, t| c.post(&url).bearer_auth(t.unwrap_or_default()).json(&body))?;
        let v: Value = r.json().map_err(|e| GraphError::new("parse", e.to_string()))?;
        let url = v["uploadUrl"].as_str().ok_or_else(|| GraphError::new("parse", "No uploadUrl in upload session"))?.to_string();
        Ok(UploadSession { url, expires: v["expirationDateTime"].as_str().map(String::from) })
    }

    /// Next byte the session expects (None: the session is gone or complete).
    pub fn session_next(&self, upload_url: &str) -> GResult<Option<u64>> {
        let r = self.send(false, &|c, _| c.get(upload_url));
        match r {
            Ok(r) => {
                let v: Value = r.json().unwrap_or(Value::Null);
                Ok(v["nextExpectedRanges"].as_array().and_then(|a| a.first()).and_then(|s| s.as_str()).and_then(|s| s.split('-').next()).and_then(|s| s.parse().ok()))
            }
            Err(e) if matches!(e.status, Some(404) | Some(410)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn cancel_session(&self, upload_url: &str) {
        let _ = self.http.delete(upload_url).send();
    }

    /// PUT one byte range. `body` streams the chunk (and reports progress as it is read).
    pub fn put_chunk(&self, upload_url: &str, start: u64, len: u64, total: u64, body: &dyn Fn() -> reqwest::blocking::Body) -> GResult<ChunkResult> {
        let end = start + len - 1;
        let r = self.send(false, &|c, _| {
            c.put(upload_url).header("Content-Length", len.to_string()).header("Content-Range", format!("bytes {start}-{end}/{total}")).body(body())
        })?;
        let status = r.status();
        let v: Value = r.json().unwrap_or(Value::Null);
        if status == StatusCode::ACCEPTED {
            let next = v["nextExpectedRanges"].as_array().and_then(|a| a.first()).and_then(|s| s.as_str()).and_then(|s| s.split('-').next()).and_then(|s| s.parse().ok()).unwrap_or(end + 1);
            Ok(ChunkResult::Next(next))
        } else {
            Ok(ChunkResult::Done(v))
        }
    }

    /// Simple upload (used for empty files, which upload sessions reject).
    pub fn put_small(&self, drive_id: &str, parent_id: &str, rel: &str, data: Vec<u8>) -> GResult<Value> {
        let url = format!("{GRAPH}/drives/{drive_id}/items/{parent_id}:/{}:/content?@microsoft.graph.conflictBehavior=replace", encode_path(rel));
        let r = self.send(true, &|c, t| c.put(&url).bearer_auth(t.unwrap_or_default()).body(data.clone()))?;
        r.json().map_err(|e| GraphError::new("parse", e.to_string()))
    }

    pub fn set_times(&self, drive_id: &str, item_id: &str, mtime: &str, ctime: &str) -> GResult<Value> {
        let url = format!("{GRAPH}/drives/{drive_id}/items/{item_id}");
        let body = json!({ "fileSystemInfo": { "lastModifiedDateTime": mtime, "createdDateTime": ctime } });
        let r = self.send(true, &|c, t| c.patch(&url).bearer_auth(t.unwrap_or_default()).json(&body))?;
        r.json().map_err(|e| GraphError::new("parse", e.to_string()))
    }

    /// Delete an item. SharePoint moves it to the site recycle bin.
    pub fn delete_item(&self, drive_id: &str, item_id: &str) -> GResult<()> {
        let url = format!("{GRAPH}/drives/{drive_id}/items/{item_id}");
        match self.send(true, &|c, t| c.delete(&url).bearer_auth(t.unwrap_or_default())) {
            Ok(_) => Ok(()),
            Err(e) if e.status == Some(404) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn encode_server_path(p: &str) -> String {
    format!("/{}", encode_path(p))
}

fn site_node(s: &Value) -> SpNode {
    let name = s["displayName"].as_str().or(s["name"].as_str()).unwrap_or("(site)").to_string();
    let url = s["webUrl"].as_str().unwrap_or_default().to_string();
    SpNode {
        id: s["id"].as_str().unwrap_or_default().into(),
        name,
        detail: Some(url.clone()),
        web_url: url,
        has_children: true,
    }
}

fn error_from(r: Response) -> GraphError {
    let status = r.status().as_u16();
    let text = r.text().unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let code = v["error"]["code"].as_str().unwrap_or("httpError").to_string();
    let mut message = v["error"]["message"].as_str().map(String::from).unwrap_or_else(|| {
        let t = text.trim();
        if t.is_empty() { format!("HTTP {status}") } else { t.chars().take(300).collect() }
    });
    if status == 403 && message.to_lowercase().contains("access denied") {
        message.push_str(". Check the app registration's API permissions and that the account can write to this library.");
    }
    GraphError { status: Some(status), code, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_encoding() {
        assert_eq!(encode_path("A B/č#1%.docx"), "A%20B/%C4%8D%231%25.docx");
        assert_eq!(encode_path("/x//y/"), "x/y");
    }

    #[test]
    fn error_codes_map_to_windows_numbers() {
        assert_eq!(GraphError { status: Some(423), code: "x".into(), message: "".into() }.win_code(), 32);
        assert_eq!(GraphError::new("network", "x").win_code(), 1460);
    }
}
