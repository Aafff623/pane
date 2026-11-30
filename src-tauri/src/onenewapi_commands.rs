//! Tauri commands and application-side cache coordination for One/New API.

use crate::providers::onenewapi::commands::*;
use serde_json::{json, Value};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Effects: cache, config and alerts. App-only.
// ---------------------------------------------------------------------------

mod effects {
    use super::*;
    use crate::providers::onenewapi::SiteDto;
    use crate::snapshot_store::CachedSnap;

    pub(crate) fn forget_card_ids(
        card_ids: impl IntoIterator<Item = String>,
    ) -> Result<(), String> {
        let ids: Vec<String> = card_ids.into_iter().collect();
        crate::forget_provider_snapshots(&snapshot_ids(&ids))
    }

    pub(crate) fn after_site_update(previous: &SiteDto, site: &SiteDto) -> Result<(), String> {
        if site.base_url != previous.base_url {
            forget_card_ids(site_ids(previous))
        } else {
            after_site_save(previous, site, rename_cached_snapshots)
        }
    }

    pub(crate) fn after_site_auth(previous: &SiteDto, site: &SiteDto) -> Result<(), String> {
        if previous.has_token_only_card() && !site.has_token_only_card() {
            purge_cards(std::slice::from_ref(&previous.id))
        } else {
            forget_card_ids(site_ids(previous))
        }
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
        purge_cards_and_forget(key_ids, &[])
    }

    pub(crate) fn purge_cards_and_forget(
        key_ids: &[String],
        more_cache_ids: &[String],
    ) -> Result<(), String> {
        purge_cards_coordinated(
            key_ids,
            persist_config_purge,
            |ids| forget_card_ids(ids.iter().chain(more_cache_ids).cloned()),
            restore_config_purge,
        )
    }

    #[cfg(test)]
    pub(crate) fn purge_cards_with(
        key_ids: &[String],
        persist_config: impl FnOnce(&[String]) -> Result<(), String>,
    ) -> Result<(), String> {
        purge_cards_coordinated(
            key_ids,
            |ids| persist_config(ids).map(|()| json!({})),
            |ids| forget_card_ids(ids.iter().cloned()),
            |_| Ok(()),
        )
    }

    pub(crate) fn rename_cached_snapshot(id: &str, new_name: String) -> Result<(), String> {
        rename_cached_snapshots(&[(id.to_string(), new_name)])
    }

    pub(crate) fn rename_cached_snapshots(renames: &[(String, String)]) -> Result<(), String> {
        let mut map = crate::last_ok().lock().unwrap_or_else(|e| e.into_inner());
        rename_cached_snapshots_in(&mut map, renames, crate::persist_last_ok)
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

mod tauri_commands {
    use super::effects;
    use super::site_ids;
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
        let (verified_base_url, display) = match base_url {
            Some(raw) if onenewapi::normalize_site_url(&raw)? != previous.base_url => {
                let (dto, display) = onenewapi::probe_site_display(raw).await?;
                (Some(dto.base_url), Some(display))
            }
            _ => (None, None),
        };
        onenewapi::update_site_consistently(
            id,
            name,
            verified_base_url,
            display,
            effects::after_site_update,
        )
    }

    #[tauri::command]
    pub(crate) fn onenewapi_delete_site(id: String) -> Result<(), String> {
        onenewapi::delete_site_consistently(id, |site| effects::purge_cards(&site_ids(site)))
    }

    #[tauri::command]
    pub(crate) fn onenewapi_set_site_access_token(
        site_id: String,
        access_token: Option<String>,
        user_id: Option<String>,
    ) -> Result<onenewapi::SiteDto, String> {
        onenewapi::set_site_access_token_consistently(
            site_id,
            access_token,
            user_id,
            effects::after_site_auth,
        )
    }

    #[tauri::command]
    pub(crate) fn onenewapi_create_key(
        site_id: String,
        label: String,
        api_key: String,
    ) -> Result<onenewapi::CreatedKey, String> {
        onenewapi::create_key_consistently(site_id, label, api_key, |previous, _| {
            if previous.has_token_only_card() {
                effects::purge_cards(std::slice::from_ref(&previous.id))?;
            }
            Ok(())
        })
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
        onenewapi::update_key_consistently(
            site_id,
            key_id.clone(),
            label,
            api_key,
            |previous, site| {
                if previous.has_token_only_card() && !site.has_token_only_card() {
                    effects::purge_cards_and_forget(
                        std::slice::from_ref(&site.id),
                        std::slice::from_ref(&key_id),
                    )?;
                } else if rotated {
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
        let cleanup_key_id = key_id.clone();
        onenewapi::delete_key_consistently(site_id, key_id, || {
            effects::purge_cards(&[cleanup_key_id])
        })
    }
}

pub(crate) use tauri_commands::*;

#[cfg(test)]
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
        let result = effects::rename_cached_snapshots_in(
            &mut map,
            &[(id.into(), "Panel · New".into())],
            |_| Err("snapshot cache locked".into()),
        );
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
        effects::forget_card_ids(["drop-b".into(), "drop-c".into()]).unwrap();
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
        effects::after_site_update(&previous, &updated).unwrap();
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
        effects::after_site_update(&previous, &updated).unwrap();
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
    fn token_only_site_cache_follows_rename_rotation_and_removal() {
        let key = "token-only-cache-test";
        let id = format!("onenewapi@{key}");
        let mut original = onenewapi_site(key, "Panel", "https://panel.example", &[]);
        original.has_access_token = true;
        original.user_id = "42".into();
        let mut renamed = original.clone();
        renamed.name = "Renamed".into();
        let _guard = seed_onenewapi_cache(key, "Panel");

        effects::after_site_update(&original, &renamed).unwrap();
        assert_eq!(last_ok().lock().unwrap()[&id].snap.name, "Renamed");
        effects::after_site_auth(&renamed, &renamed).unwrap();
        assert!(!last_ok().lock().unwrap().contains_key(&id));

        let _guard = seed_onenewapi_cache(key, "Renamed");
        let mut cleared = renamed.clone();
        cleared.has_access_token = false;
        effects::after_site_auth(&renamed, &cleared).unwrap();
        assert!(!last_ok().lock().unwrap().contains_key(&id));

        let _guard = seed_onenewapi_cache(key, "Renamed");
        effects::purge_cards(&site_ids(&renamed)).unwrap();
        assert!(!last_ok().lock().unwrap().contains_key(&id));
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
