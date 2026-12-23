//! Peak/off-peak time-of-use pricing rules (forward-only from 2026-08-17).
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/proxy/usage/peak_pricing.rs`
//! and vendor pricing pages:
//!   - DeepSeek: https://api-docs.deepseek.com/quick_start/pricing
//!   - Alibaba Cloud Model Studio: https://help.aliyun.com/zh/model-studio/model-pricing
//!   - MiniMax: https://platform.minimax.io/docs/guides/pricing-paygo
//!   - Ollama Cloud: https://ollama.com/pricing
//!   - Command Code: https://commandcode.ai/docs/resources/pricing-limits
//!   - OpenCode Go: https://opencode.ai/console/go#pricing
//!   - 2027 CN statutory holidays: https://www.gov.cn/zhengce/content/202611/content_7085101.htm
//!
//! Only vendors with uniform documented peak/off-peak pricing default to ON.
//! Requests before [`STARTED_AT_MS`] never receive a peak/off-peak adjustment,
//! preserving historical bills untouched. Adjustments apply only to the
//! per-event price copy and never mutate immutable `pricing_timeline` pins.

use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc, Weekday};

use crate::pricing::Price;

/// Beijing time 2026-08-17 00:00:00 (UTC 2026-08-16 16:00:00).
pub const STARTED_AT_MS: i64 = 1_786_896_000_000;

/// Weekday Chinese statutory holidays (after peak pricing began).
/// Weekend make-up workdays are already off-peak and need not be listed.
/// Years not listed fall back to weekday-only evaluation.
#[rustfmt::skip]
const CN_WEEKDAY_HOLIDAYS: &[(i32, u32, u32)] = &[
    // 2026 (post 2026-08-17)
    (2026, 9, 25),
    (2026, 10, 1), (2026, 10, 2), (2026, 10, 5), (2026, 10, 6), (2026, 10, 7),
    // 2027 (gov.cn announcement)
    (2027, 1, 1),
    (2027, 2, 5), (2027, 2, 8), (2027, 2, 9), (2027, 2, 10), (2027, 2, 11), (2027, 2, 12),
    (2027, 4, 5),
    (2027, 5, 3), (2027, 5, 4), (2027, 5, 5),
    (2027, 6, 9),
    (2027, 9, 15),
    (2027, 10, 1), (2027, 10, 4), (2027, 10, 5), (2027, 10, 6), (2027, 10, 7),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeakTier {
    Peak,
    OffPeak,
}

impl PeakTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Peak => "peak",
            Self::OffPeak => "off_peak",
        }
    }
}

/// UTC peak windows by provider schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schedule {
    /// Mon–Fri UTC 01:00–04:00 & 06:00–10:00, excluding CN statutory holidays.
    DeepSeek,
    /// Mon–Fri UTC 01:00–04:00 & 06:00–10:00, including CN statutory holidays.
    Weekdays,
    /// Every day UTC 01:00–04:00 & 06:00–10:00 (including weekends).
    Daily,
    /// Mon–Fri UTC 12:00–18:00.
    Ollama,
}

impl Schedule {
    pub fn is_peak(self, at: DateTime<Utc>) -> bool {
        let hour = at.hour();
        let weekday = !matches!(at.weekday(), Weekday::Sat | Weekday::Sun);
        let ds_window = (1..4).contains(&hour) || (6..10).contains(&hour);
        match self {
            Self::DeepSeek => ds_window && weekday && !is_cn_holiday(at.date_naive()),
            Self::Weekdays => ds_window && weekday,
            Self::Daily => ds_window,
            Self::Ollama => weekday && (12..18).contains(&hour),
        }
    }

    pub fn tier_at_ms(self, ts_ms: i64) -> Option<PeakTier> {
        if ts_ms < STARTED_AT_MS {
            return None;
        }
        let at = DateTime::<Utc>::from_timestamp_millis(ts_ms)?;
        Some(if self.is_peak(at) {
            PeakTier::Peak
        } else {
            PeakTier::OffPeak
        })
    }
}

/// Known peak/off-peak hosts ordered most-specific first.
/// Tuple: `(host_or_prefix, schedule, default_enabled)`.
pub const KNOWN_HOSTS: &[(&str, Schedule, bool)] = &[
    ("api.deepseek.com", Schedule::DeepSeek, true),
    ("aliyuncs.com", Schedule::DeepSeek, true),
    ("api.minimax.cn", Schedule::DeepSeek, true),
    ("api.minimaxi.com", Schedule::DeepSeek, true),
    ("api.minimax.io", Schedule::DeepSeek, true),
    ("api.cline.bot", Schedule::DeepSeek, true),
    ("ollama.com", Schedule::Ollama, true),
    ("api.commandcode.ai", Schedule::Weekdays, true),
    ("opencode.ai/zen/go", Schedule::Weekdays, true),
    ("opencode.ai/inference/go", Schedule::Weekdays, true),
    // Mixed/flat-rate hosts: explicit opt-in only.
    ("opencode.ai", Schedule::Weekdays, false),
    ("aihubmix.com", Schedule::Daily, false),
    ("teamorouter.com", Schedule::Weekdays, false),
    ("volces.com", Schedule::Weekdays, false),
    ("bytepluses.com", Schedule::Weekdays, false),
    ("tencent.com", Schedule::Weekdays, false),
    ("tencentmaas.com", Schedule::Weekdays, false),
    ("tencentmaas.cn", Schedule::Weekdays, false),
    ("tencentcloudmaas.com", Schedule::Weekdays, false),
];

/// Peak-pricing defaults for local spend scopes where the upstream host is
/// unambiguous. Scopes whose base URL may be an arbitrary flat-rate relay
/// stay `None` so we never double-charge or halve a fixed price.
pub fn schedule_for_scope(scope: &str) -> Option<Schedule> {
    match scope {
        "deepseek" | "dsh" | "minimax" | "clinepass" => Some(Schedule::DeepSeek),
        "ollama" => Some(Schedule::Ollama),
        "commandcode" => Some(Schedule::Weekdays),
        _ => None,
    }
}

/// Resolves the schedule for a base URL given an optional explicit override.
pub fn schedule_for_url(base_url: &str, explicit: Option<bool>) -> Option<Schedule> {
    let known = KNOWN_HOSTS
        .iter()
        .find(|(pattern, ..)| url_matches(base_url, pattern));
    let enabled = explicit.unwrap_or_else(|| known.is_some_and(|(.., default_on)| *default_on));
    enabled.then(|| known.map_or(Schedule::DeepSeek, |(_, schedule, _)| *schedule))
}

fn url_matches(base_url: &str, pattern: &str) -> bool {
    let stripped = base_url
        .trim()
        .split_once("://")
        .map_or(base_url.trim(), |(_, rest)| rest);
    let url = stripped
        .split(['"', '\'', '?', '#'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (authority, path) = url.split_once('/').unwrap_or((&url, ""));
    let (host, prefix) = pattern.split_once('/').unwrap_or((pattern, ""));
    let hostname = authority.split(':').next().unwrap_or_default();
    let host_ok = hostname
        .strip_suffix(host)
        .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'));
    let path_ok = prefix.is_empty()
        || path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'));
    host_ok && path_ok
}

pub fn is_cn_holiday(date: NaiveDate) -> bool {
    CN_WEEKDAY_HOLIDAYS.contains(&(date.year(), date.month(), date.day()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeepSeekFamily {
    Flash,
    Pro,
}

/// Only V4+ Flash and Pro models follow DeepSeek's peak/off-peak tiering.
/// V3, R1, and unrelated models stay flat-priced.
fn deepseek_family(model: &str) -> Option<DeepSeekFamily> {
    let lower = model.to_ascii_lowercase();
    let rest = lower.rsplit_once("deepseek-")?.1;
    let rest = match rest.strip_prefix("v4") {
        Some(rest) => [".1", "-1", "p1"]
            .iter()
            .find_map(|minor| rest.strip_prefix(minor))
            .unwrap_or(rest)
            .strip_prefix('-')?,
        None => rest,
    };
    let name = rest.split(['-', ':', '[', '@']).next()?;
    match name {
        "flash" => Some(DeepSeekFamily::Flash),
        "pro" => Some(DeepSeekFamily::Pro),
        _ => None,
    }
}

pub fn has_peak_hours(model: &str) -> bool {
    deepseek_family(model).is_some()
}

/// Official DeepSeek V4 peak rates (USD per 1M tokens): `[input, output, cache_read]`.
fn official_peak_rates(family: DeepSeekFamily) -> [f64; 3] {
    match family {
        DeepSeekFamily::Flash => [0.3, 1.2, 0.006],
        DeepSeekFamily::Pro => [1.32, 3.96, 0.044],
    }
}

fn approx_eq(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Adjusts a per-request price copy to `tier`.
/// If the catalog row equals the official peak rate, off-peak halves it.
/// Otherwise (models.dev off-peak rows or custom rows), peak doubles it.
pub fn adjust_price(price: &mut Price, model: &str, tier: PeakTier) {
    let Some(family) = deepseek_family(model) else {
        return;
    };
    let peak = official_peak_rates(family);
    let table_is_peak = approx_eq(price.input, peak[0])
        && approx_eq(price.output, peak[1])
        && approx_eq(price.cache_read, peak[2]);
    let factor = match (tier, table_is_peak) {
        (PeakTier::Peak, false) => 2.0,
        (PeakTier::OffPeak, true) => 0.5,
        _ => return,
    };
    scale_price(price, factor);
}

fn scale_price(price: &mut Price, factor: f64) {
    price.input *= factor;
    price.output *= factor;
    price.cache_read *= factor;
    price.cache_write *= factor;
    if let Some(v) = &mut price.input_200k {
        *v *= factor;
    }
    if let Some(v) = &mut price.output_200k {
        *v *= factor;
    }
    if let Some(v) = &mut price.cache_read_200k {
        *v *= factor;
    }
    if let Some(v) = &mut price.cache_write_200k {
        *v *= factor;
    }
    if let Some(v) = &mut price.cache_write_1h {
        *v *= factor;
    }
    if let Some(v) = &mut price.cache_write_1h_200k {
        *v *= factor;
    }
}

/// Forward-only hook for `spend.rs`: adjusts the resolved price copy without
/// rewriting `pricing_timeline` history or pre-2026-08-17 events.
pub fn adjust_for_scope(scope: &str, model: &str, ts_ms: i64, price: &mut Option<Price>) {
    let Some(schedule) = schedule_for_scope(scope) else {
        return;
    };
    let Some(tier) = schedule.tier_at_ms(ts_ms) else {
        return;
    };
    if let Some(p) = price.as_mut() {
        adjust_price(p, model, tier);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc_ms(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis()
    }

    #[test]
    fn pre_effective_date_returns_none_and_leaves_price_untouched() {
        let before = utc_ms(2026, 8, 16, 15, 59);
        assert_eq!(Schedule::DeepSeek.tier_at_ms(before), None);
        let mut price = Some(Price::flat(0.15, 0.6, 0.003, 0.15));
        adjust_for_scope("deepseek", "deepseek-v4-flash", before, &mut price);
        assert!(approx_eq(price.unwrap().input, 0.15));
    }

    #[test]
    fn schedules_respect_utc_windows_weekends_and_2026_2027_holidays() {
        // 2026-09-21 is Monday (normal workday)
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 9, 21, 1, 0)), Some(PeakTier::Peak));
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 9, 21, 4, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 9, 21, 6, 30)), Some(PeakTier::Peak));
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 9, 21, 10, 0)), Some(PeakTier::OffPeak));

        // 2026-10-01 is CN National Day holiday (Thursday)
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 10, 1, 2, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::Weekdays.tier_at_ms(utc_ms(2026, 10, 1, 2, 0)), Some(PeakTier::Peak));

        // 2027-02-08 is Spring Festival holiday (Monday)
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2027, 2, 8, 7, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::Weekdays.tier_at_ms(utc_ms(2027, 2, 8, 7, 0)), Some(PeakTier::Peak));

        // 2026-09-20 is Sunday
        assert_eq!(Schedule::DeepSeek.tier_at_ms(utc_ms(2026, 9, 20, 2, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::Weekdays.tier_at_ms(utc_ms(2026, 9, 20, 2, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::Daily.tier_at_ms(utc_ms(2026, 9, 20, 2, 0)), Some(PeakTier::Peak));

        // Ollama Cloud: Mon-Fri UTC 12:00-18:00
        assert_eq!(Schedule::Ollama.tier_at_ms(utc_ms(2026, 9, 21, 12, 0)), Some(PeakTier::Peak));
        assert_eq!(Schedule::Ollama.tier_at_ms(utc_ms(2026, 9, 21, 18, 0)), Some(PeakTier::OffPeak));
        assert_eq!(Schedule::Ollama.tier_at_ms(utc_ms(2026, 9, 20, 14, 0)), Some(PeakTier::OffPeak));
    }

    #[test]
    fn host_defaults_match_official_evidence_policy() {
        assert_eq!(schedule_for_url("https://api.deepseek.com/v1", None), Some(Schedule::DeepSeek));
        assert_eq!(schedule_for_url("https://dashscope.aliyuncs.com/compatible-mode/v1", None), Some(Schedule::DeepSeek));
        assert_eq!(schedule_for_url("https://api.minimax.io/v1", None), Some(Schedule::DeepSeek));
        assert_eq!(schedule_for_url("https://ollama.com/v1", None), Some(Schedule::Ollama));
        assert_eq!(schedule_for_url("https://opencode.ai/zen/go/v1", None), Some(Schedule::Weekdays));
        // Flat-rate / mixed hosts default OFF unless explicitly enabled
        assert_eq!(schedule_for_url("https://opencode.ai/zen/v1", None), None);
        assert_eq!(schedule_for_url("https://aihubmix.com/v1", None), None);
        assert_eq!(schedule_for_url("https://ark.cn-beijing.volces.com/api/v3", None), None);
        assert_eq!(schedule_for_url("https://aihubmix.com/v1", Some(true)), Some(Schedule::Daily));
        assert_eq!(schedule_for_url("https://api.deepseek.com/v1", Some(false)), None);
    }

    #[test]
    fn model_family_matches_only_v4_flash_and_pro() {
        assert!(has_peak_hours("deepseek-flash"));
        assert!(has_peak_hours("deepseek/deepseek-v4.1-flash"));
        assert!(has_peak_hours("deepseek-v4-1-flash-261214"));
        assert!(has_peak_hours("global:deepseek-v4-pro"));
        assert!(!has_peak_hours("deepseek-v3"));
        assert!(!has_peak_hours("deepseek-r1"));
        assert!(!has_peak_hours("claude-sonnet-4"));
    }

    #[test]
    fn adjust_price_halves_official_peak_and_doubles_off_peak_tables() {
        let mut off_peak_table = Price::flat(0.15, 0.6, 0.003, 0.15);
        adjust_price(&mut off_peak_table, "deepseek-v4-flash", PeakTier::Peak);
        assert!(approx_eq(off_peak_table.input, 0.3));
        assert!(approx_eq(off_peak_table.output, 1.2));

        let mut peak_table = Price::flat(0.3, 1.2, 0.006, 0.3);
        adjust_price(&mut peak_table, "deepseek-v4-flash", PeakTier::OffPeak);
        assert!(approx_eq(peak_table.input, 0.15));
        assert!(approx_eq(peak_table.output, 0.6));

        // Non-v4 model untouched
        let mut v3 = Price::flat(0.27, 1.1, 0.07, 0.27);
        adjust_price(&mut v3, "deepseek-v3", PeakTier::Peak);
        assert!(approx_eq(v3.input, 0.27));
    }
}
