//! Snapshot acceptance and fallback policy, shared by boot and live refresh.

use crate::providers;
use crate::providers::Snapshot;
use serde_json::Value;
use std::collections::HashMap;

/// Discard results whose account disappeared or whose default slot changed
/// while the request was in flight. Unknown families retain native behavior.
pub(crate) fn retain_account_identities(
    snapshots: &mut Vec<Snapshot>,
    expected: &HashMap<String, String>,
    current: &HashMap<String, String>,
) {
    snapshots.retain(|snapshot| expected.get(&snapshot.id)
        .is_none_or(|identity| current.get(&snapshot.id) == Some(identity)));
}

#[cfg(test)]
mod account_identity_tests {
    use super::*;

    #[test]
    fn a_removed_login_and_a_changed_default_cannot_repopulate_cache_or_history() {
        let expected = HashMap::from([
            ("tokenrhythm".into(), "account-a".into()),
            ("copilot@removed".into(), "account-c".into()),
        ]);
        let current = HashMap::from([("tokenrhythm".into(), "account-b".into())]);
        let mut rows = vec![
            Snapshot::ok("tokenrhythm", "A", None, vec![]),
            Snapshot::ok("copilot@removed", "C", None, vec![]),
            Snapshot::ok("unrelated", "Other", None, vec![]),
        ];
        retain_account_identities(&mut rows, &expected, &current);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "unrelated");
        let empty = HashMap::from([("tokenrhythm".into(), String::new())]);
        rows.push(Snapshot::no_credentials("tokenrhythm", "No account", "Add account".into()));
        retain_account_identities(&mut rows, &empty, &empty);
        assert_eq!(rows[1].status, "no_credentials");
    }
}

/// Last-good snapshots older than this are too misleading to show or to
/// use as a stand-in for a live Moonshot card.
pub(crate) const SNAPSHOT_CACHE_MS: i64 = 24 * 60 * 60 * 1000;
/// One failed cycle isn't "Outdated": vendors hiccup routinely.
pub(crate) const STALE_GRACE_MS: i64 = 3 * 60 * 1000;

pub(crate) struct FailState {
    pub(crate) until_ms: i64,
    pub(crate) note: String,
    pub(crate) rate_limited: bool,
}

pub(crate) fn retain_rate_limited_benches(map: &mut HashMap<String, FailState>) {
    map.retain(|_, f| f.rate_limited);
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub(crate) struct CachedSnap {
    pub(crate) at: i64,
    pub(crate) snap: providers::Snapshot,
}

/// Login families whose older snapshots could store the account label as the
/// entire name. Relay site/key names and other families have their own format.
fn login_snapshot_provider_name(id: &str) -> Option<&'static str> {
    let (family, _) = id.split_once('@')?;
    match family {
        "codex" | "copilot" | "kiro" | "qoder" | "windsurf" | "trae" | "zed" | "grok"
        | "codebuddy" | "codebuddycn" | "workbuddy" | "workbuddyai" => {
            crate::provider_catalog::provider_definition(family).map(|provider| provider.display_name)
        }
        _ => None,
    }
}

fn normalize_cached_login_name(snapshot: &mut Snapshot) {
    let Some(provider) = login_snapshot_provider_name(&snapshot.id) else {
        return;
    };
    let prefix = format!("{provider} — ");
    let name = snapshot.name.trim();
    let suffix = name.strip_prefix(&prefix).unwrap_or(name);
    let suffix = match provider {
        "Zed" => suffix.strip_prefix(&prefix).unwrap_or(suffix),
        "WorkBuddy" | "WorkBuddy AI" if suffix.strip_prefix(&prefix) == Some("desktop app") => "desktop app",
        _ => suffix,
    };
    let normalized = if suffix.is_empty() || name == provider {
        provider.to_string()
    } else if name.starts_with(&format!("{provider} @")) {
        name.to_string()
    } else {
        format!("{prefix}{suffix}")
    };
    if provider == "Zed" && snapshot.plan.as_deref() == Some(snapshot.name.as_str()) {
        snapshot.plan = Some(normalized.clone());
    }
    snapshot.name = normalized;
}

pub(crate) fn decode_cached_snapshots(raw: &str) -> serde_json::Result<HashMap<String, CachedSnap>> {
    let mut snapshots: HashMap<String, CachedSnap> = serde_json::from_str(raw)?;
    for entry in snapshots.values_mut() {
        normalize_cached_login_name(&mut entry.snap);
    }
    Ok(snapshots)
}

pub(crate) fn cached_kimi_ok_from(doc: &Value, now_ms: i64) -> bool {
    if doc.pointer("/kimi/snap/status").and_then(Value::as_str) != Some("ok") {
        return false;
    }
    let at = doc.pointer("/kimi/at").and_then(Value::as_i64).unwrap_or(0);
    at > 0 && now_ms.saturating_sub(at) <= SNAPSHOT_CACHE_MS
}

pub(crate) fn fold_moonshot_into_kimi(all: &mut Vec<providers::Snapshot>) {
    let Some(kimi) = all.iter().find(|s| s.id == "kimi" && s.status == "ok") else {
        return;
    };
    // Don't throw away a freshly fetched wallet just because the plan
    // card loaded. Fold only when Kimi already carries those rows, or
    // when Moonshot has nothing to show (plan-only / no_credentials).
    let kimi_has_wallet = kimi.metrics.iter().any(|m| is_kimi_wallet_label(&m.label));
    let moonshot_has_rows = all
        .iter()
        .any(|s| s.id == "moonshot" && !s.metrics.is_empty());
    if kimi_has_wallet || !moonshot_has_rows {
        all.retain(|s| s.id != "moonshot");
    }
}

pub(crate) fn is_kimi_wallet_label(label: &str) -> bool {
    matches!(
        label,
        "API" | "Credits used" | "Balance" | "Vouchers" | "Cash"
    )
}

pub(crate) fn restore_kimi_wallet_rows(
    current: &mut providers::Snapshot,
    previous: &providers::Snapshot,
) {
    if current.metrics.iter().any(|m| m.label == "API") {
        return;
    }
    for m in &previous.metrics {
        if is_kimi_wallet_label(&m.label) && !current.metrics.iter().any(|x| x.label == m.label) {
            current.metrics.push(m.clone());
        }
    }
}

pub(crate) fn restore_last_success_after_error(
    current: &mut providers::Snapshot,
    previous: &providers::Snapshot,
    age_ms: i64,
    consecutive_failures: u32,
) -> bool {
    if current.status != "error" || age_ms > SNAPSHOT_CACHE_MS {
        return false;
    }
    // A rejected credential invalidates the cached numbers: repainting the
    // last good plan would claim a subscription the vendor already refused.
    if credential_rejected_snapshot(current) {
        return false;
    }
    let warning = current.error.clone();
    // Prefer the current account title over a stale one. Generic errors from
    // the refresh gate only know the family name, so keep the cached identity.
    let current_name = login_snapshot_provider_name(&current.id)
        .filter(|provider| !current.name.trim().is_empty() && current.name.trim() != *provider)
        .map(|_| current.name.clone());
    *current = previous.clone();
    normalize_cached_login_name(current);
    if let Some(name) = current_name {
        if current.id.starts_with("zed@") && current.plan.as_deref() == Some(current.name.as_str()) {
            current.plan = Some(name.clone());
        }
        current.name = name;
    }
    if providers::should_mark_stale(age_ms > STALE_GRACE_MS, consecutive_failures) {
        current.stale = true;
        current.warning = warning;
    }
    true
}

pub(crate) fn identity_changed(stored: &Value, current: &Value, family: &str) -> bool {
    matches!(
        (stored.get(family).and_then(Value::as_str), current.get(family).and_then(Value::as_str)),
        (Some(old), Some(new)) if old != new
    )
}

/// Save the pruned cache before advancing its identity stamp. A failed cache
/// write leaves the old stamp intact so the next launch rechecks the swap.
pub(crate) fn reconcile_identities(
    cache: &mut HashMap<String, CachedSnap>,
    stored: &Value,
    current: &Value,
    persist_cache: impl FnOnce(&HashMap<String, CachedSnap>) -> Result<(), String>,
    persist_stamp: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<(), String> {
    let mut stamp = serde_json::Map::new();
    let mut swapped = false;
    for family in ["claude", "codex"] {
        if identity_changed(stored, current, family) {
            cache.remove(family);
            swapped = true;
        }
        let old = stored.get(family).cloned().unwrap_or(Value::Null);
        let new = current.get(family).cloned().unwrap_or(Value::Null);
        stamp.insert(family.to_string(), if new.is_null() { old } else { new });
    }
    if swapped {
        persist_cache(cache)?;
    }
    let stamp = Value::Object(stamp);
    if &stamp != stored {
        persist_stamp(&stamp)?;
    }
    Ok(())
}

/// Pick the one progress bar that best represents a card's quota when no
/// absolute counter exists: the longest declared window (monthly > weekly >
/// 5-hour session), preferring a bar with a known reset time when windows
/// tie, else the first headline bar. The value becomes today's high-water
/// sample under a `percent` meter; older samples in the same day are maxed by
/// usage_history, not overwritten.
fn quota_percent_days(metrics: &[providers::Metric], today: &str) -> Option<crate::usage_units::UsageDays> {
    let mut chosen: Option<(&str, f64, i64, bool)> = None;
    for metric in metrics {
        if metric.kind != "progress" {
            continue;
        }
        let Some(percent) = metric.used_percent.filter(|value| value.is_finite()) else {
            continue;
        };
        let period = metric.period_ms.unwrap_or(0);
        let has_reset = metric.resets_at.is_some();
        let replace = match chosen {
            None => true,
            Some((_, _, best_period, best_reset)) => (period, has_reset) > (best_period, best_reset),
        };
        if replace {
            chosen = Some((&metric.label, percent.clamp(0.0, 100.0), period, has_reset));
        }
    }
    let (label, percent, period, _) = chosen?;
    // A window length is a stable identity across copy changes; bar labels
    // are not (a renamed row would restart a 30-day trend). Bars without a
    // declared window keep their label.
    let scope = if period > 0 {
        format!("period:{period}")
    } else {
        label.to_string()
    };
    Some(crate::usage_units::UsageDays {
        unit: crate::usage_units::UsageUnit::Percent,
        scope,
        days: std::collections::BTreeMap::from([(today.to_string(), percent)]),
    })
}

#[cfg(test)]
mod quota_trend_tests {
    use super::*;
    use crate::providers::Metric;
    use crate::usage_units::UsageUnit;

    #[test]
    fn percent_fallback_tracks_the_longest_window_not_the_session_bar() {
        let metrics = vec![
            Metric::progress("Session", 66.0, None).with_reset(None, Some(18_000_000)),
            Metric::progress("Weekly", 12.5, None).with_reset(None, Some(604_800_000)),
            Metric::text("Weekly", "Unlimited".into()),
        ];
        let sample = quota_percent_days(&metrics, "2026-10-24").expect("percent sample");
        assert_eq!(sample.unit, UsageUnit::Percent);
        assert_eq!(sample.scope, "period:604800000", "the window is the stable series identity");
        assert_eq!(sample.days["2026-10-24"], 12.5);

        let windowless = vec![Metric::progress("Firecrawl", 0.0, None)];
        assert_eq!(
            quota_percent_days(&windowless, "2026-10-24").unwrap().scope,
            "Firecrawl",
            "a bar with no declared window keeps its label"
        );
    }

    #[test]
    fn percent_fallback_needs_a_real_progress_bar() {
        let text_only = vec![Metric::text("Balance", "¥0.00".into())];
        assert!(quota_percent_days(&text_only, "2026-10-24").is_none());
        let invalid = vec![Metric::progress("Session", f64::NAN, None)];
        assert!(quota_percent_days(&invalid, "2026-10-24").is_none());
    }

    #[test]
    fn a_quantity_meter_suppresses_the_percent_fallback_in_the_merge() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let mut percent_only = Snapshot::ok(
            "minimax",
            "MiniMax",
            None,
            vec![Metric::progress("Session", 66.0, None).with_reset(None, Some(18_000_000))],
        );
        let (_, readings, daily) = merge_snapshot(&mut percent_only, &mut cache, &mut failures, 1_000);
        assert!(readings.is_empty());
        assert!(daily.iter().any(|sample| sample.unit == UsageUnit::Percent));

        let mut quantity = Snapshot::ok(
            "tavily",
            "Tavily",
            None,
            vec![
                Metric::progress("Key 1", 45.5, None)
                    .with_reset(None, None)
                    .with_usage(UsageUnit::Credits, 455.0, Some(1000.0)),
                Metric::progress("Session", 40.0, None),
            ],
        );
        let (_, readings, daily) = merge_snapshot(&mut quantity, &mut cache, &mut failures, 1_001);
        assert_eq!(readings.len(), 1);
        assert!(daily.iter().all(|sample| sample.unit != UsageUnit::Percent));
    }
}

/// Returns whether the cache changed and valid observed meter readings.
/// A restored wallet never refreshes its original timestamp.
pub(crate) fn merge_snapshot(
    snapshot: &mut Snapshot,
    cache: &mut HashMap<String, CachedSnap>,
    failures: &mut HashMap<String, u32>,
    now_ms: i64,
) -> (
    bool,
    Vec<crate::usage_units::UsageReading>,
    Vec<crate::usage_units::UsageDays>,
) {
    let mut restored_wallet = false;
    if snapshot.id == "kimi" && snapshot.status == "ok" && snapshot.warning.is_some() {
        if let Some(previous) = cache.get("kimi") {
            let age = now_ms.saturating_sub(previous.at);
            if age <= SNAPSHOT_CACHE_MS {
                let rows = snapshot.metrics.len();
                restore_kimi_wallet_rows(snapshot, &previous.snap);
                restored_wallet = snapshot.metrics.len() > rows;
                if restored_wallet && age > STALE_GRACE_MS {
                    snapshot.stale = true;
                }
            }
        }
    }
    if snapshot.status == "ok" && !restored_wallet {
        failures.remove(&snapshot.id);
        let observed_at = snapshot
            .observed_at
            .filter(|value| *value > 0)
            .unwrap_or(now_ms);
        snapshot.observed_at = Some(observed_at);
        cache.insert(
            snapshot.id.clone(),
            CachedSnap {
                at: observed_at,
                snap: snapshot.clone(),
            },
        );
        let readings = crate::usage_history::readings_from_metrics(&snapshot.metrics);
        let mut daily: Vec<crate::usage_units::UsageDays> = snapshot
            .metrics
            .iter()
            .filter_map(|metric| metric.daily_usage.clone())
            .collect();
        // Percentage-only quotas (MiniMax, Brave, Firecrawl, …) have no
        // absolute counter to difference; record today's strongest bar as a
        // daily sample so the card still gets a trend. A real quantity
        // series always wins — one judgment, one sample per card.
        if readings.is_empty() {
            let today = chrono::Local::now().format("%Y-%m-%d").to_string();
            if let Some(sample) = quota_percent_days(&snapshot.metrics, &today) {
                daily.push(sample);
            }
        }
        return (true, readings, daily);
    }
    if snapshot.status == "ok" && restored_wallet {
        snapshot.observed_at = None;
    }
    if snapshot.status == "error" {
        let streak = failures.entry(snapshot.id.clone()).or_default();
        *streak = streak.saturating_add(1);
        if credential_rejected_snapshot(snapshot) {
            // Evict instead of restoring: the card must show the rejection,
            // and the persisted cache must not resurrect the old plan.
            let evicted = cache.remove(&snapshot.id).is_some();
            return (evicted, Vec::new(), Vec::new());
        }
        let cached_age = cache
            .get(&snapshot.id)
            .map(|previous| now_ms.saturating_sub(previous.at));
        if let Some(age) = cached_age {
            if age > SNAPSHOT_CACHE_MS {
                let evicted = cache.remove(&snapshot.id).is_some();
                return (evicted, Vec::new(), Vec::new());
            }
            if let Some(previous) = cache.get(&snapshot.id) {
                restore_last_success_after_error(snapshot, &previous.snap, age, *streak);
            }
        }
    }
    (false, Vec::new(), Vec::new())
}

/// Structured kind first (new snapshots); the legacy string scan stays for
/// old cached snapshots and hand-built test fixtures.
pub(crate) fn credential_rejected_snapshot(snapshot: &providers::Snapshot) -> bool {
    if let Some(info) = &snapshot.error_info {
        return matches!(
            info.kind,
            providers::ErrorKind::AuthRejected
                | providers::ErrorKind::AuthExpired
                | providers::ErrorKind::PermissionDenied
                | providers::ErrorKind::SubscriptionExpired
        );
    }
    providers::credential_rejected(snapshot.error.as_deref().unwrap_or_default())
}

pub(crate) fn bench_after_error(error: &str, now_ms: i64, interval_ms: i64) -> FailState {
    bench_after_failure(error, None, now_ms, interval_ms)
}

/// Structured fields win when present; string sniffing remains the fallback
/// for old cached snapshots.
pub(crate) fn bench_after_failure(
    error: &str,
    info: Option<&providers::ErrorInfo>,
    now_ms: i64,
    interval_ms: i64,
) -> FailState {
    let rate_limited = match info.map(|info| info.kind) {
        Some(providers::ErrorKind::RateLimited) => true,
        Some(kind) if kind != providers::ErrorKind::Unknown => false,
        _ => error.contains("429"),
    };
    let retry_after_ms: Option<i64> = info
        .and_then(|info| info.retry_after_secs)
        .map(|seconds| (seconds.min(3600) as i64) * 1000)
        .or_else(|| {
            error
                .split("retry_after_s=")
                .nth(1)
                .and_then(|rest| {
                    rest.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>()
                        .parse::<i64>()
                        .ok()
                })
                .map(|seconds| seconds.saturating_mul(1000).min(3_600_000))
        });
    // Vendor hint and the local floor both apply: a 30s hint must not cut a
    // 429 cooldown below the 5-minute floor, and a long hint wins over it.
    let floor_ms = if rate_limited { 300_000 } else { 60_000 };
    let base_ms = interval_ms.max(floor_ms);
    let bench_ms = retry_after_ms
        .unwrap_or(base_ms)
        .max(base_ms)
        .min(3_600_000);
    FailState {
        until_ms: now_ms.saturating_add(bench_ms),
        rate_limited,
        note: match retry_after_ms {
            Some(ms) => format!(
                "rate limited — the vendor asked to wait ~{}m",
                (ms / 60_000).max(1)
            ),
            None if rate_limited => {
                format!("rate limited — cooling down for a few minutes ({error})")
            }
            None => error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{ErrorInfo, ErrorKind, Metric};
    use serde_json::json;

    #[test]
    fn structured_kind_takes_priority_over_legacy_text_sniffing() {
        let previous = Snapshot::ok(
            "opencode",
            "OpenCode",
            Some("Go".into()),
            vec![Metric::progress("Session", 0.0, None)],
        );
        // The text looks transient ("please retry"), but the structured kind
        // proves the credential was rejected: never restore the old plan.
        let mut current = Snapshot::error_with(
            "opencode",
            "OpenCode",
            "please retry later",
            ErrorInfo::new(ErrorKind::AuthRejected),
        );
        assert!(!restore_last_success_after_error(&mut current, &previous, 1_000, 1));

        // Conversely, a transient structured kind wins over an HTTP-looking
        // message that the old string scan would have evicted.
        let mut transient = Snapshot::error_with(
            "opencode",
            "OpenCode",
            "gateway said HTTP 401 while warming up",
            ErrorInfo::new(ErrorKind::Network),
        );
        assert!(restore_last_success_after_error(&mut transient, &previous, 1_000, 1));
        assert_eq!(transient.status, "ok");
    }

    #[test]
    fn structured_retry_after_drives_the_rate_limit_bench() {
        let info = ErrorInfo::new(ErrorKind::RateLimited).with_retry_after_secs(Some(600));
        let state = bench_after_failure("vendor said slow down", Some(&info), 10_000, 60_000);
        assert!(state.rate_limited);
        assert_eq!(state.until_ms, 610_000);

        // Legacy string fallback still works for old cached snapshots.
        let legacy = bench_after_error("HTTP 429 retry_after_s=7200", 10_000, 60_000);
        assert!(legacy.rate_limited);
        assert_eq!(legacy.until_ms, 3_610_000);

        let transient = ErrorInfo::new(ErrorKind::Network);
        let state = bench_after_failure("HTTP 429 in old text", Some(&transient), 10_000, 60_000);
        assert!(!state.rate_limited, "structured non-rate-limit kind wins");
    }

    #[test]
    fn legacy_cached_snapshot_without_error_info_still_deserializes() {
        let snapshot: Snapshot = serde_json::from_value(json!({
            "id": "x",
            "name": "X",
            "plan": null,
            "status": "error",
            "error": "usage endpoint: HTTP 401 Unauthorized",
            "metrics": [],
            "stale": false,
            "warning": null
        }))
        .unwrap();
        assert!(snapshot.error_info.is_none());
        let info = snapshot.effective_error_info().unwrap();
        assert_eq!(info.kind, ErrorKind::AuthRejected);
        assert_eq!(info.http_status, Some(401));
    }

    #[test]
    fn live_merge_keeps_last_success_through_failure_then_replaces_it_on_recovery() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let mut success = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 25.0, None)],
        );
        assert!(merge_snapshot(&mut success, &mut cache, &mut failures, 1_000).0);
        for (attempt, warned) in [(1, false), (2, true)] {
            let mut error = Snapshot::error("codex", "Codex", "timeout".into());
            assert!(
                !merge_snapshot(
                    &mut error,
                    &mut cache,
                    &mut failures,
                    STALE_GRACE_MS + 2_000
                )
                .0
            );
            assert_eq!(error.status, "ok");
            assert_eq!(error.stale, warned, "failure {attempt}");
            assert_eq!(
                cache["codex"].at, 1_000,
                "fallback must not refresh the timestamp"
            );
        }
        let mut recovered = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 40.0, None)],
        );
        merge_snapshot(&mut recovered, &mut cache, &mut failures, 500_000);
        assert!(failures.is_empty());
        assert_eq!(cache["codex"].snap.metrics[0].used_percent, Some(40.0));
    }

    #[test]
    fn a_cache_hit_keeps_the_original_observation_time() {
        let mut fresh = Snapshot::ok(
            "searchquota",
            "Search",
            None,
            vec![Metric::progress("Monthly", 10.0, None)],
        );
        crate::providers::stamp_observations(std::slice::from_mut(&mut fresh), 12 * 3_600_000);
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        merge_snapshot(&mut fresh, &mut cache, &mut failures, 12 * 3_600_000);
        assert_eq!(cache["searchquota"].at, 12 * 3_600_000);

        let cached_hit = fresh.clone();
        assert_eq!(cached_hit.observed_at, Some(12 * 3_600_000));
        merge_snapshot(&mut fresh, &mut cache, &mut failures, 13 * 3_600_000);
        let mut cached_hit = cached_hit;
        merge_snapshot(&mut cached_hit, &mut cache, &mut failures, 13 * 3_600_000);
        assert_eq!(
            cache["searchquota"].at,
            12 * 3_600_000,
            "a cached read must not be restamped"
        );
        assert_eq!(cached_hit.observed_at, Some(12 * 3_600_000));
    }

    #[test]
    fn wallet_fallback_does_not_extend_the_old_balance_lifetime() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let mut wallet = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![Metric::text("Balance", "$10".into())],
        );
        merge_snapshot(&mut wallet, &mut cache, &mut failures, 1_000);
        let mut plan = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![Metric::progress("Session", 20.0, None)],
        );
        plan.observed_at = Some(STALE_GRACE_MS + 2_000);
        plan.warning = Some("wallet timeout".into());
        assert!(!merge_snapshot(&mut plan, &mut cache, &mut failures, STALE_GRACE_MS + 2_000).0);
        assert_eq!(plan.metrics.len(), 2);
        assert!(plan.stale);
        assert!(plan.observed_at.is_none(), "mixed fresh and restored rows are unknown");
        assert_eq!(cache["kimi"].at, 1_000);
    }

    #[test]
    fn daily_flow_survives_the_snapshot_policy_without_becoming_a_cumulative_meter() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let metric =
            Metric::text("app", "3 calls".into()).with_daily_usage(crate::usage_units::UsageDays {
                unit: crate::usage_units::UsageUnit::Requests,
                scope: "app:7".into(),
                days: std::collections::BTreeMap::from([("2026-10-16".into(), 3.0)]),
            });
        let mut snapshot = Snapshot::ok("giphy", "GIPHY", None, vec![metric]);
        let (changed, readings, daily) =
            merge_snapshot(&mut snapshot, &mut cache, &mut failures, 1_000);
        assert!(changed);
        assert!(
            readings.is_empty(),
            "daily flow is not a cumulative reading"
        );
        assert_eq!(daily[0].days["2026-10-16"], 3.0);
    }

    #[test]
    fn identity_swaps_do_not_invalidate_unknown_or_unrelated_accounts() {
        let stored = json!({"claude": "old", "codex": "same"});
        let current = json!({"claude": "new", "codex": "same"});
        assert!(identity_changed(&stored, &current, "claude"));
        assert!(!identity_changed(&stored, &current, "codex"));
        assert!(!identity_changed(
            &stored,
            &json!({"claude": null}),
            "claude"
        ));
        assert!(!identity_changed(&json!({}), &current, "claude"));
        assert!(!identity_changed(&stored, &current, "claude@extra"));
    }

    #[test]
    fn failed_cache_prune_never_advances_the_identity_stamp_even_on_retry() {
        use std::cell::Cell;
        let mut cache = HashMap::from([(
            "claude".into(),
            CachedSnap {
                at: 1,
                snap: Snapshot::ok("claude", "Claude", None, vec![]),
            },
        )]);
        let stored = json!({"claude": "old", "codex": null});
        let current = json!({"claude": "new", "codex": null});
        let stamp_writes = Cell::new(0);
        for _ in 0..2 {
            assert!(reconcile_identities(
                &mut cache,
                &stored,
                &current,
                |_| Err("disk full".into()),
                |_| {
                    stamp_writes.set(stamp_writes.get() + 1);
                    Ok(())
                },
            )
            .is_err());
        }
        assert_eq!(stamp_writes.get(), 0);
        assert!(!cache.contains_key("claude"));
    }

    #[test]
    fn identity_reconciliation_preserves_known_stamps_and_orders_effects() {
        use std::cell::RefCell;
        let mut cache = HashMap::from([(
            "claude".into(),
            CachedSnap {
                at: 1,
                snap: Snapshot::ok("claude", "Claude", None, vec![]),
            },
        )]);
        let effects = RefCell::new(vec![]);
        reconcile_identities(
            &mut cache,
            &json!({"claude": "old", "codex": "keep"}),
            &json!({"claude": "new", "codex": null}),
            |pruned| {
                assert!(!pruned.contains_key("claude"));
                effects.borrow_mut().push("cache");
                Ok(())
            },
            |stamp| {
                assert_eq!(stamp["codex"], "keep");
                effects.borrow_mut().push("stamp");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(*effects.borrow(), ["cache", "stamp"]);
    }

    #[test]
    fn cooldown_obeys_retry_after_and_manual_refresh_keeps_vendor_rate_limits() {
        let mut benches = HashMap::from([
            (
                "rate".into(),
                bench_after_error("HTTP 429 retry_after_s=7200", 10_000, 60_000),
            ),
            (
                "network".into(),
                bench_after_error("timeout", 10_000, 300_000),
            ),
        ]);
        assert_eq!(benches["rate"].until_ms, 3_610_000);
        assert_eq!(benches["network"].until_ms, 310_000);
        retain_rate_limited_benches(&mut benches);
        assert!(benches.contains_key("rate"));
        assert!(!benches.contains_key("network"));
    }
    #[test]
    fn kimi_wallet_labels() {
        assert!(is_kimi_wallet_label("API"));
        assert!(is_kimi_wallet_label("Balance"));
        assert!(!is_kimi_wallet_label("Session"));
        assert!(!is_kimi_wallet_label("Weekly"));
    }
    #[test]
    fn restore_wallet_rows_when_api_missing() {
        let mut current = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![Metric::progress("Session", 0.0, None)],
        );
        current.warning = Some("Moonshot API wallet couldn't refresh".into());
        let previous = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![
                Metric::progress("Session", 10.0, None),
                Metric::progress("API", 24.0, None),
                Metric::text("Balance", "$152.00".into()),
            ],
        );
        restore_kimi_wallet_rows(&mut current, &previous);
        let labels: Vec<_> = current.metrics.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, ["Session", "API", "Balance"]);
    }
    #[test]
    fn restore_wallet_rows_skips_when_api_present() {
        let mut current = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![
                Metric::progress("Session", 0.0, None),
                Metric::progress("API", 1.0, None),
            ],
        );
        let previous = Snapshot::ok(
            "kimi",
            "Kimi Code",
            None,
            vec![Metric::progress("API", 99.0, None)],
        );
        restore_kimi_wallet_rows(&mut current, &previous);
        let api = current.metrics.iter().find(|m| m.label == "API").unwrap();
        assert!((api.used_percent.unwrap() - 1.0).abs() < 0.01);
    }
    #[test]
    fn cached_kimi_ok_ignores_stale_or_missing_entries() {
        let now = 1_800_000_000_000i64;
        let fresh = json!({"kimi": {"at": now - 60_000, "snap": {"status": "ok"}}});
        assert!(cached_kimi_ok_from(&fresh, now));
        let old = json!({"kimi": {"at": now - SNAPSHOT_CACHE_MS - 1, "snap": {"status": "ok"}}});
        assert!(!cached_kimi_ok_from(&old, now));
        let err = json!({"kimi": {"at": now, "snap": {"status": "error"}}});
        assert!(!cached_kimi_ok_from(&err, now));
        assert!(!cached_kimi_ok_from(&json!({}), now));
    }
    #[test]
    fn boot_cache_normalizes_legacy_login_names_but_keeps_relay_names() {
        let rows = [
            ("codex", "Codex", "Codex"),
            ("codex@a", " user@example.test ", "Codex — user@example.test"),
            ("qoder@b", " Qoder — 团队 ", "Qoder — 团队"),
            ("copilot@c", "Copilot @legacy", "Copilot @legacy"),
            ("zed@d", "Zed — Zed — 12", "Zed — 12"),
            ("workbuddy@e", "WorkBuddy — WorkBuddy — desktop app", "WorkBuddy — desktop app"),
            ("workbuddyai@f", "WorkBuddy AI — desktop app", "WorkBuddy AI — desktop app"),
            ("onenewapi@site", "My relay · Production", "My relay · Production"),
        ];
        let old: HashMap<_, _> = rows.iter().map(|&(id, name, _)| {
            (id, CachedSnap { at: 42, snap: Snapshot::ok(id, name,
                id.starts_with("zed@").then(|| name.to_string()), vec![]) })
        }).collect();
        let loaded = decode_cached_snapshots(&serde_json::to_string(&old).unwrap()).unwrap();
        for (id, _, name) in rows {
            assert_eq!(loaded[id].at, 42);
            assert_eq!(loaded[id].snap.name, name);
        }
        assert_eq!(loaded["zed@d"].snap.plan.as_deref(), Some("Zed — 12"));
        let loaded_again = decode_cached_snapshots(&serde_json::to_string(&loaded).unwrap()).unwrap();
        assert_eq!(loaded_again["codex@a"].snap.name, "Codex — user@example.test");
    }

    #[test]
    fn transient_login_error_restores_quota_with_the_current_account_name() {
        let id = "codex@a";
        let old = Snapshot::ok(id, "old@example.test", Some("Plus".into()), vec![Metric::progress("Weekly", 25.0, None)]);
        let cache_entry = CachedSnap { at: 1_000, snap: old };
        let mut cache = HashMap::from([(id.into(), cache_entry)]);
        let mut failures = HashMap::new();
        for (fresh, expected) in [("Codex — 现用账号", "Codex — 现用账号"), ("Codex", "Codex — old@example.test")] {
            let mut current = Snapshot::error(id, fresh, "timeout".into());
            assert!(!merge_snapshot(&mut current, &mut cache, &mut failures, STALE_GRACE_MS + 2_000).0);
            assert_eq!(current.name, expected);
            assert_eq!(current.plan.as_deref(), Some("Plus"));
            assert_eq!(current.metrics[0].used_percent, Some(25.0));
            assert_eq!(cache[id].at, 1_000);
        }
    }

    #[test]
    fn recent_error_fallback_within_grace_is_not_marked_stale() {
        let previous = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 25.0, None)],
        );
        let mut current = Snapshot::error("codex", "Codex", "timeout".into());

        assert!(restore_last_success_after_error(
            &mut current,
            &previous,
            1_000,
            1,
        ));
        assert_eq!(current.status, "ok");
        assert!(!current.stale);
        assert_eq!(current.warning, None);
        assert_eq!(current.metrics[0].used_percent, Some(25.0));
    }
    #[test]
    fn recent_error_fallback_after_grace_is_marked_stale() {
        let previous = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 25.0, None)],
        );
        let mut current = Snapshot::error("codex", "Codex", "timeout".into());

        assert!(restore_last_success_after_error(
            &mut current,
            &previous,
            STALE_GRACE_MS + 1,
            2,
        ));
        assert_eq!(current.status, "ok");
        assert!(current.stale);
        assert_eq!(current.warning.as_deref(), Some("timeout"));
        assert_eq!(current.metrics[0].used_percent, Some(25.0));
    }
    #[test]
    fn one_consecutive_failure_past_the_grace_stays_silent() {
        let previous = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 25.0, None)],
        );
        let mut current = Snapshot::error("codex", "Codex", "timeout".into());

        assert!(restore_last_success_after_error(
            &mut current,
            &previous,
            STALE_GRACE_MS + 1,
            1,
        ));
        assert_eq!(current.status, "ok");
        assert!(!current.stale, "the first failure never warns");
        assert_eq!(current.warning, None);
    }
    #[test]
    fn expired_error_fallback_is_not_restored() {
        let previous = Snapshot::ok(
            "codex",
            "Codex",
            None,
            vec![Metric::progress("Weekly", 25.0, None)],
        );
        let mut current = Snapshot::error("codex", "Codex", "timeout".into());

        assert!(!restore_last_success_after_error(
            &mut current,
            &previous,
            SNAPSHOT_CACHE_MS + 1,
            5,
        ));
        assert_eq!(current.status, "error");
        assert!(!current.stale);
    }
    #[test]
    fn rejected_credential_is_never_restored_from_cache() {
        let previous = Snapshot::ok(
            "opencode",
            "OpenCode",
            Some("Go".into()),
            vec![Metric::progress("Session", 0.0, None)],
        );
        let mut current =
            Snapshot::error("opencode", "OpenCode", "usage endpoint: HTTP 401 Unauthorized".into());
        assert!(!restore_last_success_after_error(&mut current, &previous, 1_000, 1));
        assert_eq!(current.status, "error");
        assert_eq!(current.plan, None);
    }

    #[test]
    fn rejected_credential_evicts_the_cached_plan() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let mut good = Snapshot::ok(
            "opencode",
            "OpenCode",
            Some("Go".into()),
            vec![Metric::progress("Session", 0.0, None)],
        );
        assert!(merge_snapshot(&mut good, &mut cache, &mut failures, 0).0);
        assert!(cache.contains_key("opencode"));

        let mut rejected =
            Snapshot::error("opencode", "OpenCode", "usage endpoint: HTTP 401 Unauthorized".into());
        let (changed, _, _) = merge_snapshot(&mut rejected, &mut cache, &mut failures, 1_000);
        assert!(changed, "eviction must be persisted");
        assert_eq!(rejected.status, "error");
        assert!(!cache.contains_key("opencode"));
    }

    #[test]
    fn firecrawl_failure_restores_last_success_as_stale_without_advancing_capture_time() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let captured_at = 1_000_000;
        let reset_at = 1_796_000_000_000;
        let mut good = Snapshot::ok(
            "firecrawl",
            "Firecrawl",
            None,
            vec![
                Metric::text("Credits", "4/4 keys · 每 Key 独立进度（团队余额可能共享）".into()),
                Metric::progress("Firecrawl", 0.0, Some("剩余 10935 credits（套餐 1000；含额外额度）".into()))
                    .with_reset(Some(reset_at), Some(30 * 86_400_000))
                    .with_available(true),
            ],
        );
        assert!(merge_snapshot(&mut good, &mut cache, &mut failures, captured_at).0);

        for (attempt, warned) in [(1, false), (2, true)] {
            let mut error = Snapshot::error(
                "firecrawl",
                "Firecrawl",
                "Firecrawl 查询失败: 接口失效（HTTP 410 Gone）".into(),
            );
            let (changed, _, _) = merge_snapshot(
                &mut error,
                &mut cache,
                &mut failures,
                captured_at + STALE_GRACE_MS + 1,
            );
            assert!(!changed, "fallback must not rewrite the cached capture time");
            assert_eq!(error.status, "ok");
            assert_eq!(error.stale, warned, "failure {attempt}");
            assert_eq!(error.metrics[1].resets_at, Some(reset_at));
            assert!(error.metrics[1]
                .detail
                .as_deref()
                .unwrap()
                .contains("10935 credits"));
            assert_eq!(cache["firecrawl"].at, captured_at);
            if warned {
                assert!(error
                    .warning
                    .as_deref()
                    .is_some_and(|warning| warning.contains("410")));
            } else {
                assert_eq!(error.warning, None);
            }
        }

        let recovered_at = captured_at + STALE_GRACE_MS + 2;
        let mut recovered = Snapshot::ok(
            "firecrawl",
            "Firecrawl",
            None,
            vec![Metric::progress(
                "Firecrawl",
                0.0,
                Some("剩余 10930 credits（套餐 1000；含额外额度）".into()),
            )
            .with_reset(Some(reset_at), Some(30 * 86_400_000))
            .with_available(true)],
        );
        let (changed, _, _) =
            merge_snapshot(&mut recovered, &mut cache, &mut failures, recovered_at);
        assert!(changed);
        assert_eq!(recovered.status, "ok");
        assert!(!recovered.stale);
        assert_eq!(recovered.warning, None);
        assert!(failures.is_empty());
        assert_eq!(cache["firecrawl"].at, recovered_at);
        assert!(recovered.metrics[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("10930 credits"));
    }

    #[test]
    fn firecrawl_rejected_key_evicts_last_good_balance() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let mut good = Snapshot::ok(
            "firecrawl",
            "Firecrawl",
            None,
            vec![Metric::progress(
                "Firecrawl",
                0.0,
                Some("剩余 10935 credits（套餐 1000；含额外额度）".into()),
            )],
        );
        assert!(merge_snapshot(&mut good, &mut cache, &mut failures, 1_000).0);

        let mut rejected = Snapshot::error(
            "firecrawl",
            "Firecrawl",
            "Firecrawl 查询失败: 凭据异常（HTTP 401 Unauthorized），key 无效".into(),
        );
        let (changed, _, _) = merge_snapshot(&mut rejected, &mut cache, &mut failures, 2_000);
        assert!(changed);
        assert_eq!(rejected.status, "error");
        assert!(!cache.contains_key("firecrawl"));
    }

    #[test]
    fn expired_last_good_snapshot_is_evicted_instead_of_lingering_in_cache() {
        let mut cache = HashMap::new();
        let mut failures = HashMap::new();
        let captured_at = 1_000;
        let mut good = Snapshot::ok(
            "firecrawl",
            "Firecrawl",
            None,
            vec![Metric::progress(
                "Firecrawl",
                0.0,
                Some("剩余 10935 credits（套餐 1000；含额外额度）".into()),
            )],
        );
        assert!(merge_snapshot(&mut good, &mut cache, &mut failures, captured_at).0);

        let mut expired = Snapshot::error(
            "firecrawl",
            "Firecrawl",
            "Firecrawl 查询失败: 接口失效（HTTP 410 Gone）".into(),
        );
        let (changed, _, _) = merge_snapshot(
            &mut expired,
            &mut cache,
            &mut failures,
            captured_at + SNAPSHOT_CACHE_MS + 1,
        );
        assert!(changed, "expired cache eviction must be persisted");
        assert_eq!(expired.status, "error");
        assert!(!cache.contains_key("firecrawl"));
    }
    #[test]
    fn fold_keeps_moonshot_when_kimi_has_no_wallet() {
        let mut all = vec![
            Snapshot::ok(
                "kimi",
                "Kimi Code",
                None,
                vec![Metric::progress("Session", 0.0, None)],
            ),
            Snapshot::ok(
                "moonshot",
                "Kimi API",
                None,
                vec![Metric::progress("Credits used", 24.0, None)],
            ),
        ];
        fold_moonshot_into_kimi(&mut all);
        assert!(all.iter().any(|s| s.id == "moonshot"));
    }
    #[test]
    fn fold_hides_moonshot_when_kimi_has_wallet_or_moonshot_is_empty() {
        let mut with_api = vec![
            Snapshot::ok(
                "kimi",
                "Kimi Code",
                None,
                vec![
                    Metric::progress("Session", 0.0, None),
                    Metric::progress("API", 24.0, None),
                ],
            ),
            Snapshot::ok(
                "moonshot",
                "Kimi API",
                None,
                vec![Metric::progress("Credits used", 24.0, None)],
            ),
        ];
        fold_moonshot_into_kimi(&mut with_api);
        assert!(!with_api.iter().any(|s| s.id == "moonshot"));

        let mut empty_moon = vec![
            Snapshot::ok(
                "kimi",
                "Kimi Code",
                None,
                vec![Metric::progress("Session", 0.0, None)],
            ),
            Snapshot::no_credentials("moonshot", "Kimi API", "paste a key"),
        ];
        fold_moonshot_into_kimi(&mut empty_moon);
        assert!(!empty_moon.iter().any(|s| s.id == "moonshot"));
    }
    #[test]
    fn clear_soft_benches_keeps_only_rate_limits() {
        let mut map = HashMap::new();
        map.insert(
            "claude@bench-soft".to_string(),
            FailState {
                until_ms: i64::MAX,
                note: "connection refused".into(),
                rate_limited: false,
            },
        );
        map.insert(
            "codex@bench-hard".to_string(),
            FailState {
                until_ms: i64::MAX,
                note: "rate limited — cooling down".into(),
                rate_limited: true,
            },
        );
        retain_rate_limited_benches(&mut map);
        assert!(
            !map.contains_key("claude@bench-soft"),
            "ordinary bench must drop"
        );
        assert!(
            map.contains_key("codex@bench-hard"),
            "429 bench must survive"
        );
    }
}
