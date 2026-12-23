//! Multi-currency reference exchange rates (USD -> 7 display currencies).
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/services/exchange_rates.rs`.
//! Primary source: `https://open.er-api.com/v6/latest/USD`
//! Fallback source: `https://www.floatrates.com/daily/usd.json`
//! Request timeout: 8 seconds per source.
//!
//! Truth gate / ADR 0003 boundary: these rates are strictly for OPTIONAL
//! display conversion in the UI with explicit source + timestamp labelling.
//! They NEVER alter stored vendor charges or mix currencies in accounting.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub const TARGET_CURRENCIES: [&str; 7] = ["CNY", "EUR", "JPY", "TWD", "TRY", "KRW", "THB"];

const OPEN_ER_API_URL: &str = "https://open.er-api.com/v6/latest/USD";
const FLOATRATES_URL: &str = "https://www.floatrates.com/daily/usd.json";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BODY_BYTES: usize = 512 * 1024;
const CACHE_FILE: &str = "exchange_rates.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExchangeRates {
    /// Units of target currency per 1 USD (uppercase ISO code).
    pub rates: BTreeMap<String, f64>,
    /// Epoch milliseconds when rates were fetched (or `0` for manual-only).
    pub fetched_at: i64,
    /// Origin label shown next to converted reference numbers.
    pub source: String,
    /// True when served from disk cache because live fetch failed.
    #[serde(default)]
    pub stale: bool,
}

#[derive(Deserialize)]
struct OpenErApiResponse {
    result: Option<String>,
    rates: Option<BTreeMap<String, f64>>,
}

fn pick_target_rates(raw: impl IntoIterator<Item = (String, f64)>) -> BTreeMap<String, f64> {
    raw.into_iter()
        .filter_map(|(code, rate)| {
            let code = code.trim().to_ascii_uppercase();
            let valid =
                TARGET_CURRENCIES.contains(&code.as_str()) && rate.is_finite() && rate > 0.0;
            valid.then_some((code, rate))
        })
        .collect()
}

/// Parses `open.er-api.com`: `{"result":"success","rates":{"CNY":7.2,...}}`.
pub fn parse_open_er_api(body: &[u8]) -> Option<BTreeMap<String, f64>> {
    let parsed: OpenErApiResponse = serde_json::from_slice(body).ok()?;
    if parsed.result.as_deref() != Some("success") {
        return None;
    }
    let rates = pick_target_rates(parsed.rates?);
    (!rates.is_empty()).then_some(rates)
}

/// Parses `floatrates.com`: `{"cny":{"rate":"7.2",...},...}` (lowercase keys, string/number rates).
pub fn parse_floatrates(body: &[u8]) -> Option<BTreeMap<String, f64>> {
    let parsed: BTreeMap<String, serde_json::Value> = serde_json::from_slice(body).ok()?;
    let rates = pick_target_rates(parsed.into_iter().filter_map(|(code, entry)| {
        let raw = entry.get("rate")?;
        let rate = raw
            .as_f64()
            .or_else(|| raw.as_str()?.trim().parse::<f64>().ok())?;
        Some((code, rate))
    }));
    (!rates.is_empty()).then_some(rates)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn load_cache_from(dir: &Path) -> Option<ExchangeRates> {
    let raw = std::fs::read_to_string(dir.join(CACHE_FILE)).ok()?;
    let mut cached: ExchangeRates = serde_json::from_str(&raw).ok()?;
    cached.rates = pick_target_rates(cached.rates);
    (!cached.rates.is_empty()).then_some(cached)
}

fn save_cache_to(dir: &Path, rates: &ExchangeRates) {
    let _ = std::fs::create_dir_all(dir);
    if let Ok(json) = serde_json::to_string_pretty(rates) {
        let _ = crate::state_file::write_json_atomic(&dir.join(CACHE_FILE), json);
    }
}

pub fn load_cached() -> Option<ExchangeRates> {
    load_cache_from(&crate::providers::config_dir())
}

async fn fetch_source(
    url: &str,
    parser: fn(&[u8]) -> Option<BTreeMap<String, f64>>,
) -> Result<BTreeMap<String, f64>, String> {
    let resp = crate::providers::http()
        .get(url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| crate::providers::error_chain(&e))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    if resp.content_length().is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return Err("response too large".into());
    }
    let raw = resp
        .bytes()
        .await
        .map_err(|e| crate::providers::error_chain(&e))?;
    if raw.len() > MAX_BODY_BYTES {
        return Err("response too large".into());
    }
    parser(&raw).ok_or_else(|| "unrecognized rate payload".into())
}

/// Fetches USD reference rates from `open.er-api.com`, falling back to
/// `floatrates.com`, then disk cache (marked `stale: true`), without ever
/// fabricating a rate.
pub async fn fetch_usd_rates() -> Result<ExchangeRates, String> {
    let dir = crate::providers::config_dir();
    let sources: [(&str, &str, fn(&[u8]) -> Option<BTreeMap<String, f64>>); 2] = [
        ("open.er-api.com", OPEN_ER_API_URL, parse_open_er_api),
        ("floatrates.com", FLOATRATES_URL, parse_floatrates),
    ];

    let mut errors = Vec::new();
    for (name, url, parser) in sources {
        match fetch_source(url, parser).await {
            Ok(rates) => {
                let record = ExchangeRates {
                    rates,
                    fetched_at: now_ms(),
                    source: name.to_string(),
                    stale: false,
                };
                save_cache_to(&dir, &record);
                return Ok(record);
            }
            Err(err) => errors.push(format!("{name}: {err}")),
        }
    }

    if let Some(mut cached) = load_cache_from(&dir) {
        cached.stale = true;
        return Ok(cached);
    }

    Err(format!(
        "Failed to fetch reference exchange rates ({})",
        errors.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_open_er_api_and_keeps_only_seven_targets() {
        let body = br#"{"result":"success","base_code":"USD","rates":{
            "USD":1,"CNY":7.21,"EUR":0.92,"JPY":153.4,"TWD":32.1,"TRY":35.2,"KRW":1380.0,"THB":34.5,"GBP":0.79
        }}"#;
        let rates = parse_open_er_api(body).expect("open.er-api");
        assert_eq!(rates.len(), 7);
        assert_eq!(rates.get("CNY"), Some(&7.21));
        assert_eq!(rates.get("THB"), Some(&34.5));
        assert!(!rates.contains_key("GBP"));
        assert!(!rates.contains_key("USD"));
    }

    #[test]
    fn rejects_invalid_or_error_open_er_api_payloads() {
        assert!(parse_open_er_api(br#"{"result":"error","rates":{"CNY":7.2}}"#).is_none());
        assert!(parse_open_er_api(br#"{"result":"success","rates":{"CNY":-1,"EUR":0}}"#).is_none());
        assert!(parse_open_er_api(b"not-json").is_none());
    }

    #[test]
    fn parses_floatrates_strings_and_drops_bad_entries() {
        let body = br#"{
            "cny":{"code":"CNY","rate":"7.20"},
            "jpy":{"code":"JPY","rate":153.5},
            "try":{"code":"TRY","rate":"0"},
            "eur":{"code":"EUR","rate":"bad"},
            "gbp":{"code":"GBP","rate":"0.79"}
        }"#;
        let rates = parse_floatrates(body).expect("floatrates");
        assert_eq!(rates.len(), 2);
        assert_eq!(rates.get("CNY"), Some(&7.2));
        assert_eq!(rates.get("JPY"), Some(&153.5));
    }

    #[test]
    fn cache_round_trips_and_filters_unknown_currencies() {
        let dir = std::env::temp_dir().join(format!("pane-fx-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut map = BTreeMap::new();
        map.insert("CNY".into(), 7.18);
        map.insert("GBP".into(), 0.79);
        let record = ExchangeRates {
            rates: map,
            fetched_at: 1_766_000_000_000,
            source: "open.er-api.com".into(),
            stale: false,
        };
        save_cache_to(&dir, &record);
        let loaded = load_cache_from(&dir).expect("loaded cache");
        assert_eq!(loaded.rates.len(), 1);
        assert_eq!(loaded.rates.get("CNY"), Some(&7.18));
        assert_eq!(loaded.source, "open.er-api.com");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
