//! One/New API coordination and its command surface.
//!
//! One/New API is the only family whose cards are created, renamed and
//! deleted by the user at runtime, so it needs policies the provider layer
//! does not: mutation generations that invalidate in-flight refreshes,
//! config cleanup for deleted key cards, and cache renames that follow a site
//! rename. The policy lives here. The *effects* (snapshot cache, config
//! persistence, alerts) stay with the composition root because other
//! families share them; `effects` is the thin adapter half and the command
//! wrappers sit on top of it.
//!
//! The policy half compiles in the parse-tests harness (`feature = "harness"`);
//! the Tauri commands and the cache/config adapters are app-only.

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
            restore.insert(key.clone(), original.get(key).cloned().unwrap_or(Value::Null));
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

/// When a site goes from zero keys to one, the family-level and card-level
/// disable entries are stale: the user just chose to configure it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_zero_to_one_enable(disabled: &mut Vec<Value>, key_id: &str) {
    let snap_id = format!("onenewapi@{key_id}");
    disabled.retain(|v| match v.as_str() {
        Some("onenewapi") => false,
        Some(id) if id == snap_id => false,
        _ => true,
    });
}

/// Renames child cards after a site rename. A URL change is not a rename —
/// the cards are forgotten instead, because their metrics belong to the old
/// endpoint.
pub(crate) fn after_site_save(
    previous: &super::SiteDto,
    site: &super::SiteDto,
    rename: impl FnOnce(&[(String, String)]) -> Result<(), String>,
) -> Result<(), String> {
    if site.base_url != previous.base_url {
        return Ok(());
    }
    if site.name != previous.name {
        let renames: Vec<(String, String)> = site
            .keys
            .iter()
            .map(|key| {
                (
                    format!("onenewapi@{}", key.id),
                    format!("{} · {}", site.name, key.label),
                )
            })
            .collect();
        rename(&renames)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Effects: cache, config and alerts. App-only.
// ---------------------------------------------------------------------------

#[cfg(not(feature = "harness"))]
mod effects {
    use super::*;
    use crate::snapshot_store::CachedSnap;

    pub(crate) fn forget_key_ids(
        key_ids: impl IntoIterator<Item = String>,
    ) -> Result<(), String> {
        let ids: Vec<String> = key_ids.into_iter().collect();
        crate::forget_provider_snapshots(&snapshot_ids(&ids))
    }

    pub(crate) fn persist_config_purge(snapshot_ids: &[String]) -> Result<Value, String> {
        // Tests must not rewrite the developer's real config.json.
        if cfg!(test) {
            return Ok(json!({}));
        }
        let mut cfg = crate::config::config_with_defaults(crate::load_config());
        let original = cfg.clone();
        let patch = purge_from_config(&mut cfg, snapshot_ids);
        let restore = purge_restore_patch(&original, &patch);
        if patch.as_object().is_some_and(|o| !o.is_empty()) {
            crate::set_config_inner(patch)?;
        }
        Ok(restore)
    }

    pub(crate) fn restore_config_purge(restore: Value) -> Result<(), String> {
        if restore.as_object().map(|o| o.is_empty()).unwrap_or(true) {
            return Ok(());
        }
        if cfg!(test) {
            return Ok(());
        }
        crate::set_config_inner(restore).map(|_| ())
    }

    pub(crate) fn purge_cards(key_ids: &[String]) -> Result<(), String> {
        purge_cards_with_effects(
            key_ids,
            persist_config_purge,
            |ids| forget_key_ids(ids.iter().cloned()),
            restore_config_purge,
        )
    }

    pub(crate) fn purge_cards_with(
        key_ids: &[String],
        persist_config: impl FnOnce(&[String]) -> Result<(), String>,
    ) -> Result<(), String> {
        purge_cards_with_effects(
            key_ids,
            |ids| persist_config(ids).map(|()| json!({})),
            |ids| forget_key_ids(ids.iter().cloned()),
            |_| Ok(()),
        )
    }

    fn purge_cards_with_effects(
        key_ids: &[String],
        persist_config: impl FnOnce(&[String]) -> Result<Value, String>,
        forget: impl FnOnce(&[String]) -> Result<(), String>,
        restore_config: impl FnOnce(Value) -> Result<(), String>,
    ) -> Result<(), String> {
        purge_cards_coordinated(key_ids, persist_config, forget, restore_config)
    }

    pub(crate) fn rename_cached_snapshot(id: &str, new_name: String) -> Result<(), String> {
        rename_cached_snapshots(&[(id.to_string(), new_name)])
    }

    pub(crate) fn rename_cached_snapshots(
        renames: &[(String, String)],
    ) -> Result<(), String> {
        let mut map = crate::last_ok().lock().unwrap_or_else(|e| e.into_inner());
        rename_cached_snapshots_in(&mut map, renames, crate::persist_last_ok)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn rename_cached_snapshot_in<Persist>(
        map: &mut HashMap<String, CachedSnap>,
        id: &str,
        new_name: String,
        persist: Persist,
    ) -> Result<(), String>
    where
        Persist: FnOnce(&HashMap<String, CachedSnap>) -> Result<(), String>,
    {
        rename_cached_snapshots_in(map, &[(id.to_string(), new_name)], persist)
    }

    pub(crate) fn rename_cached_snapshots_in<Persist>(
        map: &mut HashMap<String, CachedSnap>,
        renames: &[(String, String)],
        persist: Persist,
    ) -> Result<(), String>
    where
        Persist: FnOnce(&HashMap<String, CachedSnap>) -> Result<(), String>,
    {
        let mut next = map.clone();
        let mut changed = false;
        for (id, new_name) in renames {
            if let Some(entry) = next.get_mut(id) {
                if entry.snap.name != *new_name {
                    entry.snap.name = new_name.clone();
                    changed = true;
                }
            }
        }
        if changed {
            persist(&next)?;
            *map = next;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tauri commands. App-only: the harness has no command macro or AppHandle.
// ---------------------------------------------------------------------------

#[cfg(not(feature = "harness"))]
mod tauri_commands {
    use super::effects;
    use super::{after_site_save, snapshot_ids, MutationGuard};
    use crate::providers::onenewapi;

    #[tauri::command]
    pub(crate) fn onenewapi_list_sites() -> Result<Vec<onenewapi::SiteDto>, String> {
        onenewapi::list_sites()
    }

    #[tauri::command]
    pub(crate) async fn onenewapi_probe_site(
        base_url: String,
    ) -> Result<onenewapi::ProbeDto, String> {
        onenewapi::probe_site(base_url).await
    }

    #[tauri::command]
    pub(crate) async fn onenewapi_create_site(
        name: String,
        base_url: String,
    ) -> Result<onenewapi::CreateSiteResult, String> {
        onenewapi::create_site(name, base_url).await
    }

    #[tauri::command]
    pub(crate) async fn onenewapi_update_site(
        id: String,
        name: Option<String>,
        base_url: Option<String>,
    ) -> Result<onenewapi::SiteDto, String> {
        let previous = onenewapi::list_sites()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| "site not found".to_string())?;
        let normalized_base_url = base_url
            .as_deref()
            .map(onenewapi::normalize_site_url)
            .transpose()?;
        let url_changed = normalized_base_url
            .as_deref()
            .is_some_and(|candidate| candidate != previous.base_url);
        let (verified_base_url, display) = if url_changed {
            let raw = base_url
                .as_ref()
                .ok_or_else(|| "site URL is required".to_string())?;
            let (dto, display) = onenewapi::probe_site_display(raw.clone()).await?;
            (Some(dto.base_url), Some(display))
        } else {
            (normalized_base_url, None)
        };
        let key_ids = previous
            .keys
            .iter()
            .map(|key| key.id.clone())
            .collect::<Vec<_>>();
        let affected_snapshot_ids = snapshot_ids(&key_ids);
        let _mutation = MutationGuard::begin(affected_snapshot_ids);
        onenewapi::update_site_consistently(id, name, verified_base_url, display, |site| {
            if url_changed {
                effects::forget_key_ids(key_ids)?;
                Ok(())
            } else {
                after_site_save(&previous, site, effects::rename_cached_snapshots)
            }
        })
    }

    #[tauri::command]
    pub(crate) fn onenewapi_delete_site(id: String) -> Result<(), String> {
        let key_ids = onenewapi::list_sites()?
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| s.keys.into_iter().map(|k| k.id).collect::<Vec<_>>())
            .ok_or_else(|| "site not found".to_string())?;
        let _mutation = MutationGuard::begin(snapshot_ids(&key_ids));
        onenewapi::delete_site_consistently(id, || effects::purge_cards(&key_ids))
    }

    #[tauri::command]
    pub(crate) fn onenewapi_set_site_access_token(
        site_id: String,
        access_token: Option<String>,
        user_id: Option<String>,
    ) -> Result<onenewapi::SiteDto, String> {
        let key_ids = onenewapi::list_sites()?
            .into_iter()
            .find(|s| s.id == site_id)
            .map(|s| s.keys.into_iter().map(|k| k.id).collect::<Vec<_>>())
            .unwrap_or_default();
        let _mutation = MutationGuard::begin(snapshot_ids(&key_ids));
        onenewapi::set_site_access_token(site_id, access_token, user_id)
    }

    #[tauri::command]
    pub(crate) fn onenewapi_create_key(
        site_id: String,
        label: String,
        api_key: String,
    ) -> Result<onenewapi::CreatedKey, String> {
        let _mutation = MutationGuard::begin(Vec::new());
        onenewapi::create_key(site_id, label, api_key)
    }

    #[tauri::command]
    pub(crate) fn onenewapi_update_key(
        site_id: String,
        key_id: String,
        label: Option<String>,
        api_key: Option<String>,
    ) -> Result<onenewapi::SiteDto, String> {
        let rotated = api_key
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        let label_changed = label.is_some();
        let snap_id = format!("onenewapi@{key_id}");
        let _mutation = MutationGuard::begin(vec![snap_id.clone()]);
        onenewapi::update_key_consistently(
            site_id,
            key_id.clone(),
            label,
            api_key,
            |site| {
                if rotated {
                    crate::forget_provider_snapshot(&snap_id)?;
                } else if label_changed {
                    if let Some(key) = site.keys.iter().find(|k| k.id == key_id) {
                        effects::rename_cached_snapshot(
                            &snap_id,
                            format!("{} · {}", site.name, key.label),
                        )?;
                    }
                }
                Ok(())
            },
        )
    }

    #[tauri::command]
    pub(crate) fn onenewapi_delete_key(
        site_id: String,
        key_id: String,
    ) -> Result<onenewapi::SiteDto, String> {
        let _mutation = MutationGuard::begin(vec![format!("onenewapi@{key_id}")]);
        let cleanup_key_id = key_id.clone();
        onenewapi::delete_key_consistently(site_id, key_id, || {
            effects::purge_cards(&[cleanup_key_id])
        })
    }
}

#[cfg(not(feature = "harness"))]
pub(crate) use tauri_commands::*;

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
    fn onenewapi_zero_to_one_auto_enable_clears_family_and_new_key() {
        let mut disabled = vec![
            json!("onenewapi"),
            json!("onenewapi@abc"),
            json!("onenewapi@other"),
            json!("claude"),
        ];
        apply_zero_to_one_enable(&mut disabled, "abc");
        assert_eq!(disabled, vec![json!("onenewapi@other"), json!("claude")]);
    }

    #[test]
    fn onenewapi_zero_to_one_does_not_add_the_new_key_to_disabled() {
        let mut disabled: Vec<Value> = vec![];
        apply_zero_to_one_enable(&mut disabled, "abc");
        assert!(disabled.is_empty());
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
        let patch = purge_from_config(
            &mut cfg,
            &["onenewapi@a1".into(), "onenewapi@a2".into()],
        );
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
        assert_eq!(*seen.borrow(), [("onenewapi@k".into(), "New · One".into())]);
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

// Cache/config tests need the app's real globals, so they only compile in the
// app crate's test build. The pure policy above runs in the parse-tests
// harness.
#[cfg(all(test, not(feature = "harness")))]
mod cache_tests {
    use super::effects;
    use super::*;
    use crate::providers::{Metric, Snapshot};
    use crate::snapshot_store::{CachedSnap, FailState};
    use crate::{alerts, fail_state, last_ok, persist_last_ok_at};
    use serde_json::json;
    use std::collections::HashMap;

    struct TempConfig {
        dir: std::path::PathBuf,
    }

    impl TempConfig {
        fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "pane-onenewapi-config-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }
    }

    impl Drop for TempConfig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct SnapCacheGuard(String);

    impl SnapCacheGuard {
        fn new(id: &str) -> Self {
            Self(id.to_string())
        }
    }

    impl Drop for SnapCacheGuard {
        fn drop(&mut self) {
            fail_state().lock().unwrap().remove(&self.0);
            last_ok().lock().unwrap().remove(&self.0);
        }
    }

    fn seed_onenewapi_cache(key_id: &str, name: &str) -> SnapCacheGuard {
        let id = format!("onenewapi@{key_id}");
        fail_state().lock().unwrap().insert(
            id.clone(),
            FailState {
                until_ms: i64::MAX,
                note: "benched".into(),
                rate_limited: false,
            },
        );
        last_ok().lock().unwrap().insert(
            id.clone(),
            CachedSnap {
                at: 42,
                snap: Snapshot::ok(
                    &id,
                    name,
                    None,
                    vec![Metric::text("Limit", "$10.00".into())],
                ),
            },
        );
        SnapCacheGuard::new(&id)
    }

    #[test]
    fn onenewapi_snapshot_cache_write_failure_is_reported() {
        let root =
            std::env::temp_dir().join(format!("pane-onenewapi-cache-fail-{}", std::process::id()));
        let _ = std::fs::remove_file(&root);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::write(&root, "not a directory").unwrap();
        let result = persist_last_ok_at(&root.join("last_snapshots.json"), &HashMap::new());
        let _ = std::fs::remove_file(&root);
        assert!(
            result.is_err(),
            "cache persistence errors must reach deletion cleanup"
        );
    }

    #[test]
    fn forget_provider_snapshot_clears_fail_state_and_last_ok() {
        let id = "onenewapi@ticket03-forget";
        let _guard = SnapCacheGuard::new(id);
        fail_state().lock().unwrap().insert(
            id.to_string(),
            FailState {
                until_ms: i64::MAX,
                note: "benched".into(),
                rate_limited: false,
            },
        );
        last_ok().lock().unwrap().insert(
            id.to_string(),
            CachedSnap {
                at: 1,
                snap: Snapshot::ok(
                    id,
                    "Panel · Old",
                    None,
                    vec![Metric::text("Limit", "$10.00".into())],
                ),
            },
        );
        crate::forget_provider_snapshot(id).unwrap();
        assert!(!fail_state().lock().unwrap().contains_key(id));
        assert!(!last_ok().lock().unwrap().contains_key(id));
    }

    #[test]
    fn rename_cached_snapshot_updates_name_only() {
        let id = "onenewapi@ticket03-rename";
        let _guard = SnapCacheGuard::new(id);
        fail_state().lock().unwrap().insert(
            id.to_string(),
            FailState {
                until_ms: i64::MAX,
                note: "benched".into(),
                rate_limited: false,
            },
        );
        last_ok().lock().unwrap().insert(
            id.to_string(),
            CachedSnap {
                at: 42,
                snap: Snapshot::ok(
                    id,
                    "Panel · Old",
                    None,
                    vec![Metric::text("Limit", "$10.00".into())],
                ),
            },
        );
        effects::rename_cached_snapshot(id, "Panel · New".into()).unwrap();
        let map = last_ok().lock().unwrap();
        let entry = map.get(id).unwrap();
        assert_eq!(entry.snap.name, "Panel · New");
        assert_eq!(entry.at, 42);
        assert_eq!(entry.snap.status, "ok");
        assert_eq!(entry.snap.metrics.len(), 1);
        assert_eq!(entry.snap.metrics[0].label, "Limit");
        assert_eq!(entry.snap.metrics[0].value.as_deref(), Some("$10.00"));
        drop(map);
        assert_eq!(
            fail_state().lock().unwrap().get(id).unwrap().note,
            "benched"
        );
    }

    #[test]
    fn onenewapi_cached_rename_write_failure_keeps_old_name() {
        let id = "onenewapi@ticket03-rename-fail";
        let mut map = HashMap::from([(
            id.to_string(),
            CachedSnap {
                at: 42,
                snap: Snapshot::ok(id, "Panel · Old", None, vec![]),
            },
        )]);
        let result = effects::rename_cached_snapshot_in(&mut map, id, "Panel · New".into(), |_| {
            Err("snapshot cache locked".into())
        });
        assert_eq!(result.unwrap_err(), "snapshot cache locked");
        assert_eq!(map.get(id).unwrap().snap.name, "Panel · Old");
    }

    #[test]
    fn onenewapi_multi_key_rename_write_failure_keeps_all_old_names() {
        let a = "onenewapi@ticket06-rename-a";
        let b = "onenewapi@ticket06-rename-b";
        let mut map = HashMap::from([
            (
                a.to_string(),
                CachedSnap {
                    at: 1,
                    snap: Snapshot::ok(a, "Old · One", None, vec![]),
                },
            ),
            (
                b.to_string(),
                CachedSnap {
                    at: 2,
                    snap: Snapshot::ok(b, "Old · Two", None, vec![]),
                },
            ),
        ]);
        let result = effects::rename_cached_snapshots_in(
            &mut map,
            &[
                (a.to_string(), "New · One".into()),
                (b.to_string(), "New · Two".into()),
            ],
            |_| Err("snapshot cache locked".into()),
        );
        assert_eq!(result.unwrap_err(), "snapshot cache locked");
        assert_eq!(map.get(a).unwrap().snap.name, "Old · One");
        assert_eq!(map.get(b).unwrap().snap.name, "Old · Two");
        assert_eq!(map.get(a).unwrap().at, 1);
        assert_eq!(map.get(b).unwrap().at, 2);
    }

    #[test]
    fn forget_onenewapi_key_ids_clears_listed_keys_only() {
        let _a = seed_onenewapi_cache("keep-a", "Panel · A");
        let _b = seed_onenewapi_cache("drop-b", "Panel · B");
        let _c = seed_onenewapi_cache("drop-c", "Panel · C");
        effects::forget_key_ids(["drop-b".into(), "drop-c".into()]).unwrap();
        assert!(last_ok().lock().unwrap().contains_key("onenewapi@keep-a"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@keep-a"));
        assert!(!last_ok().lock().unwrap().contains_key("onenewapi@drop-b"));
        assert!(!fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@drop-b"));
        assert!(!last_ok().lock().unwrap().contains_key("onenewapi@drop-c"));
        assert!(!fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@drop-c"));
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
    fn onenewapi_url_change_forgets_that_sites_keys() {
        let _a = seed_onenewapi_cache("site-a1", "Panel · One");
        let _b = seed_onenewapi_cache("site-a2", "Panel · Two");
        let _other = seed_onenewapi_cache("other-1", "Other · One");
        let previous = onenewapi_site(
            "site-a",
            "Panel",
            "http://127.0.0.1:1",
            &[("site-a1", "One"), ("site-a2", "Two")],
        );
        let updated = onenewapi_site(
            "site-a",
            "Panel",
            "http://127.0.0.1:2",
            &[("site-a1", "One"), ("site-a2", "Two")],
        );
        effects::forget_key_ids(updated.keys.iter().map(|key| key.id.clone())).unwrap();
        after_site_save(&previous, &updated, effects::rename_cached_snapshots).unwrap();
        assert!(!last_ok().lock().unwrap().contains_key("onenewapi@site-a1"));
        assert!(!last_ok().lock().unwrap().contains_key("onenewapi@site-a2"));
        assert!(!fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@site-a1"));
        assert!(last_ok().lock().unwrap().contains_key("onenewapi@other-1"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@other-1"));
    }

    #[test]
    fn onenewapi_name_change_renames_child_cache_without_clearing() {
        let _a = seed_onenewapi_cache("site-n1", "Old · One");
        let _b = seed_onenewapi_cache("site-n2", "Old · Two");
        let previous = onenewapi_site(
            "site-n",
            "Old",
            "http://127.0.0.1:1",
            &[("site-n1", "One"), ("site-n2", "Two")],
        );
        let updated = onenewapi_site(
            "site-n",
            "New",
            "http://127.0.0.1:1",
            &[("site-n1", "One"), ("site-n2", "Two")],
        );
        after_site_save(&previous, &updated, effects::rename_cached_snapshots).unwrap();
        let map = last_ok().lock().unwrap();
        assert_eq!(map.get("onenewapi@site-n1").unwrap().snap.name, "New · One");
        assert_eq!(map.get("onenewapi@site-n2").unwrap().snap.name, "New · Two");
        assert_eq!(map.get("onenewapi@site-n1").unwrap().at, 42);
        assert_eq!(map.get("onenewapi@site-n1").unwrap().snap.metrics.len(), 1);
        drop(map);
        assert_eq!(
            fail_state()
                .lock()
                .unwrap()
                .get("onenewapi@site-n1")
                .unwrap()
                .note,
            "benched"
        );
    }

    #[test]
    fn purge_onenewapi_cards_drops_one_key_cache_and_alerts() {
        let _keep = seed_onenewapi_cache("ticket07-keep", "Panel · Keep");
        let _drop = seed_onenewapi_cache("ticket07-drop", "Panel · Drop");
        let _other = seed_onenewapi_cache("ticket07-other", "Other · One");
        alerts::insert_state_for_test("onenewapi@ticket07-drop:Usage");
        alerts::insert_state_for_test("onenewapi@ticket07-keep:Usage");
        alerts::insert_state_for_test("onenewapi@ticket07-other:Usage");
        effects::purge_cards(&["ticket07-drop".into()]).unwrap();
        assert!(last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-keep"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-keep"));
        assert!(!last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-drop"));
        assert!(!fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-drop"));
        assert!(last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-other"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-other"));
        assert!(!alerts::has_state_for_test("onenewapi@ticket07-drop:Usage"));
        assert!(alerts::has_state_for_test("onenewapi@ticket07-keep:Usage"));
        assert!(alerts::has_state_for_test("onenewapi@ticket07-other:Usage"));
        alerts::forget_snapshot("onenewapi@ticket07-keep");
        alerts::forget_snapshot("onenewapi@ticket07-other");
    }

    #[test]
    fn purge_onenewapi_cards_config_save_failure_keeps_snapshots_and_alerts() {
        let _keep = seed_onenewapi_cache("ticket07-keep-cfg", "Panel · Keep");
        let _drop = seed_onenewapi_cache("ticket07-drop-cfg", "Panel · Drop");
        alerts::insert_state_for_test("onenewapi@ticket07-drop-cfg:Usage");
        alerts::insert_state_for_test("onenewapi@ticket07-keep-cfg:Usage");
        let result = effects::purge_cards_with(&["ticket07-drop-cfg".into()], |_| {
            Err("config locked".into())
        });
        assert_eq!(result.unwrap_err(), "config locked");
        assert!(last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-drop-cfg"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-drop-cfg"));
        assert!(last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-keep-cfg"));
        assert!(fail_state()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-keep-cfg"));
        assert!(alerts::has_state_for_test(
            "onenewapi@ticket07-drop-cfg:Usage"
        ));
        assert!(alerts::has_state_for_test(
            "onenewapi@ticket07-keep-cfg:Usage"
        ));
        alerts::forget_snapshot("onenewapi@ticket07-drop-cfg");
        alerts::forget_snapshot("onenewapi@ticket07-keep-cfg");
    }

    #[test]
    fn purge_restores_card_settings_when_cache_cleanup_fails() {
        let cfg = std::cell::RefCell::new(json!({
            "disabled": ["onenewapi@drop", "aihubmix"],
            "layout": {
                "providerOrder": ["onenewapi@drop", "aihubmix"],
                "providers": {
                    "onenewapi@drop": {"starred": ["Usage"]},
                    "aihubmix": {"starred": ["Usage"]}
                }
            },
            "pinned": {"provider": "onenewapi@drop", "metric": "Usage"},
            "trayProviders": ["onenewapi@drop", "aihubmix"]
        }));
        let original = cfg.borrow().clone();
        let _keep = seed_onenewapi_cache("keep", "Panel · Keep");
        let _drop = seed_onenewapi_cache("drop", "Panel · Drop");
        alerts::insert_state_for_test("onenewapi@drop:Usage");
        alerts::insert_state_for_test("onenewapi@keep:Usage");
        let result = purge_cards_coordinated(
            &["drop".into()],
            |ids| {
                let mut cfg = cfg.borrow_mut();
                let before = cfg.clone();
                let patch = purge_from_config(&mut cfg, ids);
                assert!(!patch.as_object().unwrap().is_empty());
                assert_ne!(*cfg, before);
                Ok(purge_restore_patch(&before, &patch))
            },
            |_| Err("cache locked".into()),
            |restore| {
                let mut cfg = cfg.borrow_mut();
                if let Some(obj) = restore.as_object() {
                    for (k, v) in obj {
                        cfg[k.clone()] = v.clone();
                    }
                }
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err(), "cache locked");
        assert_eq!(*cfg.borrow(), original);
        assert!(last_ok().lock().unwrap().contains_key("onenewapi@drop"));
        assert!(last_ok().lock().unwrap().contains_key("onenewapi@keep"));
        assert!(alerts::has_state_for_test("onenewapi@drop:Usage"));
        assert!(alerts::has_state_for_test("onenewapi@keep:Usage"));
        alerts::forget_snapshot("onenewapi@drop");
        alerts::forget_snapshot("onenewapi@keep");
    }

    #[test]
    fn purge_onenewapi_cards_drops_all_site_child_cache() {
        let _a1 = seed_onenewapi_cache("ticket07-a1", "Panel · One");
        let _a2 = seed_onenewapi_cache("ticket07-a2", "Panel · Two");
        let _b1 = seed_onenewapi_cache("ticket07-b1", "Other · One");
        alerts::insert_state_for_test("onenewapi@ticket07-a1:Usage");
        alerts::insert_state_for_test("onenewapi@ticket07-a2:Usage");
        alerts::insert_state_for_test("onenewapi@ticket07-b1:Usage");
        effects::purge_cards(&["ticket07-a1".into(), "ticket07-a2".into()]).unwrap();
        assert!(!last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-a1"));
        assert!(!last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-a2"));
        assert!(last_ok()
            .lock()
            .unwrap()
            .contains_key("onenewapi@ticket07-b1"));
        assert!(!alerts::has_state_for_test("onenewapi@ticket07-a1:Usage"));
        assert!(!alerts::has_state_for_test("onenewapi@ticket07-a2:Usage"));
        assert!(alerts::has_state_for_test("onenewapi@ticket07-b1:Usage"));
        alerts::forget_snapshot("onenewapi@ticket07-b1");
    }
}
