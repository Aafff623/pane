//! `/v1/limits` — a stable, machine-readable limits envelope
//! (`openusage.limits.v1`) kept separate from the UI-shaped `/v1/usage` rows.
//! Only structured values enter; free-text detail is never parsed, and a
//! metric without a known structured reading is omitted rather than zeroed.

use crate::providers::Snapshot;
use serde_json::{json, Map, Value};

pub const SCHEMA: &str = "openusage.limits.v1";
pub const SCHEMA_V2: &str = "openusage.limits.v2";

/// Exact card id first, otherwise every card in the same provider family.
/// `/v1/usage/:id` keeps its exact-only behavior for macOS parity.
pub fn select_snapshots(snapshots: &[Snapshot], id: &str) -> Vec<Snapshot> {
    let exact = snapshots.iter().any(|snapshot| snapshot.id == id);
    if exact {
        return snapshots
            .iter()
            .filter(|snapshot| snapshot.id == id)
            .cloned()
            .collect();
    }
    let family = crate::provider_catalog::family_of(id);
    snapshots
        .iter()
        .filter(|snapshot| crate::provider_catalog::family_of(&snapshot.id) == family)
        .cloned()
        .collect()
}

fn effective_resets_at(metric: &crate::providers::Metric) -> Option<i64> {
    if metric.pace.as_ref().is_some_and(|pace| pace.not_started) {
        return None;
    }
    metric.resets_at
}

fn iso(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

pub fn limits_payload(snapshots: &[Snapshot], generated_at: &str) -> Value {
    let mut providers = Map::new();
    let mut errors = Vec::new();
    for snapshot in snapshots {
        if snapshot.status != "ok" {
            let mut error = Map::new();
            error.insert("providerId".into(), json!(snapshot.id));
            error.insert("code".into(), json!(snapshot.status));
            error.insert(
                "message".into(),
                json!(snapshot.error.as_deref().map(crate::text_scrub::sanitize_text)),
            );
            if let Some(info) = snapshot.effective_error_info() {
                error.insert("kind".into(), json!(info.kind));
                if let Some(detail) = info.detail {
                    error.insert(
                        "detail".into(),
                        json!(crate::text_scrub::sanitize_text(&detail)),
                    );
                }
            }
            errors.push(Value::Object(error));
            continue;
        }
        let mut resources = Map::new();
        for metric in &snapshot.metrics {
            if let Some(quota) = metric.quota.as_ref().filter(|quota| quota.valid()) {
                let mut row = Map::new();
                row.insert("kind".into(), json!(if quota.limit.is_some() { "consumption" } else { "balance" }));
                row.insert("unit".into(), json!(quota.unit));
                if quota.limit.is_some() {
                    let limit = quota.limit.unwrap_or(0.0);
                    let remaining = (limit - quota.used).max(0.0);
                    row.insert("used".into(), json!(quota.used));
                    row.insert("limit".into(), json!(limit));
                    row.insert("remaining".into(), json!(remaining));
                    if limit > 0.0 {
                        row.insert("utilization".into(), json!((quota.used / limit).clamp(0.0, 1.0)));
                    }
                } else {
                    row.insert("remaining".into(), json!(quota.used));
                    row.insert("available".into(), json!(quota.used > 0.0));
                }
                if let Some(resets_at) = effective_resets_at(metric) {
                    row.insert("resetsAt".into(), json!(iso(resets_at)));
                }
                if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
                    row.insert("windowSeconds".into(), json!(period_ms / 1000));
                }
                resources.insert(metric.label.clone(), Value::Object(row));
                continue;
            }
            if let Some(reading) = metric.usage.as_ref().filter(|reading| reading.valid()) {
                let mut row = Map::new();
                row.insert("kind".into(), json!("consumption"));
                row.insert("unit".into(), json!(reading.unit));
                row.insert("used".into(), json!(reading.used));
                if let Some(total) = reading.total.filter(|total| *total > 0.0) {
                    row.insert("limit".into(), json!(total));
                    row.insert("remaining".into(), json!((total - reading.used).max(0.0)));
                    row.insert("utilization".into(), json!((reading.used / total).clamp(0.0, 1.0)));
                }
                if let Some(resets_at) = effective_resets_at(metric) {
                    row.insert("resetsAt".into(), json!(iso(resets_at)));
                }
                if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
                    row.insert("windowSeconds".into(), json!(period_ms / 1000));
                }
                resources.insert(metric.label.clone(), Value::Object(row));
                continue;
            }
            let Some(used) = metric.used_percent.and_then(finite) else { continue };
            let used = used.clamp(0.0, 100.0);
            let mut row = Map::new();
            row.insert("kind".into(), json!("consumption"));
            row.insert("unit".into(), json!("percent"));
            row.insert("used".into(), json!(used));
            row.insert("limit".into(), json!(100.0));
            row.insert("remaining".into(), json!((100.0 - used).max(0.0)));
            row.insert("utilization".into(), json!(used / 100.0));
            if let Some(resets_at) = effective_resets_at(metric) {
                row.insert("resetsAt".into(), json!(iso(resets_at)));
            }
            if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
                row.insert("windowSeconds".into(), json!(period_ms / 1000));
            }
            resources.insert(metric.label.clone(), Value::Object(row));
        }
        if resources.is_empty() {
            continue;
        }
        providers.insert(
            snapshot.id.clone(),
            json!({
                "displayName": snapshot.name,
                "plan": snapshot.plan,
                "fetchedAt": generated_at,
                "stale": snapshot.stale,
                "resources": resources,
            }),
        );
    }
    json!({
        "schema": SCHEMA,
        "generatedAt": generated_at,
        "providers": providers,
        "errors": errors,
    })
}

pub(crate) fn stable_id(prefix: &str, value: &str) -> String {
    use sha2::Digest;
    let mut digest = sha2::Sha256::new();
    digest.update(prefix.as_bytes());
    digest.update([0]);
    digest.update(value.as_bytes());
    format!("{prefix}_{:x}", digest.finalize())[..prefix.len() + 17].to_string()
}

fn resource(
    snapshot: &Snapshot,
    metric: &crate::providers::Metric,
    observed_at: Option<i64>,
) -> Option<Value> {
    let mut row = Map::new();
    row.insert("label".into(), json!(metric.label));
    if let Some(at) = observed_at {
        row.insert("observedAt".into(), json!(iso(at)));
    }
    row.insert("estimated".into(), json!(false));
    if let Some(unit) = metric.unlimited_quota_unit {
        row.insert("kind".into(), json!("consumption"));
        row.insert("unit".into(), json!(unit));
        row.insert("unlimited".into(), json!(true));
        if let Some(usage) = metric.usage.as_ref().filter(|usage| usage.valid()) {
            row.insert("used".into(), json!(usage.used));
        }
        if let Some(resets_at) = effective_resets_at(metric) {
            row.insert("resetsAt".into(), json!(iso(resets_at)));
        }
        if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
            row.insert("windowSeconds".into(), json!(period_ms / 1000));
        }
        return finish_resource(row, snapshot, metric);
    }
    if let Some(quota) = metric.quota.as_ref().filter(|quota| quota.valid()) {
        row.insert(
            "kind".into(),
            json!(if quota.limit.is_some() {
                "consumption"
            } else {
                "balance"
            }),
        );
        row.insert("unit".into(), json!(quota.unit));
        if quota.limit.is_some() {
            let limit = quota.limit.unwrap_or(0.0);
            row.insert("used".into(), json!(quota.used));
            row.insert("limit".into(), json!(limit));
            row.insert("remaining".into(), json!((limit - quota.used).max(0.0)));
            if limit > 0.0 {
                row.insert(
                    "utilization".into(),
                    json!((quota.used / limit).clamp(0.0, 1.0)),
                );
            }
        } else {
            row.insert("remaining".into(), json!(quota.used));
            row.insert("available".into(), json!(quota.used > 0.0));
        }
        if let Some(resets_at) = effective_resets_at(metric) {
            row.insert("resetsAt".into(), json!(iso(resets_at)));
        }
        if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
            row.insert("windowSeconds".into(), json!(period_ms / 1000));
        }
        return finish_resource(row, snapshot, metric);
    }
    if let Some(reading) = metric.usage.as_ref().filter(|reading| reading.valid()) {
        row.insert("kind".into(), json!("consumption"));
        row.insert("unit".into(), json!(reading.unit));
        row.insert("used".into(), json!(reading.used));
        if let Some(total) = reading.total.filter(|total| *total > 0.0) {
            row.insert("limit".into(), json!(total));
            row.insert("remaining".into(), json!((total - reading.used).max(0.0)));
            row.insert(
                "utilization".into(),
                json!((reading.used / total).clamp(0.0, 1.0)),
            );
        }
        if let Some(resets_at) = effective_resets_at(metric) {
            row.insert("resetsAt".into(), json!(iso(resets_at)));
        }
        if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
            row.insert("windowSeconds".into(), json!(period_ms / 1000));
        }
        return finish_resource(row, snapshot, metric);
    }
    let used = metric.used_percent.and_then(finite)?.clamp(0.0, 100.0);
    row.insert("kind".into(), json!("consumption"));
    row.insert("unit".into(), json!("percent"));
    row.insert("used".into(), json!(used));
    row.insert("limit".into(), json!(100.0));
    row.insert("remaining".into(), json!((100.0 - used).max(0.0)));
    row.insert("utilization".into(), json!(used / 100.0));
    if let Some(resets_at) = effective_resets_at(metric) {
        row.insert("resetsAt".into(), json!(iso(resets_at)));
    }
    if let Some(period_ms) = metric.period_ms.filter(|period| *period > 0) {
        row.insert("windowSeconds".into(), json!(period_ms / 1000));
    }
    finish_resource(row, snapshot, metric)
}

/// A grant is bound to the pool semantics, not the display label alone.
/// Unit, window, kind and the structured usage scope all participate, so a
/// vendor renaming or re-scoping a pool invalidates the old grant instead of
/// silently exposing a different resource. Values and reset times stay out:
/// normal consumption and renewals must not change identity.
fn finish_resource(
    mut row: Map<String, Value>,
    snapshot: &Snapshot,
    metric: &crate::providers::Metric,
) -> Option<Value> {
    let kind = row.get("kind")?.as_str()?.to_string();
    let unit = row.get("unit")?.to_string();
    let window = row.get("windowSeconds").and_then(Value::as_i64).unwrap_or(0);
    let scope = metric.usage.as_ref().map(|usage| usage.scope.as_str()).unwrap_or("");
    let unlimited = row.get("unlimited").and_then(Value::as_bool).unwrap_or(false);
    let identity = format!(
        "{}\0{}\0{}\0{}\0{}\0{}",
        snapshot.id, metric.label, kind, unit, window, scope
    );
    row.insert("resourceId".into(), json!(stable_id("res", &identity)));
    row.insert(
        "shareable".into(),
        json!(kind == "balance" || window > 0 || unlimited || !scope.trim().is_empty()),
    );
    Some(Value::Object(row))
}

/// Stable local contract for Pane and native clients. The card id never
/// appears raw: providers carry an opaque account key, while the account
/// label remains the user's local display label. LAN projection projects
/// from this shape and never exposes this label by default.
pub fn limits_v2_payload(
    snapshots: &[Snapshot],
    generated_at: &str,
) -> Value {
    let mut providers = Vec::new();
    let mut errors = Vec::new();
    for snapshot in snapshots {
        if snapshot.status != "ok" {
            let mut error = Map::new();
            error.insert(
                "providerId".into(),
                json!(stable_id("provider", &snapshot.id)),
            );
            error.insert(
                "providerFamily".into(),
                json!(crate::provider_catalog::family_of(&snapshot.id)),
            );
            error.insert("code".into(), json!(snapshot.status));
            if let Some(info) = snapshot.effective_error_info() {
                error.insert("kind".into(), json!(info.kind));
            }
            errors.push(Value::Object(error));
            continue;
        }
        let at = snapshot.observed_at.filter(|value| *value > 0);
        let mut labels = std::collections::HashMap::new();
        for metric in &snapshot.metrics {
            *labels.entry(metric.label.as_str()).or_insert(0usize) += 1;
        }
        let resources: Vec<_> = snapshot
            .metrics
            .iter()
            .filter(|metric| labels.get(metric.label.as_str()) == Some(&1))
            .filter_map(|metric| resource(snapshot, metric, at))
            .collect();
        if resources.is_empty() {
            continue;
        }
        let family = crate::provider_catalog::family_of(&snapshot.id);
        let product = crate::provider_catalog::provider_definition(&family)
            .map(|provider| provider.display_name.to_string())
            .unwrap_or_else(|| family.to_string());
        let mut provider = Map::new();
        provider.insert(
            "providerId".into(),
            json!(stable_id("provider", &snapshot.id)),
        );
        provider.insert("providerFamily".into(), json!(family));
        provider.insert(
            "accountKey".into(),
            json!(stable_id("account", &snapshot.id)),
        );
        provider.insert(
            "accountLabel".into(),
            json!(crate::text_scrub::sanitize_text(&snapshot.name)),
        );
        provider.insert("productName".into(), json!(product));
        provider.insert("plan".into(), json!(snapshot.plan));
        if let Some(at) = at {
            provider.insert("observedAt".into(), json!(iso(at)));
        }
        provider.insert(
            "cacheState".into(),
            json!(if at.is_none() {
                "unknown"
            } else if snapshot.stale || snapshot.boot_cache {
                "stale"
            } else {
                "live"
            }),
        );
        provider.insert("stale".into(), json!(snapshot.stale || snapshot.boot_cache));
        provider.insert("resources".into(), json!(resources));
        providers.push(Value::Object(provider));
    }
    json!({
        "schema": SCHEMA_V2,
        "generatedAt": generated_at,
        "providers": providers,
        "errors": errors,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{Metric, Snapshot};

    #[test]
    fn errors_expose_structured_kind_and_redacted_detail() {
        let snapshot = Snapshot::error(
            "opencode",
            "OpenCode",
            "usage endpoint: HTTP 401 Unauthorized https://private.relay.example/v1?api_key=sk-abcdefgh12345678"
                .into(),
        );
        let v1 = limits_payload(std::slice::from_ref(&snapshot), "2026-12-05T00:00:00Z");
        let error = &v1["errors"][0];
        assert_eq!(error["code"], "error");
        assert_eq!(error["kind"], "auth_rejected");
        let detail = error["detail"].as_str().unwrap();
        assert!(detail.contains("<endpoint>"), "{detail}");
        let text = v1.to_string();
        for leak in ["private.relay.example", "sk-abcdefgh12345678", "api_key"] {
            assert!(!text.contains(leak), "leaked {leak}: {text}");
        }

        let v2 = limits_v2_payload(std::slice::from_ref(&snapshot), "2026-12-05T00:00:00Z");
        let error = &v2["errors"][0];
        assert_eq!(error["code"], "error");
        assert_eq!(error["kind"], "auth_rejected");
        assert!(error.get("detail").is_none(), "v2 stays additive and minimal");
        let text = v2.to_string();
        assert!(!text.contains("private.relay.example"), "{text}");
        assert!(!text.contains("sk-abcdefgh12345678"), "{text}");
    }

    #[test]
    fn untouched_window_has_no_reset_countdown() {
        // Snapshot::ok attaches pace itself; make the window genuinely full
        // (0% with a reset exactly one period ahead) so the production rule
        // marks it not_started.
        let now = chrono::Utc::now().timestamp_millis();
        let mut metric = Metric::progress("Session", 0.0, None);
        metric.resets_at = Some(now + 604_800_000);
        metric.period_ms = Some(604_800_000);
        let snapshot = Snapshot::ok("antigravity", "Antigravity", None, vec![metric]);
        assert!(snapshot.metrics[0]
            .pace
            .as_ref()
            .is_some_and(|pace| pace.not_started));
        let payload = limits_payload(&[snapshot], "2026-10-26T00:00:00Z");
        let session = &payload["providers"]["antigravity"]["resources"]["Session"];
        assert!(session.get("resetsAt").is_none(), "{session}");
    }

    #[test]
    fn balance_quota_projects_as_a_balance_resource() {
        let mut metric = Metric::text("Extra credits", "$7.50 left".into());
        metric.quota = Some(crate::usage_units::QuotaReading {
            unit: "usd".into(),
            used: 7.5,
            limit: None,
        });
        let snapshot = Snapshot::ok("codex", "Codex", None, vec![metric]);
        let payload = limits_payload(&[snapshot], "2026-10-26T00:00:00Z");
        let credits = &payload["providers"]["codex"]["resources"]["Extra credits"];
        assert_eq!(credits["kind"], "balance");
        assert_eq!(credits["unit"], "usd");
        assert_eq!(credits["remaining"], 7.5);
        assert_eq!(credits["available"], true);
        assert!(credits.get("used").is_none());
        assert!(credits.get("limit").is_none());
    }

    #[test]
    fn id_selection_prefers_exact_then_falls_back_to_family() {
        let a = Snapshot::ok(
            "onenewapi@abc",
            "Site A",
            None,
            vec![Metric::progress("Usage", 10.0, None)],
        );
        let b = Snapshot::ok(
            "onenewapi@def",
            "Site B",
            None,
            vec![Metric::progress("Usage", 20.0, None)],
        );
        let claude = Snapshot::ok("claude", "Claude", None, vec![Metric::progress("Session", 1.0, None)]);
        let all = vec![a, b, claude];
        let exact = select_snapshots(&all, "onenewapi@abc");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].id, "onenewapi@abc");
        let family = select_snapshots(&all, "onenewapi");
        assert_eq!(family.len(), 2);
        assert!(select_snapshots(&all, "missing").is_empty());
    }

    #[test]
    fn envelope_projects_progress_usage_and_omits_unknown_rows() {
        let mut metric = Metric::progress("Weekly", 42.0, None);
        metric.resets_at = Some(1_790_000_000_000);
        metric.period_ms = Some(604_800_000);
        let usage = Metric {
            usage: Some(crate::usage_units::UsageReading {
                unit: crate::usage_units::UsageUnit::Tokens,
                used: 120.0,
                total: Some(1000.0),
                scope: String::new(),
            }),
            ..Metric::text("Tokens", "120".into())
        };
        let snapshot = Snapshot::ok("claude", "Claude", None, vec![metric, usage]);
        let payload = limits_payload(&[snapshot], "2026-10-26T00:00:00Z");
        assert_eq!(payload["schema"], SCHEMA);
        let weekly = &payload["providers"]["claude"]["resources"]["Weekly"];
        assert_eq!(weekly["used"], 42.0);
        assert_eq!(weekly["limit"], 100.0);
        assert_eq!(weekly["utilization"], 0.42);
        assert_eq!(weekly["windowSeconds"], 604_800);
        let tokens = &payload["providers"]["claude"]["resources"]["Tokens"];
        assert_eq!(tokens["remaining"], 880.0);
        // A text-only row never invents a quota.
        let text_only = Snapshot::ok("x", "X", None, vec![Metric::text("Note", "hi".into())]);
        let payload = limits_payload(&[text_only], "2026-10-26T00:00:00Z");
        assert!(payload["providers"].as_object().unwrap().is_empty());
    }

    #[test]
    fn explicit_unlimited_quota_is_typed_and_not_a_percentage() {
        let unlimited = Metric::text("Extra credits", "Unlimited".into())
            .with_unlimited_quota(crate::usage_units::UsageUnit::Credits);
        let snapshot = Snapshot::ok("codex", "Codex", Some("Plus".into()), vec![unlimited]);
        let payload = limits_v2_payload(&[snapshot], "2026-12-05T08:00:00Z");
        let row = &payload["providers"][0]["resources"][0];
        assert_eq!(row["unit"], "credits");
        assert_eq!(row["unlimited"], true);
        assert!(row.get("limit").is_none());
        assert!(row.get("utilization").is_none());
    }

    #[test]
    fn quota_window_keeps_reset_and_period_in_v1_and_v2() {
        let mut metric = Metric::progress("Monthly", 20.0, None);
        metric.resets_at = Some(1_790_000_000_000);
        metric.period_ms = Some(2_592_000_000);
        metric.quota = Some(crate::usage_units::QuotaReading {
            unit: "usd".into(),
            used: 20.0,
            limit: Some(100.0),
        });
        let snapshot = Snapshot::ok("codex@a", "Codex", Some("Team".into()), vec![metric]);
        let mut snapshot = snapshot;
        snapshot.observed_at = Some(1_789_999_000_000);
        let v1 = limits_payload(std::slice::from_ref(&snapshot), "2026-12-05T00:00:00Z");
        let v2 = limits_v2_payload(&[snapshot], "2026-12-05T00:00:00Z");
        let old = &v1["providers"]["codex@a"]["resources"]["Monthly"];
        assert_eq!(old["windowSeconds"], 2_592_000);
        assert_eq!(old["resetsAt"], "2026-09-21T14:13:20Z");
        let row = &v2["providers"][0];
        assert_eq!(row["providerFamily"], "codex");
        assert_eq!(row["plan"], "Team");
        assert_eq!(row["cacheState"], "live");
        assert_eq!(row["observedAt"], "2026-09-21T13:56:40Z");
        assert!(row["accountKey"].as_str().unwrap().starts_with("account_"));
        assert!(row["resources"][0]["resourceId"].as_str().unwrap().starts_with("res_"));
        assert_eq!(row["resources"][0]["windowSeconds"], 2_592_000);
        assert_eq!(row["resources"][0]["estimated"], false);
    }

    #[test]
    fn v2_keeps_unknown_observation_and_cache_time_apart() {
        let snapshot = Snapshot::ok(
            "codex",
            "Codex",
            Some("Plus".into()),
            vec![Metric::progress("Weekly", 30.0, None)],
        );
        let payload = limits_v2_payload(&[snapshot], "2026-12-05T00:00:00Z");
        let row = &payload["providers"][0];
        assert_eq!(payload["generatedAt"], "2026-12-05T00:00:00Z");
        assert!(row.get("observedAt").is_none());
        assert_eq!(row["cacheState"], "unknown");
    }

    #[test]
    fn v2_missing_observation_stays_unknown_even_when_marked_stale() {
        let mut snapshot = Snapshot::ok(
            "codex",
            "Codex",
            Some("Plus".into()),
            vec![Metric::progress("Weekly", 30.0, None)],
        );
        snapshot.observed_at = None;
        snapshot.stale = true;
        let payload = limits_v2_payload(&[snapshot.clone()], "2026-12-05T00:00:00Z");
        let row = &payload["providers"][0];
        assert!(row.get("observedAt").is_none());
        assert_eq!(row["cacheState"], "unknown", "no observation time cannot claim stale-known state");
        assert_eq!(row["stale"], true);
        snapshot.stale = false;
        snapshot.boot_cache = true;
        let payload = limits_v2_payload(&[snapshot], "2026-12-05T00:00:00Z");
        assert_eq!(payload["providers"][0]["cacheState"], "unknown");
    }

    #[test]
    fn v2_ids_stay_stable_and_do_not_embed_card_ids() {
        let snap = Snapshot::ok(
            "onenewapi@private-key-hash",
            "Site",
            None,
            vec![Metric::progress("Usage", 1.0, None)],
        );
        let payload = limits_v2_payload(std::slice::from_ref(&snap), "2026-12-05T00:00:00Z");
        let text = payload.to_string();
        assert!(!text.contains("private-key-hash"));
        assert_eq!(payload["providers"][0]["resources"].as_array().unwrap().len(), 1);
    }

    fn resource_id(metric: crate::providers::Metric) -> String {
        let snapshot = Snapshot::ok("codex@a", "Codex", None, vec![metric]);
        let payload = limits_v2_payload(&[snapshot], "2026-12-05T00:00:00Z");
        payload["providers"][0]["resources"][0]["resourceId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn resource_identity_tracks_pool_semantics_but_not_values_or_resets() {
        let base = Metric::progress("Weekly", 20.0, None)
            .with_reset(Some(1_790_000_000_000), Some(604_800_000));
        let original = resource_id(base.clone());
        let consumed = Metric::progress("Weekly", 80.0, None)
            .with_reset(Some(1_800_000_000_000), Some(604_800_000));
        assert_eq!(resource_id(consumed), original, "values and resets are not identity");
        let other_window = Metric::progress("Weekly", 20.0, None)
            .with_reset(Some(1_790_000_000_000), Some(86_400_000));
        assert_ne!(resource_id(other_window), original, "window is identity");
        let other_unit = Metric::progress("Weekly", 20.0, None)
            .with_reset(Some(1_790_000_000_000), Some(604_800_000))
            .with_usage(crate::usage_units::UsageUnit::Tokens, 20.0, Some(100.0));
        assert_ne!(resource_id(other_unit), original, "unit is identity");
        let scoped = Metric::progress("Weekly", 20.0, None)
            .with_reset(Some(1_790_000_000_000), Some(604_800_000))
            .with_usage(crate::usage_units::UsageUnit::Percent, 20.0, Some(100.0))
            .with_usage_scope("pool-a".into());
        let other_scope = Metric::progress("Weekly", 20.0, None)
            .with_reset(Some(1_790_000_000_000), Some(604_800_000))
            .with_usage(crate::usage_units::UsageUnit::Percent, 20.0, Some(100.0))
            .with_usage_scope("pool-b".into());
        assert_ne!(resource_id(scoped), resource_id(other_scope), "scope is identity");
        let unknown_pool = Metric::progress("Weekly", 20.0, None);
        let snapshot = Snapshot::ok("codex@a", "Codex", None, vec![unknown_pool]);
        let payload = limits_v2_payload(&[snapshot], "2026-12-05T00:00:00Z");
        assert_eq!(payload["providers"][0]["resources"][0]["shareable"], false);
    }
}
