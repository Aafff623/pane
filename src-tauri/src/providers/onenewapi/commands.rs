//! Card mutation generations and configuration changes for One/New API.
//! App commands and their cache effects live in `onenewapi_commands`.

use crate::provider_catalog;
use crate::providers::Snapshot;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// `["a", "b"]` → `["onenewapi@a", "onenewapi@b"]`.
pub(crate) fn snapshot_ids(key_ids: &[String]) -> Vec<String> {
    key_ids.iter().map(|id| format!("onenewapi@{id}")).collect()
}

/// Include the site id even while keys supply its visible cards. That id
/// can become active again when the site falls back to dashboard-token mode.
pub(crate) fn site_ids(site: &super::SiteDto) -> Vec<String> {
    std::iter::once(site.id.clone())
        .chain(site.keys.iter().map(|key| key.id.clone()))
        .collect()
}

/// A cached One/New API card is only valid while its key still exists.
/// Every other family is unaffected.
pub(crate) fn cached_id_is_configured(id: &str, configured: &HashSet<String>) -> bool {
    provider_catalog::family_of(id) != "onenewapi" || configured.contains(id)
}

/// Drops refresh results whose key card was mutated while the request was in
/// flight; returns the ids that were discarded.
pub(crate) fn retain_current_results(
    all: &mut Vec<Snapshot>,
    expected: &HashMap<String, u64>,
    current: &HashMap<String, u64>,
) -> Vec<String> {
    let stale: Vec<String> = all
        .iter()
        .filter(|snapshot| {
            provider_catalog::family_of(&snapshot.id) == "onenewapi"
                && expected.get(&snapshot.id) != current.get(&snapshot.id)
        })
        .map(|snapshot| snapshot.id.clone())
        .collect();
    let stale_set: HashSet<&str> = stale.iter().map(String::as_str).collect();
    all.retain(|snapshot| !stale_set.contains(snapshot.id.as_str()));
    stale
}

static MUTATION_GENERATION: AtomicU64 = AtomicU64::new(0);
static ACTIVE_MUTATIONS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_GENERATIONS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();

pub(crate) fn mutation_generation() -> u64 {
    MUTATION_GENERATION.load(Ordering::Acquire)
}

pub(crate) fn active_mutations() -> u64 {
    ACTIVE_MUTATIONS.load(Ordering::Acquire)
}

pub(crate) fn snapshot_generations(ids: impl IntoIterator<Item = String>) -> HashMap<String, u64> {
    let generations = SNAPSHOT_GENERATIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap();
    ids.into_iter()
        .map(|id| {
            let generation = generations.get(&id).copied().unwrap_or(0);
            (id, generation)
        })
        .collect()
}

fn bump_snapshot_generations(ids: &[String]) {
    let mut generations = SNAPSHOT_GENERATIONS
        .get_or_init(Default::default)
        .lock()
        .unwrap();
    for id in ids {
        *generations.entry(id.clone()).or_default() += 1;
    }
}

/// Marks a mutation window: every affected card's generation is bumped on
/// begin and on drop, and the global generation moves with it. The refresh
/// orchestration compares both sides so a request that started before the
/// mutation can never publish its result.
pub(crate) struct MutationGuard {
    snapshot_ids: Vec<String>,
}

impl MutationGuard {
    pub(crate) fn begin(snapshot_ids: Vec<String>) -> Self {
        ACTIVE_MUTATIONS.fetch_add(1, Ordering::AcqRel);
        bump_snapshot_generations(&snapshot_ids);
        MUTATION_GENERATION.fetch_add(1, Ordering::AcqRel);
        Self { snapshot_ids }
    }
}

impl Drop for MutationGuard {
    fn drop(&mut self) {
        bump_snapshot_generations(&self.snapshot_ids);
        MUTATION_GENERATION.fetch_add(1, Ordering::AcqRel);
        ACTIVE_MUTATIONS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Strip deleted One/New API *key cards* from config. Never removes family id
/// `onenewapi` just because keys went away. Returns only changed keys.
pub(crate) fn purge_from_config(cfg: &mut Value, snapshot_ids: &[String]) -> Value {
    if snapshot_ids.is_empty() {
        return json!({});
    }
    let drop: HashSet<&str> = snapshot_ids.iter().map(String::as_str).collect();
    let mut patch = serde_json::Map::new();

    if let Some(arr) = cfg.get_mut("disabled").and_then(Value::as_array_mut) {
        let before = arr.len();
        arr.retain(|v| v.as_str().map(|s| !drop.contains(s)).unwrap_or(true));
        if arr.len() != before {
            patch.insert("disabled".into(), Value::Array(arr.clone()));
        }
    }

    let mut layout_changed = false;
    if let Some(layout) = cfg.get_mut("layout").and_then(Value::as_object_mut) {
        if let Some(order) = layout
            .get_mut("providerOrder")
            .and_then(Value::as_array_mut)
        {
            let before = order.len();
            order.retain(|v| v.as_str().map(|s| !drop.contains(s)).unwrap_or(true));
            layout_changed |= order.len() != before;
        }
        if let Some(providers) = layout.get_mut("providers").and_then(Value::as_object_mut) {
            for id in snapshot_ids {
                layout_changed |= providers.remove(id).is_some();
            }
        }
    }
    if layout_changed {
        if let Some(layout) = cfg.get("layout") {
            patch.insert("layout".into(), layout.clone());
        }
    }

    let pinned_hit = cfg
        .get("pinned")
        .and_then(|p| p.get("provider"))
        .and_then(Value::as_str)
        .is_some_and(|p| drop.contains(p));
    if pinned_hit {
        cfg["pinned"] = Value::Null;
        patch.insert("pinned".into(), Value::Null);
    }

    if let Some(arr) = cfg.get_mut("trayProviders").and_then(Value::as_array_mut) {
        let before = arr.len();
        arr.retain(|v| v.as_str().map(|s| !drop.contains(s)).unwrap_or(true));
        if arr.len() != before {
            patch.insert("trayProviders".into(), Value::Array(arr.clone()));
        }
    }

    Value::Object(patch)
}

/// The inverse of `purge_from_config` for the keys that patch touched: the
/// pre-purge values, so a failed cache cleanup can restore the card settings.
pub(crate) fn purge_restore_patch(original: &Value, purge_patch: &Value) -> Value {
    let mut restore = serde_json::Map::new();
    if let Some(obj) = purge_patch.as_object() {
        for key in obj.keys() {
            restore.insert(
                key.clone(),
                original.get(key).cloned().unwrap_or(Value::Null),
            );
        }
    }
    Value::Object(restore)
}

/// Config persisted first, cache cleanup second. If cleanup fails the config
/// patch is rolled back, so a failed delete never leaves half a card gone.
pub(crate) fn purge_cards_coordinated(
    key_ids: &[String],
    persist_config: impl FnOnce(&[String]) -> Result<Value, String>,
    forget: impl FnOnce(&[String]) -> Result<(), String>,
    restore_config: impl FnOnce(Value) -> Result<(), String>,
) -> Result<(), String> {
    if key_ids.is_empty() {
        return Ok(());
    }
    let restore = persist_config(&snapshot_ids(key_ids))?;
    if let Err(error) = forget(key_ids) {
        return match restore_config(restore) {
            Ok(()) => Err(error),
            Err(restore_error) => Err(format!(
                "{error}; restore card settings failed: {restore_error}"
            )),
        };
    }
    Ok(())
}

/// Renames the site's own card and all key cards after a site rename.
pub(crate) fn after_site_save(
    previous: &super::SiteDto,
    site: &super::SiteDto,
    rename: impl FnOnce(&[(String, String)]) -> Result<(), String>,
) -> Result<(), String> {
    if site.base_url != previous.base_url {
        return Ok(());
    }
    if site.name != previous.name {
        let renames: Vec<_> =
            std::iter::once((format!("onenewapi@{}", site.id), site.name.clone()))
                .chain(site.keys.iter().map(|key| {
                    (
                        format!("onenewapi@{}", key.id),
                        format!("{} · {}", site.name, key.label),
                    )
                }))
                .collect();
        rename(&renames)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Snapshot;
    use serde_json::{json, Value};

    fn sample_card_layout() -> Value {
        json!({
            "metricOrder": ["Usage"],
            "onDemand": [],
            "hidden": [],
            "starred": ["Usage"],
            "expanded": false
        })
    }

    fn onenewapi_site(
        id: &str,
        name: &str,
        base_url: &str,
        keys: &[(&str, &str)],
    ) -> crate::providers::onenewapi::SiteDto {
        crate::providers::onenewapi::SiteDto {
            id: id.into(),
            name: name.into(),
            base_url: base_url.into(),
            has_access_token: false,
            user_id: String::new(),
            keys: keys
                .iter()
                .map(|(kid, label)| crate::providers::onenewapi::KeyDto {
                    id: (*kid).into(),
                    label: (*label).into(),
                    has_api_key: true,
                })
                .collect(),
        }
    }

    #[test]
    fn snapshot_ids_are_family_scoped() {
        assert_eq!(
            snapshot_ids(&["a".into(), "b".into()]),
            ["onenewapi@a", "onenewapi@b"]
        );
        assert!(snapshot_ids(&[]).is_empty());
    }

    #[test]
    fn site_ids_include_the_subscription_card_even_without_keys() {
        let token_only = onenewapi_site("site", "Panel", "https://panel.example", &[]);
        assert_eq!(site_ids(&token_only), ["site"]);
        let keyed = onenewapi_site("site", "Panel", "https://panel.example", &[("key", "One")]);
        assert_eq!(site_ids(&keyed), ["site", "key"]);
    }

    #[test]
    fn onenewapi_cached_cards_require_a_configured_key() {
        let configured = HashSet::from(["onenewapi@keep".to_string()]);
        assert!(cached_id_is_configured("onenewapi@keep", &configured));
        assert!(!cached_id_is_configured("onenewapi@deleted", &configured));
        assert!(cached_id_is_configured("claude", &configured));
    }

    #[test]
    fn onenewapi_stale_refresh_results_are_discarded() {
        let expected = snapshot_generations(["onenewapi@old".into()]);
        let mutation = MutationGuard::begin(vec!["onenewapi@old".into()]);
        drop(mutation);
        let current = snapshot_generations(["onenewapi@old".into()]);
        let mut snapshots = vec![
            Snapshot::ok("onenewapi@old", "Old · Key 1", None, vec![]),
            Snapshot::ok("claude", "Claude", None, vec![]),
        ];
        let stale = retain_current_results(&mut snapshots, &expected, &current);
        assert_eq!(stale, ["onenewapi@old"]);
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].id, "claude");
    }

    #[test]
    fn purge_onenewapi_from_config_drops_only_those_snapshot_ids() {
        let mut cfg = json!({
            "disabled": ["onenewapi", "onenewapi@drop", "onenewapi@keep", "aihubmix"],
            "layout": {
                "providerOrder": [
                    "aihubmix",
                    "onenewapi",
                    "onenewapi@drop",
                    "onenewapi@keep",
                    "onenewapi@other"
                ],
                "providers": {
                    "aihubmix": sample_card_layout(),
                    "onenewapi": sample_card_layout(),
                    "onenewapi@drop": sample_card_layout(),
                    "onenewapi@keep": sample_card_layout(),
                    "onenewapi@other": sample_card_layout()
                }
            },
            "pinned": {"provider": "onenewapi@drop", "label": "Usage"},
            "trayProviders": ["onenewapi@drop", "aihubmix", "onenewapi@keep"]
        });
        let patch = purge_from_config(&mut cfg, &["onenewapi@drop".into()]);
        assert_eq!(
            cfg["disabled"],
            json!(["onenewapi", "onenewapi@keep", "aihubmix"])
        );
        assert_eq!(
            cfg["layout"]["providerOrder"],
            json!(["aihubmix", "onenewapi", "onenewapi@keep", "onenewapi@other"])
        );
        assert!(cfg["layout"]["providers"].get("onenewapi@drop").is_none());
        assert!(cfg["layout"]["providers"].get("onenewapi@keep").is_some());
        assert!(cfg["layout"]["providers"].get("onenewapi@other").is_some());
        assert!(cfg["layout"]["providers"].get("aihubmix").is_some());
        assert!(cfg["layout"]["providers"].get("onenewapi").is_some());
        assert_eq!(cfg["pinned"], Value::Null);
        assert_eq!(cfg["trayProviders"], json!(["aihubmix", "onenewapi@keep"]));
        assert!(patch.get("disabled").is_some());
        assert!(patch.get("layout").is_some());
        assert_eq!(patch["pinned"], Value::Null);
        assert!(patch.get("trayProviders").is_some());
    }

    #[test]
    fn purge_onenewapi_from_config_keeps_family_disabled_and_unrelated_pin() {
        let mut cfg = json!({
            "disabled": ["onenewapi", "onenewapi@drop"],
            "layout": {
                "providerOrder": ["aihubmix", "onenewapi", "onenewapi@drop"],
                "providers": {
                    "aihubmix": sample_card_layout(),
                    "onenewapi@drop": sample_card_layout()
                }
            },
            "pinned": {"provider": "aihubmix", "label": "Usage"},
            "trayProviders": ["aihubmix"]
        });
        let patch = purge_from_config(&mut cfg, &["onenewapi@drop".into()]);
        assert_eq!(cfg["disabled"], json!(["onenewapi"]));
        assert_eq!(
            cfg["pinned"],
            json!({"provider": "aihubmix", "label": "Usage"})
        );
        assert_eq!(cfg["trayProviders"], json!(["aihubmix"]));
        assert_eq!(
            cfg["layout"]["providerOrder"],
            json!(["aihubmix", "onenewapi"])
        );
        assert!(patch.get("pinned").is_none());
        assert!(patch.get("trayProviders").is_none());
    }

    #[test]
    fn purge_onenewapi_from_config_drops_all_site_keys_keeps_other_sites() {
        let mut cfg = json!({
            "disabled": ["onenewapi@a1", "onenewapi@a2", "onenewapi@b1", "aihubmix"],
            "layout": {
                "providerOrder": [
                    "aihubmix",
                    "onenewapi@a1",
                    "onenewapi@a2",
                    "onenewapi@b1"
                ],
                "providers": {
                    "aihubmix": sample_card_layout(),
                    "onenewapi@a1": sample_card_layout(),
                    "onenewapi@a2": sample_card_layout(),
                    "onenewapi@b1": sample_card_layout()
                }
            },
            "pinned": {"provider": "onenewapi@a2", "label": "Usage"},
            "trayProviders": ["onenewapi@a1", "onenewapi@b1", "aihubmix"]
        });
        let patch = purge_from_config(&mut cfg, &["onenewapi@a1".into(), "onenewapi@a2".into()]);
        assert_eq!(cfg["disabled"], json!(["onenewapi@b1", "aihubmix"]));
        assert_eq!(
            cfg["layout"]["providerOrder"],
            json!(["aihubmix", "onenewapi@b1"])
        );
        assert!(cfg["layout"]["providers"].get("onenewapi@a1").is_none());
        assert!(cfg["layout"]["providers"].get("onenewapi@a2").is_none());
        assert!(cfg["layout"]["providers"].get("onenewapi@b1").is_some());
        assert!(cfg["layout"]["providers"].get("aihubmix").is_some());
        assert_eq!(cfg["pinned"], Value::Null);
        assert_eq!(cfg["trayProviders"], json!(["onenewapi@b1", "aihubmix"]));
        assert!(patch.get("disabled").is_some());
    }

    #[test]
    fn purge_restore_patch_keeps_only_touched_keys() {
        let original = json!({
            "disabled": ["onenewapi@drop"],
            "pinned": {"provider": "onenewapi@drop"},
            "locale": "zh"
        });
        let patch = json!({"disabled": [], "pinned": null});
        assert_eq!(
            purge_restore_patch(&original, &patch),
            json!({"disabled": ["onenewapi@drop"], "pinned": {"provider": "onenewapi@drop"}})
        );
    }

    #[test]
    fn after_site_save_renames_only_on_name_change() {
        let previous = onenewapi_site("s", "Old", "http://127.0.0.1:1", &[("k", "One")]);
        let renamed = onenewapi_site("s", "New", "http://127.0.0.1:1", &[("k", "One")]);
        let moved = onenewapi_site("s", "Old", "http://127.0.0.1:2", &[("k", "One")]);
        let seen = std::cell::RefCell::new(Vec::new());
        after_site_save(&previous, &renamed, |renames| {
            seen.borrow_mut().extend_from_slice(renames);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            *seen.borrow(),
            [
                ("onenewapi@s".into(), "New".into()),
                ("onenewapi@k".into(), "New · One".into())
            ]
        );
        after_site_save(&previous, &moved, |_| panic!("URL change must not rename")).unwrap();
    }

    #[test]
    fn mutation_guard_moves_the_generation_on_both_edges() {
        let id = "onenewapi@guard-test".to_string();
        let before = snapshot_generations([id.clone()]);
        let guard = MutationGuard::begin(vec![id.clone()]);
        let during = snapshot_generations([id.clone()]);
        assert_ne!(before, during);
        drop(guard);
        let after = snapshot_generations([id.clone()]);
        assert_ne!(during, after);
    }
}
