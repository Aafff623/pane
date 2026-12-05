use std::{collections::HashMap, sync::Mutex};

use serde_json::{json, Value};

use super::protocol::{self, Grant};
use crate::{limits, providers::Snapshot};

#[derive(Clone)]
enum Identity {
    Account(String),
    Relay { generation: u64, identity: String },
}

#[derive(Clone)]
struct Published {
    snapshot: Snapshot,
    identity: Identity,
    observed: i64,
}

static PUBLISHED: Mutex<Vec<Published>> = Mutex::new(Vec::new());

pub fn publish(
    snapshots: &[Snapshot],
    identities: &HashMap<String, String>,
    generations: &HashMap<String, u64>,
    relay_identities: &HashMap<String, String>,
) {
    let Ok(cache) = crate::last_ok().lock() else {
        return;
    };
    let rows = snapshots
        .iter()
        .filter_map(|snapshot| {
            if snapshot.status == "no_credentials" || snapshot.limited.is_some() {
                return None;
            }
            let identity = if let Some(generation) = generations.get(&snapshot.id) {
                Identity::Relay {
                    generation: *generation,
                    identity: relay_identities.get(&snapshot.id)?.clone(),
                }
            } else {
                Identity::Account(
                    identities
                        .get(&snapshot.id)
                        .filter(|key| !key.is_empty())?
                        .clone(),
                )
            };
            let cached = cache.get(&snapshot.id)?;
            let mut reading = cached.snap.clone();
            reading.stale = snapshot.status != "ok" || snapshot.stale || reading.stale;
            Some(Published {
                snapshot: reading,
                identity,
                observed: cached.at,
            })
        })
        .collect();
    drop(cache);
    if let Ok(mut published) = PUBLISHED.lock() {
        *published = rows;
    }
}

pub fn inventory() -> Result<Value, String> {
    let published = PUBLISHED
        .lock()
        .map_err(|_| "share_cache_unavailable")?
        .clone();
    let relay = if published
        .iter()
        .any(|entry| matches!(entry.identity, Identity::Relay { .. }))
    {
        let before = crate::providers::onenewapi::commands::mutation_generation();
        let cards =
            crate::providers::onenewapi::key_cards().map_err(|_| "share_cache_unavailable")?;
        let generations = crate::providers::onenewapi::commands::snapshot_generations(
            cards.iter().map(|card| card.id.clone()),
        );
        let entries = cards
            .iter()
            .map(|card| (card.id.clone(), relay_identity(card)))
            .collect::<HashMap<_, _>>();
        Some((before, entries, generations))
    } else {
        None
    };
    let _account = crate::account_lifecycle::mutation_lock()
        .lock()
        .map_err(|_| "share_accounts_unavailable")?;
    let cache = crate::last_ok()
        .lock()
        .map_err(|_| "share_cache_unavailable")?;
    let mut accounts = crate::account_index::managed_identities();
    let mut families = std::collections::HashSet::new();
    for entry in published.iter() {
        let family = crate::family_of(&entry.snapshot.id);
        if crate::provider_catalog::provider_definition(&family)
            .is_some_and(|provider| provider.supports_api_key)
            && families.insert(family.clone())
        {
            accounts.extend(crate::accounts::snapshot_identities(
                &family,
                &crate::accounts::load_accounts(&family),
            ));
        }
    }
    if let Some(identity) = crate::providers::claude::default_identity() {
        accounts.insert("claude".into(), identity);
    }
    if let Some((before, _, _)) = relay.as_ref() {
        if *before != crate::providers::onenewapi::commands::mutation_generation()
            || crate::providers::onenewapi::commands::active_mutations() != 0
        {
            return Err("share_cache_unavailable".into());
        }
    }
    let disabled =
        crate::effective_disabled_list(&crate::config_with_defaults(crate::load_config()));
    let rows: Vec<_> = published
        .iter()
        .filter(|entry| {
            let id = &entry.snapshot.id;
            !crate::card_is_disabled(id, &disabled)
                && cache.get(id).is_some_and(|cached| {
                    cached.at == entry.observed
                        && protocol::now().saturating_sub(cached.at)
                            < crate::snapshot_store::SNAPSHOT_CACHE_MS
                })
                && match &entry.identity {
                    Identity::Account(key) => accounts.get(id) == Some(key),
                    Identity::Relay {
                        generation,
                        identity,
                    } => relay
                        .as_ref()
                        .is_some_and(|(before, entries, generations)| {
                            *before == crate::providers::onenewapi::commands::mutation_generation()
                                && crate::providers::onenewapi::commands::active_mutations() == 0
                                && generations.get(id) == Some(generation)
                                && entries.get(id) == Some(identity)
                        }),
                }
        })
        .map(|entry| {
            let mut snapshot = entry.snapshot.clone();
            // The bare slot can refer to different accounts over time. Scope the
            // shared identity to the account that actually produced the reading.
            snapshot.id = match &entry.identity {
                Identity::Account(key) => format!("{}\0{key}", snapshot.id),
                Identity::Relay { identity, .. } => format!("{}\0{identity}", snapshot.id),
            };
            snapshot
        })
        .collect();
    let times = published
        .iter()
        .map(|entry| {
            let id = match &entry.identity {
                Identity::Account(key) => format!("{}\0{key}", entry.snapshot.id),
                Identity::Relay { identity, .. } => format!("{}\0{identity}", entry.snapshot.id),
            };
            (id, entry.observed)
        })
        .collect();
    let generated_at = chrono::Utc::now().to_rfc3339();
    let mut result = limits::limits_v2_payload(&rows, &generated_at, &times);
    if let Some(providers) = result["providers"].as_array_mut() {
        for provider in providers {
            let family = provider["providerFamily"]
                .as_str()
                .unwrap_or_default()
                .split('\0')
                .next()
                .unwrap_or_default();
            let product = crate::provider_catalog::provider_definition(family)
                .map(|entry| entry.display_name)
                .unwrap_or("AI");
            provider["providerFamily"] = json!(family);
            provider["productName"] = json!(product);
        }
    }
    Ok(result)
}

pub fn relay_identity(card: &crate::providers::onenewapi::KeyCard) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for value in [
        &card.origin,
        &card.api_key,
        card.access_token.as_deref().unwrap_or_default(),
        card.user_id.as_deref().unwrap_or_default(),
    ] {
        hash.update(value.len().to_le_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub fn project(inventory: &Value, grant: &Grant) -> Value {
    let mut rows = Vec::new();
    let providers: Vec<_> = inventory["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let group_key = |provider: &Value| {
        format!(
            "{}\0{}",
            provider["productName"].as_str().unwrap_or_default(),
            provider["plan"].as_str().unwrap_or_default()
        )
    };
    let mut group_counts = std::collections::HashMap::new();
    for provider in &providers {
        *group_counts.entry(group_key(provider)).or_insert(0usize) += 1;
    }
    let mut group_index = std::collections::HashMap::new();
    for provider in providers {
        let Some(account_key) = provider["accountKey"].as_str() else {
            continue;
        };
        let mut resources = Vec::new();
        for resource in provider["resources"].as_array().into_iter().flatten() {
            let Some(resource_id) = resource["resourceId"].as_str() else {
                continue;
            };
            let Some(index) = grant.pools.iter().position(|pool| {
                pool.account_key == account_key && pool.resource_id == resource_id
            }) else {
                continue;
            };
            let label = match resource["windowSeconds"].as_u64() {
                Some(18_000) => "5-hour quota".to_string(),
                Some(604_800) => "7-day quota".to_string(),
                Some(2_592_000..=2_678_400) => "30-day quota".to_string(),
                _ if resource["kind"] == "balance" => format!("Balance {}", index + 1),
                _ => format!("Quota {}", index + 1),
            };
            let mut row = json!({
                "resourceId": limits::stable_id("res", &format!("{}\0{resource_id}", grant.id)),
                "label": label,
            });
            for field in [
                "kind",
                "unit",
                "used",
                "limit",
                "remaining",
                "utilization",
                "resetsAt",
                "windowSeconds",
                "observedAt",
                "available",
                "estimated",
                "unlimited",
            ] {
                if let Some(value) = resource.get(field) {
                    row[field] = value.clone();
                }
            }
            resources.push(row);
        }
        if resources.is_empty() {
            continue;
        }
        let id = format!("{}\0{account_key}", grant.id);
        let key = group_key(provider);
        let ordinal = group_index.entry(key.clone()).or_insert(0usize);
        *ordinal += 1;
        let alias = if group_counts.get(&key).copied().unwrap_or(1) > 1 {
            let prefix: String = grant.alias.chars().take(34).collect();
            format!("{prefix} {}", *ordinal)
        } else {
            grant.alias.clone()
        };
        let mut row = json!({
            "providerId": limits::stable_id("provider", &id),
            "accountKey": limits::stable_id("account", &id),
            "accountLabel": alias,
            "resources": resources,
        });
        for field in [
            "providerFamily",
            "productName",
            "observedAt",
            "cacheState",
            "stale",
        ] {
            if let Some(value) = provider.get(field) {
                row[field] = value.clone();
            }
        }
        let plan = provider["plan"].as_str().unwrap_or_default();
        row["plan"] = match plan.to_ascii_lowercase().as_str() {
            "free" | "plus" | "pro" | "team" | "business" | "enterprise" | "max" | "ultra" => {
                json!(plan)
            }
            _ => Value::Null,
        };
        rows.push(row);
    }
    json!({
        "schema": limits::SCHEMA_V2,
        "generatedAt": inventory["generatedAt"],
        "providers": rows,
        "errors": [],
    })
}

pub fn preview(inventory: &Value, grant: &Grant) -> Value {
    let mut snapshot = project(inventory, grant);
    snapshot["shareSchema"] = json!(protocol::SCHEMA);
    snapshot
}
