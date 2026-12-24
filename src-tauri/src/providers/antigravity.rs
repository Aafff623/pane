//! Antigravity (Google's AI IDE). Mirrors the Mac app's three-step strategy:
//! 1. Talk to the IDE's local language server (found by scanning processes
//!    for `language_server*` / `agy` started with Antigravity flags).
//! 2. Fall back to Google's Cloud Code API with the OAuth token Antigravity
//!    keeps in the OS credential store (`gemini:antigravity-unified`, or the
//!    older `gemini:antigravity` target).
//! 3. Report honestly when neither works.

use std::time::Duration;

use serde_json::{json, Value};

use super::{ErrorInfo, ErrorKind, Metric, Snapshot};

const ID: &str = "antigravity";
const NAME: &str = "Antigravity";

const LS_SERVICE: &str = "exa.language_server_pb.LanguageServerService";
const CLOUD_BASES: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com",
    "https://cloudcode-pa.googleapis.com",
];
// Installed-app OAuth client — intentionally public, same values the IDE ships.
const GOOGLE_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
const GOOGLE_CLIENT_SECRET: &str = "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";
/// Antigravity moved its go-keyring target to `-unified`; older installs
/// still write the plain name. Try the new target first, then the legacy one.
const CREDENTIAL_TARGETS: [&str; 2] = ["gemini:antigravity-unified", "gemini:antigravity"];

/// Pure local probe for the Customize gear panel (no process scan, no
/// network): the OAuth token Antigravity keeps in Windows Credential
/// Manager is present.
pub fn local_credential_hint() -> Option<String> {
    CREDENTIAL_TARGETS
        .iter()
        .any(|target| super::credential_string(target).is_some())
        .then(|| "Antigravity sign-in (OS credential store)".to_string())
}

pub async fn snapshot() -> Snapshot {
    // Process discovery + netstat are blocking child-process calls.
    let servers = tauri::async_runtime::spawn_blocking(discover_language_servers)
        .await
        .unwrap_or_default();

    for server in &servers {
        if let Some(snap) = try_language_server(server).await {
            return snap;
        }
    }

    match try_cloud().await {
        CloudResult::Ok(snap) => snap,
        CloudResult::AuthExpired => Snapshot::error_with(
            ID,
            NAME,
            "Antigravity sign-in expired. Open Antigravity to refresh it.",
            ErrorInfo::new(ErrorKind::AuthExpired),
        ),
        CloudResult::Discontinued(detail) => discontinued_snapshot(ID, NAME, detail.as_deref()),
        CloudResult::PermissionDenied(detail) => {
            let info = match detail {
                Some(detail) => ErrorInfo::http(ErrorKind::PermissionDenied, 403)
                    .with_detail(detail),
                None => ErrorInfo::http(ErrorKind::PermissionDenied, 403),
            };
            Snapshot::error_with(
                ID,
                NAME,
                "Antigravity quota is not available for this account (HTTP 403). Verify the account in Antigravity.",
                info,
            )
        }
        CloudResult::Unavailable => Snapshot::error_with(
            ID,
            NAME,
            "Antigravity usage is temporarily unavailable. Try again shortly.",
            ErrorInfo::new(ErrorKind::ServerError),
        ),
        CloudResult::NoCredentials => {
            if installed() {
                Snapshot::no_credentials(ID, NAME, "Start Antigravity once and try again.")
            } else {
                Snapshot::no_credentials(ID, NAME, "Antigravity not found on this PC.")
            }
        }
    }
}

fn installed() -> bool {
    let mut candidates = Vec::new();
    if let Some(cfg) = crate::platform::config_home() {
        candidates.push(cfg.join("Antigravity"));
    }
    if let Some(local) = crate::platform::data_local_home() {
        candidates.push(local.join("Programs").join("Antigravity"));
        candidates.push(local.join("Antigravity"));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".antigravity"));
        candidates.push(home.join("Applications").join("Antigravity.app"));
        candidates.push(std::path::PathBuf::from("/Applications/Antigravity.app"));
    }
    candidates.iter().any(|p| p.exists())
}

// ---------------------------------------------------------------------------
// Language-server discovery
// ---------------------------------------------------------------------------

struct LanguageServer {
    ports: Vec<u16>,
    extension_port: Option<u16>,
    csrf_token: String,
}

/// `--flag value` or `--flag=value` from a whitespace-tokenized command line.
fn flag_value(tokens: &[&str], flag: &str) -> Option<String> {
    for (i, t) in tokens.iter().enumerate() {
        if let Some(v) = t.strip_prefix(&format!("{flag}=")) {
            return Some(v.trim_matches('"').to_string());
        }
        if *t == flag {
            return tokens.get(i + 1).map(|v| v.trim_matches('"').to_string());
        }
    }
    None
}

fn flag_value_any(tokens: &[&str], flags: &[&str]) -> Option<String> {
    flags.iter().find_map(|flag| flag_value(tokens, flag))
}

/// Antigravity's desktop language server uses underscored flags, while the
/// `agy acp` CLI (and the sessions Orca launches) uses hyphenated ones and
/// `--app-data-dir ...\orca\agy-sessions\<id>` — which never names
/// "antigravity", so the old app-data check rejected it.
fn is_antigravity_process(tokens: &[&str], executable: Option<&std::path::Path>) -> bool {
    let ide_name = flag_value_any(
        tokens,
        &["--ide_name", "--ide-name", "--override_ide_name", "--override-ide-name"],
    )
    .unwrap_or_default()
    .to_lowercase();
    if ide_name == "antigravity" || ide_name == "antigravity-ide" {
        return true;
    }
    let app_data = flag_value_any(tokens, &["--app_data_dir", "--app-data-dir"])
        .unwrap_or_default()
        .to_lowercase();
    if app_data.contains("antigravity") || app_data.contains("agy-sessions") {
        return true;
    }
    let exe_is_agy = executable
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| {
            let n = n.to_lowercase();
            n == "agy" || n == "agy.exe"
        });
    exe_is_agy
        || tokens
            .iter()
            .any(|t| *t == "--gemini-dir" || t.starts_with("--gemini-dir="))
}

fn hub_discovery_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::home_dir() {
        let gemini = home.join(".gemini");
        if let Ok(entries) = std::fs::read_dir(&gemini) {
            let mut editions: Vec<std::path::PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("antigravity"))
                })
                .collect();
            editions.sort();
            for ed in editions {
                dirs.push(ed.join("daemon"));
            }
        }
        push_orca_slot_subdirs(&gemini.join("sessions"), "daemon", &mut dirs);
    }
    if let Some(cfg) = crate::platform::config_home() {
        push_orca_slot_subdirs(&cfg.join("orca").join("agy-sessions"), "daemon", &mut dirs);
    }
    dirs
}

fn push_orca_slot_subdirs(root: &std::path::Path, leaf: &str, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut slots: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .collect();
    slots.sort();
    for slot in slots {
        out.push(slot.join(leaf));
    }
}

/// Newer Antigravity builds drop `--csrf_token` from the language-server
/// command line and write it to `daemon/hub_<port>.json` (desktop) or
/// `daemon/cli_<port>.json` (Orca/CLI slots). Match the file by process id so
/// a stale daemon record from another pid is never reused.
fn hub_discovery_for_pid(
    dir: &std::path::Path,
    pid: u32,
) -> Option<(String, Vec<u16>)> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_daemon_json =
            (name.starts_with("hub_") || name.starts_with("cli_")) && name.ends_with(".json");
        if !is_daemon_json {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(doc) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if doc.get("pid").and_then(Value::as_u64) != Some(u64::from(pid)) {
            continue;
        }
        let csrf = doc
            .get("csrfToken")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if csrf.is_empty() {
            continue;
        }
        let mut ports = Vec::new();
        for key in ["httpPort", "httpsPort"] {
            if let Some(port) = doc
                .get(key)
                .and_then(Value::as_u64)
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port != 0)
            {
                ports.push(port);
            }
        }
        return Some((csrf, ports));
    }
    None
}

fn discover_language_servers() -> Vec<LanguageServer> {
    let procs = crate::platform::list_processes(&["language_server", "agy"]);
    if procs.is_empty() {
        return Vec::new();
    }
    // One port scan for the whole pass — the tool call is the expensive part.
    let ports_by_pid = crate::platform::listening_loopback_ports();

    let mut found = Vec::new();
    for p in procs {
        let tokens: Vec<&str> = p.command_line.split_whitespace().collect();

        // Only Antigravity's own language server — Windsurf ships the same
        // binary with a different --ide_name.
        if !is_antigravity_process(&tokens, p.executable.as_deref()) {
            continue;
        }

        let mut csrf_token = flag_value_any(&tokens, &["--csrf_token", "--csrf-token"])
            .unwrap_or_default();
        let extension_port = flag_value_any(
            &tokens,
            &["--extension_server_port", "--extension-server-port"],
        )
        .and_then(|v| v.parse::<u16>().ok());

        let mut ports = ports_by_pid.get(&p.pid).cloned().unwrap_or_default();
        if csrf_token.is_empty() {
            for dir in hub_discovery_dirs() {
                if let Some((hub_csrf, hub_ports)) = hub_discovery_for_pid(&dir, p.pid) {
                    csrf_token = hub_csrf;
                    ports.extend(hub_ports);
                    break;
                }
            }
        }
        ports.sort_unstable();
        ports.dedup();

        if csrf_token.is_empty() || (ports.is_empty() && extension_port.is_none()) {
            continue;
        }
        found.push(LanguageServer { ports, extension_port, csrf_token });
    }
    found
}

// ---------------------------------------------------------------------------
// Language-server RPC
// ---------------------------------------------------------------------------

/// The LS uses a self-signed cert on loopback; this client is only ever
/// pointed at 127.0.0.1.
fn ls_client() -> reqwest::Client {
    reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| super::http_direct())
}

async fn ls_call(scheme: &str, port: u16, csrf: &str, method: &str) -> Option<Value> {
    let url = format!("{scheme}://127.0.0.1:{port}/{LS_SERVICE}/{method}");
    let body = json!({
        "metadata": {
            "ideName": "antigravity",
            "extensionName": "antigravity",
            "ideVersion": "unknown",
            "locale": "en",
        }
    });
    let resp = ls_client()
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Connect-Protocol-Version", "1")
        .header("x-codeium-csrf-token", csrf)
        .json(&body)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn try_language_server(server: &LanguageServer) -> Option<Snapshot> {
    let mut attempts: Vec<(String, u16)> = Vec::new();
    for scheme in ["https", "http"] {
        for port in &server.ports {
            attempts.push((scheme.to_string(), *port));
        }
    }
    if let Some(ext) = server.extension_port {
        attempts.push(("http".into(), ext));
    }

    for (scheme, port) in attempts {
        // Authoritative endpoint first: merged pools + weekly windows.
        if let Some(doc) =
            ls_call(&scheme, port, &server.csrf_token, "RetrieveUserQuotaSummary").await
        {
            let payload = doc.get("response").unwrap_or(&doc);
            let metrics = parse_quota_buckets(payload);
            if !metrics.is_empty() {
                let plan = ls_call(&scheme, port, &server.csrf_token, "GetUserStatus")
                    .await
                    .and_then(|d| extract_plan(&d));
                return Some(Snapshot::ok(ID, NAME, plan, metrics));
            }
        }
        // Legacy: per-model configs pooled into Session/Claude.
        if let Some(doc) = ls_call(&scheme, port, &server.csrf_token, "GetUserStatus").await {
            let metrics = parse_model_configs(&doc);
            if !metrics.is_empty() {
                let plan = extract_plan(&doc);
                return Some(Snapshot::ok(ID, NAME, plan, metrics));
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Cloud Code fallback (works while the IDE is closed)
// ---------------------------------------------------------------------------

enum CloudResult {
    Ok(Snapshot),
    AuthExpired,
    Discontinued(Option<String>),
    PermissionDenied(Option<String>),
    Unavailable,
    NoCredentials,
}

/// Stable marker for accounts impacted by Google's personal-account Gemini CLI
/// client discontinuation (2026-06-18). The credential itself is still valid,
/// so Pane surfaces `ErrorKind::Unsupported` instead of asking the user to
/// re-login.
pub const GEMINI_CLI_DISCONTINUED: &str = "gemini_cli_discontinued";

/// `loadCodeAssist` says this client no longer serves the account when neither
/// `currentTier` nor `paidTier` is present and `ineligibleTiers` contains
/// `reasonCode: "UNSUPPORTED_CLIENT"`. Workspace/enterprise accounts with an
/// active tier stay supported.
pub(crate) fn gemini_client_unsupported(load_raw: &[u8]) -> bool {
    let Ok(body) = serde_json::from_slice::<Value>(load_raw) else {
        return false;
    };
    let has_tier = |key: &str| body.get(key).is_some_and(|tier| !tier.is_null());
    if has_tier("currentTier") || has_tier("paidTier") {
        return false;
    }
    body.get("ineligibleTiers")
        .and_then(Value::as_array)
        .is_some_and(|tiers| {
            tiers.iter().any(|tier| {
                tier.get("reasonCode").and_then(Value::as_str) == Some("UNSUPPORTED_CLIENT")
            })
        })
}

/// A 403 from quota endpoints with `google.rpc.ErrorInfo.reason ==
/// "SUBSCRIPTION_REQUIRED"` indicates missing product entitlement rather than
/// an expired login or a generic scope failure. Other 403 reasons pass through
/// untouched.
pub(crate) fn gemini_subscription_required(raw: &[u8]) -> bool {
    let Ok(body) = serde_json::from_slice::<Value>(raw) else {
        return false;
    };
    body.pointer("/error/details")
        .and_then(Value::as_array)
        .is_some_and(|details| {
            details.iter().any(|detail| {
                detail.get("reason").and_then(Value::as_str) == Some("SUBSCRIPTION_REQUIRED")
            })
        })
}

fn discontinued_snapshot(id: &str, name: &str, detail: Option<&str>) -> Snapshot {
    let info_detail = match detail.map(str::trim).filter(|s| !s.is_empty()) {
        Some(reason) => format!("{GEMINI_CLI_DISCONTINUED}: {reason}"),
        None => GEMINI_CLI_DISCONTINUED.to_string(),
    };
    Snapshot::error_with(
        id,
        name,
        "Gemini CLI client is discontinued for this personal account (re-login will not resolve it).",
        ErrorInfo::http(ErrorKind::Unsupported, 403).with_detail(info_detail),
    )
}

#[derive(Debug)]
struct CloudHttpError {
    status: u16,
    detail: Option<String>,
    discontinued: bool,
}

pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: Option<i64>,
}

/// Antigravity stores its Google OAuth token via go-keyring:
/// `go-keyring-base64:<base64 of {"token":{access_token,refresh_token,expiry}}>`.
/// Some builds write the token fields at the root instead of under `token`.
fn parse_stored_token(json_text: &str) -> Option<StoredToken> {
    let doc: Value = serde_json::from_str(json_text.trim()).ok()?;
    let token = doc.get("token").unwrap_or(&doc);
    let access = token.get("access_token").and_then(Value::as_str)?.to_string();
    let refresh = token.get("refresh_token").and_then(Value::as_str).map(str::to_string);
    let expires_at_ms = token
        .get("expiry")
        .and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis());
    Some(StoredToken { access_token: access, refresh_token: refresh, expires_at_ms })
}

fn load_stored_token_with(reader: impl Fn(&str) -> Option<String>) -> Option<StoredToken> {
    CREDENTIAL_TARGETS
        .iter()
        .find_map(|target| reader(target).and_then(|raw| parse_stored_token(&raw)))
}

fn load_stored_token() -> Option<StoredToken> {
    load_stored_token_with(super::credential_string)
}

/// Read-only wrapper for lib.rs's slot-capture command: the IDE's current
/// OAuth bundle. Secrets never leave this crate's calling boundary — the
/// slot store persists them, the frontend only ever sees masked ids.
pub fn load_stored_token_pub() -> Option<StoredToken> {
    load_stored_token()
}

/// The refresh token of the account currently logged into the IDE, if any.
/// Slots whose refresh token matches this one ARE the logged-in account —
/// the bare family card already shows them, so no slot card is spawned.
pub fn current_refresh_token() -> Option<String> {
    load_stored_token()?.refresh_token.filter(|t| !t.trim().is_empty())
}

fn cached_token_path() -> std::path::PathBuf {
    super::config_dir().join("antigravity-token.json")
}

/// Stable, non-reversible-enough binding between the cache and the account
/// whose refresh token produced it. Without it, a still-valid access token
/// cached from a previous Antigravity account would keep answering after a
/// reinstall/account switch.
fn refresh_fingerprint(refresh_token: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in refresh_token.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn cache_document(access_token: &str, expires_at_ms: i64, refresh_token: &str) -> Value {
    json!({
        "accessToken": access_token,
        "expiresAtMs": expires_at_ms,
        "refreshFingerprint": refresh_fingerprint(refresh_token),
    })
}

fn parse_cached_refresh(doc: &Value, stored_refresh: Option<&str>) -> Option<(String, i64)> {
    let expected = stored_refresh
        .filter(|t| !t.trim().is_empty())
        .map(refresh_fingerprint)?;
    if doc.get("refreshFingerprint").and_then(Value::as_str)? != expected {
        return None;
    }
    Some((
        doc.get("accessToken")?.as_str()?.to_string(),
        doc.get("expiresAtMs")?.as_i64()?,
    ))
}

fn load_cached_refresh(stored_refresh: Option<&str>) -> Option<(String, i64)> {
    let doc: Value =
        serde_json::from_str(&std::fs::read_to_string(cached_token_path()).ok()?).ok()?;
    parse_cached_refresh(&doc, stored_refresh)
}

fn save_cached_refresh(access_token: &str, expires_at_ms: i64, refresh_token: &str) {
    let _ = std::fs::create_dir_all(super::config_dir());
    let _ = std::fs::write(
        cached_token_path(),
        cache_document(access_token, expires_at_ms, refresh_token).to_string(),
    );
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

enum Refresh {
    Refreshed(String, i64),
    AuthFailed,
    Unavailable,
}

async fn refresh_google_token(refresh_token: &str) -> Refresh {
    let form = [
        ("client_id", GOOGLE_CLIENT_ID),
        ("client_secret", GOOGLE_CLIENT_SECRET),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    let resp = match super::http()
        .post("https://oauth2.googleapis.com/token")
        .form(&form)
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return Refresh::Unavailable,
    };
    let status = resp.status();
    if status.is_success() {
        if let Ok(doc) = resp.json::<Value>().await {
            if let Some(access) = doc.get("access_token").and_then(Value::as_str) {
                let expires_in = doc.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
                return Refresh::Refreshed(access.to_string(), now_ms() + expires_in * 1000);
            }
        }
        Refresh::Unavailable
    } else if status.as_u16() == 408 || status.as_u16() == 429 {
        Refresh::Unavailable
    } else if status.is_client_error() {
        Refresh::AuthFailed
    } else {
        Refresh::Unavailable
    }
}

async fn cloud_call(access_token: &str, path: &str) -> Result<Option<Value>, CloudHttpError> {
    // Ok(Some(doc)) = 2xx; Ok(None) = non-auth failure; Err = 401/403 with
    // the server's own message so callers can tell expiry from permission.
    for base in CLOUD_BASES {
        let resp = super::http()
            .post(format!("{base}{path}"))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {access_token}"))
            .header("User-Agent", "antigravity")
            .json(&json!({}))
            .send()
            .await;
        match resp {
            Ok(r) if r.status().is_success() => {
                let raw = match r.bytes().await {
                    Ok(bytes) => bytes,
                    Err(_) => return Ok(None),
                };
                if path == "/v1internal:loadCodeAssist" && gemini_client_unsupported(&raw) {
                    return Err(CloudHttpError {
                        status: 403,
                        detail: Some("UNSUPPORTED_CLIENT".to_string()),
                        discontinued: true,
                    });
                }
                return Ok(serde_json::from_slice::<Value>(&raw).ok());
            }
            Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                let status = r.status().as_u16();
                let raw = r.bytes().await.unwrap_or_default();
                let discontinued = status == 403 && gemini_subscription_required(&raw);
                let detail = serde_json::from_slice::<Value>(&raw)
                    .ok()
                    .and_then(|doc| {
                        doc.pointer("/error/message")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .or_else(|| discontinued.then(|| "SUBSCRIPTION_REQUIRED".to_string()));
                return Err(CloudHttpError {
                    status,
                    detail,
                    discontinued,
                });
            }
            _ => continue,
        }
    }
    Ok(None)
}

async fn cloud_snapshot(access_token: &str) -> Result<Option<Snapshot>, CloudHttpError> {
    let doc = cloud_call(access_token, "/v1internal:retrieveUserQuotaSummary").await?;
    if let Some(doc) = doc {
        let metrics = parse_quota_buckets(&doc);
        if !metrics.is_empty() {
            let plan = match cloud_call(access_token, "/v1internal:loadCodeAssist").await {
                Ok(Some(d)) => d
                    .get("paidTier")
                    .or_else(|| d.get("currentTier"))
                    .and_then(|t| t.get("name"))
                    .and_then(Value::as_str)
                    .map(format_plan),
                _ => None,
            };
            return Ok(Some(Snapshot::ok(ID, NAME, plan, metrics)));
        }
    }
    Ok(None)
}

async fn try_cloud() -> CloudResult {
    let Some(stored) = load_stored_token() else {
        return CloudResult::NoCredentials;
    };

    // Freshest first: a still-valid cached refresh, then the stored token.
    let stored_refresh = stored
        .refresh_token
        .as_deref()
        .filter(|t| !t.trim().is_empty());
    let mut candidates: Vec<String> = Vec::new();
    if let Some((access, expires)) = load_cached_refresh(stored_refresh) {
        if expires - now_ms() > 60_000 {
            candidates.push(access);
        }
    }
    let stored_valid = stored.expires_at_ms.map(|e| e - now_ms() > 60_000).unwrap_or(true);
    if stored_valid {
        candidates.push(stored.access_token.clone());
    }

    let mut auth_failed = false;
    let mut permission_denied: Option<Option<String>> = None;
    for token in &candidates {
        match cloud_snapshot(token).await {
            Ok(Some(snap)) => return CloudResult::Ok(snap),
            Ok(None) => return CloudResult::Unavailable,
            Err(error) if error.discontinued => return CloudResult::Discontinued(error.detail),
            Err(error) if error.status == 401 => auth_failed = true,
            Err(error) => permission_denied = Some(error.detail),
        }
    }

    // Tokens rejected or expired — refresh and retry once.
    if auth_failed || !stored_valid || candidates.is_empty() {
        let Some(refresh_token) = stored_refresh else {
            if auth_failed {
                return CloudResult::AuthExpired;
            }
            return match permission_denied {
                Some(detail) => CloudResult::PermissionDenied(detail),
                None => CloudResult::NoCredentials,
            };
        };
        match refresh_google_token(refresh_token).await {
            Refresh::Refreshed(access, expires_at) => {
                save_cached_refresh(&access, expires_at, refresh_token);
                match cloud_snapshot(&access).await {
                    Ok(Some(snap)) => CloudResult::Ok(snap),
                    Ok(None) => CloudResult::Unavailable,
                    Err(error) if error.discontinued => {
                        CloudResult::Discontinued(error.detail)
                    }
                    Err(error) if error.status == 401 => CloudResult::AuthExpired,
                    Err(error) => CloudResult::PermissionDenied(error.detail),
                }
            }
            Refresh::AuthFailed => CloudResult::AuthExpired,
            Refresh::Unavailable => CloudResult::Unavailable,
        }
    } else if let Some(detail) = permission_denied {
        CloudResult::PermissionDenied(detail)
    } else {
        CloudResult::Unavailable
    }
}

// ---------------------------------------------------------------------------
// Response parsing (shared by LS and Cloud Code shapes)
// ---------------------------------------------------------------------------

const FIVE_HOURS_MS: i64 = 5 * 60 * 60 * 1000;
const ONE_WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

fn bucket_label(bucket_id: &str) -> Option<(&'static str, i64, usize)> {
    // label, period, sort order — exact bucketId match like the Mac app.
    match bucket_id {
        "gemini-5h" => Some(("Session", FIVE_HOURS_MS, 0)),
        "gemini-weekly" => Some(("Weekly", ONE_WEEK_MS, 1)),
        "3p-5h" => Some(("Claude", FIVE_HOURS_MS, 2)),
        "3p-weekly" => Some(("Claude Weekly", ONE_WEEK_MS, 3)),
        _ => None,
    }
}

fn parse_iso_ms(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_str)
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp_millis())
}

/// Quota snapshot for one captured credential slot (an account that is NOT
/// currently logged into the IDE). Refreshes the slot's own refresh token
/// and queries Cloud Code directly — the IDE's language-server channel is
/// per-definition unavailable for a logged-out account.
pub async fn snapshot_for_slot(
    refresh_token: &str,
    card_id: &str,
    card_name: &str,
) -> Snapshot {
    let access = match refresh_google_token(refresh_token).await {
        Refresh::Refreshed(token, _) => {
            // Deliberately NOT save_cached_refresh here — that file is the
            // logged-in account's cache; slot tokens must not evict it.
            token
        }
        Refresh::AuthFailed => {
            return Snapshot::error_with(
                card_id,
                card_name,
                "Google 授权已失效 — 在 Antigravity 重新登录后重新捕获该账号",
                ErrorInfo::new(ErrorKind::AuthExpired),
            );
        }
        Refresh::Unavailable => {
            return Snapshot::error_with(
                card_id,
                card_name,
                "usage request failed (network)",
                ErrorInfo::new(ErrorKind::Network),
            );
        }
    };
    match cloud_snapshot(&access).await {
        Ok(Some(mut snap)) => {
            snap.id = card_id.to_string();
            snap.name = card_name.to_string();
            snap
        }
        Ok(None) => Snapshot::error_with(
            card_id,
            card_name,
            "usage temporarily unavailable",
            ErrorInfo::new(ErrorKind::ServerError),
        ),
        Err(error) if error.discontinued => {
            discontinued_snapshot(card_id, card_name, error.detail.as_deref())
        }
        Err(error) if error.status == 401 => Snapshot::error_with(
            card_id,
            card_name,
            "Google 授权已失效 — 在 Antigravity 重新登录后重新捕获该账号",
            ErrorInfo::new(ErrorKind::AuthExpired),
        ),
        Err(error) => {
            let info = match error.detail {
                Some(detail) => ErrorInfo::http(ErrorKind::PermissionDenied, error.status)
                    .with_detail(detail),
                None => ErrorInfo::http(ErrorKind::PermissionDenied, error.status),
            };
            Snapshot::error_with(
                card_id,
                card_name,
                "Antigravity quota is not available for this account.",
                info,
            )
        }
    }
}

fn parse_quota_buckets(doc: &Value) -> Vec<Metric> {
    let mut rows: Vec<(usize, Metric)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let groups = doc.get("groups").and_then(Value::as_array).cloned().unwrap_or_default();
    for group in groups {
        let buckets = group.get("buckets").and_then(Value::as_array).cloned().unwrap_or_default();
        for bucket in buckets {
            let Some(id) = bucket.get("bucketId").and_then(Value::as_str) else { continue };
            if seen.iter().any(|s| s == id) {
                continue;
            }
            let Some((label, period_ms, order)) = bucket_label(id) else { continue };
            let Some(remaining) = bucket.get("remainingFraction").and_then(Value::as_f64) else {
                continue;
            };
            if !remaining.is_finite() {
                continue;
            }
            seen.push(id.to_string());
            let used = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
            let resets_at = parse_iso_ms(bucket.get("resetTime"));
            rows.push((
                order,
                Metric::progress(label, used, None).with_reset(resets_at, Some(period_ms)),
            ));
        }
    }
    rows.sort_by_key(|(order, _)| *order);
    rows.into_iter().map(|(_, m)| m).collect()
}

/// Legacy shape: per-model quotas pooled into "Session" (Gemini) and
/// "Claude" (everything else), keeping each pool's worst remaining fraction.
fn parse_model_configs(doc: &Value) -> Vec<Metric> {
    let configs = doc
        .pointer("/userStatus/cascadeModelConfigData/clientModelConfigs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut pools: [Option<(f64, Option<i64>)>; 2] = [None, None]; // [gemini, other]
    for cfg in configs {
        let label = cfg.get("label").and_then(Value::as_str).unwrap_or_default();
        let Some(remaining) = cfg.pointer("/quotaInfo/remainingFraction").and_then(Value::as_f64)
        else {
            continue;
        };
        let resets_at = parse_iso_ms(cfg.pointer("/quotaInfo/resetTime"));
        let idx = if label.to_lowercase().contains("gemini") { 0 } else { 1 };
        let worse = match pools[idx] {
            Some((existing, _)) => remaining < existing,
            None => true,
        };
        if worse {
            pools[idx] = Some((remaining, resets_at));
        }
    }
    let mut metrics = Vec::new();
    for (idx, label) in [(0, "Session"), (1, "Claude")] {
        if let Some((remaining, resets_at)) = pools[idx] {
            let used = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
            metrics.push(
                Metric::progress(label, used, None).with_reset(resets_at, Some(FIVE_HOURS_MS)),
            );
        }
    }
    metrics
}

fn format_plan(raw: &str) -> String {
    let stripped = raw.trim().trim_start_matches("Google AI ").trim();
    for tier in ["Ultra", "Pro", "Free"] {
        if stripped.contains(tier) {
            return tier.to_string();
        }
    }
    stripped.to_string()
}

fn extract_plan(doc: &Value) -> Option<String> {
    let raw = doc
        .pointer("/userStatus/userTier/name")
        .or_else(|| doc.pointer("/userStatus/planStatus/planInfo/planName"))
        .and_then(Value::as_str)?;
    Some(format_plan(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fake_credential(target: &str, access: &str, refresh: &str) -> Option<String> {
        match target {
            "gemini:antigravity-unified" => Some(
                json!({
                    "token": {
                        "access_token": access,
                        "refresh_token": refresh,
                        "expiry": "2026-12-22T14:46:47.6830462+08:00"
                    }
                })
                .to_string(),
            ),
            _ => None,
        }
    }

    #[test]
    fn stored_token_reads_unified_target_wrapper_shape() {
        let token = load_stored_token_with(|target| {
            fake_credential(target, "test-access-unified", "test-refresh-unified")
        })
        .expect("token");
        assert_eq!(token.access_token, "test-access-unified");
        assert_eq!(token.refresh_token.as_deref(), Some("test-refresh-unified"));
        assert!(token.expires_at_ms.is_some());
    }

    #[test]
    fn stored_token_falls_back_to_legacy_target_and_flat_shape() {
        let token = load_stored_token_with(|target| {
            (target == "gemini:antigravity").then(|| {
                json!({
                    "access_token": "test-access-legacy",
                    "refresh_token": "test-refresh-legacy",
                    "expiry": "2026-12-22T14:46:47+08:00"
                })
                .to_string()
            })
        })
        .expect("legacy token");
        assert_eq!(token.access_token, "test-access-legacy");
        assert_eq!(token.refresh_token.as_deref(), Some("test-refresh-legacy"));
        assert!(token.expires_at_ms.is_some());
    }

    #[test]
    fn stored_token_prefers_unified_target_when_both_exist() {
        let token = load_stored_token_with(|target| match target {
            "gemini:antigravity-unified" => Some(
                json!({"token": {"access_token": "test-access-new"}}).to_string(),
            ),
            "gemini:antigravity" => Some(
                json!({"token": {"access_token": "test-access-old"}}).to_string(),
            ),
            _ => None,
        })
        .expect("token");
        assert_eq!(token.access_token, "test-access-new");
    }

    #[test]
    fn orca_agy_acp_cli_is_recognized_as_antigravity() {
        let cmdline = r#"C:\Users\Lenovo\AppData\Local\agy\bin\agy.exe acp --dangerously-skip-permissions --add-dir C:\Users\Lenovo\AppData\Roaming\orca\chat-scratch\a9fc --gemini-dir C:\Users\Lenovo\.gemini --app-data-dir ..\AppData\Roaming\orca\agy-sessions\a9fc23fcc573c04dca23ccb258088a1d"#;
        let tokens: Vec<&str> = cmdline.split_whitespace().collect();
        assert!(is_antigravity_process(
            &tokens,
            Some(std::path::Path::new(r"C:\Users\Lenovo\AppData\Local\agy\bin\agy.exe"))
        ));
        // Even without the executable path (e.g. platforms that omit it).
        assert!(is_antigravity_process(&tokens, None));
    }

    #[test]
    fn hyphenated_orca_app_data_flag_alone_is_recognized() {
        let tokens = vec!["agy", "--app-data-dir", r"..\AppData\Roaming\orca\agy-sessions\abc"];
        assert!(is_antigravity_process(&tokens, None));
    }

    #[test]
    fn desktop_language_server_underscore_flags_are_recognized() {
        let tokens = vec![
            "language_server.exe",
            "--ide_name",
            "antigravity",
            "--app_data_dir",
            "C:\\Users\\x\\.gemini\\antigravity",
        ];
        assert!(is_antigravity_process(&tokens, None));
    }

    #[test]
    fn windsurf_language_server_is_rejected() {
        let tokens = vec![
            "language_server.exe",
            "--ide_name",
            "windsurf",
            "--app_data_dir",
            "C:\\Users\\x\\.codeium\\windsurf",
        ];
        assert!(!is_antigravity_process(
            &tokens,
            Some(std::path::Path::new("C:\\Program Files\\Windsurf\\language_server.exe"))
        ));
    }

    #[test]
    fn quota_buckets_fixture_maps_five_hour_and_weekly_windows() {
        let doc = json!({
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "buckets": [
                        {
                            "bucketId": "gemini-weekly",
                            "window": "weekly",
                            "remainingFraction": 0.099252366,
                            "resetTime": "2026-12-29T05:48:09Z"
                        },
                        {
                            "bucketId": "gemini-5h",
                            "window": "5h",
                            "remainingFraction": 0.8028857,
                            "resetTime": "2026-12-24T05:01:31Z"
                        }
                    ]
                },
                {
                    "displayName": "Claude and GPT models",
                    "buckets": [
                        { "bucketId": "3p-5h", "window": "5h", "remainingFraction": 1 },
                        { "bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 1 }
                    ]
                }
            ]
        });
        let metrics = parse_quota_buckets(&doc);
        let labels: Vec<&str> = metrics.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, vec!["Session", "Weekly", "Claude", "Claude Weekly"]);
        let used = |label: &str| {
            metrics
                .iter()
                .find(|m| m.label == label)
                .and_then(|m| m.used_percent)
                .expect("used percent")
        };
        assert!((used("Session") - 19.71143).abs() < 0.01);
        assert!((used("Weekly") - 90.0747634).abs() < 0.01);
        assert_eq!(metrics[0].period_ms, Some(FIVE_HOURS_MS));
        assert_eq!(metrics[1].period_ms, Some(ONE_WEEK_MS));
        assert!(metrics[0].resets_at.is_some());
    }

    #[test]
    fn hub_discovery_matches_pid_and_reads_csrf_and_ports() {
        let root = std::env::temp_dir().join(format!(
            "pane-antigravity-hub-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("hub_2739.json"),
            json!({
                "pid": 4242,
                "httpPort": 2739,
                "httpsPort": 0,
                "csrfToken": "test-csrf-token",
                "lsVersion": "2.42.0"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join("hub_13856.json"),
            json!({
                "pid": 9999,
                "httpPort": 13856,
                "csrfToken": "other-token"
            })
            .to_string(),
        )
        .unwrap();
        let (csrf, ports) = hub_discovery_for_pid(&root, 4242).expect("hub match");
        assert_eq!(csrf, "test-csrf-token");
        assert_eq!(ports, vec![2739]);
        assert!(hub_discovery_for_pid(&root, 1111).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hub_discovery_skips_empty_csrf() {
        let root = std::env::temp_dir().join(format!(
            "pane-antigravity-hub-empty-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("hub_2739.json"),
            json!({"pid": 4242, "httpPort": 2739, "csrfToken": ""}).to_string(),
        )
        .unwrap();
        assert!(hub_discovery_for_pid(&root, 4242).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hub_discovery_matches_orca_cli_daemon_json_by_pid() {
        let root = std::env::temp_dir().join(format!(
            "pane-antigravity-cli-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let slot = root.join("d20ab500d67ffde367157a0b8c4bf956");
        let daemon = slot.join("daemon");
        std::fs::create_dir_all(&daemon).unwrap();
        std::fs::create_dir_all(root.join("not-a-slot")).unwrap();
        std::fs::write(
            daemon.join("cli_9496.json"),
            json!({
                "pid": 41648,
                "httpPort": 9496,
                "httpsPort": 0,
                "csrfToken": "test-cli-csrf",
                "lsVersion": "2.42.0"
            })
            .to_string(),
        )
        .unwrap();
        let mut discovered = Vec::new();
        push_orca_slot_subdirs(&root, "daemon", &mut discovered);
        assert_eq!(discovered, vec![daemon.clone()]);
        let (csrf, ports) = hub_discovery_for_pid(&daemon, 41648).expect("cli daemon match");
        assert_eq!(csrf, "test-cli-csrf");
        assert_eq!(ports, vec![9496]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_is_bound_to_current_refresh_token() {
        let cache = cache_document("test-access-old", 1_800_000_000_000, "test-refresh-old");
        assert!(parse_cached_refresh(&cache, Some("test-refresh-old")).is_some());
        assert!(parse_cached_refresh(&cache, Some("test-refresh-new")).is_none());
        assert!(parse_cached_refresh(&cache, None).is_none());
    }

    #[test]
    fn legacy_cache_without_fingerprint_is_ignored() {
        let legacy = json!({ "accessToken": "test-access-old", "expiresAtMs": 1_800_000_000_000i64 });
        assert!(parse_cached_refresh(&legacy, Some("test-refresh-new")).is_none());
    }

    #[test]
    fn personal_account_unsupported_client_maps_to_unsupported_not_auth_expired() {
        let personal = br#"{
            "allowedTiers": [{"id": "standard-tier", "name": "Gemini Code Assist", "isDefault": true}],
            "ineligibleTiers": [{"reasonCode": "UNSUPPORTED_CLIENT", "reasonMessage": "no longer supported", "tierId": "free-tier"}],
            "isWorkspaceUser": false
        }"#;
        assert!(gemini_client_unsupported(personal));
        let snap = discontinued_snapshot(ID, NAME, Some("UNSUPPORTED_CLIENT"));
        assert_eq!(snap.status, "error");
        let info = snap.error_info.expect("error_info");
        assert_eq!(info.kind, ErrorKind::Unsupported);
        assert_eq!(info.http_status, Some(403));
        assert!(info.detail.unwrap_or_default().contains(GEMINI_CLI_DISCONTINUED));
        assert!(!snap.error.unwrap_or_default().to_ascii_lowercase().contains("expired"));
    }

    #[test]
    fn workspace_account_with_active_tier_is_not_discontinued() {
        let with_current = br#"{"currentTier":{"id":"standard-tier"},"ineligibleTiers":[{"reasonCode":"UNSUPPORTED_CLIENT"}]}"#;
        let with_paid = br#"{"paidTier":{"id":"pro-tier"},"ineligibleTiers":[{"reasonCode":"UNSUPPORTED_CLIENT"}]}"#;
        assert!(!gemini_client_unsupported(with_current));
        assert!(!gemini_client_unsupported(with_paid));
        assert!(!gemini_client_unsupported(b"{}"));
        assert!(!gemini_client_unsupported(b"not json"));
    }

    #[test]
    fn only_subscription_required_403_means_discontinued() {
        let sub_req = br#"{"error":{"code":403,"status":"PERMISSION_DENIED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"SUBSCRIPTION_REQUIRED"}]}}"#;
        assert!(gemini_subscription_required(sub_req));
        let other_403 = br#"{"error":{"code":403,"details":[{"reason":"ACCESS_TOKEN_SCOPE_INSUFFICIENT"}]}}"#;
        assert!(!gemini_subscription_required(other_403));
        assert!(!gemini_subscription_required(b""));
        assert!(!gemini_subscription_required(b"not json"));
    }

    /// Live probe against this machine's real credentials — run manually via
    /// `cargo test --lib antigravity -- --ignored --nocapture`. Prints field
    /// names and numbers only, never token values.
    #[test]
    #[ignore]
    fn live_probe() {
        let snap = tauri::async_runtime::block_on(super::snapshot());
        eprintln!(
            "antigravity: status={} plan={:?} error={:?} metrics={}",
            snap.status,
            snap.plan,
            snap.error,
            snap.metrics.len()
        );
        for m in &snap.metrics {
            eprintln!(
                "  {}: used={:?} resets_at={:?} period={:?}",
                m.label, m.used_percent, m.resets_at, m.period_ms
            );
        }
    }
}
