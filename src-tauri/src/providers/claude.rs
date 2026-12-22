use super::{http, Metric, Snapshot};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::path::PathBuf;

// Claude Code's public OAuth client id — the same one the CLI itself uses.
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const ID: &str = "claude";
const NAME: &str = "Claude";

fn default_dir() -> PathBuf {
    std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".claude"))
}

/// One discovered Claude login. The account at the default config dir keeps
/// the bare "claude" id forever (upstream OpenUsage's migration-killing
/// decision: existing layouts, pins, and API consumers never move); every
/// extra account mints "claude@<hash8>" from its accountUuid.
pub struct ClaudeAccount {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
}

/// The account identity living in a config dir: (accountUuid, label).
/// Claude Code keeps `.claude.json` inside a custom CLAUDE_CONFIG_DIR but
/// as a home-level sibling (`~/.claude.json`) for the default `~/.claude`.
fn dir_identity(dir: &std::path::Path) -> Option<(String, Option<String>)> {
    let mut candidates = vec![dir.join(".claude.json")];
    if let Some(home) = dirs::home_dir() {
        if dir == home.join(".claude") {
            candidates.push(home.join(".claude.json"));
        }
    }
    candidates.into_iter().find_map(|p| cached_identity_of(&p))
}

/// Identity parses memoized by (mtime, size): ~/.claude.json carries far
/// more than the oauthAccount and grows to multiple MB on active installs,
/// and identity is consulted several times per refresh cycle (discovery in
/// the fetch, the cache stamp, and the spend scan).
fn cached_identity_of(path: &std::path::Path) -> Option<(String, Option<String>)> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    type Entry = (SystemTime, u64, Option<(String, Option<String>)>);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();

    let meta = std::fs::metadata(path).ok()?;
    let (mtime, size) = (meta.modified().ok()?, meta.len());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((m, s, v)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if *m == mtime && *s == size {
            return v.clone();
        }
    }
    let parsed = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|doc| identity_from(&doc));
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (mtime, size, parsed.clone()));
    parsed
}

/// (accountUuid, label) from a parsed .claude.json — org name first, email
/// as the fallback label; no uuid, no identity.
fn identity_from(doc: &Value) -> Option<(String, Option<String>)> {
    let acct = doc.get("oauthAccount")?;
    let uuid = acct.get("accountUuid").and_then(Value::as_str)?;
    let label = acct
        .get("organizationName")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| acct.get("emailAddress").and_then(Value::as_str))
        .map(str::to_string);
    Some((uuid.to_string(), label))
}

#[cfg(test)]
mod tests {
    use super::identity_from;
    use serde_json::json;

    #[test]
    fn claude_identity_extraction_is_validation() {
        // Org name wins the label; email is the fallback.
        let org = json!({"oauthAccount": {"accountUuid": "u-1",
            "organizationName": "Acme", "emailAddress": "a@b.c"}});
        assert_eq!(identity_from(&org), Some(("u-1".into(), Some("Acme".into()))));
        let email_only = json!({"oauthAccount": {"accountUuid": "u-2",
            "organizationName": "  ", "emailAddress": "a@b.c"}});
        assert_eq!(identity_from(&email_only), Some(("u-2".into(), Some("a@b.c".into()))));
        // No uuid → no identity → no card (a dir that can't name its
        // account never becomes one).
        assert_eq!(identity_from(&json!({"oauthAccount": {}})), None);
        assert_eq!(identity_from(&json!({})), None);
    }
}

/// Extra Claude logins beyond the default config dir: dot-dirs in the home
/// folder plus dirs under ~/.config that hold a `.credentials.json` with a
/// claudeAiOauth entry (how a second account is kept via CLAUDE_CONFIG_DIR).
/// Identity extraction is validation (upstream's rule): a dir that can't
/// name its account never becomes a card, and a dir naming an already-seen
/// account is just another source of it — skipped, so duplicate cards are
/// structurally impossible.
pub fn discover_extra_accounts() -> Vec<ClaudeAccount> {
    discover_extra_accounts_at(default_dir(), super::account_scan_roots())
}

pub(crate) fn discover_extra_accounts_at(default: PathBuf, roots: Vec<PathBuf>) -> Vec<ClaudeAccount> {
    let default_identity = dir_identity(&default);
    // If the default dir HAS a login but can't name its account, the
    // duplicate-card guarantee is gone (a candidate holding that same
    // account would card twice) — discover nothing rather than risk it.
    if default.join(".credentials.json").exists() && default_identity.is_none() {
        return Vec::new();
    }
    let mut seen: Vec<String> = default_identity.map(|(u, _)| u).into_iter().collect();

    let mut out = Vec::new();
    for dir in roots {
        if dir == default {
            continue;
        }
        let has_oauth = std::fs::read_to_string(dir.join(".credentials.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .is_some_and(|doc| doc.get("claudeAiOauth").is_some());
        if !has_oauth {
            continue;
        }
        let Some((uuid, label)) = dir_identity(&dir) else { continue };
        if seen.iter().any(|u| u == &uuid) {
            continue;
        }
        seen.push(uuid.clone());
        let hash8: String = uuid.chars().filter(|c| *c != '-').take(8).collect();
        let name = match label {
            Some(l) => format!("Claude — {l}"),
            None => format!("Claude @{hash8}"),
        };
        out.push(ClaudeAccount { id: format!("claude@{hash8}"), name, dir });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// The default login's account identity, for the snapshot-cache stamp: a
/// different account signing into the default dir between launches must
/// not be served the previous account's cached card.
pub fn default_identity() -> Option<String> {
    dir_identity(&default_dir()).map(|(uuid, _)| uuid)
}

/// Pure local probe for the Customize gear panel (existence only, no
/// network): which Claude Code sign-in this machine already has.
pub fn local_credential_hint() -> Option<String> {
    if default_dir().join(".credentials.json").exists() {
        return Some("Claude Code sign-in (default profile)".into());
    }
    if !discover_extra_accounts().is_empty() {
        return Some("Claude Code sign-in (extra config dir)".into());
    }
    None
}

pub async fn snapshot() -> Snapshot {
    snapshot_at(default_dir(), ID.to_string(), NAME.to_string()).await
}

/// Snapshot for one account's config dir — the default card and every
/// discovered extra account run the exact same flow, only the paths and
/// the card identity differ.
pub async fn snapshot_at(dir: PathBuf, id: String, name: String) -> Snapshot {
    match fetch(&dir, &id, &name).await {
        Ok(s) => s,
        Err(e) => Snapshot::error(&id, &name, e),
    }
}

async fn fetch(dir: &std::path::Path, id: &str, name: &str) -> Result<Snapshot, String> {
    let path = dir.join(".credentials.json");
    if !path.exists() {
        return Ok(Snapshot::no_credentials(
            id,
            name,
            "Claude Code sign-in not found. Run `claude` in a terminal and log in.",
        ));
    }

    let raw = std::fs::read_to_string(&path).map_err(|e| format!("read credentials: {e}"))?;
    let mut doc: Value = serde_json::from_str(&raw).map_err(|e| format!("parse credentials: {e}"))?;
    let oauth = doc
        .get("claudeAiOauth")
        .cloned()
        .ok_or("credentials file has no claudeAiOauth entry")?;

    let mut access = oauth
        .get("accessToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let refresh = oauth
        .get("refreshToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let expires_at = oauth.get("expiresAt").and_then(Value::as_i64).unwrap_or(0);
    let plan = oauth
        .get("subscriptionType")
        .and_then(Value::as_str)
        .map(str::to_string);

    // Tokens go stale; swap the refresh token for a fresh access token when needed.
    let now_ms = Utc::now().timestamp_millis();
    if access.is_empty() || expires_at <= now_ms + 60_000 {
        if refresh.is_empty() {
            return Err("token expired and no refresh token present — run `claude` and log in again".into());
        }
        let resp = http()
            .post("https://platform.claude.com/v1/oauth/token")
            .json(&json!({
                "grant_type": "refresh_token",
                "refresh_token": refresh,
                "client_id": CLIENT_ID,
            }))
            .send()
            .await
            .map_err(|e| format!("token refresh: {}", super::error_chain(&e)))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            // A rejected refresh token isn't transient: another app (Claude
            // Code itself, or a second machine) rotated it and this copy is
            // dead. Only a fresh CLI sign-in mints a working pair — say so
            // instead of leaving a bare HTTP code on the card.
            if body.contains("invalid_grant") {
                return Err(
                    "Claude sign-in was rotated by another app — run `claude` in a terminal once and Pane recovers automatically"
                        .into(),
                );
            }
            return Err(format!("token refresh failed: HTTP {status}"));
        }
        let tok: Value = resp.json().await.map_err(|e| format!("token refresh parse: {e}"))?;
        let new_access = tok
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or("refresh response missing access_token")?
            .to_string();
        let new_refresh = tok
            .get("refresh_token")
            .and_then(Value::as_str)
            .unwrap_or(&refresh)
            .to_string();
        let expires_in = tok.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);

        access = new_access.clone();

        // Refresh tokens rotate on use — write the new pair back so Claude Code
        // itself stays logged in.
        if let Some(entry) = doc.get_mut("claudeAiOauth").filter(|v| v.is_object()) {
            entry["accessToken"] = Value::from(new_access);
            entry["refreshToken"] = Value::from(new_refresh);
            entry["expiresAt"] = Value::from(now_ms + expires_in * 1000);
            // Keep a copy of the CLI's own file before touching it, so a bad
            // write can never cost the user their login.
            let _ = std::fs::copy(&path, path.with_extension("json.pane-bak"));
            crate::state_file::write_json_atomic(
                &path,
                serde_json::to_string_pretty(&doc).unwrap_or(raw),
            )
            .map_err(|e| format!("write refreshed credentials: {e}"))?;
        }
    }

    let resp = http()
        .get("https://api.anthropic.com/api/oauth/usage")
        .bearer_auth(&access)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
        .map_err(|e| format!("usage request: {}", super::error_chain(&e)))?;
    if !resp.status().is_success() {
        // Anthropic's 429s state how long the cooldown runs (a plan change
        // can trigger a ~25-minute one); carry it so the fetch guard can
        // bench for exactly that long instead of knocking every 5 minutes.
        if resp.status().as_u16() == 429 {
            if let Some(secs) = crate::providers::retry_after_secs(
                resp.headers(),
                chrono::Utc::now().timestamp_millis(),
            ) {
                return Err(format!(
                    "usage endpoint: HTTP 429 (retry_after_s={secs})"
                ));
            }
        }
        return Err(format!(
            "usage endpoint: HTTP {}{}",
            resp.status(),
            super::retry_hint(&resp)
        ));
    }
    let usage: Value = resp.json().await.map_err(|e| format!("usage parse: {e}"))?;

    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 86_400_000;
    let now_ms = chrono::Utc::now().timestamp_millis();
    let mut metrics = Vec::new();
    push_window(&mut metrics, usage.get("five_hour"), "Session", 5 * HOUR, now_ms);
    push_window(&mut metrics, usage.get("seven_day"), "Weekly", 7 * DAY, now_ms);
    push_window(&mut metrics, usage.get("seven_day_sonnet"), "Sonnet weekly", 7 * DAY, now_ms);
    push_window(&mut metrics, usage.get("seven_day_opus"), "Opus weekly", 7 * DAY, now_ms);

    // Newer per-model weeklies (Fable era) live in a `limits` array instead of
    // legacy `seven_day_<model>` keys. Add any we don't already show.
    for entry in usage.get("limits").and_then(Value::as_array).unwrap_or(&vec![]) {
        if entry.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        let Some(name) = entry.pointer("/scope/model/display_name").and_then(Value::as_str) else {
            continue;
        };
        let label = format!("{name} weekly");
        if metrics.iter().any(|m| m.label == label) {
            continue;
        }
        let percent = entry
            .get("percent")
            .and_then(Value::as_f64)
            .and_then(normalize_utilization);
        let resets_at = parse_reset(entry.get("resets_at"));
        metrics.push(window_metric(&label, percent, resets_at, 7 * DAY, now_ms));
    }

    // Extra Usage: pay-as-you-go overage spend, in cents. Bounded meter when
    // a monthly cap is set, plain dollars when uncapped, absent when unused.
    if let Some(extra) = usage.get("extra_usage") {
        let enabled = extra.get("is_enabled").and_then(Value::as_bool).unwrap_or(false);
        let used_cents = extra.get("used_credits").and_then(Value::as_f64);
        if enabled {
            if let Some(used_cents) = used_cents {
                let used = (used_cents.round()) / 100.0;
                let cap = extra
                    .get("monthly_limit")
                    .and_then(Value::as_f64)
                    .map(|c| c.round() / 100.0)
                    .filter(|c| *c > 0.0);
                if let Some(cap) = cap {
                    metrics.push(Metric::progress(
                        "Extra usage",
                        (used / cap * 100.0).clamp(0.0, 100.0),
                        Some(format!("${used:.2} of ${cap:.2} limit")),
                    ).with_reset(parse_reset(extra.get("resets_at")), Some(30 * DAY)));
                } else if used > 0.0 {
                    metrics.push(Metric::text("Extra usage", format!("${used:.2} spent")));
                }
            }
        }
    }

    if metrics.is_empty() {
        return Err("usage response had no recognizable limit windows".into());
    }
    Ok(Snapshot::ok(id, name, plan, metrics))
}

/// `resets_at` arrives as ISO-8601 or epoch (seconds when < 1e10, else ms).
fn parse_reset(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis()),
        Value::Number(n) => {
            let n = n.as_f64()?;
            Some(if n.abs() < 1e10 { (n * 1000.0) as i64 } else { n as i64 })
        }
        _ => None,
    }
}

/// Claude's utilization is a 0–100 percent. The (0,1) open interval is the
/// only legacy fraction shape still accepted (1.0 stays 1%, not 100%);
/// negative, non-finite and >101 values are leaks, not "100% used".
pub(crate) fn normalize_utilization(raw: f64) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 || raw > 101.0 {
        return None;
    }
    if raw > 0.0 && raw < 1.0 {
        return Some(raw * 100.0);
    }
    Some(raw)
}

fn window_metric(
    label: &str,
    usage: Option<f64>,
    resets_at: Option<i64>,
    period_ms: i64,
    now_ms: i64,
) -> Metric {
    match usage {
        None => Metric::text(label, "Usage unavailable".into()),
        Some(_) if resets_at.is_some_and(|at| at <= now_ms) => {
            Metric::text(label, "Window expired — awaiting refresh".into())
        }
        Some(used) => Metric::progress(label, used, None).with_reset(resets_at, Some(period_ms)),
    }
}

fn push_window(
    metrics: &mut Vec<Metric>,
    node: Option<&Value>,
    label: &str,
    period_ms: i64,
    now_ms: i64,
) {
    let Some(node) = node else { return };
    let used = node
        .get("utilization")
        .and_then(Value::as_f64)
        .and_then(normalize_utilization);
    let resets_at = parse_reset(node.get("resets_at"));
    metrics.push(window_metric(label, used, resets_at, period_ms, now_ms));
}

#[cfg(test)]
mod window_tests {
    use super::{normalize_utilization, parse_reset, window_metric};
    use crate::providers::Metric;
    use serde_json::json;

    #[test]
    fn utilization_normalization_rejects_leaks_and_accepts_both_contracts() {
        assert_eq!(normalize_utilization(0.0), Some(0.0));
        assert_eq!(normalize_utilization(0.5), Some(50.0));
        assert_eq!(normalize_utilization(1.0), Some(1.0));
        assert_eq!(normalize_utilization(42.5), Some(42.5));
        assert_eq!(normalize_utilization(101.0), Some(101.0));
        assert_eq!(normalize_utilization(101.5), None);
        assert_eq!(normalize_utilization(-1.0), None);
        assert_eq!(normalize_utilization(f64::NAN), None);
        assert_eq!(normalize_utilization(f64::INFINITY), None);
    }

    #[test]
    fn expired_and_invalid_windows_become_text_not_fake_percentages() {
        let expired = window_metric("Weekly", Some(42.0), Some(1_000), 7, 2_000);
        assert_eq!(expired.kind, "text");
        assert_eq!(expired.value.as_deref(), Some("Window expired — awaiting refresh"));
        let invalid = window_metric("Weekly", None, None, 7, 2_000);
        assert_eq!(invalid.kind, "text");
        assert_eq!(invalid.value.as_deref(), Some("Usage unavailable"));
        let live = window_metric("Weekly", Some(42.0), Some(9_000), 7, 2_000);
        assert_eq!(live.kind, "progress");
        assert_eq!(live.used_percent, Some(42.0));
    }

    #[test]
    fn parse_reset_accepts_iso_seconds_and_milliseconds() {
        assert_eq!(parse_reset(Some(&json!("1970-01-01T00:00:02Z"))), Some(2_000));
        assert_eq!(parse_reset(Some(&json!(2))), Some(2_000));
        // Values below 1e10 are epoch seconds; a real millisecond timestamp
        // (>= 1e10) is passed through unchanged.
        assert_eq!(parse_reset(Some(&json!(42_000_000_000i64))), Some(42_000_000_000));
        assert_eq!(parse_reset(None), None);
    }
}
