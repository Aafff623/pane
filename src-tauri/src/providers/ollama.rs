//! Ollama — local daemon status (`http://127.0.0.1:11434`) plus optional
//! Ollama Cloud quota (`GET https://ollama.com/api/balance`, Bearer).
//!
//! When an Ollama Cloud API key is saved (or `OLLAMA_API_KEY` is set), Pane
//! queries Cloud quota first; without a key it keeps the zero-config local
//! daemon check. For Cloud responses:
//!   - Current plans return `included.balance_usd` / `included.allowance_usd`
//!     with `included.period.{from,until}` -> one monthly progress row.
//!   - Legacy plans return `included.session` / `included.weekly` with
//!     `remaining_percent` and `resets_at`.
//!   - `purchased.balance_usd` is NEVER mixed into the included plan tier
//!     (per docs.ollama.com/api/balance & CC Switch v4.0.60).
//!   - HTTP 403 maps to `ErrorKind::PermissionDenied` (account suspended /
//!     no access), never a generic error.

use super::{
    http, send_for_json, stored_api_key, ErrorInfo, ErrorKind, JsonReply, Metric, Snapshot,
};
use serde_json::Value;
use std::time::Duration;

const ID: &str = "ollama";
const NAME: &str = "Ollama";
const LOCAL_BASE: &str = "http://127.0.0.1:11434";
const CLOUD_BALANCE_URL: &str = "https://ollama.com/api/balance";
const MAX_BODY_BYTES: usize = 64 * 1024;
const FIVE_HOURS_MS: i64 = 5 * 3_600_000;
const WEEK_MS: i64 = 7 * 86_400_000;
const MONTH_MS: i64 = 30 * 86_400_000;

pub fn local_credential_hint() -> Option<String> {
    stored_api_key(ID, &["OLLAMA_API_KEY"]).map(|_| "Ollama Cloud API key".into())
}

pub async fn snapshot() -> Snapshot {
    if let Some(key) = stored_api_key(ID, &["OLLAMA_API_KEY"]) {
        return snapshot_with_key(&key).await;
    }
    match fetch_local().await {
        Ok(s) => s,
        Err(e) => Snapshot::error(ID, NAME, e),
    }
}

/// Live test of an Ollama Cloud API key (Customize "Test"); never saved here.
pub async fn snapshot_with_key(key: &str) -> Snapshot {
    let key = key.trim();
    if key.is_empty() {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste an Ollama Cloud API key in Settings (gear icon), or run Ollama locally.",
        );
    }
    fetch_cloud_at(CLOUD_BALANCE_URL, key).await
}

async fn fetch_cloud_at(url: &str, api_key: &str) -> Snapshot {
    let req = http()
        .get(url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(req, MAX_BODY_BYTES, "ollama balance").await {
        Ok(JsonReply::Body(body)) => body,
        Ok(JsonReply::Denied { status: 403, retry_hint, .. }) => {
            return Snapshot::error_with(
                ID,
                NAME,
                format!("Ollama Cloud account is suspended or lacks permission (HTTP 403){retry_hint}"),
                ErrorInfo::http(ErrorKind::PermissionDenied, 403),
            );
        }
        Ok(JsonReply::Denied { status, retry_hint, .. }) => {
            return Snapshot::error_with(
                ID,
                NAME,
                format!("Ollama Cloud rejected this API key (HTTP {status}){retry_hint}"),
                ErrorInfo::http(ErrorKind::AuthRejected, status),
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

    match parse_cloud_metrics(&body) {
        Ok(metrics) => Snapshot::ok(ID, NAME, Some("Ollama Cloud".into()), metrics),
        Err(NoIncludedPlan) => Snapshot::error_with(
            ID,
            NAME,
            "No included Ollama Cloud credits on this account (pay-as-you-go).",
            ErrorInfo::new(ErrorKind::Empty),
        ),
        Err(UnexpectedShape) => Snapshot::error_with(
            ID,
            NAME,
            "Unexpected Ollama Cloud balance response shape.",
            ErrorInfo::new(ErrorKind::Parse),
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CloudParseErr {
    NoIncludedPlan,
    UnexpectedShape,
}

fn parse_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|v| v.is_finite())
}

fn parse_reset_ms(value: &Value) -> Option<i64> {
    if let Some(s) = value.as_str() {
        return chrono::DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|dt| dt.timestamp_millis())
            .filter(|ms| *ms > 0);
    }
    value.as_i64().filter(|t| *t > 0).map(|t| {
        if t > 1_000_000_000_000 {
            t
        } else {
            t * 1000
        }
    })
}

/// Parses `GET https://ollama.com/api/balance`.
/// Never mixes `purchased.balance_usd` into the included plan quota rows.
fn parse_cloud_metrics(body: &Value) -> Result<Vec<Metric>, CloudParseErr> {
    let Some(included) = body.get("included").filter(|v| v.is_object()) else {
        return Err(CloudParseErr::UnexpectedShape);
    };

    let balance = included.get("balance_usd").and_then(parse_f64);
    let allowance = included.get("allowance_usd").and_then(parse_f64);
    if let (Some(balance), Some(allowance)) = (balance, allowance) {
        if allowance <= 0.0 {
            return Err(CloudParseErr::NoIncludedPlan);
        }
        let period = included.get("period");
        let start = period.and_then(|p| p.get("from")).and_then(parse_reset_ms);
        let end = period.and_then(|p| p.get("until")).and_then(parse_reset_ms);
        let period_ms = match (start, end) {
            (Some(s), Some(e)) if e > s => Some(e - s),
            _ => Some(MONTH_MS),
        };
        let used = (allowance - balance).clamp(0.0, allowance);
        let pct = (used / allowance * 100.0).clamp(0.0, 100.0);
        return Ok(vec![Metric::progress(
            "Monthly",
            pct,
            Some(format!("${used:.2} of ${allowance:.2} included")),
        )
        .with_quota("usd", used, Some(allowance))
        .with_reset(end, period_ms)]);
    }

    let mut metrics = Vec::new();
    for (key, label, period_ms) in [
        ("session", "Session", FIVE_HOURS_MS),
        ("weekly", "Weekly", WEEK_MS),
    ] {
        let Some(window) = included.get(key) else {
            continue;
        };
        let Some(remaining) = window.get("remaining_percent").and_then(parse_f64) else {
            continue;
        };
        let used_pct = (100.0 - remaining).clamp(0.0, 100.0);
        let resets_at = window.get("resets_at").and_then(parse_reset_ms);
        metrics.push(Metric::progress(label, used_pct, None).with_reset(resets_at, Some(period_ms)));
    }
    if metrics.is_empty() {
        return Err(CloudParseErr::UnexpectedShape);
    }
    Ok(metrics)
}

use CloudParseErr::{NoIncludedPlan, UnexpectedShape};

async fn fetch_local() -> Result<Snapshot, String> {
    let version = match http().get(format!("{LOCAL_BASE}/api/version")).send().await {
        Ok(resp) if resp.status().is_success() => resp
            .json::<Value>()
            .await
            .ok()
            .and_then(|v| v.get("version").and_then(Value::as_str).map(String::from)),
        _ => {
            return Ok(Snapshot::no_credentials(
                ID,
                NAME,
                "Ollama isn't running on this PC (nothing on port 11434).",
            ));
        }
    };

    let mut metrics = Vec::new();

    if let Ok(resp) = http().get(format!("{LOCAL_BASE}/api/tags")).send().await {
        if let Ok(doc) = resp.json::<Value>().await {
            let models = doc
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let bytes: u64 = models
                .iter()
                .filter_map(|m| m.get("size").and_then(Value::as_u64))
                .sum();
            metrics.push(Metric::text(
                "Installed models",
                format!("{} ({:.1} GB on disk)", models.len(), bytes as f64 / 1e9),
            ));
        }
    }

    if let Ok(resp) = http().get(format!("{LOCAL_BASE}/api/ps")).send().await {
        if let Ok(doc) = resp.json::<Value>().await {
            let names: Vec<String> = doc
                .get("models")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            metrics.push(Metric::text(
                "Loaded now",
                if names.is_empty() {
                    "None".to_string()
                } else {
                    names.join(", ")
                },
            ));
        }
    }

    if metrics.is_empty() {
        return Err("server answered but reported no model info".into());
    }
    Ok(Snapshot::ok(ID, NAME, version.map(|v| format!("v{v}")), metrics))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::drain_request_head;
    use serde_json::json;

    #[test]
    fn monthly_included_usd_ignores_purchased_balance() {
        let body = json!({
            "included": {
                "balance_usd": "12.50",
                "allowance_usd": "20.00",
                "period": {
                    "from": "2026-12-01T00:00:00Z",
                    "until": "2027-01-01T00:00:00Z"
                }
            },
            "purchased": {
                "balance_usd": "999.00"
            }
        });
        let metrics = parse_cloud_metrics(&body).expect("monthly tier");
        assert_eq!(metrics.len(), 1);
        assert_eq!(metrics[0].label, "Monthly");
        assert!((metrics[0].used_percent.unwrap() - 37.5).abs() < 0.01);
        assert_eq!(metrics[0].detail.as_deref(), Some("$7.50 of $20.00 included"));
        assert!(metrics[0].resets_at.is_some());
        assert_eq!(
            metrics[0].quota.as_ref().and_then(|q| q.limit),
            Some(20.0)
        );
    }

    #[test]
    fn legacy_session_and_weekly_remaining_percent_parse() {
        let body = json!({
            "included": {
                "session": { "remaining_percent": 75.0, "resets_at": "2026-12-22T18:00:00Z" },
                "weekly": { "remaining_percent": 40.0, "resets_at": "2026-12-28T00:00:00Z" }
            }
        });
        let metrics = parse_cloud_metrics(&body).expect("legacy tiers");
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].label, "Session");
        assert!((metrics[0].used_percent.unwrap() - 25.0).abs() < 0.01);
        assert_eq!(metrics[1].label, "Weekly");
        assert!((metrics[1].used_percent.unwrap() - 60.0).abs() < 0.01);
    }

    #[test]
    fn zero_allowance_payg_is_empty_not_zero_percent() {
        let body = json!({
            "included": { "balance_usd": 0, "allowance_usd": 0 },
            "purchased": { "balance_usd": "50.00" }
        });
        assert_eq!(parse_cloud_metrics(&body).err(), Some(CloudParseErr::NoIncludedPlan));
        assert_eq!(parse_cloud_metrics(&json!({})).err(), Some(CloudParseErr::UnexpectedShape));
    }

    #[tokio::test]
    async fn forbidden_403_maps_to_permission_denied_suspension_hint() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                drain_request_head(&mut stream).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                    .await;
                let _ = stream.flush().await;
                let _ = stream.shutdown().await;
            }
        });
        let snap = fetch_cloud_at(&format!("http://{addr}/api/balance"), "test-key").await;
        assert_eq!(snap.status, "error");
        let info = snap.error_info.expect("error_info");
        assert_eq!(info.kind, ErrorKind::PermissionDenied);
        assert_eq!(info.http_status, Some(403));
        assert!(snap.error.unwrap_or_default().contains("suspended"));
    }
}
