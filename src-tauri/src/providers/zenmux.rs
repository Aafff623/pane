//! ZenMux plan quota adapter (strict HTTPS allowlist against SSRF/key leak).
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/services/coding_plan.rs:629-680`.
//! Security boundary: unlike CC Switch (which GETs an arbitrary user `base_url`),
//! Pane strictly requires HTTPS and pins hostnames to `zenmux.ai` or
//! `*.zenmux.ai` before attaching the Bearer API key.
//!
//! Verification status: synthetic unit tests only (no live ZenMux key/sample
//! in this environment — endpoint path must be verified against a real account).

use super::{
    http, send_for_json, stored_api_key, stored_base_url, ErrorInfo, ErrorKind, JsonReply, Metric,
    Snapshot,
};
use reqwest::Url;
use serde_json::Value;
use std::time::Duration;

const ID: &str = "zenmux";
const NAME: &str = "ZenMux";
const DEFAULT_URL: &str = "https://zenmux.ai/api/v1/usage";
const ALLOWED_DOMAIN: &str = "zenmux.ai";
const MAX_BODY_BYTES: usize = 64 * 1024;
const FIVE_HOURS_MS: i64 = 5 * 3_600_000;
const WEEK_MS: i64 = 7 * 86_400_000;

pub fn local_credential_hint() -> Option<String> {
    stored_api_key(ID, &["ZENMUX_API_KEY"]).map(|_| "ZenMux API key".into())
}

/// Validates a ZenMux usage URL strictly against `https://` + `zenmux.ai`
/// (or subdomain), rejecting userinfo, query/fragment, HTTP, and foreign hosts.
pub fn validate_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_URL.to_string());
    }
    let url = Url::parse(trimmed).map_err(|_| "Invalid ZenMux URL".to_string())?;
    if url.scheme() != "https" {
        return Err("ZenMux URL must use https://".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("ZenMux URL must not include a username or password".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("ZenMux URL must not include a query or fragment".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "ZenMux URL is missing a host".to_string())?
        .to_ascii_lowercase();
    let allowed = host == ALLOWED_DOMAIN || host.ends_with(&format!(".{ALLOWED_DOMAIN}"));
    if !allowed {
        return Err("ZenMux URL must point to zenmux.ai".to_string());
    }
    Ok(url.as_str().to_string())
}

pub async fn snapshot() -> Snapshot {
    let Some(key) = stored_api_key(ID, &["ZENMUX_API_KEY"]) else {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste a ZenMux API key in Settings (gear icon).",
        );
    };
    let url = stored_base_url(ID).unwrap_or_else(|| DEFAULT_URL.to_string());
    snapshot_with_key(&key, Some(&url)).await
}

pub async fn snapshot_with_key(key: &str, base_url: Option<&str>) -> Snapshot {
    let key = key.trim();
    if key.is_empty() {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste a ZenMux API key in Settings (gear icon).",
        );
    }
    let url = match validate_url(base_url.unwrap_or(DEFAULT_URL)) {
        Ok(url) => url,
        Err(msg) => {
            return Snapshot::error_with(ID, NAME, msg, ErrorInfo::new(ErrorKind::Unsupported));
        }
    };
    fetch_at(&url, key).await
}

async fn fetch_at(url: &str, api_key: &str) -> Snapshot {
    let req = http()
        .get(url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(req, MAX_BODY_BYTES, "zenmux quota").await {
        Ok(JsonReply::Body(body)) => body,
        Ok(JsonReply::Denied { status, retry_hint, .. }) => {
            return Snapshot::error_with(
                ID,
                NAME,
                format!("ZenMux rejected this API key (HTTP {status}){retry_hint}"),
                ErrorInfo::http(ErrorKind::from_http_status(status), status),
            );
        }
        Ok(JsonReply::Failed { status, message, retry_after_secs, parse_error, .. }) => {
            let kind = if parse_error {
                ErrorKind::Parse
            } else {
                ErrorKind::from_http_status(status)
            };
            return Snapshot::error_with(
                ID,
                NAME,
                message,
                ErrorInfo::http(kind, status).with_retry_after_secs(retry_after_secs),
            );
        }
        Err(err) => return Snapshot::error_from(ID, NAME, err),
    };
    parse_quota(&body)
}

fn parse_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|v| v.is_finite())
}

fn parse_reset_ms(value: &Value) -> Option<i64> {
    let text = value.as_str()?.trim();
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|dt| dt.timestamp_millis())
        .filter(|ms| *ms > 0)
}

fn parse_quota(body: &Value) -> Snapshot {
    if body.get("success").and_then(Value::as_bool) != Some(true) {
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
            .unwrap_or("ZenMux quota API returned an error.");
        return Snapshot::error_with(ID, NAME, msg, ErrorInfo::new(ErrorKind::Parse));
    }
    let Some(data) = body.get("data").filter(|d| d.is_object()) else {
        return Snapshot::error_with(
            ID,
            NAME,
            "Missing 'data' field in ZenMux response.",
            ErrorInfo::new(ErrorKind::Parse),
        );
    };

    let mut metrics = Vec::new();
    for (key, label, period_ms) in [
        ("quota_5_hour", "Session", FIVE_HOURS_MS),
        ("quota_7_day", "Weekly", WEEK_MS),
    ] {
        let Some(win) = data.get(key).filter(|w| w.is_object()) else {
            continue;
        };
        let Some(pct_ratio) = win.get("usage_percentage").and_then(parse_f64) else {
            continue;
        };
        let used_usd = win.get("used_value_usd").and_then(parse_f64);
        let max_usd = win.get("max_value_usd").and_then(parse_f64);
        let detail = match (used_usd, max_usd) {
            (Some(used), Some(max)) if max > 0.0 => Some(format!("${used:.2} of ${max:.2}")),
            _ => None,
        };
        let resets_at = win.get("resets_at").and_then(parse_reset_ms);
        let mut metric = Metric::progress(label, (pct_ratio * 100.0).clamp(0.0, 100.0), detail)
            .with_reset(resets_at, Some(period_ms));
        if let (Some(used), Some(max)) = (used_usd, max_usd) {
            if max > 0.0 {
                metric = metric.with_quota("usd", used, Some(max));
            }
        }
        metrics.push(metric);
    }

    if metrics.is_empty() {
        return Snapshot::error_with(
            ID,
            NAME,
            "Unexpected ZenMux quota response shape.",
            ErrorInfo::new(ErrorKind::Parse),
        );
    }

    let tier = data
        .pointer("/plan/tier")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let status = data
        .get("account_status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let plan = match (tier.is_empty(), status.is_empty()) {
        (false, false) => Some(format!("{tier} ({status})")),
        (false, true) => Some(tier.to_string()),
        _ => None,
    };
    Snapshot::ok(ID, NAME, plan, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_allowlist_blocks_ssrf_and_foreign_hosts() {
        assert_eq!(validate_url("").unwrap(), DEFAULT_URL);
        assert_eq!(
            validate_url("https://api.zenmux.ai/v1/usage").unwrap(),
            "https://api.zenmux.ai/v1/usage"
        );
        assert!(validate_url("http://zenmux.ai/api/v1/usage").is_err());
        assert!(validate_url("https://evil.example.com/v1/usage").is_err());
        assert!(validate_url("https://zenmux.ai.evil.com/v1/usage").is_err());
        assert!(validate_url("https://user:pass@zenmux.ai/v1/usage").is_err());
        assert!(validate_url("https://zenmux.ai/v1/usage?leak=1").is_err());
    }

    #[test]
    fn parses_five_hour_and_weekly_windows_with_usd_caps() {
        let body = json!({
            "success": true,
            "data": {
                "plan": { "tier": "Pro" },
                "account_status": "active",
                "quota_5_hour": {
                    "usage_percentage": 0.25,
                    "used_value_usd": 2.5,
                    "max_value_usd": 10.0,
                    "resets_at": "2026-12-22T18:00:00Z"
                },
                "quota_7_day": {
                    "usage_percentage": "0.60",
                    "used_value_usd": "30.00",
                    "max_value_usd": "50.00",
                    "resets_at": "2026-12-29T00:00:00Z"
                }
            }
        });
        let snap = parse_quota(&body);
        assert_eq!(snap.status, "ok");
        assert_eq!(snap.plan.as_deref(), Some("Pro (active)"));
        assert_eq!(snap.metrics.len(), 2);
        assert_eq!(snap.metrics[0].label, "Session");
        assert!((snap.metrics[0].used_percent.unwrap() - 25.0).abs() < 0.01);
        assert_eq!(snap.metrics[0].detail.as_deref(), Some("$2.50 of $10.00"));
        assert_eq!(snap.metrics[1].label, "Weekly");
        assert!((snap.metrics[1].used_percent.unwrap() - 60.0).abs() < 0.01);
    }

    #[test]
    fn rejects_business_error_and_missing_data() {
        assert_eq!(
            parse_quota(&json!({"success": false, "message": "denied"})).status,
            "error"
        );
        assert_eq!(parse_quota(&json!({"success": true})).status, "error");
    }
}
