//! HTTP server for the remote API (`/api/<object>[/<id>][/<function>]`), so tools such as Sonarr and
//! Radarr can drive NZBsweeper. Login: `auth/nonce` → `auth/login` with
//! `base64(sha256("nonce:cnonce:apikey"))` → `sessionid` on every further call.

pub mod http;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::engine::{AddOptions, Core, JobSummary};
use crate::model::JobPriority;
pub use http::HttpRequest;

pub const API_LEVEL: &str = "2.3";

/// A running API server; dropping or stopping it closes the listeners.
pub struct ApiServer {
    tasks: Vec<JoinHandle<()>>,
}

impl ApiServer {
    pub fn stop(&self) {
        for task in &self.tasks {
            task.abort();
        }
    }

    pub(crate) fn start(core: Weak<Core>, handle: &Handle, port: i64, api_key: &str, whitelist: &str) -> Result<ApiServer, String> {
        Self::start_with_timeout(core, handle, port, api_key, whitelist, Duration::from_secs(30))
    }

    pub(crate) fn start_with_timeout(
        core: Weak<Core>,
        handle: &Handle,
        port: i64,
        api_key: &str,
        whitelist: &str,
        read_timeout: Duration,
    ) -> Result<ApiServer, String> {
        let port = u16::try_from(port).ok().filter(|p| *p > 0).ok_or_else(|| format!("Invalid port {port}"))?;
        let _guard = handle.enter();
        // IPv6 first (dual-stack on macOS and Linux), then IPv4 for systems where IPv6 sockets are v6-only.
        let mut listeners = Vec::new();
        let mut last_error = None;
        for addr in [SocketAddr::from(([0u16; 8], port)), SocketAddr::from(([0u8; 4], port))] {
            match std::net::TcpListener::bind(addr).and_then(|l| {
                l.set_nonblocking(true)?;
                tokio::net::TcpListener::from_std(l)
            }) {
                Ok(l) => listeners.push(l),
                Err(e) => last_error = Some(e),
            }
        }
        if listeners.is_empty() {
            return Err(format!("port {port}: {}", last_error.map(|e| e.to_string()).unwrap_or_default()));
        }
        let api = Arc::new(Api::new(core, api_key, whitelist));
        let tasks = listeners
            .into_iter()
            .map(|listener| {
                let api = api.clone();
                handle.spawn(async move {
                    while let Ok((mut stream, peer)) = listener.accept().await {
                        let api = api.clone();
                        tokio::spawn(async move {
                            let ip = client_address(peer.ip());
                            // Refuse addresses outside the whitelist before reading (up to 64 MB of) their request.
                            if !api.allows(&ip) {
                                let _ = stream.write_all(&http::json(&json!({"result": "not allowed"}), 403, None)).await;
                                let _ = stream.shutdown().await;
                                return;
                            }
                            // Connections that have not delivered a full request by then are dropped.
                            let Ok(Some(request)) = tokio::time::timeout(read_timeout, HttpRequest::read(&mut stream)).await else {
                                return;
                            };
                            let response = api.respond(&request, &ip).await;
                            let _ = stream.write_all(&response).await;
                            let _ = stream.shutdown().await;
                        });
                    }
                })
            })
            .collect();
        Ok(ApiServer { tasks })
    }
}

impl Drop for ApiServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The peer's IP, with IPv4-mapped IPv6 addresses shown as plain IPv4.
fn client_address(ip: IpAddr) -> String {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(|| v6.to_string(), |v4| v4.to_string()),
        IpAddr::V4(v4) => v4.to_string(),
    }
}

/// `base64(sha256("nonce:cnonce:apikey"))`.
pub fn login_hash(nonce: &str, cnonce: &str, api_key: &str) -> String {
    let digest = Sha256::digest(format!("{nonce}:{cnonce}:{api_key}").as_bytes());
    base64::engine::general_purpose::STANDARD.encode(digest)
}

pub(crate) struct Api {
    core: Weak<Core>,
    api_key: String,
    whitelist: Vec<IpRule>,
    /// No whitelist was typed. Entries that cannot be read do not open the API to everyone.
    allow_all: bool,
    nonces: Mutex<HashMap<String, (String, Instant)>>,
    sessions: Mutex<HashMap<String, (String, Instant)>>,
}

const LIFETIME: Duration = Duration::from_secs(300);

impl Api {
    pub(crate) fn new(core: Weak<Core>, api_key: &str, whitelist: &str) -> Api {
        Api {
            core,
            api_key: api_key.to_string(),
            whitelist: whitelist.split(',').filter_map(|r| IpRule::parse(r.trim())).collect(),
            allow_all: whitelist.split(',').all(|r| r.trim().is_empty()),
            nonces: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// The full HTTP response for one request.
    pub(crate) async fn respond(&self, request: &HttpRequest, ip: &str) -> Vec<u8> {
        if !self.allows(ip) {
            return http::json(&json!({"result": "not allowed"}), 403, None);
        }
        let callback = request.query.get("callback").map(String::as_str);
        let unknown = || http::json(&json!({"result": "unknown command"}), 404, callback);
        if !(request.path.starts_with("/api/") || request.path == "/api") {
            return unknown();
        }
        let parts: Vec<&str> = request.path.get(5..).unwrap_or("").split('/').filter(|p| !p.is_empty()).collect();
        let Some(object) = parts.first().map(|o| o.to_lowercase()) else { return unknown() };
        let (identifier, function) = match parts.get(1) {
            Some(second) => match second.parse::<i64>() {
                Ok(n) => (Some(n), parts.get(2).map(|f| f.to_lowercase())),
                Err(_) => (None, Some(second.to_lowercase())),
            },
            None => (None, None),
        };
        let params = request.params();

        if object == "auth" {
            return http::json(&self.auth(function.as_deref(), &params, ip), 200, callback);
        }
        let session = params.get("sessionid").cloned().or_else(|| request.cookies().get("sessionid").cloned());
        if !self.authenticated(session.as_deref(), ip) {
            return http::json(&json!({"result": "not logged in"}), 403, callback);
        }
        let Some(core) = self.core.upgrade() else { return unknown() };
        let result = match object.as_str() {
            "app" => app(function.as_deref()),
            "nzb" => nzb(&core, identifier, function.as_deref(), &params, request).await,
            "file" => file(&core, identifier),
            "speedlimit" => speed_limit(&core, &params),
            "group" => Some(json!({"groups": core.categories().into_iter().map(|name| json!({"groupName": name})).collect::<Vec<_>>()})),
            _ => None,
        };
        let Some(mut body) = result else { return unknown() };
        if body.get("result").is_none() {
            body["result"] = json!("ok");
        }
        http::json(&body, 200, callback)
    }

    /// An empty whitelist allows everyone; this computer is always allowed.
    pub(crate) fn allows(&self, ip: &str) -> bool {
        self.allow_all || self.whitelist.iter().any(|r| r.matches(ip)) || ip == "127.0.0.1" || ip == "::1"
    }

    fn auth(&self, function: Option<&str>, params: &HashMap<String, String>, ip: &str) -> Value {
        let now = Instant::now();
        let mut nonces = self.nonces.lock();
        nonces.retain(|_, (_, expires)| *expires > now);
        match function {
            Some("nonce") => {
                // Nonces need no login to request; keep a flood of them from growing without bound.
                if nonces.len() >= 1000
                    && let Some(oldest) = nonces.iter().min_by_key(|(_, (_, e))| *e).map(|(k, _)| k.clone()) {
                        nonces.remove(&oldest);
                    }
                let nonce = Uuid::new_v4().hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string();
                nonces.insert(nonce.clone(), (ip.to_string(), now + LIFETIME));
                json!({"authNonce": nonce})
            }
            Some("login") => {
                let (Some(nonce), Some(cnonce), Some(hash)) = (params.get("nonce"), params.get("cnonce"), params.get("hash")) else {
                    return json!({"loginResult": "failed"});
                };
                if nonces.get(nonce).is_none_or(|(owner, _)| owner != ip) {
                    return json!({"loginResult": "failed"});
                }
                nonces.remove(nonce);
                if login_hash(nonce, cnonce, &self.api_key) != hash.replace(' ', "+") {
                    return json!({"loginResult": "failed"});
                }
                let session = Uuid::new_v4().hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string();
                self.sessions.lock().insert(session.clone(), (ip.to_string(), now + LIFETIME));
                json!({"loginResult": "successful", "sessionID": session})
            }
            _ => json!({"result": "unknown command"}),
        }
    }

    fn authenticated(&self, session: Option<&str>, ip: &str) -> bool {
        let now = Instant::now();
        let mut sessions = self.sessions.lock();
        sessions.retain(|_, (_, expires)| *expires > now);
        let Some(session) = session else { return false };
        match sessions.get_mut(session) {
            Some((owner, expires)) if owner == ip => {
                // Sessions slide forward on every use.
                *expires = now + LIFETIME;
                true
            }
            _ => false,
        }
    }
}

fn app(function: Option<&str>) -> Option<Value> {
    match function {
        Some("apilevel") => Some(json!({"apilevel": API_LEVEL})),
        Some("appversion") => Some(json!({"appversion": env!("CARGO_PKG_VERSION"), "apilevel": API_LEVEL})),
        _ => None,
    }
}

/// A parameter by name, ignoring the case of the name (`groupname` / `groupName`).
fn param<'a>(params: &'a HashMap<String, String>, name: &str) -> Option<&'a String> {
    params.get(name).or_else(|| params.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
}

fn truthy(value: &str) -> bool {
    value == "1" || value.eq_ignore_ascii_case("true")
}

async fn nzb(core: &Arc<Core>, id: Option<i64>, function: Option<&str>, params: &HashMap<String, String>, request: &HttpRequest) -> Option<Value> {
    let priority = params.get("priority").and_then(|p| p.parse().ok()).and_then(JobPriority::from_raw).unwrap_or_default();
    let options = AddOptions {
        title: params.get("name").filter(|n| !n.is_empty()).cloned(),
        priority,
        paused: params.get("paused").map(|p| truthy(p)),
        // Sonarr and Radarr file their downloads under a group and list only that group.
        category: param(params, "groupname").map(|g| g.trim().to_string()).filter(|g| !g.is_empty()),
    };
    let jobs = core.snapshot().jobs.clone();

    if let Some(id) = id {
        let Some(job) = jobs.iter().find(|j| j.api_id == id) else { return Some(json!({"result": "not found"})) };
        let job_id = job.id;
        match function {
            None => return Some(json!({"nzbs": [describe(job)]})),
            Some("pause") => core.pause(job_id),
            Some("resume") => core.resume(job_id),
            Some("cancel") => core.remove(job_id, false),
            Some("canceldelete") => core.remove(job_id, true),
            Some("moveup") => core.move_up(job_id),
            Some("movedown") => core.move_down(job_id),
            Some("movetop" | "downloadnext") => core.move_to_top(job_id),
            Some("movebottom") => core.move_to_bottom(job_id),
            Some("movetoindex") => core.move_job(job_id, params.get("index").and_then(|i| i.parse().ok()).unwrap_or(0)),
            Some("priority") => core.set_priority(
                job_id,
                params.get("priority").and_then(|p| p.parse().ok()).and_then(JobPriority::from_raw).unwrap_or_default(),
            ),
            Some(_) => return None,
        }
        return Some(json!({}));
    }

    match function {
        None => {
            let group = param(params, "groupname").map(|g| g.trim().to_lowercase()).filter(|g| !g.is_empty());
            let mut list: Vec<&JobSummary> = jobs
                .iter()
                .filter(|j| group.as_ref().is_none_or(|g| j.category.as_ref().is_some_and(|c| c.to_lowercase() == *g)))
                .collect();
            if let Some(limit) = params.get("limitDone").and_then(|l| l.parse::<usize>().ok()).filter(|l| *l > 0) {
                let done: Vec<&JobSummary> = list.iter().copied().filter(|j| j.state.is_finished()).collect();
                let keep = &done[done.len().saturating_sub(limit)..];
                let mut trimmed: Vec<&JobSummary> = list.iter().copied().filter(|j| !j.state.is_finished()).collect();
                trimmed.extend_from_slice(keep);
                list = trimmed;
            }
            Some(json!({"nzbs": list.into_iter().map(describe).collect::<Vec<_>>()}))
        }
        Some("add") => {
            let mut added = Vec::new();
            if let Some(url) = params.get("url") {
                let lower = url.to_ascii_lowercase();
                // Remote clients may only point at the web, never at files on this computer.
                if !(lower.starts_with("http://") || lower.starts_with("https://")) {
                    return Some(json!({"result": "error", "error": "only http and https URLs are supported"}));
                }
                match core.add_nzb_url(url, options.clone()).await {
                    Ok(id) => added.push(id),
                    Err(e) => return Some(json!({"result": "error", "error": e.to_string()})),
                }
            }
            for upload in &request.files {
                match core.add_nzb_data(&upload.data, &upload.file_name, options.clone()) {
                    Ok(id) => added.push(id),
                    Err(e) => return Some(json!({"result": "error", "error": e.to_string()})),
                }
            }
            let Some(first) = added.first() else { return Some(json!({"result": "error", "error": "no nzb supplied"})) };
            Some(json!({
                "id": crate::engine::api_id(*first),
                "add_uuid": first.hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string(),
            }))
        }
        Some("pauseall") => {
            core.pause_all();
            Some(json!({}))
        }
        Some("resumeall") => {
            core.resume_all();
            Some(json!({}))
        }
        Some(f @ ("cancel" | "canceldelete")) => {
            for job in jobs.iter().filter(|j| !j.state.is_finished()) {
                core.remove(job.id, f == "canceldelete");
            }
            Some(json!({}))
        }
        Some("clearfinished") => {
            core.clear_finished();
            Some(json!({}))
        }
        Some(_) => None,
    }
}

fn file(core: &Core, id: Option<i64>) -> Option<Value> {
    let job = core.snapshot().jobs.iter().find(|j| Some(j.api_id) == id)?.id;
    let files: Vec<Value> = core
        .job_files(job)
        .iter()
        .enumerate()
        .map(|(i, f)| {
            json!({
                "id": i,
                "fileName": f.name,
                "state": if f.is_complete { 2 } else if f.is_skipped { 3 } else { 0 },
                "totalDownloadSize": f.total_bytes,
                "downloadedSize": f.downloaded_bytes,
            })
        })
        .collect();
    Some(json!({"files": files}))
}

fn speed_limit(core: &Core, params: &HashMap<String, String>) -> Option<Value> {
    core.update_settings(|s| {
        if let Some(value) = params.get("speed").and_then(|v| v.parse::<i64>().ok()) {
            s.speed_limit_kb = value;
            s.speed_limit_enabled = value > 0;
        }
        if let Some(enabled) = params.get("enabled") {
            s.speed_limit_enabled = truthy(enabled);
        }
    });
    let settings = core.settings();
    Some(json!({"speedlimit": settings.speed_limit_kb, "enabled": settings.speed_limit_enabled}))
}

fn describe(job: &JobSummary) -> Value {
    json!({
        "id": job.api_id,
        "uiTitle": job.title,
        "nzbFileName": job.nzb_file_name,
        "destinationPath": job.completed_path.as_ref().unwrap_or(&job.working_directory).to_string_lossy(),
        "state": job.state.raw(),
        "statusText": job.status_text,
        "isPaused": job.is_paused,
        "transferedSpeed": job.speed,
        "progress": (job.progress * 100.0).round() as i64,
        "downloadedSize": job.downloaded_bytes,
        "totalDownloadSize": job.total_bytes,
        "totalArticleCount": job.total_article_count,
        "failedArticleCount": job.failed_article_count,
        "postDate": job.post_date.map_or(0, |d| d.timestamp()),
        "addUUID": job.id.hyphenated().encode_upper(&mut Uuid::encode_buffer()).to_string(),
        "groupUUID": "",
        "groupName": job.category.clone().unwrap_or_default(),
        "category": job.category.clone().unwrap_or_default(),
        "priority": job.priority.raw(),
    })
}

/// `10.0.0.1`, `10.0.*.*` or `10.0.0.0/24`, the supported whitelist formats.
pub struct IpRule {
    kind: IpRuleKind,
}

enum IpRuleKind {
    Exact(u32),
    Wildcard([Option<u32>; 4]),
    Cidr { base: u32, mask: u32 },
}

impl IpRule {
    pub fn parse(text: &str) -> Option<IpRule> {
        let kind = if let Some((base, bits)) = text.split_once('/') {
            let base = parse_ipv4(base)?;
            let bits: u32 = bits.parse().ok().filter(|b| *b <= 32)?;
            let mask = if bits == 0 { 0 } else { u32::MAX << (32 - bits) };
            IpRuleKind::Cidr { base, mask }
        } else if text.contains('*') {
            let parts: Vec<&str> = text.split('.').collect();
            if parts.len() != 4 {
                return None;
            }
            let mut octets = [None; 4];
            for (i, p) in parts.iter().enumerate() {
                octets[i] = if *p == "*" { None } else { Some(p.parse().ok().filter(|o: &u32| *o < 256)?) };
            }
            IpRuleKind::Wildcard(octets)
        } else {
            IpRuleKind::Exact(parse_ipv4(text)?)
        };
        Some(IpRule { kind })
    }

    pub fn matches(&self, address: &str) -> bool {
        let Some(ip) = parse_ipv4(address) else { return false };
        match &self.kind {
            IpRuleKind::Exact(e) => ip == *e,
            IpRuleKind::Cidr { base, mask } => ip & mask == base & mask,
            IpRuleKind::Wildcard(pattern) => {
                let octets = [ip >> 24, (ip >> 16) & 255, (ip >> 8) & 255, ip & 255];
                pattern.iter().zip(octets).all(|(p, o)| p.is_none_or(|p| p == o))
            }
        }
    }
}

fn parse_ipv4(s: &str) -> Option<u32> {
    let octets: Vec<u32> = s.split('.').map(|o| o.parse().ok()).collect::<Option<_>>()?;
    (octets.len() == 4 && octets.iter().all(|o| *o < 256)).then(|| octets.iter().fold(0, |acc, o| acc << 8 | o))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_whitelist() {
        assert!(IpRule::parse("10.0.0.1").unwrap().matches("10.0.0.1"));
        assert!(IpRule::parse("10.0.*.*").unwrap().matches("10.0.7.9"));
        assert!(!IpRule::parse("10.0.*.*").unwrap().matches("10.1.0.1"));
        assert!(IpRule::parse("192.168.1.0/24").unwrap().matches("192.168.1.77"));
        assert!(!IpRule::parse("192.168.1.0/24").unwrap().matches("192.168.2.1"));
        assert!(IpRule::parse("nonsense").is_none());
    }

    #[test]
    fn a_whitelist_of_unreadable_entries_lets_nobody_else_in() {
        let open = Api::new(Weak::new(), "k", " , ");
        assert!(open.allows("203.0.113.9"));
        let typo = Api::new(Weak::new(), "k", "192.168.1.0/33, fe80::1");
        assert!(!typo.allows("203.0.113.9"));
        assert!(typo.allows("127.0.0.1"));
        let mixed = Api::new(Weak::new(), "k", "nonsense, 10.0.0.5");
        assert!(mixed.allows("10.0.0.5"));
        assert!(!mixed.allows("10.0.0.6"));
    }

    #[test]
    fn login_hash_matches_reference() {
        // base64(sha256("n:c:k")) computed independently with openssl.
        assert_eq!(login_hash("n", "c", "k"), "N+V1u9de+4TR4tKMRiKTVaTA5i1wLPyZKQPf2RAP0Vg=");
    }
}
