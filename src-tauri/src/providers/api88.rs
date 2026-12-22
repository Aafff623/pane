//! 88API balance query (`GET {origin}/api/usage/token/`, Bearer).
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/services/balance.rs:384-458`.
//! Security boundary: strictly enforces HTTPS and host allowlist
//! (`88api.ai`, `88api.net`, and subdomains) before attaching any API key.
//! Quota unit: `500_000 = ¥1 CNY`.
//!
//! Verification status: synthetic unit tests only (no live 88API key in this
//! environment).

use super::{
    http, send_for_json, stored_api_key, stored_base_url, ErrorInfo, ErrorKind, JsonReply, Metric,
    Snapshot,
};
use reqwest::Url;
use serde_json::Value;
use std::time::Duration;

const ID: &str = "api88";
const NAME: &str = "88API";
const DEFAULT_ORIGIN: &str = "https://88api.ai";
const ALLOWED_DOMAINS: &[&str] = &["88api.ai", "88api.net"];
const QUOTA_PER_CNY: f64 = 500_000.0;
const MAX_BODY_BYTES: usize = 64 * 1024;

pub fn local_credential_hint() -> Option<String> {
    stored_api_key(ID, &["API88_API_KEY"]).map(|_| "88API key".into())
}

/// Validates and normalizes an 88API origin.
/// Rejects non-HTTPS schemes, userinfo, query/fragment, and any host outside
/// `88api.ai` / `88api.net` (or their subdomains) to prevent API key leakage.
pub fn validate_origin(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_ORIGIN.to_string());
    }
    let url = Url::parse(trimmed).map_err(|_| "Invalid 88API URL".to_string())?;
    if url.scheme() != "https" {
        return Err("88API URL must use https://".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("88API URL must not include a username or password".to_string());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err("88API URL must not include a query or fragment".to_string());
    }
    let host = url
        .host_str()
        .ok_or_else(|| "88API URL is missing a host".to_string())?
        .to_ascii_lowercase();
    let allowed = ALLOWED_DOMAINS.iter().any(|domain| {
        host == *domain || host.ends_with(&format!(".{domain}"))
    });
    if !allowed {
        return Err("88API URL must point to 88api.ai or 88api.net".to_string());
    }
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Ok(format!("https://{host}{port}"))
}

pub async fn snapshot() -> Snapshot {
    let Some(key) = stored_api_key(ID, &["API88_API_KEY"]) else {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste an 88API key in Settings (gear icon).",
        );
    };
    let origin = stored_base_url(ID).unwrap_or_else(|| DEFAULT_ORIGIN.to_string());
    snapshot_with_key(&key, Some(&origin)).await
}

pub async fn snapshot_with_key(key: &str, base_url: Option<&str>) -> Snapshot {
    let key = key.trim();
    if key.is_empty() {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste an 88API key in Settings (gear icon).",
        );
    }
    let origin = match validate_origin(base_url.unwrap_or(DEFAULT_ORIGIN)) {
        Ok(origin) => origin,
        Err(msg) => {
            return Snapshot::error_with(
                ID,
                NAME,
                msg,
                ErrorInfo::new(ErrorKind::Unsupported),
            );
        }
    };
    fetch_at(&format!("{origin}/api/usage/token/"), key).await
}

async fn fetch_at(url: &str, api_key: &str) -> Snapshot {
    let req = http()
        .get(url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(req, MAX_BODY_BYTES, "88api balance").await {
        Ok(JsonReply::Body(body)) => body,
        Ok(JsonReply::Denied { status, retry_hint, .. }) => {
            return Snapshot::error_with(
                ID,
                NAME,
                format!("88API rejected this API key (HTTP {status}){retry_hint}"),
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
    parse_balance(&body)
}

fn parse_cny(obj: &Value, field: &str) -> Option<f64> {
    obj.get(field)
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()))
        .map(|v| v / QUOTA_PER_CNY)
        .filter(|v| v.is_finite())
}

fn parse_balance(body: &Value) -> Snapshot {
    let ok = body.get("code").and_then(Value::as_bool) == Some(true);
    let Some(data) = body.get("data").filter(|d| ok && d.is_object()) else {
        let msg = body
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
            .unwrap_or("Invalid 88API balance response.");
        return Snapshot::error_with(ID, NAME, msg, ErrorInfo::new(ErrorKind::Parse));
    };

    let mut metrics = Vec::new();
    if let Some(wallet) = data.get("user_quota").filter(|v| v.is_object()) {
        let Some(remaining) = parse_cny(wallet, "total_available") else {
            return Snapshot::error_with(
                ID,
                NAME,
                "Missing or invalid 88API wallet balance.",
                ErrorInfo::new(ErrorKind::Parse),
            );
        };
        if let Some(m) = super::balance_metric("¥", remaining.max(0.0), "Wallet", "") {
            metrics.push(m);
        }
    }
    if data.get("unlimited_quota").and_then(Value::as_bool) == Some(false) {
        if let Some(remaining) = parse_cny(data, "total_available") {
            let granted = parse_cny(data, "total_granted");
            let used = parse_cny(data, "total_used");
            if let (Some(total), Some(used)) = (granted, used) {
                if total > 0.0 {
                    let pct = (used / total * 100.0).clamp(0.0, 100.0);
                    metrics.push(
                        Metric::progress(
                            "Key Quota",
                            pct,
                            Some(format!("¥{used:.2} of ¥{total:.2}")),
                        )
                        .with_quota("cny", used, Some(total)),
                    );
                } else if let Some(m) = super::balance_metric("¥", remaining.max(0.0), "Key Quota", "") {
                    metrics.push(m);
                }
            } else if let Some(m) = super::balance_metric("¥", remaining.max(0.0), "Key Quota", "") {
                metrics.push(m);
            }
        }
    }

    if metrics.is_empty() {
        return Snapshot::needs_setup(
            ID,
            NAME,
            None,
            vec![],
            "Turn on \"Allow querying user quota\" for this key in the 88API console to show the wallet balance.",
        );
    }
    Snapshot::ok(ID, NAME, None, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn origin_allowlist_blocks_http_and_foreign_hosts() {
        assert_eq!(validate_origin("").unwrap(), "https://88api.ai");
        assert_eq!(validate_origin("https://api.88api.net/v1").unwrap(), "https://api.88api.net");
        assert!(validate_origin("http://88api.ai").is_err());
        assert!(validate_origin("https://evil.example.com").is_err());
        assert!(validate_origin("https://88api.ai.evil.com").is_err());
        assert!(validate_origin("https://user:pass@88api.ai").is_err());
        assert!(validate_origin("https://88api.ai?leak=1").is_err());
    }

    #[test]
    fn balance_converts_500k_units_per_cny_and_handles_unlimited_keys() {
        let body = json!({
            "code": true,
            "data": {
                "user_quota": { "total_available": 2_500_000 },
                "unlimited_quota": false,
                "total_available": 750_000,
                "total_granted": 1_000_000,
                "total_used": 250_000
            }
        });
        let snap = parse_balance(&body);
        assert_eq!(snap.status, "ok");
        assert_eq!(snap.metrics[0].label, "Wallet");
        assert_eq!(snap.metrics[0].value.as_deref(), Some("¥5.00 left"));
        assert_eq!(snap.metrics[1].label, "Key Quota");
        assert!((snap.metrics[1].used_percent.unwrap() - 25.0).abs() < 0.01);

        let unlimited_no_wallet = json!({
            "code": true,
            "data": { "unlimited_quota": true }
        });
        let snap2 = parse_balance(&unlimited_no_wallet);
        assert_eq!(snap2.status, "needs_setup");
    }
}
