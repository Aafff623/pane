//! Generic API-key balance adapter.
//!
//! The vendor list is a fixed, audited spec table: fixed HTTPS origin, GET
//! path, auth placement and JSON pointers. No user-controlled URL, no redirect
//! following, no script/JSONPath, and no secret in errors. `providers/mod.rs`
//! owns the request/body guards; this module only shapes the result.

use super::{json_body, stored_api_key, ErrorInfo, ErrorKind, Metric, ProviderError, Snapshot};
use crate::usage_units::UsageUnit;
use serde_json::Value;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
enum Auth {
    Bearer,
    Header(&'static str, &'static str),
    Query(&'static str),
}

#[derive(Clone, Copy)]
struct ApiKeySpec {
    family: &'static str,
    display: &'static str,
    host: &'static str,
    path: &'static str,
    auth: Auth,
    unit: UsageUnit,
    used: Option<&'static str>,
    limit: Option<&'static str>,
    remaining: Option<&'static str>,
    label: &'static str,
    unit_text: &'static str,
    auth_kind: &'static str,
    probe_kind: &'static str,
    quota_scope: &'static str,
    reset_semantics: &'static str,
    pace_capability: bool,
}

const SPECS: &[ApiKeySpec] = &[
    ApiKeySpec {
        family: "deepl",
        display: "DeepL",
        host: "https://api-free.deepl.com",
        path: "/v2/usage",
        auth: Auth::Header("Authorization", "DeepL-Auth-Key "),
        unit: UsageUnit::Characters,
        used: Some("/character_count"),
        limit: Some("/character_limit"),
        remaining: None,
        label: "Usage",
        unit_text: "characters",
        auth_kind: "api_key",
        probe_kind: "active_get",
        quota_scope: "account",
        reset_semantics: "monthly_inferred",
        pace_capability: false,
    },
    ApiKeySpec {
        family: "serpapi",
        display: "SerpApi",
        host: "https://serpapi.com",
        path: "/account",
        auth: Auth::Query("api_key"),
        unit: UsageUnit::Requests,
        used: None,
        limit: Some("/searches_per_month"),
        remaining: Some("/plan_searches_left"),
        label: "Requests this month",
        unit_text: "requests",
        auth_kind: "api_key",
        probe_kind: "active_get",
        quota_scope: "account",
        reset_semantics: "monthly_inferred",
        pace_capability: false,
    },
    ApiKeySpec {
        family: "stability",
        display: "Stability AI",
        host: "https://api.stability.ai",
        path: "/v1/user/balance",
        auth: Auth::Bearer,
        unit: UsageUnit::Credits,
        used: None,
        limit: None,
        remaining: Some("/credits"),
        label: "Balance",
        unit_text: "credits",
        auth_kind: "api_key",
        probe_kind: "active_get",
        quota_scope: "account",
        reset_semantics: "none",
        pace_capability: false,
    },
];

pub const FAMILIES: &[&str] = &["deepl", "serpapi", "stability"];

fn spec(family: &str) -> Option<&'static ApiKeySpec> {
    SPECS.iter().find(|spec| spec.family == family)
}

pub fn supports(family: &str) -> bool {
    spec(family).is_some()
}

#[derive(serde::Serialize)]
pub struct Descriptor {
    pub family: &'static str,
    pub auth_kind: &'static str,
    pub probe_kind: &'static str,
    pub quota_scope: &'static str,
    pub reset_semantics: &'static str,
    pub pace_capability: bool,
}

pub fn descriptor(family: &str) -> Option<Descriptor> {
    spec(family).map(|spec| Descriptor {
        family: spec.family,
        auth_kind: spec.auth_kind,
        probe_kind: spec.probe_kind,
        quota_scope: spec.quota_scope,
        reset_semantics: spec.reset_semantics,
        pace_capability: spec.pace_capability,
    })
}

pub fn snapshot_owned(family: &str) -> impl std::future::Future<Output = Snapshot> + Send + 'static {
    let family = family.to_string();
    async move { snapshot(&family).await }
}

fn number_at(doc: &Value, pointer: Option<&str>) -> Option<f64> {
    let value = doc.pointer(pointer?)?;
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (number.is_finite() && number >= 0.0).then_some(number)
}

fn metrics_from(spec: &ApiKeySpec, doc: &Value) -> Result<Vec<Metric>, String> {
    let used = number_at(doc, spec.used);
    let limit = number_at(doc, spec.limit);
    let remaining = number_at(doc, spec.remaining);
    // A monthly label is not a measured window start. Only the vendor's
    // explicit reset timestamp is shown; an inferred 30-day period would
    // imply precision the response does not contain.
    let period = None;
    let reset = match spec.family {
        "deepl" => doc.get("end_time").and_then(Value::as_str)
            .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
            .map(|end| end.timestamp_millis()),
        _ => None,
    };
    if let (Some(limit), Some(remaining)) = (limit, remaining) {
        let used = used.unwrap_or((limit - remaining).max(0.0));
        let percent = if limit > 0.0 { (used / limit) * 100.0 } else { 100.0 };
        let mut detail = format!("{} of {} {} left", remaining, limit, spec.unit_text);
        if spec.family == "serpapi" {
            if let Some(date) = doc.get("plan_renewal_date").and_then(Value::as_str) {
                detail.push_str(&format!(" · renews {date}"));
            }
        }
        return Ok(vec![Metric::progress(
            spec.label,
            percent,
            Some(detail),
        )
        .with_usage(spec.unit, used, Some(limit))
        .with_reset(reset, period)]);
    }
    if let (Some(used), Some(limit)) = (used, limit) {
        // DeepL uses 10^12 for an uncapped account.
        if spec.family == "deepl" && limit >= 1_000_000_000_000.0 {
            return Ok(vec![Metric::text(spec.label, format!("{used} characters used"))
                .with_usage(spec.unit, used, None)
                .with_unlimited_quota(spec.unit)
                .with_reset(reset, period)]);
        }
        let percent = if limit > 0.0 { (used / limit) * 100.0 } else { 100.0 };
        return Ok(vec![Metric::progress(
            spec.label,
            percent,
            Some(format!("{} of {} {} used", used, limit, spec.unit_text)),
        )
        .with_usage(spec.unit, used, Some(limit))
        .with_reset(reset, period)]);
    }
    if let Some(remaining) = remaining {
        return Ok(vec![Metric::text(
            spec.label,
            format!("{} {}", remaining, spec.unit_text),
        )]);
    }
    Err(format!("{} response has no readable quota fields", spec.display))
}

pub async fn snapshot(family: &str) -> Snapshot {
    let Some(spec) = spec(family) else {
        return Snapshot::error_with(
            family,
            family,
            "unknown API-key adapter",
            ErrorInfo::new(ErrorKind::Unsupported),
        );
    };
    let Some(key) = stored_api_key(family, &[]) else {
        return Snapshot::no_credentials(
            family,
            spec.display,
            "Paste this provider's API key in Settings.",
        );
    };
    snapshot_with_key_as(family, &key, family, spec.display).await
}

pub async fn snapshot_with_key(family: &str, key: &str) -> Snapshot {
    let Some(spec) = spec(family) else {
        return Snapshot::error_with(
            family,
            family,
            "unknown API-key adapter",
            ErrorInfo::new(ErrorKind::Unsupported),
        );
    };
    snapshot_with_key_as(family, key, family, spec.display).await
}

pub async fn snapshot_with_key_as(
    family: &str,
    key: &str,
    card_id: &str,
    card_name: &str,
) -> Snapshot {
    let Some(spec) = spec(family) else {
        return Snapshot::error_with(
            card_id,
            card_name,
            "unknown API-key adapter",
            ErrorInfo::new(ErrorKind::Unsupported),
        );
    };
    let mut request = super::http_no_redirect()
        .get(format!("{}{}", spec.host, spec.path))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(10));
    request = match spec.auth {
        Auth::Bearer => request.bearer_auth(key),
        Auth::Header(name, prefix) => request.header(name, format!("{prefix}{key}")),
        Auth::Query(name) => request.query(&[(name, key)]),
    };
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            let what = format!("{} request failed", spec.display);
            return Snapshot::error_from(
                card_id,
                card_name,
                ProviderError::network(&what, &error),
            );
        }
    };
    let status = response.status().as_u16();
    let retry_after = super::retry_after_secs(
        response.headers(),
        chrono::Utc::now().timestamp_millis(),
    );
    if let Some(error) = status_failure(spec, status, retry_after) {
        return Snapshot::error_from(card_id, card_name, error);
    }
    let doc = match json_body(response, MAX_BODY_BYTES, "quota").await {
        Ok(doc) => doc,
        Err(error) => {
            return Snapshot::error_from(
                card_id,
                card_name,
                ProviderError::new(ErrorKind::Parse, error),
            );
        }
    };
    match metrics_from(spec, &doc) {
        Ok(metrics) => Snapshot::ok(card_id, card_name, None, metrics),
        Err(error) => Snapshot::error_from(
            card_id,
            card_name,
            ProviderError::new(ErrorKind::Parse, error),
        ),
    }
}

fn status_failure(spec: &ApiKeySpec, status: u16, retry_after: Option<u64>) -> Option<ProviderError> {
    let error = status_error(spec, status)?;
    let message = match retry_after {
        Some(seconds) => format!("{error} retry_after_s={seconds}"),
        None => error,
    };
    Some(ProviderError::http(status, message, retry_after))
}

fn status_error(spec: &ApiKeySpec, status: u16) -> Option<String> {
    match status {
        401 => Some(format!("{} rejected this key", spec.display)),
        402 => Some(format!("{} says this account needs payment", spec.display)),
        429 => Some(format!("{} rate-limited the quota check", spec.display)),
        s if !(200..300).contains(&s) => {
            Some(format!("{} quota endpoint: HTTP {s}", spec.display))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deepl_reads_character_count_and_limit() {
        let metrics = metrics_from(spec("deepl").unwrap(), &json!({
            "character_count": "12345",
            "character_limit": 500000
        })).unwrap();
        assert_eq!(metrics[0].label, "Usage");
        assert_eq!(metrics[0].usage.as_ref().unwrap().unit, UsageUnit::Characters);
        assert_eq!(metrics[0].usage.as_ref().unwrap().used, 12345.0);
        assert_eq!(metrics[0].usage.as_ref().unwrap().total, Some(500000.0));
        assert_eq!(metrics[0].period_ms, None);
        let unlimited = metrics_from(spec("deepl").unwrap(), &json!({
            "character_count": 100,
            "character_limit": 1_000_000_000_000i64
        })).unwrap();
        assert_eq!(unlimited[0].used_percent, None);
    }

    #[test]
    fn serpapi_derives_used_from_remaining() {
        let metrics = metrics_from(spec("serpapi").unwrap(), &json!({
            "searches_per_month": 100,
            "plan_searches_left": "25",
            "plan_renewal_date": "2026-12-18"
        })).unwrap();
        assert_eq!(metrics[0].label, "Requests this month");
        assert_eq!(metrics[0].usage.as_ref().unwrap().used, 75.0);
        assert_eq!(metrics[0].usage.as_ref().unwrap().unit, UsageUnit::Requests);
        assert_eq!(metrics[0].period_ms, None);
        assert!(metrics[0].detail.as_deref().unwrap().contains("2026-12-18"));
    }

    #[test]
    fn stability_balance_is_a_text_row_not_a_fake_percentage() {
        let metrics = metrics_from(spec("stability").unwrap(), &json!({"credits": 42.5})).unwrap();
        assert_eq!(metrics[0].label, "Balance");
        assert_eq!(metrics[0].value.as_deref(), Some("42.5 credits"));
        assert!(metrics[0].usage.is_none());
    }

    #[test]
    fn missing_or_malformed_fields_fail_honestly() {
        assert!(metrics_from(spec("deepl").unwrap(), &json!({})).is_err());
        assert!(metrics_from(spec("stability").unwrap(), &json!({"credits": "not-a-number"})).is_err());
        assert!(metrics_from(spec("serpapi").unwrap(), &json!({"plan_searches_left": -1})).is_err());
    }

    #[test]
    fn unknown_families_have_no_spec() {
        assert!(spec("unknown").is_none());
    }

    #[test]
    fn descriptors_name_the_fetch_contract_without_a_user_url() {
        let deepl = descriptor("deepl").unwrap();
        assert_eq!(deepl.auth_kind, "api_key");
        assert_eq!(deepl.probe_kind, "active_get");
        assert_eq!(deepl.reset_semantics, "monthly_inferred");
        assert!(!deepl.pace_capability);
        assert!(descriptor("stability").is_some());
    }

    #[test]
    fn http_statuses_are_distinct_and_never_echo_the_key() {
        let deepl = spec("deepl").unwrap();
        assert!(status_error(deepl, 401).unwrap().contains("rejected"));
        assert!(status_error(deepl, 402).unwrap().contains("needs payment"));
        assert!(status_error(deepl, 429).unwrap().contains("rate-limited"));
        assert_eq!(status_error(deepl, 503).as_deref(), Some("DeepL quota endpoint: HTTP 503"));
        assert!(status_error(deepl, 200).is_none());
        assert!(status_error(deepl, 204).is_none());
    }

    #[test]
    fn status_failures_carry_structured_kinds_and_retry_after() {
        let deepl = spec("deepl").unwrap();
        let rejected = status_failure(deepl, 401, None).unwrap();
        assert_eq!(rejected.info.kind, ErrorKind::AuthRejected);
        assert_eq!(rejected.info.http_status, Some(401));
        let forbidden = status_failure(deepl, 403, None).unwrap();
        assert_eq!(forbidden.info.kind, ErrorKind::PermissionDenied);
        assert_eq!(forbidden.info.http_status, Some(403));
        let limited = status_failure(deepl, 429, Some(45)).unwrap();
        assert_eq!(limited.info.kind, ErrorKind::RateLimited);
        assert_eq!(limited.info.http_status, Some(429));
        assert_eq!(limited.info.retry_after_secs, Some(45));
        assert_eq!(
            limited.info.detail.as_deref(),
            Some("DeepL rate-limited the quota check")
        );
        assert!(limited.message.contains("retry_after_s=45"));
        let server = status_failure(deepl, 503, None).unwrap();
        assert_eq!(server.info.kind, ErrorKind::ServerError);
        assert_eq!(server.info.http_status, Some(503));
        assert_eq!(
            server.info.detail.as_deref(),
            Some("DeepL quota endpoint: HTTP 503")
        );
        assert!(status_failure(deepl, 200, None).is_none());
    }

    #[test]
    fn malformed_response_shape_is_classified_as_parse() {
        let error = metrics_from(spec("deepl").unwrap(), &json!({}))
            .err()
            .expect("empty response must fail");
        let snapshot = Snapshot::error_from(
            "deepl",
            "DeepL",
            ProviderError::new(ErrorKind::Parse, error),
        );
        assert_eq!(snapshot.status, "error");
        assert_eq!(
            snapshot.error_info.as_ref().map(|info| info.kind),
            Some(ErrorKind::Parse)
        );
    }

    #[test]
    fn every_spec_is_a_fixed_https_origin_with_no_user_url() {
        for spec in SPECS {
            assert!(spec.host.starts_with("https://"), "{} host is not HTTPS", spec.family);
            assert!(!spec.host.contains(' '));
            assert!(spec.path.starts_with('/'));
            assert!(!spec.path.contains("://"));
        }
    }

    #[test]
    fn sanitized_fixtures_cover_ok_empty_and_html() {
        let deepl: Value =
            serde_json::from_str(include_str!("../../../parse-tests/fixtures/deepl/200.json"))
                .unwrap();
        assert!(metrics_from(spec("deepl").unwrap(), &deepl).is_ok());
        assert_eq!(
            metrics_from(spec("deepl").unwrap(), &deepl).unwrap()[0]
                .usage.as_ref().unwrap().unit,
            UsageUnit::Characters
        );

        let serpapi: Value =
            serde_json::from_str(include_str!("../../../parse-tests/fixtures/serpapi/200.json"))
                .unwrap();
        let metrics = metrics_from(spec("serpapi").unwrap(), &serpapi).unwrap();
        assert_eq!(metrics[0].usage.as_ref().unwrap().unit, UsageUnit::Requests);
        assert_eq!(metrics[0].usage.as_ref().unwrap().used, 225.0);

        let stability: Value =
            serde_json::from_str(include_str!("../../../parse-tests/fixtures/stability/200.json"))
                .unwrap();
        let metrics = metrics_from(spec("stability").unwrap(), &stability).unwrap();
        assert_eq!(metrics[0].label, "Balance");
        assert!(metrics[0].usage.is_none());

        let empty: Value =
            serde_json::from_str(include_str!("../../../parse-tests/fixtures/deepl/empty.json"))
                .unwrap();
        assert!(metrics_from(spec("deepl").unwrap(), &empty).is_err());
        let html = include_str!("../../../parse-tests/fixtures/deepl/html-200.html");
        assert!(serde_json::from_str::<Value>(html).is_err(), "HTML 200 must not parse as JSON");
    }
}
