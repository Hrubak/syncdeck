//! Entra ID authentication for the SharePoint engine.
//!
//! * Delegated: authorization code + PKCE in the system browser, redirect to a loopback
//!   listener on `http://localhost:<random port>` (public client; no secret). The refresh
//!   token is kept in Windows Credential Manager and rotated on every refresh.
//! * Client credentials: app-only token from a client secret kept in Credential Manager.
//!
//! Access tokens are cached in memory only.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use parking_lot::Mutex;
use rand::RngCore;
use reqwest::blocking::Client;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::credman;
use crate::model::{SpAuthMode, SpProfile};

pub const DELEGATED_SCOPES: &str = "offline_access openid profile User.Read Sites.Read.All Files.ReadWrite.All";
pub const APP_SCOPE: &str = "https://graph.microsoft.com/.default";

fn authority(tenant: &str) -> String {
    let t = tenant.trim();
    let t = if t.is_empty() { "organizations" } else { t };
    format!("https://login.microsoftonline.com/{t}/oauth2/v2.0")
}

#[derive(Default)]
pub struct Tokens {
    cache: Mutex<HashMap<String, (String, Instant)>>,
    /// Serializes refreshes per profile: refresh tokens rotate, so two concurrent
    /// refreshes with the same token could invalidate each other.
    refresh_lock: Mutex<()>,
}

impl Tokens {
    pub fn invalidate(&self, profile_id: &str) {
        self.cache.lock().remove(profile_id);
    }

    pub fn access_token(&self, http: &Client, p: &SpProfile) -> Result<String, String> {
        if let Some((t, exp)) = self.cache.lock().get(&p.id) {
            if *exp > Instant::now() + Duration::from_secs(120) {
                return Ok(t.clone());
            }
        }
        let _g = self.refresh_lock.lock();
        if let Some((t, exp)) = self.cache.lock().get(&p.id) {
            if *exp > Instant::now() + Duration::from_secs(120) {
                return Ok(t.clone());
            }
        }
        let v = match p.mode {
            SpAuthMode::Delegated => {
                let rt = credman::get(&credman::refresh_target(&p.id)).ok_or("Not signed in. Open the job's SharePoint connection and sign in.")?;
                let v = token_request(http, &p.tenant, &[("client_id", p.client_id.as_str()), ("grant_type", "refresh_token"), ("refresh_token", rt.as_str()), ("scope", DELEGATED_SCOPES)])?;
                if let Some(new_rt) = v["refresh_token"].as_str() {
                    credman::set(&credman::refresh_target(&p.id), new_rt)?;
                }
                v
            }
            SpAuthMode::ClientCredentials => {
                let secret = credman::get(&credman::secret_target(&p.id)).ok_or("No client secret stored for this connection.")?;
                token_request(http, &p.tenant, &[("client_id", p.client_id.as_str()), ("grant_type", "client_credentials"), ("client_secret", secret.as_str()), ("scope", APP_SCOPE)])?
            }
        };
        let token = v["access_token"].as_str().ok_or("Token response had no access_token")?.to_string();
        let secs = v["expires_in"].as_u64().unwrap_or(3600);
        self.cache.lock().insert(p.id.clone(), (token.clone(), Instant::now() + Duration::from_secs(secs)));
        Ok(token)
    }

    /// Store a token obtained by an interactive sign-in.
    pub fn put(&self, profile_id: &str, access: &str, expires_in: u64) {
        self.cache.lock().insert(profile_id.into(), (access.into(), Instant::now() + Duration::from_secs(expires_in)));
    }
}

fn token_request(http: &Client, tenant: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    let r = http.post(format!("{}/token", authority(tenant))).form(form).send().map_err(|e| format!("Could not reach Entra ID: {e}"))?;
    let ok = r.status().is_success();
    let v: Value = r.json().map_err(|e| format!("Unexpected token response: {e}"))?;
    if !ok {
        let code = v["error"].as_str().unwrap_or("error");
        let desc = v["error_description"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string();
        return Err(friendly_auth_error(code, &desc));
    }
    Ok(v)
}

fn friendly_auth_error(code: &str, desc: &str) -> String {
    let hint = if desc.contains("AADSTS7000218") {
        " Enable \"Allow public client flows\" in the app registration (Authentication)."
    } else if desc.contains("AADSTS50011") {
        " Add the platform \"Mobile and desktop applications\" with redirect URI http://localhost to the app registration."
    } else if desc.contains("AADSTS65001") || desc.contains("AADSTS90094") {
        " An administrator must grant consent for the app's API permissions."
    } else if desc.contains("AADSTS7000215") {
        " The client secret is wrong or expired."
    } else if code == "invalid_grant" {
        " Sign in again."
    } else {
        ""
    };
    format!("{code}: {desc}{hint}")
}

fn b64url(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn rand_str(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut b);
    b64url(&b)
}

fn query_param(q: &str, key: &str) -> Option<String> {
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| percent_encoding::percent_decode_str(&v.replace('+', " ")).decode_utf8_lossy().into_owned())
    })
}

/// Interactive delegated sign-in. `open_url` launches the system browser.
/// Returns (access token, expires_in). The refresh token is stored in Credential Manager.
pub fn sign_in_delegated(http: &Client, p: &SpProfile, open_url: &dyn Fn(&str) -> Result<(), String>, cancel: &AtomicBool) -> Result<(String, u64), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("Could not open a local port for the sign-in redirect: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = format!("http://localhost:{port}");
    let verifier = rand_str(48);
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let state = rand_str(16);
    let enc = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
    let url = format!(
        "{}/authorize?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}&code_challenge={}&code_challenge_method=S256&state={}&prompt=select_account",
        authority(&p.tenant),
        enc(&p.client_id),
        enc(&redirect),
        enc(DELEGATED_SCOPES),
        challenge,
        state
    );
    open_url(&url)?;

    let deadline = Instant::now() + Duration::from_secs(300);
    let (code, err) = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Sign-in cancelled.".into());
        }
        if Instant::now() > deadline {
            return Err("Sign-in timed out after 5 minutes.".into());
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(150));
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        // "GET /?code=...&state=... HTTP/1.1"
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let query = target.split_once('?').map(|x| x.1).unwrap_or("");
        let code = query_param(query, "code");
        let err = query_param(query, "error_description").or_else(|| query_param(query, "error"));
        if code.is_none() && err.is_none() {
            // favicon or a stray request
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        }
        let ok_state = query_param(query, "state").as_deref() == Some(state.as_str());
        let body = if code.is_some() && ok_state {
            "<h2 style='font-family:Segoe UI'>Signed in to Syncdeck</h2><p style='font-family:Segoe UI'>You can close this tab and return to Syncdeck.</p>"
        } else {
            "<h2 style='font-family:Segoe UI'>Sign-in failed</h2><p style='font-family:Segoe UI'>Return to Syncdeck for details.</p>"
        };
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        if code.is_some() && !ok_state {
            return Err("Sign-in response did not match the request (state mismatch).".into());
        }
        break (code, err);
    };
    let code = code.ok_or_else(|| format!("Sign-in failed: {}", err.unwrap_or_default()))?;
    let v = token_request(
        http,
        &p.tenant,
        &[("client_id", p.client_id.as_str()), ("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", redirect.as_str()), ("code_verifier", verifier.as_str()), ("scope", DELEGATED_SCOPES)],
    )?;
    let rt = v["refresh_token"].as_str().ok_or("No refresh token returned (is offline_access allowed?)")?;
    credman::set(&credman::refresh_target(&p.id), rt)?;
    let at = v["access_token"].as_str().ok_or("No access token returned")?.to_string();
    Ok((at, v["expires_in"].as_u64().unwrap_or(3600)))
}

/// Verify client credentials by fetching a token (stores nothing new).
pub fn check_app(http: &Client, p: &SpProfile) -> Result<(String, u64), String> {
    let secret = credman::get(&credman::secret_target(&p.id)).ok_or("No client secret stored.")?;
    let v = token_request(http, &p.tenant, &[("client_id", p.client_id.as_str()), ("grant_type", "client_credentials"), ("client_secret", secret.as_str()), ("scope", APP_SCOPE)])?;
    Ok((v["access_token"].as_str().unwrap_or_default().to_string(), v["expires_in"].as_u64().unwrap_or(3600)))
}

pub fn has_credential(p: &SpProfile) -> bool {
    match p.mode {
        SpAuthMode::Delegated => credman::get(&credman::refresh_target(&p.id)).is_some(),
        SpAuthMode::ClientCredentials => credman::get(&credman::secret_target(&p.id)).is_some(),
    }
}

pub fn forget(profile_id: &str) {
    credman::delete(&credman::refresh_target(profile_id));
    credman::delete(&credman::secret_target(profile_id));
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_redirect_query() {
        let q = "code=0.AB%2Bc&state=xyz&session_state=1";
        assert_eq!(super::query_param(q, "code").as_deref(), Some("0.AB+c"));
        assert_eq!(super::query_param(q, "state").as_deref(), Some("xyz"));
        assert_eq!(super::query_param(q, "error"), None);
    }
}
