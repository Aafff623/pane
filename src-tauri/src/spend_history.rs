//! Permanent per-day spend rollups.
//!
//! `spend.rs` rescans the recent log window. This module keeps those daily
//! facts so older spend remains queryable after a log ages out or an account
//! is archived. The merge is replacement based and therefore idempotent.

use chrono::{Duration, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::{Mutex, OnceLock};

const VERSION: u32 = 6;

/// How far back the ZCode scanner reads `model_usage`. Only days inside
/// this window can be re-merged after a migration clears them.
const ZCODE_SCAN_DAYS: i64 = 32;

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
struct ModelDay {
    cost: f64,
    tokens: f64,
    /// Priced from an observation that postdates the day (first-install
    /// backfill). v4 records default to false.
    #[serde(default)]
    estimated: bool,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
struct ProviderDay {
    cost: f64,
    tokens: f64,
    models: BTreeMap<String, ModelDay>,
}

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
struct HistoryFile {
    version: u32,
    /// YYYY-MM-DD -> provider id -> daily rollup.
    days: BTreeMap<String, BTreeMap<String, ProviderDay>>,
    /// YYYY-MM-DD -> provider id -> "native" | "all" | "mixed".
    /// Missing means a pre-v6 rollup whose WSL content cannot be known.
    #[serde(default)]
    scopes: BTreeMap<String, BTreeMap<String, String>>,
}

static STORE: OnceLock<Mutex<Result<HistoryFile, String>>> = OnceLock::new();

fn persist_path() -> std::path::PathBuf {
    crate::providers::config_dir().join("spend_history.json")
}

fn load_file() -> Result<HistoryFile, String> {
    let raw = match fs::read_to_string(persist_path()) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HistoryFile { version: VERSION, ..HistoryFile::default() });
        }
        Err(err) => return Err(format!("read spend history: {err}")),
    };
    let file: HistoryFile = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|err| format!("parse spend history: {err}"))?;
    migrate(file)
}

/// Version ladder. Each step drops only the cells whose provider's
/// accounting changed; the next scan re-merges corrected numbers for every
/// day the source still covers, and older days of that provider stay gone.
/// Other providers are untouched.
fn migrate(mut file: HistoryFile) -> Result<HistoryFile, String> {
    if file.version == 1 {
        // v1→v2: the zcode scanner stopped double-counting cache tokens
        // (its input column already contains them, ~1.96x inflation).
        for providers in file.days.values_mut() {
            providers.remove("zcode");
        }
        file.version = 2;
    }
    if file.version == 2 {
        // v2→v3: Claude's source switched to cc-switch's ledger (its proxy
        // records real tokens even where a relay zeroed the CLI logs —
        // the self-scan undercounted ~7-24x). Every stored claude cell is
        // replaced by the real numbers the next scan merges. New
        // cc-switch-only providers (mcode, …) need no clearing: their rows
        // are pure additions.
        for providers in file.days.values_mut() {
            providers.remove("claude");
            // Extra account cards (`claude@<fnv1a>`) stay: cc-switch's
            // session import only reads the default ~/.claude/projects, so
            // their self-scan accounting did not change — clearing them
            // would erase history nothing re-merges.
        }
        file.version = 3;
    }
    if file.version == 3 {
        // v3→v4: ZCode rows are now attributed to the provider that served
        // them. A stored zcode cell inside the scan window still contains
        // those routed tokens, and the next scan adds the family cells for
        // the same days — keeping both would count them twice. Clear only
        // the days the scan can re-merge; older zcode cells are history
        // nothing can rebuild, so they stay.
        let cutoff = Local::now().date_naive() - Duration::days(ZCODE_SCAN_DAYS);
        for (day, providers) in file.days.iter_mut() {
            let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else { continue };
            if date >= cutoff {
                providers.remove("zcode");
            }
        }
        file.version = 4;
    }
    if file.version == 4 {
        // v4→v5: per-model estimated flags. No cells are dropped — old
        // records simply default to false until a scan re-merges them.
        file.version = 5;
    }
    if file.version == 5 {
        // v5→v6: track whether a cell came from a Windows-only scan or a
        // WSL-union scan. Old cells have no source, so they stay unscoped
        // and a native-only scan must not overwrite them.
        file.version = 6;
    }
    file.days.retain(|_, providers| !providers.is_empty());
    if file.version != VERSION { return Err("unsupported spend history version".into()); }
    Ok(file)
}

fn store() -> &'static Mutex<Result<HistoryFile, String>> {
    STORE.get_or_init(|| Mutex::new(load_file()))
}

fn persist(file: &HistoryFile) -> Result<(), String> {
    let path = persist_path();
    let parent = path.parent().ok_or("missing spend history directory")?;
    fs::create_dir_all(parent).map_err(|err| format!("create spend history directory: {err}"))?;
    let bytes = serde_json::to_vec_pretty(file).map_err(|err| format!("encode spend history: {err}"))?;
    crate::state_file::write_bytes_atomic(&path, &bytes)
        .map_err(|err| format!("replace spend history: {err}"))
}

fn day_key(day_ce: i32) -> Option<String> {
    NaiveDate::from_num_days_from_ce_opt(day_ce).map(|d| d.format("%Y-%m-%d").to_string())
}

/// Providers whose cells can contain WSL log data: the direct scanners plus
/// the cards they feed through model routing. Other providers never read a
/// WSL root and can keep updating while WSL collection is off.
fn may_include_wsl(provider: &str) -> bool {
    matches!(
        provider,
        "claude" | "codex" | "copilot" | "minimax" | "aihubmix" | "kimi" | "moonshot" | "qwen"
    ) || provider.starts_with("claude@")
        || provider.starts_with("codex@")
}

fn merge_into_filtered(
    file: &mut HistoryFile,
    scope: &str,
    daily: &[crate::spend::ProviderDays],
    removed: &[String],
) {
    let mut grouped: BTreeMap<String, BTreeMap<String, BTreeMap<String, ModelDay>>> = BTreeMap::new();
    for provider in daily {
        if crate::config::id_matches_removed_family(&provider.id, removed) {
            continue;
        }
        let estimated: std::collections::HashSet<(i32, String)> = provider.estimated.iter().cloned().collect();
        for ((day_ce, model), (cost, tokens)) in &provider.days {
            let Some(day) = day_key(*day_ce) else { continue };
            grouped
                .entry(day)
                .or_default()
                .entry(provider.id.clone())
                .or_default()
                .insert(
                    model.clone(),
                    ModelDay {
                        cost: *cost,
                        tokens: *tokens,
                        estimated: estimated.contains(&(*day_ce, model.clone())),
                    },
                );
        }
    }

    for (day, providers) in grouped {
        let target = file.days.entry(day.clone()).or_default();
        let scopes = file.scopes.entry(day).or_default();
        for (provider, models) in providers {
            let old_scope = scopes.get(&provider).cloned();
            // A Windows-only scan cannot rebuild a rollup that may include
            // WSL (legacy cells are unscoped). Keep the old total rather than
            // silently replacing it with a partial one. Re-enabling WSL uses
            // scope "all" and overwrites normally.
            if scope == "native"
                && target.contains_key(&provider)
                && old_scope.as_deref() != Some("native")
                && may_include_wsl(&provider)
            {
                if old_scope.is_none() {
                    scopes.insert(provider, "mixed".into());
                }
                continue;
            }
            scopes.insert(provider.clone(), scope.into());
            let cell = target.entry(provider).or_default();
            cell.models = models;
            cell.cost = cell.models.values().map(|m| m.cost).sum();
            cell.tokens = cell.models.values().map(|m| m.tokens).sum();
        }
    }
    file.version = VERSION;
}

#[cfg(test)]
fn merge_into(file: &mut HistoryFile, scope: &str, daily: &[crate::spend::ProviderDays]) {
    merge_into_filtered(file, scope, daily, &[]);
}

/// Drop every cell and scope entry for a deleted provider family and its
/// `family@<fingerprint>` account cards.
fn remove_family_from(file: &mut HistoryFile, family: &str) {
    let prefix = format!("{family}@");
    for providers in file.days.values_mut() {
        providers.retain(|id, _| id != family && !id.starts_with(&prefix));
    }
    for scopes in file.scopes.values_mut() {
        scopes.retain(|id, _| id != family && !id.starts_with(&prefix));
    }
    file.days.retain(|_, providers| !providers.is_empty());
    let kept_days: HashSet<String> = file.days.keys().cloned().collect();
    file.scopes
        .retain(|day, scopes| !scopes.is_empty() && kept_days.contains(day));
}

/// Remove persisted spend history for a provider family and its account cards.
pub fn remove_family_history(family: &str) -> Result<(), String> {
    let mut state = store().lock().map_err(|_| "spend history lock poisoned")?;
    let file = state.as_mut().map_err(|err| err.clone())?;
    let mut next = file.clone();
    remove_family_from(&mut next, family);
    if next == *file {
        return Ok(());
    }
    persist(&next)?;
    *file = next;
    Ok(())
}

fn merge_with_removed(
    file: &mut HistoryFile,
    scope: &str,
    daily: &[crate::spend::ProviderDays],
    removed: &[String],
) {
    for family in removed {
        remove_family_from(file, family);
    }
    merge_into_filtered(file, scope, daily, removed);
}

/// Replace the cells present in this scan, while preserving providers/days
/// absent from it (for example a disabled provider or a failed Cursor fetch).
pub fn merge_daily(daily: &[crate::spend::ProviderDays], scope: &str) -> Result<(), String> {
    let removed = crate::config::current_removed_provider_families();
    if daily.is_empty() && removed.is_empty() { return Ok(()); }
    let mut state = store().lock().map_err(|_| "spend history lock poisoned")?;
    let file = state.as_mut().map_err(|err| err.clone())?;
    let mut next = file.clone();
    merge_with_removed(&mut next, scope, daily, &removed);
    persist(&next)?;
    *file = next;
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct RangeSpend {
    pub id: String,
    pub cost: f64,
    pub tokens: f64,
    pub active_days: u32,
    pub models: Vec<crate::spend::ModelSpend>,
    /// Days in this range with at least one estimated model price.
    #[serde(default)]
    pub estimated_days: u32,
}

/// Historical scanner aliases: the Kimi scanner switched its output id from
/// `kimi` to `moonshot`, and the ledger keeps both names' cells. Aggregation
/// folds them into one row (per day, max) so a rename never double-counts.
fn spend_alias(id: &str) -> &str {
    match id {
        "kimi" => "moonshot",
        other => other,
    }
}

/// T-0033: one scanner, two historical ids (kimi ⇄ moonshot). Fold aliases
/// WITHIN the day — the same day often holds identical cells under both
/// names, so the bigger cell wins (never the sum), and early kimi-only
/// days survive the rename. Shared by the aggregate and detail views.
fn fold_day_aliases<'a>(
    providers: &'a BTreeMap<String, ProviderDay>,
) -> BTreeMap<&'a str, &'a ProviderDay> {
    let mut day_cells: BTreeMap<&str, &ProviderDay> = BTreeMap::new();
    for (id, cell) in providers {
        let id = spend_alias(id);
        let take = day_cells.get(id).map_or(true, |prev| cell.tokens > prev.tokens);
        if take {
            day_cells.insert(id, cell);
        }
    }
    day_cells
}

fn range_from(file: &HistoryFile, range_days: Option<u32>, today: NaiveDate) -> Vec<RangeSpend> {
    let cutoff = range_days.map(|days| today - Duration::days(days.saturating_sub(1) as i64));
    let mut by_provider: BTreeMap<String, (f64, f64, u32, BTreeMap<String, (f64, f64)>, u32)> = BTreeMap::new();
    for (day_key, providers) in &file.days {
        let Ok(day) = NaiveDate::parse_from_str(day_key, "%Y-%m-%d") else { continue };
        if cutoff.is_some_and(|start| day < start || day > today) { continue; }
        for (id, cell) in fold_day_aliases(providers) {
            let entry = by_provider.entry(id.to_string()).or_default();
            entry.0 += cell.cost;
            entry.1 += cell.tokens;
            if cell.tokens > 0.0 || cell.cost > 0.004 { entry.2 += 1; }
            if cell.models.values().any(|m| m.estimated) { entry.4 += 1; }
            for (model, usage) in &cell.models {
                let model_total = entry.3.entry(model.clone()).or_default();
                model_total.0 += usage.cost;
                model_total.1 += usage.tokens;
            }
        }
    }
    by_provider
        .into_iter()
        .filter(|(_, (cost, tokens, _, _, _))| *cost > 0.004 || *tokens > 0.0)
        .map(|(id, (cost, tokens, active_days, models, estimated_days))| {
            let mut models: Vec<_> = models
                .into_iter()
                .map(|(model, (cost, tokens))| crate::spend::ModelSpend { model, cost, tokens, stored_cost: None, missing_pricing: false })
                .collect();
            models.sort_by(|a, b| b.cost.partial_cmp(&a.cost).unwrap_or(std::cmp::Ordering::Equal));
            models.truncate(20);
            RangeSpend { id, cost, tokens, active_days, models, estimated_days }
        })
        .collect()
}

/// `None` returns all retained history; `Some(n)` includes today and the
/// preceding n-1 calendar days.
pub fn range_spend(range_days: Option<u32>) -> Result<Vec<RangeSpend>, String> {
    let state = store().lock().map_err(|_| "spend history lock poisoned")?;
    let file = state.as_ref().map_err(|err| err.clone())?;
    Ok(range_from(file, range_days, Local::now().date_naive()))
}

#[derive(Serialize, Clone)]
pub struct DailyModelSpend {
    pub model: String,
    pub cost: f64,
    pub tokens: f64,
    #[serde(default)]
    pub estimated: bool,
}

#[derive(Serialize, Clone)]
pub struct DailySpendRow {
    pub day: String,
    pub id: String,
    pub cost: f64,
    pub tokens: f64,
    pub models: Vec<DailyModelSpend>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpendProjection {
    pub projected_total: f64,
    pub month_to_date: f64,
    pub median_daily: f64,
    pub remaining_days: u32,
    pub sample_days: u32,
    pub sample_span_days: u32,
}

/// Straight-line month projection from the median of the last seven
/// effective days (cost > $0.004; zero/unpriced days never enter). "Today"
/// is explicit so the function is deterministic and cross-month resets are
/// just a new `today`, not hidden state.
pub fn project_month_from_series(
    days: &[(NaiveDate, f64)],
    today: NaiveDate,
) -> Option<SpendProjection> {
    use chrono::Datelike;
    let month_start = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;
    let lookback = today - Duration::days(30);
    let month_to_date: f64 = days
        .iter()
        .filter(|(day, _)| *day >= month_start && *day <= today)
        .map(|(_, cost)| cost)
        .sum();
    let mut sample: Vec<(NaiveDate, f64)> = days
        .iter()
        .filter(|(day, cost)| *day >= lookback && *day <= today && *cost > 0.004)
        .copied()
        .collect();
    sample.sort_by_key(|(day, _)| *day);
    sample.dedup_by_key(|(day, _)| *day);
    if sample.len() < 3 {
        return None;
    }
    let recent: Vec<f64> = sample.iter().rev().take(7).map(|(_, cost)| *cost).collect();
    if recent.len() < 3 {
        return None;
    }
    let mut sorted = recent.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = if sorted.len() % 2 == 0 {
        (sorted[sorted.len() / 2 - 1] + sorted[sorted.len() / 2]) / 2.0
    } else {
        sorted[sorted.len() / 2]
    };
    let (next_year, next_month) = if today.month() == 12 {
        (today.year() + 1, 1)
    } else {
        (today.year(), today.month() + 1)
    };
    let next_month = NaiveDate::from_ymd_opt(next_year, next_month, 1)?;
    // Calendar days after today (today is already partly in month_to_date).
    let remaining_days = (next_month - month_start).num_days() - today.day() as i64;
    if remaining_days <= 0 || !median.is_finite() {
        return None;
    }
    let span = (sample[sample.len() - 1].0 - sample[0].0).num_days() + 1;
    Some(SpendProjection {
        projected_total: month_to_date + median * remaining_days as f64,
        month_to_date,
        median_daily: median,
        remaining_days: remaining_days as u32,
        sample_days: recent.len() as u32,
        sample_span_days: span.max(1) as u32,
    })
}

pub fn month_projection() -> Result<Option<SpendProjection>, String> {
    let rows = daily_spend(Some(31))?;
    let mut by_day: BTreeMap<String, f64> = BTreeMap::new();
    for row in rows {
        *by_day.entry(row.day).or_default() += row.cost;
    }
    let series: Vec<(NaiveDate, f64)> = by_day
        .into_iter()
        .filter_map(|(day, cost)| {
            NaiveDate::parse_from_str(&day, "%Y-%m-%d")
                .ok()
                .map(|date| (date, cost))
        })
        .collect();
    Ok(project_month_from_series(&series, Local::now().date_naive()))
}

/// Day/provider/model grain for the spend-detail heatmap. Read-only, served
/// from the same cached store the merger keeps fresh.
pub fn daily_spend(range_days: Option<u32>) -> Result<Vec<DailySpendRow>, String> {
    let state = store().lock().map_err(|_| "spend history lock poisoned")?;
    let file = state.as_ref().map_err(|err| err.clone())?;
    Ok(daily_rows_from(file, range_days, Local::now().date_naive()))
}

fn daily_rows_from(file: &HistoryFile, range_days: Option<u32>, today: NaiveDate) -> Vec<DailySpendRow> {
    let cutoff = range_days.map(|days| today - Duration::days(days.saturating_sub(1) as i64));
    let mut rows = Vec::new();
    for (day, providers) in &file.days {
        let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else { continue };
        if cutoff.is_some_and(|start| date < start || date > today) { continue; }
        // The same alias fold as the aggregate view — the heatmap never
        // shows kimi + moonshot as a double spend.
        for (id, cell) in fold_day_aliases(providers) {
            let mut models: Vec<DailyModelSpend> = cell
                .models
                .iter()
                .map(|(model, usage)| DailyModelSpend {
                    model: model.clone(),
                    cost: usage.cost,
                    tokens: usage.tokens,
                    estimated: usage.estimated,
                })
                .filter(|usage| usage.cost > 0.0 || usage.tokens > 0.0)
                .collect();
            models.sort_by(|a, b| b.tokens.total_cmp(&a.tokens));
            if cell.cost <= 0.0 && cell.tokens <= 0.0 && models.is_empty() {
                continue;
            }
            rows.push(DailySpendRow {
                day: day.clone(),
                id: id.to_string(),
                cost: cell.cost,
                tokens: cell.tokens,
                models,
            });
        }
    }
    rows.sort_by(|a, b| a.day.cmp(&b.day).then_with(|| b.tokens.total_cmp(&a.tokens)));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Datelike;
    use std::collections::HashMap;

    fn days(day: NaiveDate, id: &str, model: &str, cost: f64, tokens: f64) -> crate::spend::ProviderDays {
        let mut data = HashMap::new();
        data.insert((day.num_days_from_ce(), model.to_string()), (cost, tokens));
        crate::spend::ProviderDays {
            id: id.to_string(),
            name: id.to_string(),
            days: data,
            estimated: std::collections::HashSet::new(),
        }
    }

    // ── T-0033: kimi ⇄ moonshot alias folding ─────────────────────────────

    #[test]
    #[ignore = "real-machine anchor: reads this machine's spend_history.json"]
    fn real_history_has_no_kimi_row() {
        let all = range_spend(None).unwrap_or_default();
        let ids: Vec<&str> = all.iter().map(|r| r.id.as_str()).collect();
        assert!(!ids.contains(&"kimi"), "kimi row survived the fold: {ids:?}");
        assert!(ids.contains(&"moonshot"), "moonshot row missing: {ids:?}");
    }

    /// Same day under both historical ids → ONE row (max, never the sum);
    /// an early kimi-only day survives the rename.
    #[test]
    fn range_from_folds_kimi_alias_per_day() {
        let mut days: BTreeMap<String, BTreeMap<String, ProviderDay>> = BTreeMap::new();
        let cell = |tokens: f64| ProviderDay {
            cost: tokens / 1e6,
            tokens,
            models: BTreeMap::new(),
        };
        // 2026-09-01: both names carry the same 2,389,931 (the rename dup).
        let mut day1 = BTreeMap::new();
        day1.insert("kimi".to_string(), cell(2_389_931.0));
        day1.insert("moonshot".to_string(), cell(2_389_931.0));
        days.insert("2026-09-01".to_string(), day1);
        // 2026-08-31: only the old name (pre-rename history).
        let mut day2 = BTreeMap::new();
        day2.insert("kimi".to_string(), cell(52_811_343.0));
        days.insert("2026-08-31".to_string(), day2);
        let file = HistoryFile { version: VERSION, days, ..HistoryFile::default() };
        let today = NaiveDate::from_ymd_opt(2026, 9, 2).unwrap();
        let rows = range_from(&file, None, today);
        assert_eq!(rows.len(), 1, "kimi and moonshot must fold into one row");
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["moonshot"], "unexpected rows: {ids:?}");
        assert_eq!(rows[0].id, "moonshot");
        // 2,389,931 (not doubled) + 52,811,343 (renamed day survives).
        assert_eq!(rows[0].tokens, 2_389_931.0 + 52_811_343.0);
        assert_eq!(rows[0].active_days, 2);
    }

    /// The heatmap endpoint folds the same alias: one row per day, and the
    /// pre-rename day keeps the moonshot id (T-0033 fixed the aggregate
    /// view only; this locks the detail view to the same rule).
    #[test]
    fn daily_rows_from_folds_kimi_alias_per_day() {
        let mut days: BTreeMap<String, BTreeMap<String, ProviderDay>> = BTreeMap::new();
        let cell = |tokens: f64| ProviderDay {
            cost: tokens / 1e6,
            tokens,
            models: BTreeMap::new(),
        };
        let mut day1 = BTreeMap::new();
        day1.insert("kimi".to_string(), cell(2_389_931.0));
        day1.insert("moonshot".to_string(), cell(2_389_931.0));
        days.insert("2026-09-01".to_string(), day1);
        let mut day2 = BTreeMap::new();
        day2.insert("kimi".to_string(), cell(52_811_343.0));
        days.insert("2026-08-31".to_string(), day2);
        let file = HistoryFile { version: VERSION, days, ..HistoryFile::default() };
        let today = NaiveDate::from_ymd_opt(2026, 9, 2).unwrap();
        let rows = daily_rows_from(&file, None, today);
        assert_eq!(rows.len(), 2, "two days, one row each — no kimi duplicate");
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["moonshot", "moonshot"], "ids: {ids:?}");
        let sep1 = rows.iter().find(|r| r.day == "2026-09-01").expect("rename-dup day");
        let aug31 = rows.iter().find(|r| r.day == "2026-08-31").expect("pre-rename day survives");
        assert_eq!(sep1.tokens, 2_389_931.0, "same-day dup must not double");
        assert_eq!(aug31.tokens, 52_811_343.0);
    }

    #[test]
    fn merge_is_idempotent() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let input = vec![days(today, "a", "m", 1.0, 10.0)];
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &input);
        let once = file.clone();
        merge_into(&mut file, "all", &input);
        assert_eq!(file, once);
    }

    #[test]
    fn native_scan_preserves_a_possible_wsl_mixed_cell() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[days(today, "claude", "m", 10.0, 100.0)]);
        // A v5 rollup had no source. Treat it as mixed rather than letting a
        // Windows-only scan replace it with a partial total.
        file.scopes.clear();
        merge_into(&mut file, "native", &[days(today, "claude", "m", 3.0, 30.0)]);
        assert_eq!(file.days["2026-10-01"]["claude"].tokens, 100.0);
        assert_eq!(file.days["2026-10-01"]["claude"].cost, 10.0);
        assert_eq!(file.scopes["2026-10-01"]["claude"], "mixed");
    }

    #[test]
    fn native_scan_updates_providers_that_never_read_wsl() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[days(today, "zcode", "m", 10.0, 100.0)]);
        file.scopes.clear();
        merge_into(&mut file, "native", &[days(today, "zcode", "m", 3.0, 30.0)]);
        assert_eq!(file.days["2026-10-01"]["zcode"].tokens, 30.0);
        assert_eq!(file.scopes["2026-10-01"]["zcode"], "native");
    }

    #[test]
    fn native_scan_updates_its_own_cells_normally() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "native", &[days(today, "codex", "m", 1.0, 10.0)]);
        merge_into(&mut file, "native", &[days(today, "codex", "m", 3.0, 30.0)]);
        assert_eq!(file.days["2026-10-01"]["codex"].tokens, 30.0);
        assert_eq!(file.scopes["2026-10-01"]["codex"], "native");
    }

    #[test]
    fn reenabling_wsl_replaces_mixed_history_without_double_counting() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[days(today, "claude", "m", 10.0, 100.0)]);
        file.scopes.clear();
        merge_into(&mut file, "native", &[days(today, "claude", "m", 3.0, 30.0)]);
        merge_into(&mut file, "all", &[days(today, "claude", "m", 12.0, 120.0)]);
        assert_eq!(file.days["2026-10-01"]["claude"].tokens, 120.0);
        assert_eq!(file.scopes["2026-10-01"]["claude"], "all");
    }

    #[test]
    fn merge_replaces_cell_keeps_others() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[days(today, "a", "m", 1.0, 10.0), days(today, "b", "m", 2.0, 20.0)]);
        merge_into(&mut file, "all", &[days(today, "a", "m", 3.0, 30.0)]);
        let row = &file.days["2026-10-01"];
        assert_eq!(row["a"].cost, 3.0);
        assert_eq!(row["b"].cost, 2.0);
    }

    #[test]
    fn remove_family_from_drops_family_and_account_cells_only() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[
            days(today, "claude", "m", 1.0, 10.0),
            days(today, "claude@abc", "m", 2.0, 20.0),
            days(today, "claude-desktop", "m", 3.0, 30.0),
            days(today - Duration::days(1), "claude", "m", 4.0, 40.0),
        ]);
        remove_family_from(&mut file, "claude");
        assert!(!file.days["2026-10-01"].contains_key("claude"));
        assert!(!file.days["2026-10-01"].contains_key("claude@abc"));
        assert!(file.days["2026-10-01"].contains_key("claude-desktop"));
        assert!(!file.scopes["2026-10-01"].contains_key("claude"));
        assert!(!file.scopes["2026-10-01"].contains_key("claude@abc"));
        assert!(!file.days.contains_key("2026-09-30"), "empty day collapses");
        assert!(!file.scopes.contains_key("2026-09-30"));
    }

    #[test]
    fn merge_skips_removed_families_and_purges_existing_cells() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[
            days(today, "claude", "m", 1.0, 10.0),
            days(today, "claude@abc", "m", 2.0, 20.0),
            days(today, "codex", "m", 3.0, 30.0),
        ]);
        let removed = vec!["claude".to_string()];
        merge_with_removed(&mut file, "all", &[
            days(today, "claude", "m", 9.0, 90.0),
            days(today, "claude@def", "m", 9.0, 90.0),
            days(today, "codex", "m", 4.0, 40.0),
        ], &removed);
        assert!(!file.days["2026-10-01"].contains_key("claude"));
        assert!(!file.days["2026-10-01"].contains_key("claude@abc"));
        assert!(!file.days["2026-10-01"].contains_key("claude@def"));
        assert_eq!(file.days["2026-10-01"]["codex"].tokens, 40.0);
    }

    #[test]
    fn replacing_a_day_removes_old_models_and_retains_older_days() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let old = today - Duration::days(80);
        let mut file = HistoryFile::default();
        let mut input = days(today, "a", "old", 1.0, 10.0);
        input.days.insert((today.num_days_from_ce(), "second".into()), (2.0, 20.0));
        merge_into(&mut file, "all", &[input, days(old, "a", "old", 4.0, 40.0)]);
        assert_eq!(file.days["2026-10-01"]["a"].models.len(), 2);
        merge_into(&mut file, "all", &[days(today, "a", "new", 3.0, 30.0)]);
        let current = &file.days["2026-10-01"]["a"];
        assert_eq!(current.models.len(), 1);
        assert!(current.models.contains_key("new"));
        assert_eq!(range_from(&file, None, today)[0].cost, 7.0);
    }

    #[test]
    fn empty_or_missing_scan_does_not_erase_history() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile::default();
        merge_into(&mut file, "all", &[days(today, "archived@id", "m", 0.0, 100.0)]);
        let before = file.clone();
        merge_into(&mut file, "all", &[]);
        assert_eq!(file, before);
        let result = range_from(&file, None, today);
        assert_eq!(result[0].tokens, 100.0);
        assert_eq!(result[0].active_days, 1);
    }

    #[test]
    fn range_spend_filters_and_counts_active_days() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        merge_into(&mut file, "all", &[
            days(today - Duration::days(2), "a", "m", 1.0, 10.0),
            days(today - Duration::days(1), "a", "m", 2.0, 20.0),
            days(today, "a", "m", 3.0, 30.0),
        ]);
        let recent = range_from(&file, Some(2), today);
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].cost, 5.0);
        assert_eq!(recent[0].tokens, 50.0);
        assert_eq!(recent[0].active_days, 2);
        assert_eq!(range_from(&file, None, today)[0].cost, 6.0);
    }

    #[test]
    fn daily_rows_expose_models_and_respect_cutoff() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 5).unwrap();
        let mut file = HistoryFile::default();
        merge_into(&mut file, "all", &[
            days(today, "zcode", "GLM-5.3", 1.0, 30.0),
            days(today, "zcode", "glm-5.3-flash", 0.5, 10.0),
            days(today - Duration::days(40), "old", "m", 9.0, 90.0),
        ]);
        // Same day+provider collapses into one row; models sort by tokens.
        let rows30 = daily_rows_from(&file, Some(30), today);
        assert_eq!(rows30.len(), 1);
        assert_eq!(rows30[0].id, "zcode");
        assert_eq!(rows30[0].models.len(), 2);
        assert_eq!(rows30[0].models[0].model, "GLM-5.3");
        // No cutoff keeps the aged day, day-ascending.
        let all = daily_rows_from(&file, None, today);
        assert_eq!(all.len(), 2);
        assert!(all[0].day < all[1].day);
    }

    #[test]
    fn daily_rows_skip_all_zero_cells() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 5).unwrap();
        let mut file = HistoryFile::default();
        merge_into(&mut file, "all", &[days(today, "ghost", "m", 0.0, 0.0)]);
        assert!(daily_rows_from(&file, None, today).is_empty());
    }

    // ---- Version migrations -----------------------------------------------

    fn cell(cost: f64, tokens: f64) -> ProviderDay {
        ProviderDay { cost, tokens, models: BTreeMap::new() }
    }

    #[test]
    fn v2_migration_clears_claude_and_keeps_other_providers() {
        let mut file = HistoryFile { version: 2, ..HistoryFile::default() };
        file.days.insert("2026-10-01".to_string(), BTreeMap::from([
            ("claude".to_string(), cell(1.0, 10.0)),
            ("codex".to_string(), cell(2.0, 20.0)),
        ]));
        // A day holding only claude cells collapses with them.
        file.days.insert("2026-09-30".to_string(), BTreeMap::from([
            ("claude".to_string(), cell(3.0, 30.0)),
        ]));
        let file = migrate(file).unwrap();
        assert_eq!(file.version, VERSION);
        let day = &file.days["2026-10-01"];
        assert!(!day.contains_key("claude"));
        assert_eq!(day["codex"].cost, 2.0);
        assert!(!file.days.contains_key("2026-09-30"));
    }

    #[test]
    fn v1_migration_cascades_through_v4() {
        let mut file = HistoryFile { version: 1, ..HistoryFile::default() };
        file.days.insert("2026-10-01".to_string(), BTreeMap::from([
            ("zcode".to_string(), cell(1.0, 10.0)),
            ("claude".to_string(), cell(2.0, 20.0)),
            ("kimi".to_string(), cell(3.0, 30.0)),
        ]));
        let file = migrate(file).unwrap();
        assert_eq!(file.version, VERSION);
        let day = &file.days["2026-10-01"];
        assert!(!day.contains_key("zcode"));
        assert!(!day.contains_key("claude"));
        assert_eq!(day["kimi"].cost, 3.0);
    }

    #[test]
    fn v3_to_v4_clears_scanned_zcode_days_only() {
        let today = Local::now().date_naive();
        let recent = today - Duration::days(3);
        let stale = today - Duration::days(ZCODE_SCAN_DAYS + 10);
        let mut file = HistoryFile { version: 3, ..HistoryFile::default() };
        file.days.insert(recent.format("%Y-%m-%d").to_string(), BTreeMap::from([
            ("zcode".to_string(), cell(1.0, 10.0)),
            ("claude".to_string(), cell(2.0, 20.0)),
        ]));
        file.days.insert(stale.format("%Y-%m-%d").to_string(), BTreeMap::from([
            ("zcode".to_string(), cell(3.0, 30.0)),
        ]));
        let file = migrate(file).unwrap();
        assert_eq!(file.version, VERSION);
        let day = &file.days[&recent.format("%Y-%m-%d").to_string()];
        assert!(!day.contains_key("zcode"), "recent zcode cell must be re-merged, not kept");
        assert_eq!(day["claude"].cost, 2.0);
        assert!(file.days[&stale.format("%Y-%m-%d").to_string()].contains_key("zcode"));
    }

    #[test]
    fn month_projection_uses_median_and_skips_idle_days() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 26).unwrap();
        let mut series = Vec::new();
        for offset in 1..=6 {
            series.push((today - Duration::days(offset), 1.0));
        }
        series.push((today - Duration::days(7), 50.0));
        // An idle day and a zero-cost day never enter the sample.
        series.push((today - Duration::days(8), 0.0));
        let projection = project_month_from_series(&series, today).unwrap();
        assert_eq!(projection.sample_days, 7);
        assert!((projection.median_daily - 1.0).abs() < 1e-9);
        assert_eq!(projection.remaining_days, 5);
        assert!((projection.month_to_date - 56.0).abs() < 1e-9);
        assert!((projection.projected_total - 61.0).abs() < 1e-9);

        let sparse = &series[..2];
        assert!(project_month_from_series(sparse, today).is_none());
        let last_day = NaiveDate::from_ymd_opt(2026, 10, 31).unwrap();
        assert!(project_month_from_series(&series, last_day).is_none());
    }

    #[test]
    fn even_sample_takes_the_middle_average() {
        let today = NaiveDate::from_ymd_opt(2026, 10, 10).unwrap();
        let series: Vec<(NaiveDate, f64)> = [1.0, 3.0]
            .into_iter()
            .enumerate()
            .map(|(index, cost)| (today - Duration::days(index as i64 + 1), cost))
            .collect();
        // Only two effective days → no projection.
        assert!(project_month_from_series(&series, today).is_none());
        let four: Vec<(NaiveDate, f64)> = [1.0, 2.0, 3.0, 4.0]
            .into_iter()
            .enumerate()
            .map(|(index, cost)| (today - Duration::days(index as i64 + 1), cost))
            .collect();
        let projection = project_month_from_series(&four, today).unwrap();
        assert!((projection.median_daily - 2.5).abs() < 1e-9);
    }

    #[test]
    fn current_version_loads_untouched_future_version_errors() {
        let mut file = HistoryFile { version: VERSION, ..HistoryFile::default() };
        file.days.insert("2026-10-01".to_string(), BTreeMap::from([
            ("claude".to_string(), cell(1.0, 10.0)),
        ]));
        let file = migrate(file).unwrap();
        assert!(file.days["2026-10-01"].contains_key("claude"));
        let future = HistoryFile { version: VERSION + 1, ..HistoryFile::default() };
        assert!(migrate(future).is_err());
    }
}
