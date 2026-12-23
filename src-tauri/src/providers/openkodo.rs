//! OpenKodo subscription usage (`GET https://api.openkodo.ai/api/plugin/usage`, Bearer).
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/services/coding_plan.rs:1099-1150`.
//! Only the three percentage windows are surfaced (`window_5h_used_pct`,
//! `window_7d_used_pct`, `plan_used_pct`). Go zero-value timestamps
//! (`0001-01-01T00:00:00Z`) are discarded, and `*_micros` fields are NEVER
//! displayed as USD balances.
//!
//! Verification status: synthetic unit tests only (no live OpenKodo key in
//! this environment).

use super::{
    http, send_for_json, stored_api_key, ErrorInfo, ErrorKind, JsonReply, Metric, Snapshot,
};
use serde_json::Value;
use std::time::Duration;

const ID: &str = "openkodo";
const NAME: &str = "OpenKodo";
const USAGE_URL: &str = "https://api.openkodo.ai/api/plugin/usage";
const MAX_BODY_BYTES: usize = 64 * 1024;
const FIVE_HOURS_MS: i64 = 5 * 3_600_000;
const WEEK_MS: i64 = 7 * 86_400_000;
const MONTH_MS: i64 = 30 * 86_400_000;

pub fn local_credential_hint() -> Option<String> {
    stored_api_key(ID, &["OPENKODO_API_KEY"]).map(|_| "OpenKodo API key".into())
}

pub async fn snapshot() -> Snapshot {
    let Some(key) = stored_api_key(ID, &["OPENKODO_API_KEY"]) else {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste an OpenKodo API key in Settings (gear icon).",
        );
    };
    snapshot_with_key(&key).await
}

pub async fn snapshot_with_key(key: &str) -> Snapshot {
    let key = key.trim();
    if key.is_empty() {
        return Snapshot::no_credentials(
            ID,
            NAME,
            "Paste an OpenKodo API key in Settings (gear icon).",
        );
    }
    fetch_at(USAGE_URL, key).await
}

async fn fetch_at(url: &str, api_key: &str) -> Snapshot {
    let req = http()
        .get(url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(req, MAX_BODY_BYTES, "openkodo usage").await {
        Ok(JsonReply::Body(body)) => body,
        Ok(JsonReply::Denied { status, retry_hint, .. }) => {
            return Snapshot::error_with(
                ID,
                NAME,
                format!("OpenKodo rejected this API key (HTTP {status}){retry_hint}"),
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

    match parse_metrics(&body) {
        Ok(metrics) => Snapshot::ok(ID, NAME, None, metrics),
        Err(OpenKodoErr::NoPlan) => Snapshot::needs_setup(
            ID,
            NAME,
            None,
            vec![],
            "No active OpenKodo plan on this account (wallet balance is not reported).",
        ),
        Err(OpenKodoErr::Unexpected) => Snapshot::error_with(
            ID,
            NAME,
            "Unexpected OpenKodo usage response shape.",
            ErrorInfo::new(ErrorKind::Parse),
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OpenKodoErr {
    NoPlan,
    Unexpected,
}

fn parse_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|v| v.is_finite())
}

/// Discards Go zero-value timestamps (`0001-01-01T00:00:00Z`) and empty strings.
fn parse_reset_ms(value: &Value) -> Option<i64> {
    let text = value.as_str()?.trim();
    if text.is_empty() || text.starts_with("0001-") {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|dt| dt.timestamp_millis())
        .filter(|ms| *ms > 0)
}

fn parse_metrics(body: &Value) -> Result<Vec<Metric>, OpenKodoErr> {
    if body
        .get("credits_included_micros")
        .and_then(parse_f64)
        .is_some_and(|included| included <= 0.0)
    {
        return Err(OpenKodoErr::NoPlan);
    }

    let mut metrics = Vec::new();
    for (used_key, reset_key, label, period_ms) in [
        ("window_5h_used_pct", "resets_5h_at", "Session", FIVE_HOURS_MS),
        ("window_7d_used_pct", "resets_7d_at", "Weekly", WEEK_MS),
        ("plan_used_pct", "period_end", "Monthly", MONTH_MS),
    ] {
        let Some(pct) = body.get(used_key).and_then(parse_f64) else {
            continue;
        };
        let resets_at = body.get(reset_key).and_then(parse_reset_ms);
        metrics.push(
            Metric::progress(label, pct.clamp(0.0, 100.0), None)
                .with_reset(resets_at, Some(period_ms)),
        );
    }
    if metrics.is_empty() {
        return Err(OpenKodoErr::Unexpected);
    }
    Ok(metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_percentage_windows_filters_go_zero_time_and_ignores_micros() {
        let body = json!({
            "credits_included_micros": 5_000_000,
            "credits_remaining_micros": 2_500_000,
            "window_5h_used_pct": 12.5,
            "resets_5h_at": "0001-01-01T00:00:00Z",
            "window_7d_used_pct": "48.0",
            "resets_7d_at": "2026-12-28T00:00:00Z",
            "plan_used_pct": 63.0,
            "period_end": "2027-01-01T00:00:00Z"
        });
        let metrics = parse_metrics(&body).expect("openkodo metrics");
        assert_eq!(metrics.len(), 3);
        assert_eq!(metrics[0].label, "Session");
        assert_eq!(metrics[0].resets_at, None);
        assert_eq!(metrics[1].label, "Weekly");
        assert!((metrics[1].used_percent.unwrap() - 48.0).abs() < 0.01);
        assert!(metrics[1].resets_at.is_some());
        assert_eq!(metrics[2].label, "Monthly");
        assert!(metrics.iter().all(|m| m.value.is_none()), "*_micros must never become USD balance");
    }

    #[test]
    fn zero_included_credits_reports_no_plan_not_zero_usage() {
        let body = json!({
            "credits_included_micros": 0,
            "window_5h_used_pct": 0.0
        });
        assert_eq!(parse_metrics(&body).err(), Some(OpenKodoErr::NoPlan));
        assert_eq!(parse_metrics(&json!({})).err(), Some(OpenKodoErr::Unexpected));
    }
}
