//! Blocking HTTP to Google (`ureq` + rustls). Call these from `spawn_blocking` and never
//! while holding the database lock. Error strings never contain tokens or secrets.

use std::time::Duration;

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const SCOPE: &str = "https://www.googleapis.com/auth/calendar.app.created";
pub const CALENDAR_NAME: &str = "Comedy is Art";

/// Base URLs, read from `settings` (`google_auth_url`, `google_token_url`,
/// `google_revoke_url`, `google_api_url`) so tests can point at a local fake.
#[derive(Clone, Debug)]
pub struct Urls {
    pub auth: String,
    pub token: String,
    pub revoke: String,
    pub api: String,
}

impl Urls {
    pub fn load(conn: &rusqlite::Connection) -> Urls {
        let get = |key: &str, default: &str| -> String {
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .map(|v| v.trim_end_matches('/').to_string())
            .unwrap_or_else(|_| default.to_string())
        };
        Urls {
            auth: get(
                "google_auth_url",
                "https://accounts.google.com/o/oauth2/v2/auth",
            ),
            token: get("google_token_url", "https://oauth2.googleapis.com/token"),
            revoke: get("google_revoke_url", "https://oauth2.googleapis.com/revoke"),
            api: get("google_api_url", "https://www.googleapis.com/calendar/v3"),
        }
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// A short, safe description of a failed reply.
    pub fn describe(&self) -> String {
        let v = self.json();
        let msg = v["error"]["message"]
            .as_str()
            .or_else(|| v["error_description"].as_str())
            .or_else(|| v["error"].as_str())
            .unwrap_or("");
        let msg: String = msg.chars().take(200).collect();
        format!("Google answered {} {msg}", self.status)
            .trim()
            .to_string()
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into()
}

fn finish(res: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Reply, String> {
    // The transport error text names the host and reason, never a header or body.
    let mut resp = res.map_err(|e| format!("Could not reach Google: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().read_to_string().unwrap_or_default();
    Ok(Reply { status, body })
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn form_body(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn post_form(url: &str, fields: &[(&str, &str)]) -> Result<Reply, String> {
    finish(
        agent()
            .post(url)
            .content_type("application/x-www-form-urlencoded")
            .send(form_body(fields)),
    )
}

pub fn pkce_challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub fn authorize_url(
    urls: &Urls,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    verifier: &str,
) -> String {
    let q = form_body(&[
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("state", state),
        ("code_challenge", &pkce_challenge(verifier)),
        ("code_challenge_method", "S256"),
    ]);
    let sep = if urls.auth.contains('?') { '&' } else { '?' };
    format!("{}{sep}{q}", urls.auth)
}

pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
}

fn tokens(reply: Reply) -> Result<Tokens, String> {
    if !reply.ok() {
        return Err(reply.describe());
    }
    let v = reply.json();
    let access = v["access_token"]
        .as_str()
        .ok_or("Google sent no access token.")?
        .to_string();
    Ok(Tokens {
        access,
        refresh: v["refresh_token"].as_str().map(str::to_string),
    })
}

pub fn exchange_code(
    urls: &Urls,
    client_id: &str,
    client_secret: &str,
    redirect_uri: &str,
    code: &str,
    verifier: &str,
) -> Result<Tokens, String> {
    tokens(post_form(
        &urls.token,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
        ],
    )?)
}

pub fn refresh_access(
    urls: &Urls,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<String, String> {
    tokens(post_form(
        &urls.token,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
            ("client_secret", client_secret),
        ],
    )?)
    .map(|t| t.access)
}

/// Best effort: the caller deletes its copy whatever happens here.
pub fn revoke(urls: &Urls, token: &str) {
    let _ = post_form(&urls.revoke, &[("token", token)]);
}

fn api_url(urls: &Urls, path: &str) -> String {
    format!("{}{path}", urls.api)
}

fn json_call(method: &str, url: &str, access: &str, body: Option<&Value>) -> Result<Reply, String> {
    let a = agent();
    let bearer = format!("Bearer {access}");
    let res = match (method, body) {
        ("POST", Some(b)) => a
            .post(url)
            .header("Authorization", &bearer)
            .content_type("application/json")
            .send(b.to_string()),
        ("PUT", Some(b)) => a
            .put(url)
            .header("Authorization", &bearer)
            .content_type("application/json")
            .send(b.to_string()),
        _ => a.delete(url).header("Authorization", &bearer).call(),
    };
    finish(res)
}

/// Creates the "Comedy is Art" calendar and returns its id.
pub fn create_calendar(urls: &Urls, access: &str, time_zone: &str) -> Result<String, String> {
    let body = serde_json::json!({"summary": CALENDAR_NAME, "timeZone": time_zone});
    let r = json_call("POST", &api_url(urls, "/calendars"), access, Some(&body))?;
    if !r.ok() {
        return Err(r.describe());
    }
    r.json()["id"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Google sent no calendar id.".to_string())
}

fn events_url(urls: &Urls, calendar: &str) -> String {
    api_url(
        urls,
        &format!("/calendars/{}/events", percent_encode(calendar)),
    )
}

pub fn insert_event(
    urls: &Urls,
    access: &str,
    calendar: &str,
    body: &Value,
) -> Result<Reply, String> {
    json_call("POST", &events_url(urls, calendar), access, Some(body))
}

pub fn update_event(
    urls: &Urls,
    access: &str,
    calendar: &str,
    id: &str,
    body: &Value,
) -> Result<Reply, String> {
    let url = format!("{}/{}", events_url(urls, calendar), percent_encode(id));
    json_call("PUT", &url, access, Some(body))
}

pub fn delete_event(urls: &Urls, access: &str, calendar: &str, id: &str) -> Result<Reply, String> {
    let url = format!("{}/{}", events_url(urls, calendar), percent_encode(id));
    json_call("DELETE", &url, access, None)
}
