//! Local spend computation — the "Total Spend" dashboard, per-provider
//! Today / Yesterday / Last 30 Days rows, per-model breakdowns, and the
//! 30-day Usage Trend series. Mirrors the macOS app: costs are derived
//! from the session logs each CLI already writes on this machine, so
//! nothing is sent anywhere.
//!
//! Large logs are handled with a per-file cache keyed by (mtime, size) plus
//! sampled content fingerprints: only files whose identity actually changed
//! since the last refresh are re-parsed.

use chrono::{DateTime, Datelike, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use crate::pricing;
use crate::pricing_timeline;
use crate::provider_catalog;
use crate::providers;

#[path = "spend/sources/mod.rs"]
pub mod sources;

/// A log-root override from the environment. Windows shells routinely leave
/// quotes or trailing spaces (`"D:\logs" `), and `PathBuf::from` would then
/// look for a path that cannot exist; trim and peel one matching quote pair.
/// An empty value means "unset" so the caller falls back to its default.
pub(crate) fn env_path(name: &str) -> Option<PathBuf> {
    let raw = std::env::var(name).ok()?;
    let trimmed = raw.trim();
    let unquoted = if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[trimmed.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[trimmed.len() - 1] == b'\'');
        if quoted { trimmed[1..trimmed.len() - 1].trim() } else { trimmed }
    } else {
        trimmed
    };
    (!unquoted.is_empty()).then(|| PathBuf::from(unquoted))
}

pub const TREND_DAYS: usize = 30;

#[derive(Serialize, Clone)]
pub struct ModelSpend {
    pub model: String,
    pub cost: f64,
    pub tokens: f64,
    /// Dollars the source itself recorded (log costUSD / cost_usd / gateway
    /// cost) rather than Pane's price catalog. `None` means catalog-priced.
    #[serde(default)]
    pub stored_cost: Option<f64>,
    /// At least one event for this model had no price; `cost` is a floor.
    #[serde(default)]
    pub missing_pricing: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct Window {
    pub cost: f64,
    pub tokens: f64,
    pub models: Vec<ModelSpend>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    Subscription,
    Api,
    Local,
    Payg,
    Unknown,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PricingMode {
    Display,
    Auto,
    Calculate,
    Unknown,
}

fn billing_mode_for(id: &str) -> BillingMode {
    let family = id.split('@').next().unwrap_or(id);
    if matches!(family, "claude" | "codex" | "copilot" | "cursor" | "grok" | "kiro" | "windsurf" | "antigravity" | "trae" | "qodercn" | "traecn" | "workbuddy" | "workbuddyai" | "codebuddy" | "codebuddycn") {
        BillingMode::Subscription
    } else if provider_catalog::supports_api_key(family) {
        BillingMode::Api
    } else if matches!(family, "zcode" | "dsh" | "qwen" | "kimi" | "mcode" | "opencode") {
        BillingMode::Local
    } else {
        BillingMode::Unknown
    }
}

fn pricing_mode_for(id: &str, estimated: bool, unpriced: u64) -> PricingMode {
    if estimated {
        PricingMode::Display
    } else if unpriced > 0 {
        PricingMode::Auto
    } else if matches!(billing_mode_for(id), BillingMode::Local) {
        PricingMode::Calculate
    } else {
        PricingMode::Auto
    }
}

#[derive(Serialize, Clone)]
pub struct ProviderSpend {
    /// Internal daily facts, moved into the rollup response after collection.
    #[serde(skip)]
    days: DayMap,
    /// (day, model) cells priced from a post-dated observation.
    #[serde(skip)]
    estimated_cells: HashSet<(i32, String)>,
    pub id: String,
    pub name: String,
    pub today: Window,
    pub yesterday: Window,
    pub last30: Window,
    /// Tokens per day, oldest first — trend[29] is today.
    pub trend: Vec<f64>,
    /// Dollars per day, same axis as `trend` — trend_cost[29] is today.
    pub trend_cost: Vec<f64>,
    /// Events whose model no catalog prices. Their measured tokens still
    /// count in token totals/trend, but no dollars are guessed for them
    /// (a deliberate softening of the Mac's exclude-everything semantics:
    /// tokens are facts, only prices are unknown), so dollar figures
    /// under-report and the ⚠ says so.
    pub unpriced: u64,
    pub unpriced_models: Vec<String>,
    /// Tokens are a credits-derived blend, not measured facts (Qoder CN writes
    /// all-zero usage into its local session logs). The UI flags such rows.
    #[serde(default)]
    pub estimated: bool,
    pub billing_mode: BillingMode,
    pub pricing_mode: PricingMode,
    /// Days of THIS card's data whose numbers come from cc-switch alone,
    /// per spend view (the UI's Today / Yesterday / 7d / 30d / all), so a
    /// badge never quotes a wider range than the numbers beside it. On a
    /// day the ledger covers, the local scan's rows are discarded (the
    /// day-granular cut) so no request counts twice — the two sources
    /// share no row-level identity: cc-switch's `proxy_request_logs`
    /// carries its own `request_id`/`session_id` (a session-granularity id
    /// cannot split the direct/proxied mix inside one session), and the
    /// >30-day `usage_daily_rollups` rows carry no id at all. The count is
    /// a provenance fact, NOT a claim that those days are incomplete:
    /// cc-switch also imports the same local session logs
    /// (`data_source = session_log`), so overlap is its normal state
    /// (2026-10-19, GitHub #5 second review).
    #[serde(default)]
    pub cc_sourced_days: SpendWindowDays,
    /// Days where the local Claude scan holds more tokens than the
    /// cc-switch ledger shows for the same day — the cut keeps the ledger's
    /// (lower) number, so those days likely undercount what the local logs
    /// contain (see `likely_undercount_days`). A suspicion marker, not a
    /// measurement; per spend view like `cc_sourced_days`.
    #[serde(default)]
    pub likely_undercount_days: SpendWindowDays,
    /// Days whose dollars come from an estimated (backfilled) price pin.
    #[serde(default)]
    pub estimated_days: SpendWindowDays,
}

/// Day counts per spend view. The spend panel shows Today / Yesterday /
/// 7d / 30d / all, and a marker that quoted a different range than the
/// numbers beside it would mislead — so each view gets its own count.
#[derive(Default, Clone, Serialize)]
pub struct SpendWindowDays {
    pub today: u32,
    pub yesterday: u32,
    pub d7: u32,
    pub d30: u32,
    pub all: u32,
}

impl SpendWindowDays {
    /// Bucket a flagged-day set into the five views. `d7`/`d30` are
    /// trailing windows ending today; `all` is the whole history.
    fn of(days: &HashSet<i32>) -> Self {
        let today = Local::now().date_naive().num_days_from_ce();
        let between = |from: i32, to: i32| {
            days.iter().filter(|d| **d >= from && **d <= to).count() as u32
        };
        SpendWindowDays {
            today: between(today, today),
            yesterday: between(today - 1, today - 1),
            d7: between(today - 6, today),
            d30: between(today - 29, today),
            all: days.len() as u32,
        }
    }
}

impl ProviderSpend {
    fn has_data(&self) -> bool {
        self.last30.cost > 0.004 || self.last30.tokens > 0.0 || self.unpriced > 0
    }
}

/// (local calendar day, model) → (cost, tokens). Day = days since CE.
pub type DayMap = HashMap<(i32, String), (f64, f64)>;

#[derive(Clone)]
pub struct ProviderDays {
    pub id: String,
    pub name: String,
    pub days: DayMap,
    pub estimated: HashSet<(i32, String)>,
}

/// Runtime inventory of token-usage sources. This is deliberately separate
/// from `ProviderSpend`: a source can be installed but empty, or can feed
/// another provider's card through routing (Pi, Hermes, OpenCode gateways).
/// Keeping the inventory lets us see coverage gaps without inventing tokens.
#[derive(Serialize, Clone)]
pub struct SpendSourceStatus {
    pub id: String,
    pub tool: String,
    pub form: String,
    pub collector: String,
    pub state: String,
    pub root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub feeds: Vec<String>,
    /// Microseconds this source took to probe on the last inventory pass
    /// (#42-3). It times the status probe — path discovery, stat, opening the
    /// file or listing the directory — not the parse, which still runs inside
    /// each provider's own collector. Microseconds because a stat probe is well
    /// under a millisecond and would otherwise always report 0. 0 means not
    /// measured (runtime ledgers never touch the disk).
    #[serde(default)]
    pub scan_us: u64,
    /// Files this source opened in the last scan. Paired with
    /// `files_with_usage` this is the silent-format-change sentinel: many
    /// files opened, none yielding usage, is what a renamed upstream field
    /// looks like. `None` when the source was not reached by that scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_seen: Option<u64>,
    /// Of `files_seen`, how many produced at least one priced or unpriced
    /// usage event. Individual empty files are normal (indexes, journals),
    /// so this is context, not a verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_with_usage: Option<u64>,
    /// The whole source produced no usage anywhere in the last scan while
    /// files were opened. That is the shape a renamed upstream field
    /// produces; a single empty file is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yielded_usage: Option<bool>,
    /// Files whose incremental resume was abandoned for a full re-read, with
    /// the reason. A truncation or rewrite is permanent for that file — the
    /// old byte range is never replayed — so this must be visible rather
    /// than a silent slow refresh.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<ScanPin>,
}

fn source_status(
    id: &str,
    tool: &str,
    form: &str,
    collector: &str,
    paths: &[PathBuf],
    feeds: &[&str],
) -> SpendSourceStatus {
    let existing = paths.iter().find(|p| p.exists());
    let (state, root, reason) = match existing {
        None => ("not_detected", String::new(), Some("path missing".into())),
        Some(path) => {
            let root = path.display().to_string();
            match fs::metadata(path) {
                Err(error) => ("unreadable", root, Some(error.to_string())),
                Ok(meta) if meta.is_dir() => match fs::read_dir(path) {
                    Err(error) => ("unreadable", root, Some(error.to_string())),
                    Ok(mut entries) => {
                        if entries.next().is_none() {
                            ("empty", root, Some("directory is empty".into()))
                        } else {
                            ("detected", root, None)
                        }
                    }
                },
                Ok(meta) if meta.is_file() => {
                    if meta.len() == 0 {
                        ("empty", root, Some("file is empty".into()))
                    } else {
                        match fs::File::open(path) {
                            Ok(_) => ("detected", root, None),
                            Err(error) => ("unreadable", root, Some(error.to_string())),
                        }
                    }
                }
                Ok(_) => ("detected", root, None),
            }
        }
    };
    // This builder only knows the display fields, not which family the
    // source scans under, so it leaves the scan diagnostics empty — the
    // registry attaches them where `scan_family` says they apply.
    SpendSourceStatus {
        id: id.into(),
        tool: tool.into(),
        form: form.into(),
        collector: collector.into(),
        state: state.into(),
        root,
        reason,
        feeds: feeds.iter().map(|s| (*s).into()).collect(),
        scan_us: 0,
        files_seen: None,
        files_with_usage: None,
        yielded_usage: None,
        pins: Vec::new(),
    }
}

/// Enumerates the local ledgers that the spend engine knows how to read.
/// `detected` means the source exists on this machine; it does not claim that
/// every turn was persisted by the tool. Network-only sources are marked
/// `runtime` because their local presence cannot prove account access.
pub fn source_statuses() -> Vec<SpendSourceStatus> {
    sources::statuses()
}

/// Everything one file contributes: priced per-day totals plus the tally of
/// unpriced (excluded) events per model name. Cached as a unit so exclusion
/// counts survive the per-file cache.
#[derive(Default, Clone)]
struct FileData {
    days: DayMap,
    unpriced: HashMap<String, u64>,
    /// Per-model dollars carried by the source itself (see `ModelSpend`).
    stored: HashMap<String, f64>,
    /// (day, model) cells priced from an observation that postdates them —
    /// first-install backfill. They render with a "≈" and freeze once priced.
    estimated: HashSet<(i32, String)>,
}

#[derive(Clone)]
struct FileEntry {
    mtime: SystemTime,
    size: u64,
    /// Scanner family ("claude", "codex", …) that produced this entry.
    source: String,
    /// Pricing-catalog generation the file was priced under. A catalog
    /// refresh bumps the generation; the entry is then kept only if its
    /// recorded price probes still replay identically (see `PriceProbe`).
    gen: u64,
    probes: Vec<PriceProbe>,
    data: FileData,
    /// Resume point for append-only files whose parser state is small
    /// enough to persist (Claude/Codex). `None` means a changed file is
    /// re-read in full.
    checkpoint: Option<AppendCheckpoint>,
    /// Content identity sampled when this entry was parsed (#102). The mtime
    /// and size pair cannot see a sync tool rewriting bytes while preserving
    /// both; this fingerprint can. `None` only exists on unreadable files and
    /// forces a full parse on the next pass.
    file_fingerprint: Option<u64>,
}

/// A byte offset plus the parser state at that offset. `boundary_hash`
/// covers the 4 KiB before the offset so an in-place rewrite that happens
/// to grow the file is not mistaken for an append. `file_fingerprint` is the
/// stronger, whole-file identity check: the cursor decides *where* to resume,
/// the fingerprint decides *whether* the prefix is still the one parsed.
#[derive(Clone, Serialize, Deserialize)]
struct AppendCheckpoint {
    offset: u64,
    boundary_hash: u64,
    state: Value,
}

/// One pricing question a file's parse asked, together with the answer it
/// got. Replaying the questions under a newer catalog proves whether the
/// file's cached dollars are still exact — if every probe answers the same,
/// re-parsing the file would reproduce the same numbers, so the cached
/// summary stays valid without re-reading a byte. This is what keeps the
/// daily catalog refresh from discarding the whole cache and re-reading
/// hundreds of MB of session logs whose prices didn't actually change.
/// Unique pricing questions stored per file. A log that named thousands
/// of distinct models must not grow the persist file without bound —
/// overflowing this cap forces a re-parse on the next catalog change.
const MAX_PROBES_PER_FILE: usize = 256;
/// Same bound as catalog canonicals. A log with a huge model string must
/// not inflate spend_cache.json; overflow forces a re-parse instead.
const MAX_PROBE_KEY: usize = 128;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum PriceProbe {
    /// A price resolved from the observation timeline at `ts_ms`. The pin is
    /// the effective rate this file was charged (tier multiplier and
    /// long-context/cache adjustments already folded in). Replaying at the
    /// same timestamp under an unchanged timeline reproduces it exactly;
    /// a later catalog change appends a NEW observation and leaves this one
    /// untouched, which is what makes price rises and cuts forward-only.
    Pin {
        scope: String,
        key: String,
        #[serde(default)]
        tier: String,
        ts_ms: i64,
        pin: Option<pricing::Price>,
    },
    /// The file asked more unique questions than `MAX_PROBES_PER_FILE`,
    /// or a model string longer than `MAX_PROBE_KEY`. A truncated list
    /// cannot vouch for prices we didn't record.
    Overflow,
}

impl PriceProbe {
    fn still_valid(&self) -> bool {
        // A timeline corrupted outside Pane must not silently reprice
        // history: keep the cached dollars until the owner runs the
        // explicit rebuild (which acknowledges the quarantine).
        if pricing_timeline::tampered() {
            return !matches!(self, PriceProbe::Overflow);
        }
        match self {
            PriceProbe::Pin { scope, key, tier, ts_ms, pin: Some(pin) } => {
                pricing_timeline::resolve(scope, key, tier, *ts_ms)
                    .map(|r| r.pin)
                    .flatten()
                    == Some(*pin)
            }
            // Unpriced when parsed: valid only while the model is still
            // unpriced. The moment a catalog learns it, this probe fails and
            // the file re-parses exactly once to fill the gap (spec #56 ②.5).
            PriceProbe::Pin { scope, key, tier, pin: None, .. } => {
                effective_price(scope, key, tier).is_none()
            }
            PriceProbe::Overflow => false,
        }
    }
}

/// Whether a cached file's dollars are still exact under the live catalog.
/// An empty probe list means the parse never asked the catalog (carried
/// costUSD) — keep it only if it actually produced events. Empty probes
/// plus empty data is the failed-open artifact, which must not survive
/// a catalog refresh or it hides that session forever.
fn probes_still_vouch(probes: &[PriceProbe], data: &FileData) -> bool {
    if probes.is_empty() {
        return !data.days.is_empty() || !data.unpriced.is_empty();
    }
    probes.iter().all(PriceProbe::still_valid)
}

thread_local! {
    /// Probe recorder, active only while `file_days` runs a parse. Parsers
    /// route pricing calls through `probe_lookup`/`probe_fast_multiplier`
    /// so each file's entry remembers exactly which prices it depended on.
    static PROBES: std::cell::RefCell<Option<Vec<PriceProbe>>> =
        const { std::cell::RefCell::new(None) };
}

fn record_probe(probe: PriceProbe) {
    PROBES.with(|p| {
        if let Some(list) = p.borrow_mut().as_mut() {
            if list.iter().any(|q| matches!(q, PriceProbe::Overflow) || q == &probe) {
                return;
            }
            if list.len() >= MAX_PROBES_PER_FILE {
                list.push(PriceProbe::Overflow);
                return;
            }
            list.push(probe);
        }
    });
}

// ---------------------------------------------------------------------------
// Scan diagnostics: what a pass actually saw
// ---------------------------------------------------------------------------
//
// Two failure modes used to be invisible. A file that was truncated or
// rewritten under us silently fell back to a full re-read — safe, but nobody
// learned a 300 MB log had just been re-read. And a source whose upstream
// renamed a field parsed zero events out of every file it opened, which read
// exactly like "no usage yet" on the card. Both are recorded here and surface
// in the source inventory.

/// Why a file's incremental resume was abandoned for a full re-read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanPin {
    pub file: String,
    /// "truncated" | "rewritten" | "no_fingerprint" | "boundary_mismatch"
    /// | "catalog_changed"
    pub reason: String,
}

thread_local! {
    /// Pins recorded during one `collect_daily` pass, drained into the source
    /// inventory at the end. Keyed by family so each source reports its own.
    static PINS: std::cell::RefCell<Vec<(String, ScanPin)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Per-file outcome of the pass: (family, path, parsed any usage). Files
    /// are visited more than once in a refresh (the cache miss path and the
    /// provider's own collectors), so the counter is derived from a set
    /// rather than incremented, or one file would look like a dozen.
    static SEEN: std::cell::RefCell<Vec<(String, PathBuf, bool)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn note_pin(family: &str, path: &Path, reason: &str) {
    PINS.with(|p| {
        let mut list = p.borrow_mut();
        if list.len() >= 64 {
            return;
        }
        list.push((
            family.to_string(),
            ScanPin { file: path.display().to_string(), reason: reason.to_string() },
        ));
    });
}

fn note_seen(family: &str, path: &Path, parsed_usage: bool) {
    SEEN.with(|s| {
        let mut list = s.borrow_mut();
        if let Some(row) = list
            .iter_mut()
            .find(|(f, p, _)| f == family && p == path)
        {
            // A later pass over the same file sees the full picture; only a
            // file that never yielded usage counts as a miss.
            row.2 |= parsed_usage;
            return;
        }
        if list.len() < 4096 {
            list.push((family.to_string(), path.to_path_buf(), parsed_usage));
        }
    });
}

/// Aggregated per-family coverage: (family, files opened, files with usage,
/// whether the family yielded usage anywhere). The verdict is computed here,
/// while the rows are still in hand — by the time the inventory asks, this
/// thread's recorder has been drained.
type Coverage = (String, u64, u64, bool);

fn take_raw_diagnostics() -> (Vec<(String, ScanPin)>, Vec<(String, PathBuf, bool)>) {
    (
        PINS.with(|p| std::mem::take(&mut *p.borrow_mut())),
        SEEN.with(|s| std::mem::take(&mut *s.borrow_mut())),
    )
}

fn merge_raw_diagnostics(diag: (Vec<(String, ScanPin)>, Vec<(String, PathBuf, bool)>)) {
    let (pins, seen) = diag;
    PINS.with(|p| {
        let mut list = p.borrow_mut();
        for item in pins {
            if list.len() >= 64 {
                break;
            }
            list.push(item);
        }
    });
    SEEN.with(|s| {
        let mut list = s.borrow_mut();
        for (family, path, parsed) in seen {
            if let Some(row) = list.iter_mut().find(|(f, p, _)| *f == family && *p == path) {
                row.2 |= parsed;
            } else if list.len() < 4096 {
                list.push((family, path, parsed));
            }
        }
    });
}

fn with_thread_diagnostics<T>(
    f: impl FnOnce() -> T,
) -> (T, (Vec<(String, ScanPin)>, Vec<(String, PathBuf, bool)>)) {
    let value = f();
    (value, take_raw_diagnostics())
}

fn take_diagnostics() -> (Vec<(String, ScanPin)>, Vec<Coverage>) {
    let pins = PINS.with(|p| std::mem::take(&mut *p.borrow_mut()));
    let seen = SEEN.with(|s| {
        let rows = std::mem::take(&mut *s.borrow_mut());
        let mut agg: Vec<Coverage> = Vec::new();
        for (family, _, parsed) in rows {
            let entry = match agg.iter_mut().find(|(f, _, _, _)| *f == family) {
                Some(e) => e,
                None => {
                    agg.push((family, 0, 0, false));
                    agg.last_mut().expect("just pushed")
                }
            };
            entry.1 += 1;
            entry.2 += u64::from(parsed);
            entry.3 |= parsed;
        }
        agg
    });
    (pins, seen)
}

/// Diagnostics from the most recent `collect_daily` pass, readable by the
/// source inventory. A pass and a status query are different calls, so the
/// per-thread recorders are drained into this snapshot at the end of a scan.
static LAST_SCAN: Mutex<Option<(Vec<(String, ScanPin)>, Vec<Coverage>)>> = Mutex::new(None);

fn publish_diagnostics() {
    let (pins, seen) = take_diagnostics();
    if pins.is_empty() && seen.is_empty() {
        return;
    }
    if let Ok(mut guard) = LAST_SCAN.lock() {
        *guard = Some((pins, seen));
    }
}

/// Pins and file coverage recorded by the last scan, for one family.
pub(crate) fn scan_diagnostics(
    family: &str,
) -> (Vec<ScanPin>, Option<(u64, u64, bool)>) {
    let Ok(guard) = LAST_SCAN.lock() else {
        return (Vec::new(), None);
    };
    let Some((pins, seen)) = guard.as_ref() else {
        return (Vec::new(), None);
    };
    let pins = pins
        .iter()
        .filter(|(f, _)| f == family)
        .map(|(_, pin)| pin.clone())
        .collect();
    let coverage = seen
        .iter()
        .find(|(f, _, _, _)| f == family)
        .map(|(_, files, parsed, yielded)| (*files, *parsed, *yielded));
    (pins, coverage)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Priced {
    pub price: Option<pricing::Price>,
    /// The event predates the first observation of this pin — the classic
    /// first-install backfill. Rendered as "≈" and frozen once priced.
    pub estimated: bool,
}

/// Effective rate for a (scope, model, tier) right now: the live catalog
/// chain plus every code-level adjustment the parsers used to apply after
/// lookup. Storing the adjusted card in the timeline is what lets a probe
/// replay byte-for-byte without re-running parser code.
fn effective_price(scope: &str, model: &str, tier: &str) -> Option<pricing::Price> {
    // Codex peels its `-fast` suffix for catalog lookup but keeps the full
    // slug as a fallback for third-party fast-only models.
    let (lookup_key, alias_fast) = if tier.starts_with("codex") {
        match model.strip_suffix("-fast") {
            Some(base) if !base.is_empty() => (base, true),
            _ => (model, false),
        }
    } else {
        (model, false)
    };
    let catalog = |key: &str| pricing::lookup(key);
    let base = match scope {
        "claude" => catalog(lookup_key)
            .or_else(|| claude_price(lookup_key).map(|(i, o, cr, cw)| pricing::Price::flat(i, o, cr, cw))),
        "codex" => {
            let found = catalog(lookup_key)
                .or_else(|| if alias_fast { catalog(model) } else { None });
            found.or_else(|| {
                let lower = model.to_lowercase();
                if lower.contains("gpt") || lower.contains("codex") {
                    let (i, o, cr) = codex_price(lookup_key);
                    Some(pricing::Price::flat(i, o, cr, i))
                } else {
                    None
                }
            })
        }
        "grok" => catalog(lookup_key).or_else(|| {
            if model.to_lowercase().contains("grok") {
                let (i, o) = grok_price(model);
                Some(pricing::Price::flat(i, o, i, i))
            } else {
                None
            }
        }),
        "kimi" => catalog(lookup_key).or_else(|| catalog(&format!("moonshot/{lookup_key}"))),
        "qwen" => catalog(lookup_key).or_else(|| catalog(&format!("qwen/{lookup_key}"))),
        "gemini" => catalog(lookup_key).or_else(|| catalog(&format!("google/{lookup_key}"))),
        _ => catalog(lookup_key),
    };
    match tier {
        "fast" => base.map(|p| pricing::scaled_price(&p, pricing::fast_multiplier(model))),
        "codex" => base.map(|p| codex_effective_price(p, lookup_key, false, alias_fast)),
        "codex-fast" => base.map(|p| codex_effective_price(p, lookup_key, true, alias_fast)),
        _ => base,
    }
}

/// Fold Codex's baked long-context tier, cache-discount rule and service-tier
/// multiplier into a price card. Deterministic for a given model + tier.
fn codex_effective_price(
    mut p: pricing::Price,
    rate_model: &str,
    fast: bool,
    alias_fast: bool,
) -> pricing::Price {
    let dated = codex_dated_base(&rate_model.to_lowercase());
    if let Some((i, o, cr)) = codex_long_context(&dated) {
        p.input_200k = Some(i);
        p.output_200k = Some(o);
        p.cache_read_200k = Some(cr);
    }
    if codex_no_cache_discount(&dated) {
        p.cache_read = p.input;
        p.cache_read_200k = p.input_200k;
    }
    // A third-party "-fast" slug whose base is not in the catalog already
    // carries its scaled rate; the service multiplier applies only when the
    // base actually resolved (Mac parity with the old post-cost multiply).
    if fast && (!alias_fast || pricing::lookup(rate_model).is_some()) {
        let mult = pricing::priority_multiplier_with(&dated, rate_model, || {
            pricing::fast_multiplier(rate_model)
        });
        p = pricing::scaled_price(&p, mult);
    }
    p
}

/// Scheduled catalog changes that do not arrive as a catalog-file edit must
/// still become timeline observations. Today this is only Antigravity's
/// `gemini-4-argon` ($2→$4 on 2026-12-01): the new pin is appended at the
/// change instant, so events on/after that date bill correctly even if the
/// upstream feeds are a 304 that day. Forward-only and idempotent.
fn observe_scheduled_price_change(scope: &str, model: &str, tier: &str, ts_ms: i64) {
    if model.rsplit('/').next() != Some("gemini-4-argon") {
        return;
    }
    let change_ms = pricing::argon_price_change_ms();
    if ts_ms < change_ms {
        return;
    }
    let next = pricing::argon_price_at(change_ms);
    if let Some(last) = pricing_timeline::resolve_last(scope, model, tier) {
        if last.observed_at >= change_ms || last.pin == Some(next) {
            return;
        }
    }
    pricing_timeline::append(scope, model, tier, change_ms, Some(next), "scheduled");
}

/// Resolve a price for one event through the observation timeline. First
/// sighting of a key records an observation at the catalog epoch, so every
/// event in this refresh shares one price instant.
pub(crate) fn probe_price(scope: &str, model: &str, tier: &str, ts_ms: i64) -> Priced {
    observe_scheduled_price_change(scope, model, tier, ts_ms);
    let mut priced = match pricing_timeline::resolve(scope, model, tier, ts_ms) {
        Some(resolved) => Priced { price: resolved.pin, estimated: resolved.estimated },
        None => {
            let live = effective_price(scope, model, tier);
            let at = pricing::catalog_epoch_ms();
            // An unpriced first sighting writes nothing: a timeline entry of
            // `None` would freeze the gap and block the one-time fill when a
            // catalog later learns the model. Priced sightings are pinned;
            // a later "lost its price" transition is appended by
            // `record_observations`, where the key already exists.
            if live.is_some() {
                let basis = if pricing::has_override(model) { "override" } else { "catalog" };
                pricing_timeline::append(scope, model, tier, at, live, basis);
            }
            Priced { price: live, estimated: ts_ms < at }
        }
    };
    if model.len() > MAX_PROBE_KEY {
        record_probe(PriceProbe::Overflow);
    } else {
        record_probe(PriceProbe::Pin {
            scope: scope.to_string(),
            key: model.to_string(),
            tier: tier.to_string(),
            ts_ms,
            pin: priced.price,
        });
    }
    if tier == "std" {
        crate::peak_pricing::adjust_for_scope(scope, model, ts_ms, &mut priced.price);
    }
    priced
}

/// Request-level convenience: one event at `ts`.
fn probe_lookup(scope: &str, model: &str, ts_ms: i64) -> Priced {
    probe_price(scope, model, "std", ts_ms)
}

fn record_model_probe(model: &str, make: impl FnOnce(String) -> PriceProbe) {
    if model.len() > MAX_PROBE_KEY {
        record_probe(PriceProbe::Overflow);
    } else {
        record_probe(make(model.to_string()));
    }
}

/// Re-observe every key in the timeline from the live catalog. Appends only
/// what changed; identical pins are no-ops, so a 304 refresh or a failing
/// fetch adds nothing. Called after an ingest, an override save, and a
/// corrections-revision bump — all forward-only.
pub fn record_observations(basis: &str) {
    let at = chrono::Utc::now().timestamp_millis();
    for (scope, model, tier) in pricing_timeline::keys() {
        let pin = effective_price(&scope, &model, &tier);
        pricing_timeline::append(&scope, &model, &tier, at, pin, basis);
    }
}

/// Drop the persisted per-file cache and every in-memory summary. The
/// observation timeline is intentionally untouched: a rebuild re-prices the
/// same events from the same immutable pins, so unchanged days come back
/// byte-identical and only a deliberate timeline change moves dollars.
pub fn reset_spend_cache() {
    pricing_timeline::acknowledge_rebuild();
    let _ = fs::remove_file(persist_path());
    if let Ok(mut map) = cache().lock() {
        map.clear();
    }
    if let Ok(mut t) = touched().lock() {
        t.clear();
    }
    CACHE_DIRTY.store(false, std::sync::atomic::Ordering::Relaxed);
}

fn cache() -> &'static Mutex<HashMap<PathBuf, FileEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, FileEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

// ---------------------------------------------------------------------------
// Persistent parse cache. The per-file summaries above are tiny (a few
// day/model totals per file) but rebuilding them means re-reading every
// session log ever written — thousands of files, growing forever. Saving
// the summaries to disk makes a fresh launch re-parse only files that
// changed since the last run.
//
// Trust rules: a PERSIST_VERSION mismatch (cache format *or* a parser
// change — `claude_line` / `codex_line` / `pi_line` / …) or a
// corrections-revision mismatch (the pricing *code* changed) discards
// the cache wholesale. A catalog *file* change (pricing::catalog_stamp
// moved — this happens on every daily/hourly refresh) instead replays
// each entry's recorded price probes: entries whose prices still answer
// the same stay, only files whose prices actually moved re-parse. A
// stale-price cache is worse than a slow first scan — but re-reading
// gigabytes because a catalog mtime ticked is what froze the app on
// "Scanning session logs…" every day.
// ---------------------------------------------------------------------------

const PERSIST_VERSION: u32 = 7; // bump on cache format *or* parser-logic changes
// v6→v7 (#102): every entry now records a 5×4 KiB content fingerprint, not
// just mtime+size. A same-size rewrite from a sync tool can preserve both,
// so the old cache cannot be trusted; the first launch re-parses once.
// v3→v4: zcode stopped double-counting cache buckets (input already
// contains them, AI SDK v6), so cached v3 day-totals are ~1.96x inflated.
// v5→v6 (#56): probes are timestamp-pinned observation lookups; the old
// lookup-now probes cannot vouch for historical dollars. One full reparse
// prices history from the earliest observation and marks it estimated.

/// A corrections-revision bump no longer discards the cache (that would
/// reprice history). It queues one forward-only observation pass instead.
static CORRECTIONS_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Set when any file was (re)parsed this run — nothing changed, nothing saved.
static CACHE_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Paths seen by file_days() this collect() run. Entries for paths nobody
/// scanned anymore (deleted logs, disabled providers) are dropped on save,
/// so the cache can't grow without bound.
fn touched() -> &'static Mutex<HashSet<PathBuf>> {
    static TOUCHED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    TOUCHED.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistEntry {
    path: PathBuf,
    /// mtime at full filesystem precision (NTFS is 100ns) — millisecond
    /// rounding would break the equality check and re-parse everything.
    mtime_secs: u64,
    mtime_nanos: u32,
    size: u64,
    days: Vec<(i32, String, f64, f64)>,
    unpriced: Vec<(String, u64)>,
    /// Per-model source-recorded dollars (v5). Older caches default empty.
    #[serde(default)]
    stored: Vec<(String, f64)>,
    /// (day, model) priced from an observation that postdates the event.
    #[serde(default)]
    estimated: Vec<(i32, String)>,
    /// Scanner family this file was parsed under (#59-03).
    #[serde(default)]
    source: String,
    /// Per-source parser revision at parse time. A bump re-reads only that
    /// source's files instead of discarding the whole cache.
    #[serde(default)]
    parser_rev: u32,
    /// Pricing questions this file's parse asked (see `PriceProbe`).
    /// Older caches without the field deserialize as empty — safe, because
    /// they can only load through the exact-stamp fast path.
    #[serde(default)]
    probes: Vec<PriceProbe>,
    #[serde(default)]
    checkpoint: Option<AppendCheckpoint>,
    /// 5×4 KiB content samples recorded at parse time (#102). Missing on
    /// older caches, but the v7 bump discards those anyway.
    #[serde(default)]
    file_fingerprint: Option<u64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistFile {
    version: u32,
    pricing_stamp: String,
    /// Baked-pricing revision the entries were priced under. Probes only
    /// witness catalog lookups — a changed corrections revision means the
    /// pricing *code* changed, which probes can't vouch for.
    #[serde(default)]
    corrections: u32,
    entries: Vec<PersistEntry>,
}

/// Parser revisions, one per scanner family. Bump ONLY the family whose
/// parsing logic changed; every other source keeps its cached files. The
/// global PERSIST_VERSION stays for cross-source/or cache-format changes.
fn parser_rev_for(source: &str) -> u32 {
    match source {
        "claude" => 1,
        "codex" => 1,
        "zcode" => 1,
        "pi" => 1,
        "grok" => 1,
        "qwen" => 1,
        "kimi" => 1,
        "gemini" => 1,
        _ => 1,
    }
}

fn parser_entry_current(entry: &PersistEntry) -> bool {
    !entry.source.is_empty() && entry.parser_rev == parser_rev_for(&entry.source)
}

fn persist_path() -> PathBuf {
    providers::config_dir().join("spend_cache.json")
}

/// Loads the persisted cache into the in-memory map, once per app run.
/// Runs after pricing::ensure_fresh() so the stamp reflects any catalog
/// download that just happened. An exact stamp match loads everything; a
/// stamp mismatch (a catalog file changed) replays each entry's price
/// probes and keeps the entries whose prices didn't move — only a version
/// or corrections-revision change discards the cache wholesale.
fn load_persisted_cache() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let Ok(raw) = fs::read_to_string(persist_path()) else { return };
        let Ok(doc) = serde_json::from_str::<PersistFile>(&raw) else { return };
        if doc.version != PERSIST_VERSION {
            return;
        }
        if doc.corrections != pricing::corrections_rev() {
            CORRECTIONS_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let stamp_matches = doc.pricing_stamp == pricing::catalog_stamp();
        if !stamp_matches {
            // Kept entries get re-persisted under the fresh stamp even if
            // no file re-parses this run.
            CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let gen = pricing::generation();
        let Ok(mut map) = cache().lock() else { return };
        for e in doc.entries {
            if !parser_entry_current(&e) {
                continue; // only this source re-parses; siblings stay cached
            }
            let mut data = FileData::default();
            for (day, model, cost, tokens) in e.days {
                data.days.insert((day, model), (cost, tokens));
            }
            data.unpriced = e.unpriced.into_iter().collect();
            data.stored = e.stored.into_iter().collect();
            data.estimated = e.estimated.into_iter().collect();
            if !stamp_matches && !probes_still_vouch(&e.probes, &data) {
                continue; // a price this file used changed — re-parse it
            }
            let mtime = SystemTime::UNIX_EPOCH
                + std::time::Duration::new(e.mtime_secs, e.mtime_nanos);
            map.insert(
                e.path,
                FileEntry {
                    mtime,
                    size: e.size,
                    source: e.source,
                    gen,
                    probes: e.probes,
                    data,
                    checkpoint: e.checkpoint,
                    file_fingerprint: e.file_fingerprint,
                },
            );
        }
    });
}

/// Writes the cache back to disk (atomically, via temp + rename) when this
/// run parsed anything new. Only entries that are current — touched this
/// run and priced under the live catalog generation — are persisted.
fn save_persisted_cache() {
    let dirty = CACHE_DIRTY.swap(false, std::sync::atomic::Ordering::Relaxed);
    let path = persist_path();
    if !dirty && path.exists() {
        return;
    }
    let gen = pricing::generation();
    let Ok(touched_set) = touched().lock() else { return };
    let Ok(map) = cache().lock() else { return };
    let entries: Vec<PersistEntry> = map
        .iter()
        .filter(|(p, e)| e.gen == gen && touched_set.contains(*p))
        .map(|(p, e)| {
            let d = e
                .mtime
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            PersistEntry {
                path: p.clone(),
                mtime_secs: d.as_secs(),
                mtime_nanos: d.subsec_nanos(),
                size: e.size,
                days: e
                    .data
                    .days
                    .iter()
                    .map(|((day, model), (cost, tokens))| (*day, model.clone(), *cost, *tokens))
                    .collect(),
                unpriced: e.data.unpriced.iter().map(|(m, c)| (m.clone(), *c)).collect(),
                stored: e.data.stored.iter().map(|(m, c)| (m.clone(), *c)).collect(),
                source: e.source.clone(),
                parser_rev: parser_rev_for(&e.source),
                estimated: {
                    let mut estimated: Vec<(i32, String)> = e.data.estimated.iter().cloned().collect();
                    estimated.sort();
                    estimated
                },
                probes: e.probes.clone(),
                checkpoint: e.checkpoint.clone(),
                file_fingerprint: e.file_fingerprint,
            }
        })
        .collect();
    let doc = PersistFile {
        version: PERSIST_VERSION,
        pricing_stamp: pricing::catalog_stamp(),
        corrections: pricing::corrections_rev(),
        entries,
    };
    let Ok(json) = serde_json::to_string(&doc) else { return };
    let _ = crate::state_file::write_json_atomic(&path, json);
}

fn day_of_utc(ts: DateTime<Utc>) -> i32 {
    ts.with_timezone(&Local).date_naive().num_days_from_ce()
}

fn add_event(data: &mut FileData, ts: DateTime<Utc>, model: &str, cost: f64, tokens: f64) {
    let entry = data
        .days
        .entry((day_of_utc(ts), model.to_string()))
        .or_insert((0.0, 0.0));
    entry.0 += cost;
    entry.1 += tokens;
}

/// add_event plus the "this price was observed after the fact" marker.
pub(crate) fn add_event_est(
    data: &mut FileData,
    ts: DateTime<Utc>,
    model: &str,
    cost: f64,
    tokens: f64,
    estimated: bool,
) {    add_event(data, ts, model, cost, tokens);
    if estimated {
        data.estimated.insert((day_of_utc(ts), model.to_string()));
    }
}

/// Local end of a calendar day (23:59:59.999) as epoch ms — the moment a
/// day-granular source is considered to have observed its whole day.
fn day_end_ms(day: i32) -> i64 {
    let Some(date) = chrono::NaiveDate::from_num_days_from_ce_opt(day) else { return 0 };
    let next = date + chrono::Duration::days(1);
    let local = next
        .and_hms_opt(0, 0, 0)
        .and_then(|dt| dt.and_local_timezone(Local).single())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    local - 1
}

/// `add_event` for dollars the log/gateway recorded itself. The distinction
/// survives into `ModelSpend.stored_cost` so the UI can say "vendor cost"
/// instead of implying Pane's catalog computed it.
fn add_stored_event(data: &mut FileData, ts: DateTime<Utc>, model: &str, cost: f64, tokens: f64) {
    add_event(data, ts, model, cost, tokens);
    *data.stored.entry(model.to_string()).or_insert(0.0) += cost;
}

/// Tally an event no catalog can price: its tokens still count (they're
/// measured, not guessed) at zero cost, so only the dollars under-report.
fn note_unpriced(data: &mut FileData, ts: DateTime<Utc>, model: &str, tokens: f64) {
    *data.unpriced.entry(model.to_string()).or_insert(0) += 1;
    if tokens > 0.0 {
        add_event(data, ts, model, 0.0, tokens);
    }
}

/// add_event with the local day already resolved — sources that store a
/// calendar day directly (cc-switch rollups) must not round-trip through a
/// synthesized timestamp.
fn add_day_event(data: &mut FileData, day: i32, model: &str, cost: f64, tokens: f64) {
    let entry = data
        .days
        .entry((day, model.to_string()))
        .or_insert((0.0, 0.0));
    entry.0 += cost;
    entry.1 += tokens;
}

fn add_day_event_est(
    data: &mut FileData,
    day: i32,
    model: &str,
    cost: f64,
    tokens: f64,
    estimated: bool,
) {
    add_day_event(data, day, model, cost, tokens);
    if estimated {
        data.estimated.insert((day, model.to_string()));
    }
}

/// note_unpriced with the local day already resolved — see `add_day_event`.
fn note_unpriced_day(data: &mut FileData, day: i32, model: &str, tokens: f64) {
    *data.unpriced.entry(model.to_string()).or_insert(0) += 1;
    if tokens > 0.0 {
        add_day_event(data, day, model, 0.0, tokens);
    }
}

/// The set of local days a scan owns.
fn day_set(data: &FileData) -> HashSet<i32> {
    data.days.keys().map(|(day, _)| *day).collect()
}

/// Drop whole days from a scan (another source owns those days — see the
/// cc-switch merge rules in `collect_daily`). Unpriced tallies carry no day
/// info, so models left on no surviving day are pruned: a ⚠ for a day the
/// scan no longer owns would be a false alarm.
fn retain_days(data: &mut FileData, keep: impl Fn(i32) -> bool) {
    data.days.retain(|(day, _), _| keep(*day));
    let live: HashSet<&str> = data.days.keys().map(|(_, m)| m.as_str()).collect();
    data.unpriced.retain(|model, _| live.contains(model.as_str()));
    data.stored.retain(|model, _| live.contains(model.as_str()));
}

/// Layer in only the days `target` lacks: a day with any target row stays
/// entirely the target's, so the two sources never mix within a day and
/// nothing counts twice. Unpriced tallies follow the models actually moved
/// (they carry no day info of their own).
fn merge_missing_days(target: &mut FileData, source: FileData) {
    if source.days.is_empty() {
        return;
    }
    let have = day_set(target);
    let mut moved: HashSet<String> = HashSet::new();
    for ((day, model), (cost, tokens)) in source.days {
        if have.contains(&day) {
            continue;
        }
        moved.insert(model.clone());
        let entry = target.days.entry((day, model)).or_insert((0.0, 0.0));
        entry.0 += cost;
        entry.1 += tokens;
    }
    for (model, count) in source.unpriced {
        if moved.contains(&model) {
            *target.unpriced.entry(model).or_insert(0) += count;
        }
    }
    for (model, cost) in source.stored {
        if moved.contains(&model) {
            *target.stored.entry(model).or_insert(0.0) += cost;
        }
    }
    for (day, model) in source.estimated {
        if !have.contains(&day) {
            target.estimated.insert((day, model));
        }
    }
}

fn merge_data(target: &mut FileData, source: FileData) {
    for (key, (cost, tokens)) in source.days {
        let entry = target.days.entry(key).or_insert((0.0, 0.0));
        entry.0 += cost;
        entry.1 += tokens;
    }
    for (model, count) in source.unpriced {
        *target.unpriced.entry(model).or_insert(0) += count;
    }
    for (model, cost) in source.stored {
        *target.stored.entry(model).or_insert(0.0) += cost;
    }
    target.estimated.extend(source.estimated);
}

/// A ledger pi day owns both destinations; its aggregate belongs to Claude.
fn compose_pi_days(mut claude: FileData, mut codex: FileData, ledger: FileData) -> (FileData, FileData) {
    if !ledger.days.is_empty() {
        let owned = day_set(&ledger);
        retain_days(&mut claude, |day| !owned.contains(&day));
        retain_days(&mut codex, |day| !owned.contains(&day));
        merge_data(&mut claude, ledger);
    }
    (claude, codex)
}

/// Ranked model list for one window: top models by cost, anything past the
/// fifth name or under a 5% share folds into "Other".
fn finalize_models(
    raw: HashMap<String, (f64, f64)>,
    window_cost: f64,
    unpriced: &HashMap<String, u64>,
    stored: &HashMap<String, f64>,
) -> Vec<ModelSpend> {
    let mut list: Vec<ModelSpend> = raw
        .into_iter()
        .map(|(model, (cost, tokens))| {
            let missing_pricing = unpriced.get(&model).copied().unwrap_or(0) > 0;
            let stored_cost = stored.get(&model).copied().filter(|c| *c > 0.0);
            ModelSpend { model, cost, tokens, stored_cost, missing_pricing }
        })
        .collect();
    list.sort_by(|a, b| b.cost.partial_cmp(&a.cost).unwrap_or(std::cmp::Ordering::Equal));

    let mut named = Vec::new();
    let mut other = ModelSpend {
        model: "Other".into(),
        cost: 0.0,
        tokens: 0.0,
        stored_cost: None,
        missing_pricing: false,
    };
    for (i, m) in list.into_iter().enumerate() {
        let share = if window_cost > 0.0 { m.cost / window_cost } else { 0.0 };
        if i < 5 && (share >= 0.05 || i == 0 || m.missing_pricing) {
            named.push(m);
        } else {
            other.cost += m.cost;
            other.tokens += m.tokens;
            if let Some(c) = m.stored_cost {
                *other.stored_cost.get_or_insert(0.0) += c;
            }
            other.missing_pricing |= m.missing_pricing;
        }
    }
    if other.cost > 0.001 || other.tokens > 0.0 || other.missing_pricing {
        named.push(other);
    }
    named
}

/// Qoder CN persists no usable token counters (its session jsonl carries
/// all-zero usage), but its credits ledger does move. Official docs price
/// credits per task (Ask ≈ 3-4, Agent ≈ 7-50 per request), not per token, so
/// tokens here are a blended estimate behind one tunable constant; the row is
/// flagged `estimated` everywhere it renders.


fn build_spend(id: impl Into<String>, name: impl Into<String>, data: FileData) -> ProviderSpend {
    let id = id.into();
    let name = name.into();
    let today = Local::now().date_naive().num_days_from_ce();
    let FileData { days, unpriced, stored, estimated } = data;
    let estimated_day_set: HashSet<i32> = estimated.iter().map(|(day, _)| *day).collect();
    let mut unpriced_models: Vec<String> = unpriced.keys().cloned().collect();
    unpriced_models.sort();
    unpriced_models.truncate(5);
    let billing_mode = billing_mode_for(&id);
    let pricing_mode = pricing_mode_for(&id, false, unpriced.values().sum());
    let mut sp = ProviderSpend {
        days: days.clone(),
        estimated_cells: estimated,
        id,
        name,
        today: Window::default(),
        yesterday: Window::default(),
        last30: Window::default(),
        trend: vec![0.0; TREND_DAYS],
        trend_cost: vec![0.0; TREND_DAYS],
        unpriced: unpriced.values().sum(),
        unpriced_models,
        estimated: false,
        billing_mode,
        pricing_mode,
        cc_sourced_days: SpendWindowDays::default(),
        likely_undercount_days: SpendWindowDays::default(),
        estimated_days: SpendWindowDays::of(&estimated_day_set),
    };
    let mut models: [HashMap<String, (f64, f64)>; 3] =
        [HashMap::new(), HashMap::new(), HashMap::new()];

    for ((day, model), (cost, tokens)) in days {
        let mut bump = |idx: usize, w: &mut Window| {
            w.cost += cost;
            w.tokens += tokens;
            let entry = models[idx].entry(model.clone()).or_insert((0.0, 0.0));
            entry.0 += cost;
            entry.1 += tokens;
        };
        if day == today {
            bump(0, &mut sp.today);
        }
        if day == today - 1 {
            bump(1, &mut sp.yesterday);
        }
        if day > today - TREND_DAYS as i32 {
            bump(2, &mut sp.last30);
            let idx = (day - (today - TREND_DAYS as i32 + 1)) as usize;
            if idx < TREND_DAYS {
                sp.trend[idx] += tokens;
                sp.trend_cost[idx] += cost;
            }
        }
    }

    let [m0, m1, m2] = models;
    sp.today.models = finalize_models(m0, sp.today.cost, &unpriced, &stored);
    sp.yesterday.models = finalize_models(m1, sp.yesterday.cost, &unpriced, &stored);
    sp.last30.models = finalize_models(m2, sp.last30.cost, &unpriced, &stored);
    sp
}

/// How deep below a scan root directories are visited. Session logs nest a
/// handful of levels at most; the cap keeps a pathological tree from turning
/// the walk into an unbounded crawl.
const MAX_SCAN_DEPTH: usize = 16;

/// Upper bound on directories inspected per scan root, so a link into a huge
/// tree (or `/`) can't stall the refresh thread.
const MAX_SCAN_DIRS: usize = 20_000;

/// All .jsonl files under `root` modified in the last 31 days.
/// Symlinks and junctions are followed throughout: directories are resolved
/// through links when recursing, and the recency check below reads the
/// *target* file's mtime — a link's own (usually ancient) timestamp must not
/// hide logs a user relocated to another drive.
///
/// Because links are followed, the walk is iterative and bounded: it stops at
/// `MAX_SCAN_DEPTH` levels, visits at most `MAX_SCAN_DIRS` directories, and
/// skips canonical paths already seen, so a link cycle can't spin forever.
fn is_log_file(path: &Path, include_zst: bool) -> bool {
    if path.extension().is_some_and(|e| e == "jsonl") {
        return true;
    }
    include_zst
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".jsonl.zst"))
}

fn recent_jsonl_files(root: &Path, out: &mut Vec<PathBuf>) {
    recent_log_files(root, out, false);
}

fn recent_log_files(root: &Path, out: &mut Vec<PathBuf>, include_zst: bool) {
    recent_files_matching(root, out, |path| is_log_file(path, include_zst));
}

/// Walk `root` with the shared guards (depth, directory budget, canonical
/// seen-set) and collect the files `accept` names. The 31-day window applies
/// to every source, so a log family that wants older data needs its own path,
/// not a second hand-written recursion.
fn recent_files_matching<F: Fn(&Path) -> bool>(
    root: &Path,
    out: &mut Vec<PathBuf>,
    accept: F,
) {
    let cutoff = SystemTime::now() - Duration::from_secs(31 * 86_400);
    // Canonical paths of link targets already entered. Cycles and aliases can
    // only form through links, so plain directories skip the canonicalize —
    // on Windows it opens a real handle per directory (plus an antivirus
    // round-trip), which made every refresh crawl on big log trees.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<(PathBuf, usize)> = Vec::new();
    let mut dirs_visited = 0usize;
    // Set when any link is traversed: a link can alias a subtree that is
    // also reached directly, so only then do the collected files need a
    // canonical-identity dedup (below). Link-free trees pay nothing.
    let mut followed_link = false;
    let first_new = out.len();

    seen.insert(fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf()));
    stack.push((root.to_path_buf(), 0));

    while let Some((dir, depth)) = stack.pop() {
        if !crate::wsl::scan_current() {
            return;
        }
        dirs_visited += 1;
        if dirs_visited > MAX_SCAN_DIRS {
            eprintln!(
                "[pane] spend: scan of {} stopped after {MAX_SCAN_DIRS} directories — results may be partial",
                root.display()
            );
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            // The listing itself carries the entry type (free on Windows —
            // no extra stat). Symlinks/junctions report as symlink here, not
            // as their target type.
            let Ok(ftype) = entry.file_type() else { continue };
            if ftype.is_dir() {
                if depth + 1 > MAX_SCAN_DEPTH {
                    continue;
                }
                stack.push((path, depth + 1));
            } else if ftype.is_symlink() {
                // Links still resolve (relocated logs must be found), but
                // only they pay for canonicalize and the seen-set gate.
                let Ok(meta) = fs::metadata(&path) else { continue };
                if meta.is_dir() {
                    if depth + 1 > MAX_SCAN_DEPTH {
                        continue;
                    }
                    let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if seen.insert(canonical) {
                        followed_link = true;
                        stack.push((path, depth + 1));
                    }
                } else if accept(&path)
                    && meta.modified().map(|m| m >= cutoff).unwrap_or(true)
                {
                    // Target metadata, so a link's own ancient mtime can't
                    // hide a recently written log.
                    followed_link = true;
                    out.push(path);
                }
            } else if accept(&path) {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.modified().map(|m| m >= cutoff).unwrap_or(true) {
                    out.push(path);
                }
            }
        }
    }

    // A traversed link may alias a subtree that was also walked directly
    // (either order), which would list — and count — the same log twice
    // under two spellings. Dedup by canonical identity, keeping the first
    // spelling so codex's sessions/-relative dedup keeps working.
    if followed_link {
        let tail: Vec<PathBuf> = out.split_off(first_new);
        let mut identities: HashSet<PathBuf> = HashSet::new();
        for path in tail {
            let id = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if identities.insert(id) {
                out.push(path);
            }
        }
    }
}

/// Parses one file into per-day totals, via the cache when unchanged.
fn file_days(path: &Path, source: &str, parse: &mut dyn FnMut(&str, &mut FileData)) -> FileData {
    let Ok(meta) = fs::metadata(path) else { return FileData::default() };
    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let size = meta.len();

    if let Ok(mut t) = touched().lock() {
        t.insert(path.to_path_buf());
    }
    let gen = pricing::generation();
    if let Ok(mut map) = cache().lock() {
        if let Some(entry) = map.get_mut(path) {
            // mtime+size is not identity: sync tools rewrite in place and
            // restore both. The sampled fingerprint decides whether this is
            // still the file we parsed (#102).
            let unchanged = entry.mtime == mtime
                && entry.size == size
                && entry.file_fingerprint.is_some()
                && sample_fingerprint(path, size) == entry.file_fingerprint;
            if unchanged {
                if entry.gen == gen {
                    // A cached file still counts as opened, and its cached
                    // summary still says whether the parse ever yielded
                    // usage — that is what the coverage sentinel reports.
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
                // A catalog refreshed mid-run (generation bump). The file
                // itself is unchanged — keep its summary if every price it
                // used still answers the same, instead of re-reading it.
                if probes_still_vouch(&entry.probes, &entry.data) {
                    entry.gen = gen;
                    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
            }
        }
    }

    let mut data = FileData::default();
    PROBES.with(|p| *p.borrow_mut() = Some(Vec::new()));
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => {
            // Exists (metadata succeeded) but unreadable this pass — antivirus
            // lock, permissions blip. Do not cache an empty result: empty
            // probes would vouch on the next catalog refresh and the session
            // would vanish for good.
            PROBES.with(|p| {
                p.borrow_mut().take();
            });
            return FileData::default();
        }
    };
    let mut read_ok = true;
    for line in BufReader::new(file).lines() {
        match line {
            Ok(line) => parse(&line, &mut data),
            Err(_) => {
                read_ok = false;
                break;
            }
        }
    }
    let probes = PROBES.with(|p| p.borrow_mut().take()).unwrap_or_default();
    if !read_ok {
        return data;
    }

    if let Ok(mut map) = cache().lock() {
        map.insert(
            path.to_path_buf(),
            FileEntry {
                mtime,
                size,
                source: source.to_string(),
                gen,
                probes,
                data: data.clone(),
                checkpoint: None,
                file_fingerprint: sample_fingerprint(path, size),
            },
        );
    }
    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
    note_seen(source, path, !data.days.is_empty());
    data
}

/// Persisted parser state is capped so one enormous rollout cannot turn the
/// spend cache into a multi-megabyte file. Overflow still returns the parsed
/// data; the next append simply re-reads the whole file.
const CHECKPOINT_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Bytes hashed on each side of a resume offset. A resize in place that
/// rewrites the prefix but keeps the last 4 KiB intact is indistinguishable
/// from an append without hashing the whole prefix; the size check plus this
/// boundary makes that accident unlikely while staying O(4 KiB).
const CHECKPOINT_BOUNDARY: u64 = 4096;

fn boundary_hash(path: &Path, end: u64) -> Option<u64> {
    let start = end.saturating_sub(CHECKPOINT_BOUNDARY);
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((end - start) as usize);
    file.take(end - start).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 != end - start {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    buf.hash(&mut hasher);
    Some(hasher.finish())
}

/// Content-identity sampling (#102). `boundary_hash` only sees the bytes just
/// before a resume offset, and the fast path used to trust mtime+size alone:
/// OneDrive/Dropbox/rsync can rewrite a file while preserving both, which made
/// Pane resume a parser state from a different file body. Five 4 KiB windows
/// (start, 25%, 50%, 75%, end) over the file — the recorded prefix, when a
/// resume is checked — catch prefix rewrites and middle edits without reading
/// whole multi-hundred-MB logs. Files under 20 KiB are hashed in full.
const FINGERPRINT_SAMPLE: u64 = 4096;
const FINGERPRINT_POINTS: u64 = 5;
const FINGERPRINT_SMALL: u64 = FINGERPRINT_SAMPLE * FINGERPRINT_POINTS;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x1000_0000_01b3;

fn fnv1a(mut hash: u64, bytes: &[u8]) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Network shares (WSL's `\\wsl.localhost\…` included) charge for every round
/// trip; two samples at the ends still catch a prefix rewrite at half the cost.
fn is_network_path(path: &Path) -> bool {
    let raw = path.as_os_str().to_string_lossy();
    raw.starts_with(r"\\") || raw.starts_with("//")
}

/// FNV-1a over up to five 4 KiB samples in `[0, end)`. `end` is the file length
/// (or the recorded prefix length when validating a resume). Returns `None`
/// when the file cannot be read, which forces a full parse instead of trusting
/// a cache entry.
fn sample_fingerprint(path: &Path, end: u64) -> Option<u64> {
    if end == 0 {
        return Some(fnv1a(FNV_OFFSET, &end.to_le_bytes()));
    }
    let mut file = fs::File::open(path).ok()?;
    let mut hash = fnv1a(FNV_OFFSET, &end.to_le_bytes());
    if end < FINGERPRINT_SMALL {
        let mut buf = Vec::with_capacity(end as usize);
        file.take(end).read_to_end(&mut buf).ok()?;
        if buf.len() as u64 != end {
            return None;
        }
        return Some(fnv1a(hash, &buf));
    }
    let points = if is_network_path(path) { 2 } else { FINGERPRINT_POINTS };
    let last = end - FINGERPRINT_SAMPLE;
    for index in 0..points {
        let start = last * index / (points - 1);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = vec![0u8; FINGERPRINT_SAMPLE as usize];
        file.read_exact(&mut buf).ok()?;
        hash = fnv1a(hash, &start.to_le_bytes());
        hash = fnv1a(hash, &buf);
    }
    Some(hash)
}

fn is_zstd(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".jsonl.zst") || n.ends_with(".jsonl.zstd"))
}

/// Parse complete newline-terminated lines from `start`. A half-written
/// trailing line is left for the next refresh so a resumed parse can never
/// lose its completion.
fn parse_lines_from<St>(
    path: &Path,
    start: u64,
    state: &mut St,
    data: &mut FileData,
    parse: &mut dyn FnMut(&mut St, &str, &mut FileData),
) -> Option<u64> {
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut offset = start;
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).ok()?;
        if n == 0 {
            break;
        }
        if buf.last() != Some(&b'\n') {
            break;
        }
        let line = String::from_utf8_lossy(&buf[..buf.len() - 1]);
        parse(state, &line, data);
        offset += n as u64;
    }
    Some(offset)
}

/// Decompressed ceiling for one `.zst` log. A rotated log is normally a few
/// megabytes; anything past this is a corrupt or hostile stream, and reading it
/// whole would allocate the entire text before a single line reached a parser.
/// Truncating at the cap bounds the peak — the parsers already tolerate partial
/// input, and what is cut is the tail, not the head.
const ZSTD_TEXT_CAP: u64 = 128 * 1024 * 1024;

fn decode_zstd_capped(file: std::fs::File, cap: u64) -> Option<Vec<u8>> {
    let decoder = zstd::stream::read::Decoder::new(file).ok()?;
    let mut bytes = Vec::new();
    // Streamed, not `decode_all`: the cap has to apply while decoding, not
    // after the buffer already exists.
    decoder.take(cap).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn parse_zstd_file<St>(
    path: &Path,
    state: &mut St,
    data: &mut FileData,
    parse: &mut dyn FnMut(&mut St, &str, &mut FileData),
) -> Option<u64> {
    let file = std::fs::File::open(path).ok()?;
    let bytes = decode_zstd_capped(file, ZSTD_TEXT_CAP)?;
    // Same tolerance as the plain-text path: one corrupt byte must not void
    // the whole file. Each line parser below still rejects junk it cannot
    // recognize, so lossy decoding only widens how much gets read, not what
    // counts.
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines() {
        parse(state, line, data);
    }
    Some(0)
}

fn take_probes() -> Vec<PriceProbe> {
    PROBES.with(|p| p.borrow_mut().take()).unwrap_or_default()
}

fn merge_probes(mut old: Vec<PriceProbe>, new: Vec<PriceProbe>) -> Vec<PriceProbe> {
    if old.iter().any(|p| matches!(p, PriceProbe::Overflow)) {
        return old;
    }
    for probe in new {
        if !old.contains(&probe) {
            old.push(probe);
        }
        if old.len() > MAX_PROBES_PER_FILE {
            return vec![PriceProbe::Overflow];
        }
    }
    old
}

fn checkpoint_for<St: Serialize>(path: &Path, offset: u64, state: &St) -> Option<AppendCheckpoint> {
    let state = serde_json::to_value(state).ok()?;
    if serde_json::to_vec(&state).ok()?.len() > CHECKPOINT_MAX_BYTES {
        return None;
    }
    Some(AppendCheckpoint {
        offset,
        boundary_hash: boundary_hash(path, offset)?,
        state,
    })
}

/// Stateful sibling of [`file_days`] for append-only logs. Unchanged files
/// use the cached summary; a grown file resumes at its saved offset and
/// merges only the new events; every anomaly (shrink, catalog change,
/// boundary mismatch, unreadable checkpoint, partial last line) falls back
/// to a full re-read. `zstd` inputs are always decompressed in full because
/// a byte offset inside a compressed stream is not a reliable resume point.
fn file_days_with_state<St>(
    path: &Path,
    source: &str,
    parse: &mut dyn FnMut(&mut St, &str, &mut FileData),
) -> FileData
where
    St: Default + Serialize + serde::de::DeserializeOwned,
{
    let Ok(meta) = fs::metadata(path) else { return FileData::default() };
    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let size = meta.len();
    if let Ok(mut t) = touched().lock() {
        t.insert(path.to_path_buf());
    }
    let gen = pricing::generation();
    if let Ok(mut map) = cache().lock() {
        if let Some(entry) = map.get_mut(path) {
            let unchanged = entry.mtime == mtime
                && entry.size == size
                && entry.file_fingerprint.is_some()
                && sample_fingerprint(path, size) == entry.file_fingerprint;
            if unchanged {
                if entry.gen == gen {
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
                if probes_still_vouch(&entry.probes, &entry.data) {
                    entry.gen = gen;
                    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
            }
        }
    }

    if !is_zstd(path) {
        let cached = cache().lock().ok().and_then(|map| map.get(path).cloned());
        if let Some(entry) = cached {
            // A resume needs both halves: the old cursor must still describe
            // the same prefix (whole-file samples over the recorded length),
            // and the 4 KiB boundary must still match. A sync rewrite that
            // preserved the tail is caught by the fingerprint (#102).
            let prefix_ok = entry.file_fingerprint.is_some()
                && sample_fingerprint(path, entry.size) == entry.file_fingerprint;
            if entry.gen == gen && size > entry.size && prefix_ok {
                if let Some(cp) = entry.checkpoint.clone() {
                    if cp.offset <= entry.size
                        && boundary_hash(path, cp.offset) == Some(cp.boundary_hash)
                    {
                        if let Ok(mut state) = serde_json::from_value::<St>(cp.state) {
                            let mut data = entry.data.clone();
                            PROBES.with(|p| *p.borrow_mut() = Some(Vec::new()));
                            if let Some(offset) =
                                parse_lines_from(path, cp.offset, &mut state, &mut data, parse)
                            {
                                let probes = merge_probes(entry.probes, take_probes());
                                let checkpoint = checkpoint_for(path, offset, &state);
                                if let Ok(mut map) = cache().lock() {
                                    map.insert(
                                        path.to_path_buf(),
                                        FileEntry {
                                            mtime,
                                            size,
                                            source: source.to_string(),
                                            gen,
                                            probes,
                                            data: data.clone(),
                                            checkpoint,
                                            file_fingerprint: sample_fingerprint(path, size),
                                        },
                                    );
                                }
                                CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                                note_seen(source, path, !data.days.is_empty());
                                return data;
                            }
                            PROBES.with(|p| {
                                p.borrow_mut().take();
                            });
                        }
                    }
                }
            }
            // The fast path did not apply. Say why: every branch below reads
            // the whole file, which on a multi-hundred-MB log is the
            // expensive outcome nobody was told about.
            let reason = if size <= entry.size {
                "truncated"
            } else if !prefix_ok {
                "rewritten"
            } else if entry.gen != gen {
                "catalog_changed"
            } else if entry.checkpoint.is_none() {
                "no_checkpoint"
            } else {
                "boundary_mismatch"
            };
            note_pin(source, path, reason);
        }
    }

    let mut state = St::default();
    let mut data = FileData::default();
    PROBES.with(|p| *p.borrow_mut() = Some(Vec::new()));
    let offset = if is_zstd(path) {
        parse_zstd_file(path, &mut state, &mut data, parse)
    } else {
        parse_lines_from(path, 0, &mut state, &mut data, parse)
    };
    let probes = take_probes();
    let Some(offset) = offset else {
        return data;
    };
    let checkpoint = if is_zstd(path) { None } else { checkpoint_for(path, offset, &state) };
    if let Ok(mut map) = cache().lock() {
        map.insert(
            path.to_path_buf(),
            FileEntry {
                mtime,
                size,
                source: source.to_string(),
                gen,
                probes,
                data: data.clone(),
                checkpoint,
                file_fingerprint: sample_fingerprint(path, size),
            },
        );
    }
    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
    note_seen(source, path, !data.days.is_empty());
    data
}

fn parse_ts(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let value = value?;
    if let Some(s) = value.as_str() {
        return DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc));
    }
    if let Some(n) = value.as_i64() {
        // Heuristic: values past ~2001-09 in ms are millisecond stamps.
        let ms = if n > 1_000_000_000_000 { n } else { n * 1000 };
        return DateTime::from_timestamp_millis(ms);
    }
    None
}

// ---------------------------------------------------------------------------
// Pricing (dollars per million tokens: input, output, cache read, cache write)
// ---------------------------------------------------------------------------

fn claude_price(model: &str) -> Option<(f64, f64, f64, f64)> {
    let m = model.to_lowercase();
    if m.contains("opus") {
        Some((15.0, 75.0, 1.5, 18.75))
    } else if m.contains("sonnet") {
        Some((3.0, 15.0, 0.3, 3.75))
    } else if m.contains("haiku") {
        Some((1.0, 5.0, 0.1, 1.25))
    } else {
        // Unknown model (or a new family): rely on the log's own costUSD;
        // counting tokens at a guessed price would fabricate dollars.
        None
    }
}

fn codex_price(model: &str) -> (f64, f64, f64) {
    let m = model.to_lowercase();
    // 6-series backstop (official 2026-09 pricing): keeps a fresh-offline
    // first run — supplement, catalogs and probe cache all empty — from
    // billing the new models at the gpt-5 default below. Full "gpt-6…"
    // patterns so "gpt-5.6-sol" can never match the 6-sol arm. Reached
    // only when every catalog source missed; cache write bills at input
    // here, as it always has on this static path.
    if m.contains("gpt-6.1-sol") {
        return (2.0, 10.0, 0.1);
    }
    if m.contains("gpt-6-sol") {
        return (2.0, 10.0, 0.2);
    }
    if m.contains("gpt-6-luna") {
        return (0.10, 0.5, 0.01);
    }
    if m.contains("gpt-6-astra") {
        return (10.0, 50.0, 1.0);
    }
    if m.contains("mini") || m.contains("spark") {
        (0.25, 2.0, 0.025)
    } else {
        // gpt-5 family / codex defaults
        (1.25, 10.0, 0.125)
    }
}

fn grok_price(model: &str) -> (f64, f64) {
    let m = model.to_lowercase();
    // Grok 4.6's "fast" is a 2x PREMIUM speed tier (launch post: "twice
    // the price"), the opposite of the older grok-4-fast/grok-code-fast
    // line where "fast" meant a smaller, cheaper model — 4.6 slugs must
    // never fall into that cheap branch. (Normally unreachable: the
    // baked-in catalog entry resolves 4.6 before this backstop.)
    if m.contains("4.6") || m.contains("4-6") {
        if m.contains("fast") {
            (4.0, 12.0)
        } else {
            (2.0, 6.0)
        }
    } else if m.contains("code") || m.contains("fast") {
        (0.2, 1.5)
    } else {
        (3.0, 15.0)
    }
}

// ---------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------

/// Token buckets of one Claude usage object — a message's `usage` or one
/// advisor iteration inside `usage.iterations` (same field names). `None`
/// when the required input/output counts are missing, or when `speed`
/// carries a value outside the known set (an unrecognized log shape — the
/// Mac skips those lines too).
struct ClaudeTokens {
    input: f64,
    output: f64,
    cache_read: f64,
    w5m: f64,
    w1h: f64,
    fast: bool,
}

impl ClaudeTokens {
    fn total(&self) -> f64 {
        self.input + self.output + self.cache_read + self.w5m + self.w1h
    }
}

fn claude_tokens(u: &Value) -> Option<ClaudeTokens> {
    let input = u.get("input_tokens").and_then(Value::as_f64)?;
    let output = u.get("output_tokens").and_then(Value::as_f64)?;
    let speed = u.get("speed").and_then(Value::as_str);
    if let Some(s) = speed {
        if s != "fast" && s != "standard" {
            return None;
        }
    }
    let num = |k: &str| u.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let cache_write = num("cache_creation_input_tokens");
    // Cache writes split by lifetime when the breakdown is present —
    // 1-hour writes bill at twice the input rate.
    let (w5m, w1h) = match u.get("cache_creation") {
        Some(cc) => {
            let g = |k: &str| cc.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let (a, b) = (g("ephemeral_5m_input_tokens"), g("ephemeral_1h_input_tokens"));
            if a + b > 0.0 { (a, b) } else { (cache_write, 0.0) }
        }
        None => (cache_write, 0.0),
    };
    Some(ClaudeTokens {
        input,
        output,
        cache_read: num("cache_read_input_tokens"),
        w5m,
        w1h,
        fast: speed == Some("fast"),
    })
}

/// Price one Claude entry at its event time: observation pin (live catalog
/// fallback) → None (excluded, never a guessed $0). Fast-flagged requests
/// resolve on their own "fast" tier, whose multiplier is frozen in the pin.
fn claude_cost(model: &str, t: &ClaudeTokens, ts_ms: i64) -> Option<(f64, bool)> {
    let tier = if t.fast { "fast" } else { "std" };
    let priced = probe_price("claude", model, tier, ts_ms);
    let price = priced.price?;
    let u = pricing::Usage {
        input: t.input,
        output: t.output,
        cache_read: t.cache_read,
        cache_write_5m: t.w5m,
        cache_write_1h: t.w1h,
    };
    Some((pricing::request_cost(&price, &u, true), priced.estimated))
}

/// Per-file dedup state for the Claude scanner.
#[derive(Default, Serialize, Deserialize)]
struct ClaudeFileState {
    /// (message id, request id) pairs already counted.
    seen: HashSet<String>,
    /// message id → whether its first occurrence was a sidechain line.
    seen_mids: HashMap<String, bool>,
}

/// Parse one Claude Code session-log line into spend events. Persisted
/// `claude -p` runs write the same assistant records (entrypoint "sdk-cli"),
/// so they count like interactive usage; `--no-session-persistence` runs
/// write no log at all.
fn claude_line(st: &mut ClaudeFileState, line: &str, data: &mut FileData) {
    if !line.contains("\"type\":\"assistant\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if v.get("type").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    let Some(ts) = parse_ts(v.get("timestamp")) else { return };
    let usage = v.pointer("/message/usage").cloned().unwrap_or(Value::Null);
    let Some(t) = claude_tokens(&usage) else { return };

    // Resumed sessions repeat messages under the same request id, and
    // sidechain logs replay the parent's message under a *fresh* request id
    // — dedupe on both. Keep-first: the parent line precedes its sidechain
    // replay in the log. (The Mac also re-prefers a parent that arrives
    // after its sidechain copy; a streaming pass can't retract an event, so
    // that rarer order keeps the sidechain copy — still counted once.)
    let sidechain = v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false);
    if let Some(mid) = v.pointer("/message/id").and_then(Value::as_str) {
        let rid = v.get("requestId").and_then(Value::as_str).unwrap_or("");
        if !st.seen.insert(format!("{mid}:{rid}")) {
            return;
        }
        if let Some(&first_was_sidechain) = st.seen_mids.get(mid) {
            if sidechain || first_was_sidechain {
                return;
            }
            // Same message id under distinct request ids with no sidechain
            // involved is a genuine retry — both count (Mac parity).
        }
        st.seen_mids.entry(mid.to_string()).or_insert(sidechain);
    }

    // `<synthetic>` is Claude Code's placeholder for tool-generated turns:
    // there is no real model to price or warn about, so only a carried
    // costUSD makes the line count (as unattributed usage).
    let model_raw = v.pointer("/message/model").and_then(Value::as_str);
    let synthetic = model_raw == Some("<synthetic>");
    let model = model_raw.unwrap_or("unknown").to_string();

    // Cost preference: the log's own costUSD → live catalog price
    // → static family fallback → excluded (never a guessed $0).
    match v.get("costUSD").and_then(Value::as_f64) {
        Some(c) => {
            let name = if synthetic { "unattributed" } else { model.as_str() };
            if t.total() > 0.0 || c > 0.0 {
                add_stored_event(data, ts, name, c, t.total());
            }
        }
        None if synthetic => {}
        None => match claude_cost(&model, &t, ts.timestamp_millis()) {
            Some((c, estimated)) => {
                if t.total() > 0.0 || c > 0.0 {
                    add_event_est(data, ts, &model, c, t.total(), estimated);
                }
            }
            None => {
                if t.total() > 0.0 {
                    note_unpriced(data, ts, &model, t.total());
                }
            }
        },
    }

    // Fable-era logs nest advisor work in `usage.iterations`. Only
    // advisor-message iterations become extra entries, under the advisor's
    // own model — ordinary message iterations are already inside the
    // parent's usage totals, and counting them again would double-count.
    let Some(iters) = usage.get("iterations").and_then(Value::as_array) else { return };
    for it in iters {
        if it.get("type").and_then(Value::as_str) != Some("advisor_message") {
            continue;
        }
        let Some(advisor) = it
            .get("model")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty() && *m != "<synthetic>")
        else {
            continue;
        };
        let Some(at) = claude_tokens(it) else { continue };
        if at.total() <= 0.0 {
            continue;
        }
        match claude_cost(advisor, &at, ts.timestamp_millis()) {
            Some((c, estimated)) => add_event_est(data, ts, advisor, c, at.total(), estimated),
            None => note_unpriced(data, ts, advisor, at.total()),
        }
    }
}

/// Move every event whose model starts with `prefix` out of `data` into a
/// new FileData (unpriced tallies included). Used to re-route usage that a
/// CLI logged on another vendor's behalf.
/// Prefix match is case-insensitive: gateways spell the same family both
/// ways ("qwen3.8-max", "Qwen/Qwen3-235B") and a case miss would leave
/// rows on the wrong card.
fn split_models(data: &mut FileData, prefix: &str) -> FileData {
    let prefix = pricing::normalize_model_key(prefix);
    let matches = |m: &str| pricing::normalize_model_key(m).starts_with(&prefix);
    let mut out = FileData::default();
    data.days.retain(|(day, model), v| {
        if matches(model) {
            out.days.insert((*day, model.clone()), *v);
            false
        } else {
            true
        }
    });
    let moved: Vec<String> =
        data.unpriced.keys().filter(|m| matches(m)).cloned().collect();
    for m in moved {
        if let Some(c) = data.unpriced.remove(&m) {
            out.unpriced.insert(m, c);
        }
    }
    let moved: Vec<String> = data.stored.keys().filter(|m| matches(m)).cloned().collect();
    for m in moved {
        if let Some(c) = data.stored.remove(&m) {
            out.stored.insert(m, c);
        }
    }
    let moved: Vec<(i32, String)> =
        data.estimated.iter().filter(|(_, m)| matches(m)).cloned().collect();
    for cell in moved {
        data.estimated.remove(&cell);
        out.estimated.insert(cell);
    }
    out
}

/// Peel the vendor prefixes Kimi usage arrives under, so rows routed from
/// other CLIs merge with the Kimi CLI's own spellings ("kimi-oauth/k3" and
/// "k3" are the same model on the same bill).
fn strip_kimi_prefix(model: &str) -> String {
    let lower = model.to_ascii_lowercase();
    ["moonshot-ai/", "moonshotai/", "kimi-code/", "kimi-oauth/", "moonshot/"]
        .iter()
        .find(|p| lower.starts_with(**p))
        .map(|p| model[p.len()..].to_string())
        .unwrap_or_else(|| model.to_string())
}

/// Kimi/Moonshot models logged by another CLI — Codex driven through a
/// router against the Kimi OAuth plan ("kimi-oauth/k3"), or a session
/// pointed at Moonshot's API ("moonshot-ai/kimi-k3"). Moonshot bills those
/// turns, not the CLI's own subscription, so the rows move to the
/// Kimi/Moonshot card with their vendor prefixes peeled.
fn split_kimi_routed(all: &mut FileData) -> FileData {
    let mut moved = FileData::default();
    for prefix in ["kimi", "moonshot"] {
        merge_data(&mut moved, split_models(all, prefix));
    }
    let mut out = FileData::default();
    for ((day, model), (cost, tokens)) in moved.days {
        let entry = out.days.entry((day, strip_kimi_prefix(&model))).or_insert((0.0, 0.0));
        entry.0 += cost;
        entry.1 += tokens;
    }
    for (model, count) in moved.unpriced {
        *out.unpriced.entry(strip_kimi_prefix(&model)).or_insert(0) += count;
    }
    for (model, cost) in moved.stored {
        *out.stored.entry(strip_kimi_prefix(&model)).or_insert(0.0) += cost;
    }
    out
}

/// Distinct days of `data` that cc-switch covers — days this card takes
/// from the ledger alone (the local scan's same-day rows were cut so no
/// request counts twice). A provenance fact, NOT a completeness claim:
/// the ledger also imports the same local session logs
/// (`data_source = session_log`), so a covered day is cc-switch's normal
/// state, not evidence of missed direct traffic. Distinct days only — the
/// day map is keyed by (day, model).
fn cc_sourced_days(data: &FileData, cc_days: &HashSet<i32>) -> HashSet<i32> {
    data.days
        .keys()
        .map(|(day, _)| *day)
        .filter(|day| cc_days.contains(day))
        .collect()
}

/// Per-day token totals (the day map is keyed by (day, model); both sides
/// normalize to the same five buckets — fresh input + output + cache read +
/// cache writes — so day sums are comparable across sources).
fn day_token_totals(data: &FileData) -> HashMap<i32, f64> {
    let mut out: HashMap<i32, f64> = HashMap::new();
    for ((day, _), (_, tokens)) in &data.days {
        *out.entry(*day).or_insert(0.0) += *tokens;
    }
    out
}

/// Days where the local Claude scan holds MORE tokens than the cc-switch
/// ledger shows for the same day. Callers pass Claude-attributed data on
/// BOTH sides (MiniMax/qwen/Kimi-routed rows stripped exactly as the
/// card's final data will be) — otherwise another vendor's coverage gap
/// would read as a Claude undercount. The day-granular cut discards the
/// local rows on ledger-covered days, so a shortfall means the card's
/// number for that day is lower than the local logs contain — cc-switch's
/// session import missing records, or its own session-dedup dropping
/// them. A LIKELY-undercount marker, not proof, which is why the
/// comparison is one-way: the ledger legitimately EXCEEDS the local scan
/// when a relay zeroed the CLI logs (the whole reason the ledger is
/// primary), and only the excess direction is flagged.
///
/// Thresholds are a judgment call (tunable, owner-adjustable at review):
/// the relative margin absorbs rounding, in-flight session writes and
/// cc-switch's normalization slop; the absolute floor keeps a near-idle
/// day from flipping on a handful of tokens.
const UNDERCOUNT_RELATIVE_MARGIN: f64 = 0.10;
const UNDERCOUNT_ABSOLUTE_FLOOR: f64 = 2_000.0;

fn likely_undercount_days(local: &FileData, cc: &FileData) -> HashSet<i32> {
    let ledger = day_token_totals(cc);
    let mut flagged = HashSet::new();
    for (day, local_total) in day_token_totals(local) {
        let Some(ledger_total) = ledger.get(&day) else {
            continue; // a day the ledger doesn't cover keeps the local rows
        };
        let excess = local_total - ledger_total;
        if excess > UNDERCOUNT_ABSOLUTE_FLOOR && excess > ledger_total * UNDERCOUNT_RELATIVE_MARGIN
        {
            flagged.insert(day);
        }
    }
    flagged
}

/// Claude Code writes one JSONL per session under ~/.claude/projects. Each
/// assistant line carries usage token counts and usually a precomputed
/// costUSD, which we prefer over our own pricing table.
///
/// Claude Code can also run against MiniMax's Anthropic-compatible endpoint
/// (ANTHROPIC_BASE_URL); those sessions log MiniMax models into the same
/// files. That usage is split out and returned separately — it belongs on
/// the MiniMax card, not Claude's.
///
/// Claude's primary source is cc-switch's ledger (`cc`/`cc_days`): its
/// proxy saw the real tokens even where a relay zeroed the CLI logs, so on
/// any day cc-switch covers, the self-scan yields outright. The cut is
/// day-granular by design — a day cc-switch covers only partially (say a
/// single proxied call among direct ones) is still counted from cc-switch
/// alone. `extra` (pi sessions driving Claude accounts) is merged after
/// that cut — pi days were already diffed against cc-switch's pi coverage
/// by the caller.
fn claude(extra: FileData, cc: FileData, cc_days: &HashSet<i32>) -> (ProviderSpend, FileData, FileData, FileData) {
    let roots = crate::wsl::explicit_or_roots(
        env_path("CLAUDE_CONFIG_DIR").map(|dir| dir.join("projects")),
        ".claude/projects",
    );

    let mut all = FileData::default();
    let mut files = Vec::new();
    for root in roots {
        if !crate::wsl::scan_current() {
            break;
        }
        files.clear();
        recent_jsonl_files(&root, &mut files);
        for file in &files {
            if !crate::wsl::scan_current() {
                break;
            }
            let data = file_days_with_state::<ClaudeFileState>(file, "claude", &mut |state, line, data| {
                claude_line(state, line, data)
            });
            merge_data(&mut all, data);
        }
    }
    // Compare Claude-attributed usage only. The ledger logs MiniMax/qwen/
    // Kimi-routed turns under the claude app too, and the local scan sees
    // its own — if the two sides cover those other vendors differently, a
    // day would flag on THEIR gap, not Claude's. Both sides are therefore
    // stripped exactly the way the card's final data will be.
    let mut local_claude = all.clone();
    let mut cc_claude = cc.clone();
    for side in [&mut local_claude, &mut cc_claude] {
        split_models(side, "MiniMax");
        split_models(side, "qwen");
        split_kimi_routed(side);
    }
    let undercount = likely_undercount_days(&local_claude, &cc_claude);
    retain_days(&mut all, |day| !cc_days.contains(&day));
    // Usage from other scanners that belongs on this card (pi sessions
    // driving a Claude account) joins before the splits below, so it gets
    // the same model-based routing as natively-logged rows.
    merge_data(&mut all, extra);
    merge_data(&mut all, cc);
    let minimax = split_models(&mut all, "MiniMax");
    // Qwen-family models in Claude Code logs mean the session ran against
    // AihubMix's Anthropic-compatible endpoint (the only way qwen slugs
    // appear there) — those dollars belong on the AihubMix card.
    let qwen_via_aihubmix = split_models(&mut all, "qwen");
    // Kimi slugs likewise mean Moonshot billed the session (Anthropic-
    // compatible endpoint or a router) — Kimi's card owns those dollars.
    let kimi_routed = split_kimi_routed(&mut all);
    let cc_days_on_card = SpendWindowDays::of(&cc_sourced_days(&all, cc_days));
    let mut sp = build_spend("claude", "Claude", all);
    sp.cc_sourced_days = cc_days_on_card;
    sp.likely_undercount_days = SpendWindowDays::of(&undercount);
    (sp, minimax, qwen_via_aihubmix, kimi_routed)
}

/// Spend for each discovered extra Claude account, scanned from that
/// account's own config dir (each dir keeps its own projects/ logs, so the
/// scopes never mix). MiniMax/qwen-routed rows split out the same way the
/// default account's do and are handed back for the caller to merge into
/// those cards.
fn claude_extra_accounts() -> (Vec<ProviderSpend>, FileData, FileData, FileData) {
    let mut spends = Vec::new();
    let mut minimax_extra = FileData::default();
    let mut qwen_extra = FileData::default();
    let mut kimi_extra = FileData::default();
    for acct in providers::claude::discover_extra_accounts() {
        if !crate::wsl::scan_current() {
            break;
        }
        if crate::wsl::is_wsl_path(&acct.dir) && !crate::wsl::enabled() {
            continue;
        }
        let root = acct.dir.join("projects");
        let mut files = Vec::new();
        recent_jsonl_files(&root, &mut files);
        let mut all = FileData::default();
        for file in files {
            if !crate::wsl::scan_current() {
                break;
            }
            let data = file_days_with_state::<ClaudeFileState>(&file, "claude", &mut |state, line, data| {
                claude_line(state, line, data)
            });
            merge_data(&mut all, data);
        }
        merge_data(&mut minimax_extra, split_models(&mut all, "MiniMax"));
        merge_data(&mut qwen_extra, split_models(&mut all, "qwen"));
        merge_data(&mut kimi_extra, split_kimi_routed(&mut all));
        spends.push(build_spend(acct.id, acct.name, all));
    }
    (spends, minimax_extra, qwen_extra, kimi_extra)
}

/// MiniMax spend: the Agent CLI's local token_usage store (its own cost_usd
/// preferred, catalog-priced otherwise) plus whatever Claude Code logged
/// while pointed at MiniMax's endpoint (passed in from the Claude scan).
/// Fold per-turn MiniMax-store events into `data` with catalog pricing;
/// rows carrying the CLI's own cost use it, unknown models go unpriced.
fn merge_agent_events(data: &mut FileData, events: Vec<providers::minimax::UsageEvent>) {
    for ev in events {
        let Some(ts) = DateTime::from_timestamp_millis(ev.ts_ms) else { continue };
        let tokens = ev.input + ev.output + ev.reasoning + ev.cache_read + ev.cache_write;
        if tokens <= 0.0 && ev.cost_usd <= 0.0 {
            continue;
        }
        // Rows carry provider-prefixed slugs ("minimax/MiniMax-M3") — the
        // bare model is what the card, catalogs, and the Claude-side split
        // all use.
        let model = ev.model.strip_prefix("minimax/").unwrap_or(&ev.model).to_string();
        if ev.cost_usd > 0.0 {
            add_stored_event(data, ts, &model, ev.cost_usd, tokens);
            continue;
        }
        let priced = probe_lookup("minimax", &model, ts.timestamp_millis());
        match priced.price {
            Some(p) => {
                let u = pricing::Usage {
                    input: ev.input,
                    output: ev.output + ev.reasoning,
                    cache_read: ev.cache_read,
                    cache_write_5m: ev.cache_write,
                    cache_write_1h: 0.0,
                };
                add_event_est(
                    data,
                    ts,
                    &model,
                    pricing::request_cost(&p, &u, true),
                    tokens,
                    priced.estimated,
                );
            }
            None => note_unpriced(data, ts, &model, tokens),
        }
    }
}

fn minimax(extra: FileData) -> ProviderSpend {
    let mut data = extra;
    merge_agent_events(&mut data, providers::minimax::collect_usage_events());
    build_spend("minimax", "MiniMax", data)
}

/// The MiniMax CLI's own v2 store as day-level data — the mcode backfill
/// source for days cc-switch's proxy never recorded.
fn minimax_agent_v2_data() -> FileData {
    let mut data = FileData::default();
    merge_agent_events(&mut data, providers::minimax::collect_v2_usage_events());
    data
}

/// One-shot cursor prefetch inspired by CC Switch's `load_sync_cursors`:
/// snapshots `(mtime_ms, size)` for every cached file under a single mutex
/// acquisition so scanning large session directories avoids per-file locking.
#[allow(dead_code)]
fn prefetch_file_cursors() -> HashMap<PathBuf, (SystemTime, u64)> {
    let map = cache().lock().unwrap_or_else(|e| e.into_inner());
    map.iter()
        .map(|(path, entry)| (path.clone(), (entry.mtime, entry.size)))
        .collect()
}

/// Oh My Pi (`omp`) session JSONL reader (schema mirrors CC Switch's
/// `session_usage_omp.rs` synthetic fixture; marked `needs_probe` in
/// `spend/sources/mod.rs` until calibrated against a real local log).
/// When sharing a root with Pi, only files whose first line is a `title`
/// slot belong to Oh My Pi so turns are never double-counted.
#[allow(dead_code)]
fn omp_opens_with_title_slot(path: &Path) -> bool {
    use std::io::{BufRead, BufReader, Read};
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut line = String::new();
    if BufReader::new(file.take(4096)).read_line(&mut line).is_err() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(line.trim())
        .is_ok_and(|v| v.get("type").and_then(|t| t.as_str()) == Some("title"))
}

#[allow(dead_code)]
fn omp_files_data(files: &[PathBuf]) -> FileData {
    let mut data = FileData::default();
    let mut seen_ids = std::collections::HashSet::<String>::new();
    for path in files {
        let Ok(raw) = std::fs::read_to_string(path) else { continue };
        for line in raw.lines() {
            let Ok(ev) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            let ev_type = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let (carrier, model_owner) = match ev_type {
                "message" => {
                    let Some(msg) = ev.get("message") else { continue };
                    if msg.get("role").and_then(|v| v.as_str()) != Some("assistant") {
                        continue;
                    }
                    (msg, msg)
                }
                "model_usage" => (&ev, &ev),
                _ => continue,
            };
            if let Some(id) = ev.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                if !seen_ids.insert(id.to_string()) {
                    continue;
                }
            }
            let Some(usage) = carrier.get("usage") else { continue };
            let num = |k: &str| usage.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let input = num("input");
            let output = num("output");
            let cache_read = num("cacheRead");
            let cache_write = num("cacheWrite");
            let tokens = input + output + cache_read + cache_write;
            if tokens <= 0.0 {
                continue;
            }
            let ts = ev
                .get("timestamp")
                .and_then(|v| v.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));
            let Some(ts) = ts else { continue };
            let model = model_owner
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("omp")
                .to_string();
            let reported_cost = usage
                .pointer("/cost/total")
                .and_then(|v| v.as_f64())
                .filter(|c| c.is_finite() && *c > 0.0);
            if let Some(cost) = reported_cost {
                add_stored_event(&mut data, ts, &model, cost, tokens);
            } else {
                let priced = probe_lookup("omp", &model, ts.timestamp_millis());
                match priced.price {
                    Some(p) => {
                        let u = pricing::Usage {
                            input,
                            output,
                            cache_read,
                            cache_write_5m: cache_write,
                            cache_write_1h: 0.0,
                        };
                        add_event_est(
                            &mut data,
                            ts,
                            &model,
                            pricing::request_cost(&p, &u, true),
                            tokens,
                            priced.estimated,
                        );
                    }
                    None => note_unpriced(&mut data, ts, &model, tokens),
                }
            }
        }
    }
    data
}

/// DeepSeek Harness (dsh): session logs are multi-frame zstd JSONL under
/// `~/.dsh/sessions/**/session*.jsonl.zstd`. Only `assistant/message` events
/// carry usage (`data.usage.{input,output,cacheRead,total}Tokens` — the
/// streaming chunks don't, so summing messages never double-counts); day
/// attribution is the event's top-level `time` (ms). `data.model` is often
/// empty on this machine — such turns land unpriced rather than guessed.
/// Counting follows the official community tool (LeemanCheung/dsh-token-
/// usage, MIT): reasoning is already inside output, never added again.
fn dsh_data() -> FileData {
    let Some(home) = dirs::home_dir() else {
        return FileData::default();
    };
    let root = env_path("DSH_HOME")
        .unwrap_or_else(|| home.join(".dsh"))
        .join("sessions");
    dsh_files_data(&dsh_session_files(&root))
}

/// dsh names its logs `session*.jsonl.zstd`, a spelling the shared `.jsonl.zst`
/// filter does not accept. The name rule stays here; the walk guards (depth,
/// directory budget, canonical cycle dedup) come from `recent_files_matching`,
/// so this source cannot grow a second hand-written recursion to fall over on
/// a junction loop.
fn is_dsh_session_log(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("session") && n.ends_with(".jsonl.zstd"))
}

fn dsh_session_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    recent_files_matching(root, &mut files, is_dsh_session_log);
    files.sort();
    files
}

/// Pure core of [`dsh_data`] — takes explicit files so tests can feed a
/// temp directory without env races.
fn dsh_files_data(files: &[std::path::PathBuf]) -> FileData {
    let mut data = FileData::default();
    for path in files {
        let Ok(raw) = std::fs::read(path) else { continue };
        // Multi-frame zstd: a one-shot decompress only yields the first
        // frame (~200 bytes here). The streaming Decoder drains all frames.
        let Ok(bytes) = zstd::stream::decode_all(&raw[..]) else { continue };
        // Lossy like every other log family: a stray byte inside one frame
        // must not erase the whole session file.
        let text = String::from_utf8_lossy(&bytes);
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        // The assistant turns usually carry no model name; the session's
        // `request/context` event does. Use it as the file's default.
        let model_hint = events
            .iter()
            .find_map(|ev| {
                (ev.get("type").and_then(|v| v.as_str()) == Some("request/context"))
                    .then(|| ev.get("data").and_then(|d| d.get("model")).and_then(|m| m.as_str()))
                    .flatten()
            })
            .unwrap_or_default()
            .to_string();
        for ev in &events {
            if ev.get("type").and_then(|v| v.as_str()) != Some("assistant/message") {
                continue;
            }
            let Some(usage) = ev.get("data").and_then(|d| d.get("usage")) else { continue };
            let num = |k: &str| usage.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let input = num("inputTokens");
            let output = num("outputTokens");
            let cache_read = num("cacheReadTokens");
            let tokens = input + output + cache_read;
            if tokens <= 0.0 {
                continue;
            }
            let ts_ms = ev.get("time").and_then(|v| v.as_i64()).unwrap_or_default();
            let Some(ts) = DateTime::from_timestamp_millis(ts_ms) else { continue };
            let own = ev
                .get("data")
                .and_then(|d| d.get("model"))
                .and_then(|m| m.as_str())
                .unwrap_or_default();
            let model = if own.is_empty() { model_hint.as_str() } else { own };
            let priced = probe_lookup("dsh", model, ts.timestamp_millis());
            match priced.price {
                Some(p) if !model.is_empty() => {
                    let u = pricing::Usage {
                        input,
                        output,
                        cache_read,
                        cache_write_5m: 0.0,
                        cache_write_1h: 0.0,
                    };
                    add_event_est(
                        &mut data,
                        ts,
                        model,
                        pricing::request_cost(&p, &u, true),
                        tokens,
                        priced.estimated,
                    );
                }
                _ => note_unpriced(&mut data, ts, if model.is_empty() { "dsh" } else { model }, tokens),
            }
        }
    }
    data
}

/// Which spend slice a Hermes row belongs to. MiniMax- and OpenRouter-routed
/// sessions join those providers' slices (they already have cards), including
/// a custom URL pointed at those hosts. Every other route — AihubMix, a
/// custom OpenAI-compatible URL, Nous API — stays on the Hermes card.
fn hermes_bucket(billing_provider: &str, billing_base_url: &str) -> (&'static str, &'static str) {
    providers::hermes::spend_slice(billing_provider, billing_base_url)
}

/// Hermes spend, grouped per target slice. Rows are cumulative per
/// (session, model, route) — the app updates them in place while a session
/// runs — so every refresh rebuilds from the full table instead of
/// accumulating deltas. The whole session lands on its last-active day.
fn hermes() -> Vec<(&'static str, &'static str, FileData)> {
    let mut buckets: Vec<(&'static str, &'static str, FileData)> = Vec::new();
    for ev in providers::hermes::collect_usage_events() {
        let Some(ts) = DateTime::from_timestamp_millis(ev.ts_ms) else { continue };
        let tokens = ev.input + ev.output + ev.reasoning + ev.cache_read + ev.cache_write;
        if tokens <= 0.0 && ev.cost_usd <= 0.0 {
            continue;
        }
        let (id, name) = hermes_bucket(&ev.billing_provider, &ev.billing_base_url);
        let data = match buckets.iter_mut().find(|(bid, _, _)| *bid == id) {
            Some((_, _, data)) => data,
            None => {
                buckets.push((id, name, FileData::default()));
                &mut buckets.last_mut().unwrap().2
            }
        };
        if ev.cost_usd > 0.0 {
            add_stored_event(data, ts, &ev.model, ev.cost_usd, tokens);
            continue;
        }
        let slug = providers::hermes::price_lookup_slug(
            &ev.model,
            &ev.billing_provider,
            &ev.billing_base_url,
        );
        let priced = probe_lookup("hermes", &slug, ts.timestamp_millis());
        match priced.price {
            Some(p) => {
                let u = pricing::Usage {
                    input: ev.input,
                    output: ev.output + ev.reasoning,
                    cache_read: ev.cache_read,
                    cache_write_5m: ev.cache_write,
                    cache_write_1h: 0.0,
                };
                // Rows aggregate a whole session's requests, so no single
                // request can be proven long-context — stay on base rates
                // (same reasoning as the Cursor CSV scanner).
                add_event(data, ts, &ev.model, pricing::request_cost(&p, &u, false), tokens);
            }
            None => note_unpriced(data, ts, &ev.model, tokens),
        }
    }
    buckets
}

/// One `token_count` usage object, tolerating the older field spellings
/// (`prompt_tokens`, `cache_read_input_tokens`, …) the Mac scanner accepts.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct CodexRaw {
    input: f64,
    cached: f64,
    cache_write: f64,
    output: f64,
    reasoning: f64,
    total: f64,
}

fn codex_raw(v: &Value) -> CodexRaw {
    let num = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| v.get(*k).and_then(Value::as_f64))
            .unwrap_or(0.0)
    };
    let input = num(&["input_tokens", "prompt_tokens", "input"]);
    let cached = num(&["cached_input_tokens", "cache_read_input_tokens", "cached_tokens"]);
    let cache_write = num(&[
        "cache_write_input_tokens",
        "cache_creation_input_tokens",
        "cache_write_tokens",
    ]);
    let output = num(&["output_tokens", "completion_tokens", "output"]);
    let reasoning = num(&["reasoning_output_tokens", "reasoning_tokens"]);
    let reported = num(&["total_tokens"]);
    let recomputed = input + output + reasoning;
    let total = if reported > 0.0 || recomputed == 0.0 { reported } else { recomputed };
    CodexRaw { input, cached, cache_write, output, reasoning, total }
}

impl CodexRaw {
    fn any_tokens(&self) -> bool {
        self.input > 0.0
            || self.cached > 0.0
            || self.cache_write > 0.0
            || self.output > 0.0
            || self.reasoning > 0.0
    }

    /// Recover a turn delta from cumulative totals (when `last_token_usage`
    /// is absent).
    fn minus(&self, prev: Option<&CodexRaw>) -> CodexRaw {
        let p = |f: fn(&CodexRaw) -> f64| prev.map(f).unwrap_or(0.0);
        CodexRaw {
            input: (self.input - p(|r| r.input)).max(0.0),
            cached: (self.cached - p(|r| r.cached)).max(0.0),
            cache_write: (self.cache_write - p(|r| r.cache_write)).max(0.0),
            output: (self.output - p(|r| r.output)).max(0.0),
            reasoning: (self.reasoning - p(|r| r.reasoning)).max(0.0),
            total: (self.total - p(|r| r.total)).max(0.0),
        }
    }
}

/// A session_meta payload marking the file as a child session (subagent
/// spawn or fork) whose leading `token_count` lines replay the parent's
/// history. JSON `null` and blank strings count as absent — a root session
/// declaring `forked_from_id: null` must not be misclassified as a child.
fn codex_child_meta(payload: &Value) -> bool {
    let set = |k: &str| {
        payload.get(k).is_some_and(|v| match v {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            _ => true,
        })
    };
    set("forked_from_id")
        || set("parent_thread_id")
        || payload.get("thread_source").and_then(Value::as_str) == Some("subagent")
        || payload.pointer("/source/subagent").is_some_and(|v| !v.is_null())
}

/// How a child session's replayed parent history is gated until its first
/// live turn.
#[derive(Serialize, Deserialize)]
enum CodexReplayGate {
    /// Clear when `task_started.started_at` is at/after the child's creation
    /// epoch (replayed task_started lines carry the parent's older one).
    UntilStartedAt(f64),
    /// The child's session_meta had no parseable creation timestamp: clear
    /// when `started_at` is at/after that task_started line's own wall-clock
    /// second.
    SelfTimed,
}

/// Per-file parse state for one Codex rollout.
#[derive(Default, Serialize, Deserialize)]
struct CodexFileState {
    model: String,
    saw_meta: bool,
    gate: Option<CodexReplayGate>,
    fast_tier: bool,
    prev_totals: Option<CodexRaw>,
    /// Once a per-response `token_usage_record` appears, that file's
    /// `token_count` rows duplicate it (verified: same timestamp and
    /// totals) — records own the rest of the file.
    saw_usage_record: bool,
    /// Response ids already counted, so a replayed record cannot double
    /// count after a resume or compaction rewrite.
    seen_records: HashSet<String>,
}

/// Date-stamped snapshots ("gpt-5.6-sol-2026-06-01" / "-20260601") map to
/// their base slug for the provider tables below.
fn codex_dated_base(model: &str) -> String {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"-(\d{4}-\d{2}-\d{2}|\d{8})$").unwrap());
    re.replace(model, "").into_owned()
}

/// OpenAI's published long-context rates (input, output, cache read $/MTok)
/// for Codex models — the whole request switches tiers above 272k prompt
/// tokens, not the 200k Anthropic uses.
fn codex_long_context(dated: &str) -> Option<(f64, f64, f64)> {
    match dated {
        "gpt-5.4" => Some((5.0, 22.5, 0.5)),
        "gpt-5.4-pro" | "gpt-5.5-pro" => Some((60.0, 270.0, 60.0)),
        "gpt-5.5" | "gpt-5.6-sol" => Some((10.0, 45.0, 1.0)),
        // 2026-07-31 price cut: terra/luna long-context dropped with the
        // base rates (terra used to share gpt-5.4's row).
        "gpt-5.6-terra" => Some((4.0, 18.0, 0.4)),
        "gpt-5.6-luna" => Some((0.4, 1.8, 0.04)),
        // 6-series (developers.openai.com/api/docs/pricing, verified
        // 2026-10-07): >272K bills the whole request at 2× input/cache and
        // 1.5× output, same shape as 5.6. Without these rows the supplement
        // card — a flat price with no tier fields — wins and long sessions
        // silently under-report (single-direction low bias).
        "gpt-6.1-sol" => Some((4.0, 15.0, 0.2)),
        "gpt-6-sol" => Some((4.0, 15.0, 0.4)),
        "gpt-6-luna" => Some((0.2, 0.75, 0.02)),
        "gpt-6-astra" => Some((20.0, 75.0, 2.0)),
        _ => None,
    }
}

/// OpenAI publishes no cached-input discount for these Pro models: cached
/// input bills at the full input rate.
fn codex_no_cache_discount(dated: &str) -> bool {
    matches!(dated, "gpt-5.4-pro" | "gpt-5.5-pro")
}

/// Parse one Codex rollout line. Tracks the current model (turn_context),
/// the fast/priority service tier (thread_settings_applied — config.toml is
/// deliberately not consulted, toggling it must not reprice history), and a
/// child session's replay gate; normalizes each token_count into a delta
/// event.
fn codex_line(st: &mut CodexFileState, line: &str, data: &mut FileData) {
    if !(line.contains("token_count")
        || line.contains("token_usage_record")
        || line.contains("turn_context")
        || line.contains("session_meta")
        || line.contains("task_started")
        || line.contains("thread_settings_applied"))
    {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };

    // Only the file's own (first) session_meta counts — a child file replays
    // the parent's session_meta lines right after its own.
    if v.get("type").and_then(Value::as_str) == Some("session_meta") {
        if !st.saw_meta {
            st.saw_meta = true;
            if let Some(p) = v.get("payload") {
                if codex_child_meta(p) {
                    st.gate = Some(match parse_ts(v.get("timestamp")) {
                        Some(ts) => CodexReplayGate::UntilStartedAt(ts.timestamp() as f64),
                        None => CodexReplayGate::SelfTimed,
                    });
                }
                if let Some(m) = p.get("model").and_then(Value::as_str) {
                    st.model = m.to_string();
                }
            }
        }
        return;
    }

    // Newer Codex builds write one record per response. When present it is
    // the authoritative delta; the `token_count` row emitted immediately
    // afterwards repeats the same usage (same timestamp/totals) and is
    // ignored from here on.
    if v.get("type").and_then(Value::as_str) == Some("token_usage_record") {
        let Some(p) = v.get("payload") else { return };
        let id = p.get("response_id").and_then(Value::as_str).unwrap_or("");
        if !id.is_empty() && !st.seen_records.insert(id.to_string()) {
            return;
        }
        let usage = p
            .get("usage")
            .map(codex_raw)
            .filter(|u| u.any_tokens())
            .or_else(|| {
                p.get("turn_token_usage")
                    .map(codex_raw)
                    .filter(|u| u.any_tokens())
            });
        let Some(usage) = usage else { return };
        let Some(ts) = parse_ts(v.get("timestamp")) else { return };
        st.saw_usage_record = true;
        codex_emit(st, ts, &usage, data);
        return;
    }

    match v.pointer("/payload/type").and_then(Value::as_str) {
        Some("thread_settings_applied") => {
            let tier = v
                .pointer("/payload/thread_settings/service_tier")
                .or_else(|| v.pointer("/payload/service_tier"))
                .and_then(Value::as_str);
            if let Some(t) = tier {
                st.fast_tier = t == "fast" || t == "priority";
            }
            return;
        }
        Some("task_started") => {
            // The first live task_started ends a child's replayed history —
            // replayed ones carry the parent's original, older started_at.
            if let Some(gate) = &st.gate {
                if let Some(started) = v.pointer("/payload/started_at").and_then(Value::as_f64) {
                    let cleared = match gate {
                        CodexReplayGate::UntilStartedAt(t) => started >= *t,
                        CodexReplayGate::SelfTimed => parse_ts(v.get("timestamp"))
                            .is_some_and(|ts| started >= ts.timestamp() as f64),
                    };
                    if cleared {
                        st.gate = None;
                    }
                }
            }
            return;
        }
        Some("token_count") => {}
        _ => {
            // turn_context (or older shapes): update the session's model.
            if let Some(m) = v.pointer("/payload/model").and_then(Value::as_str) {
                st.model = m.to_string();
            }
            return;
        }
    }

    // Records own this file; a later token_count is its duplicate.
    if st.saw_usage_record {
        return;
    }

    // token_count from here on. A model on the line itself wins.
    if let Some(m) = v
        .pointer("/payload/model")
        .and_then(Value::as_str)
        .or_else(|| v.pointer("/payload/info/model").and_then(Value::as_str))
    {
        st.model = m.to_string();
    }
    let Some(ts) = parse_ts(v.get("timestamp")) else { return };
    let totals = v.pointer("/payload/info/total_token_usage").map(codex_raw);

    // Replayed parent history: seed the delta baseline, never count it —
    // a large parent history takes several seconds to replay, which is why
    // this is a log marker and not a time window (the Mac's old one-second
    // window leaked replays and inflated spend ~20x).
    if st.gate.is_some() {
        if let Some(t) = totals {
            st.prev_totals = Some(t);
        }
        return;
    }
    // Unchanged cumulative totals mean a re-emitted stale snapshot, not new
    // usage — even when the line repeats a last_token_usage.
    if let (Some(t), Some(p)) = (&totals, &st.prev_totals) {
        if t == p {
            return;
        }
    }
    let usage = match v.pointer("/payload/info/last_token_usage") {
        Some(l) => codex_raw(l),
        None => match &totals {
            Some(t) => t.minus(st.prev_totals.as_ref()),
            None => return,
        },
    };
    if let Some(t) = totals {
        st.prev_totals = Some(t);
    }
    if !usage.any_tokens() {
        return;
    }

    codex_emit(st, ts, &usage, data);
}

/// Price and append one Codex usage delta. Shared by `token_count` and the
/// newer per-response `token_usage_record` rows so both paths bill the same
/// way (including the cache-write bucket).
fn codex_emit(st: &CodexFileState, ts: DateTime<Utc>, usage: &CodexRaw, data: &mut FileData) {
    let model = if st.model.is_empty() { "gpt-5".to_string() } else { st.model.clone() };
    let tokens = usage.total;

    // Codex speed is a provider tier, not Cursor's `-fast` price variant: a
    // `-fast` slug resolves through its unscaled base rates and the Codex
    // multiplier applies exactly once. A fast-only third-party slug with no
    // base entry keeps its already-scaled rate, no second multiplier.
    // Auto-review keeps its own name in the breakdown; only the dollar math
    // uses the dated GPT fallback (Mac parity with OpenUsage #1085).
    let rate_source = if model.eq_ignore_ascii_case("codex-auto-review") {
        auto_review_fallback(ts)
    } else {
        model.clone()
    };
    let (rate_model, alias_fast) = match rate_source.strip_suffix("-fast") {
        Some(base) if !base.is_empty() => (base.to_string(), true),
        _ => (rate_source.clone(), false),
    };
    let ts_ms = ts.timestamp_millis();
    let tier = if alias_fast || st.fast_tier { "codex-fast" } else { "codex" };
    let priced = probe_price("codex", &rate_source, tier, ts_ms);
    let Some(p) = priced.price else {
        note_unpriced(data, ts, &model, tokens);
        return;
    };
    // `dated` still decides the long-context threshold at request time; the
    // tier rates and multiplier are already folded into the pin.
    let dated = codex_dated_base(&rate_model.to_lowercase());
    let threshold = if codex_long_context(&dated).is_some() { 272_000.0 } else { 200_000.0 };

    // `input_tokens` is the whole prompt; cache buckets are a subset.
    let cached = usage.cached.min(usage.input);
    let cache_write = usage.cache_write.min((usage.input - cached).max(0.0));
    let u = pricing::Usage {
        input: (usage.input - cached - cache_write).max(0.0),
        output: usage.output,
        cache_read: cached,
        cache_write_5m: cache_write,
        cache_write_1h: 0.0,
    };
    add_event_est(
        data,
        ts,
        &model,
        pricing::request_cost_at(&p, &u, threshold),
        tokens,
        priced.estimated,
    );
}

/// `codex-auto-review` release timeline (newest first), from ccusage's
/// embedded snapshot: a line dated on/after a release prices as that model.
fn auto_review_fallback_date(date: &str) -> &'static str {
    if date.len() != 10
        || !date.as_bytes().iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return "gpt-5";
    }
    const FALLBACKS: &[(&str, &str)] = &[
        ("2026-04-23", "gpt-5.5"),
        ("2026-03-05", "gpt-5.4"),
        ("2026-02-05", "gpt-5.3-codex"),
        ("2025-12-11", "gpt-5.2-codex"),
        ("2025-11-13", "gpt-5.1-codex"),
        ("2025-09-15", "gpt-5-codex"),
        ("2025-08-07", "gpt-5"),
    ];
    FALLBACKS
        .iter()
        .find(|(released, _)| date >= *released)
        .map(|(_, model)| *model)
        .unwrap_or("gpt-5")
}

fn auto_review_fallback(ts: DateTime<Utc>) -> String {
    auto_review_fallback_date(&ts.format("%Y-%m-%d").to_string()).to_string()
}

/// Codex rollout files log a token_count event per turn; the model rides in
/// the surrounding turn_context/session_meta lines. Child sessions (subagent
/// spawns and forks) replay the parent's entire history at spawn — those
/// lines are skipped via a replay gate (see `codex_line`).
/// Session logs of one Codex home. An archived session is often a
/// byte-for-byte copy of one still in sessions/ — count each relative path
/// once, sessions/ winning.
fn codex_session_files(home: &Path) -> Vec<PathBuf> {
    let sessions_root = home.join("sessions");
    let archived_root = home.join("archived_sessions");
    let mut files = Vec::new();
    recent_log_files(&sessions_root, &mut files, true);
    let live_rel: HashSet<PathBuf> = files
        .iter()
        .filter_map(|f| f.strip_prefix(&sessions_root).ok().map(Path::to_path_buf))
        .collect();
    let mut archived = Vec::new();
    recent_log_files(&archived_root, &mut archived, true);
    files.extend(archived.into_iter().filter(|f| {
        f.strip_prefix(&archived_root)
            .map(|rel| !live_rel.contains(rel))
            .unwrap_or(true)
    }));
    files
}

fn codex_scan(home: &Path) -> FileData {
    let mut all = FileData::default();
    for file in codex_session_files(home) {
        if !crate::wsl::scan_current() {
            break;
        }
        let data = file_days_with_state::<CodexFileState>(&file, "codex", &mut |state, line, data| {
            codex_line(state, line, data)
        });
        merge_data(&mut all, data);
    }
    all
}

fn codex(extra: FileData, cc: FileData) -> (ProviderSpend, FileData) {
    let roots = crate::wsl::explicit_or_roots(env_path("CODEX_HOME"), ".codex");
    let mut all = FileData::default();
    for root in roots {
        if !crate::wsl::scan_current() {
            break;
        }
        merge_data(&mut all, codex_scan(&root));
    }
    // cc-switch's Codex ledger is the same logs through the same algorithm
    // (verified 1.00 day-for-day), but permanent — it fills days that aged
    // out of the 31-day jsonl scan window. Pane stays the primary source:
    // a day the self-scan covers is never mixed with cc-switch's.
    merge_missing_days(&mut all, cc);
    // Pi sessions that drove a Codex account (passed in from the pi scan).
    merge_data(&mut all, extra);
    // Kimi OAuth / Moonshot turns routed through Codex (codex-router logs
    // them as "kimi-oauth/k3" etc.) bill the Kimi plan, not the ChatGPT
    // subscription — hand them to the Kimi card.
    let kimi_routed = split_kimi_routed(&mut all);
    (build_spend("codex", "Codex", all), kimi_routed)
}

/// Spend for each discovered extra Codex account, scanned from that
/// account's own home (each keeps its own sessions/ logs). Kimi-routed
/// rows split out the same way the default account's do.
fn codex_extra_accounts() -> (Vec<ProviderSpend>, FileData) {
    let mut spends = Vec::new();
    let mut kimi_extra = FileData::default();
    for acct in providers::codex::discover_extra_accounts() {
        if !crate::wsl::scan_current() {
            break;
        }
        if crate::wsl::is_wsl_path(&acct.dir) && !crate::wsl::enabled() {
            continue;
        }
        let mut data = codex_scan(&acct.dir);
        merge_data(&mut kimi_extra, split_kimi_routed(&mut data));
        spends.push(build_spend(acct.id, acct.name, data));
    }
    (spends, kimi_extra)
}

/// ZCode validates model_usage.provider_id against its provider_config.json
/// rules. A rule's API host names the endpoint, and only endpoints Pane has
/// a family for may move a row off the ZCode card. One table so the host
/// list, the routed family set and their tests can never drift apart.
const ZCODE_HOST_FAMILIES: &[(&str, &str)] = &[
    ("tokenrhythm.studio", "tokenrhythm"),
    ("token.sensenova.cn", "sensenova"),
    ("api.stepfun.com", "stepfun-plan"),
    ("api.cline.bot", "clinepass"),
    ("api.minimax.cn", "minimax"),
    ("api.deepseek.com", "deepseek"),
];

fn zcode_family_for_host(host: &str) -> Option<&'static str> {
    ZCODE_HOST_FAMILIES
        .iter()
        .find(|(known, _)| *known == host)
        .map(|(_, family)| *family)
}

/// Template-based rules carry no baseUrl; for those the providerId is
/// already the Pane family id.
fn zcode_routed_family(provider_id: &str) -> Option<&'static str> {
    ZCODE_HOST_FAMILIES
        .iter()
        .map(|(_, family)| *family)
        .find(|family| *family == provider_id)
}

/// Host of a base URL without a URL crate: scheme, userinfo, port and path
/// dropped, host case-folded.
fn zcode_base_url_host(url: &str) -> Option<String> {
    let rest = url.trim();
    let rest = rest.split_once("://").map_or(rest, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = host.split(':').next().unwrap_or("");
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// How ZCode's `model_usage.provider_id` maps onto Pane cards, built from
/// `~/.zcode/v2/provider_config.json` → `config.providerConfigRules`.
/// An empty router (missing or corrupt file) keeps every row on ZCode.
#[derive(Default)]
struct ZcodeRouter {
    families: HashMap<String, &'static str>,
    names: HashMap<String, String>,
}

impl ZcodeRouter {
    fn from_json(raw: &str) -> Self {
        let mut router = Self::default();
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return router;
        };
        let Some(rules) = v
            .pointer("/config/providerConfigRules/providerRules")
            .and_then(Value::as_array)
        else {
            return router;
        };
        for rule in rules {
            let Some(provider_id) = rule.get("providerId").and_then(Value::as_str) else {
                continue;
            };
            if let Some(name) = rule.get("providerName").and_then(Value::as_str) {
                if !name.is_empty() {
                    router.names.insert(provider_id.to_string(), name.to_string());
                }
            }
            // A baseUrl names the endpoint; an unmapped host keeps the row
            // on ZCode even when the providerId looks like a family id.
            let family = match rule.pointer("/config/api/baseUrl").and_then(Value::as_str) {
                Some(url) => zcode_base_url_host(url).and_then(|host| zcode_family_for_host(&host)),
                None => zcode_routed_family(provider_id),
            };
            if let Some(family) = family {
                router.families.insert(provider_id.to_string(), family);
            }
        }
        router
    }

    fn family(&self, provider_id: &str) -> Option<&'static str> {
        self.families.get(provider_id).copied()
    }

    /// Routed rows keep the bare model id (the card already names the
    /// provider); rows staying on ZCode carry the provider's own name so a
    /// bare `deepseek-v4.1-flash-1017` is not mistaken for a ZCode model.
    fn label(&self, provider_id: &str, model: &str) -> String {
        match self.names.get(provider_id) {
            Some(name) => format!("{name} · {model}"),
            None => model.to_string(),
        }
    }
}

/// Put one ZCode db row on its card. Attribution only moves rows between
/// cards — the caller's totals never change.
#[allow(clippy::too_many_arguments)]
fn zcode_place_row(
    residual: &mut FileData,
    routed: &mut HashMap<String, FileData>,
    router: &ZcodeRouter,
    provider_id: &str,
    ts: DateTime<Utc>,
    model: &str,
    cost: Option<f64>,
    estimated: bool,
    tokens: f64,
) {
    let (target, label) = match router.family(provider_id) {
        Some(family) => (
            routed.entry(family.to_string()).or_default(),
            model.to_string(),
        ),
        None => (residual, router.label(provider_id, model)),
    };
    match cost {
        Some(cost) => add_event_est(target, ts, &label, cost, tokens, estimated),
        None => note_unpriced(target, ts, &label, tokens),
    }
}

// ---------------------------------------------------------------------------
// ZCode CLI — its own model I/O rollout log
// ---------------------------------------------------------------------------

/// ZCode keeps one `model-io-<session>.jsonl` per session under
/// `~/.zcode/cli/rollout`, one line per model request: camelCase usage
/// (`inputTokens`/`outputTokens`/`cacheReadTokens`/`cacheWriteTokens`)
/// plus the model id and completion timestamp. Lines also carry the full
/// request/response bodies, so the substring gate skips non-usage work.
fn zcode() -> ZcodeScan {
    // The shared SQLite (the exact table ZCode's Settings → Usage page
    // reads) is authoritative: one row per model call with started_at and
    // the four billing buckets. The rollout jsonl dir only ever catches a
    // handful of CLI sessions, so it contributes exclusively days older
    // than the db's earliest row (the db prunes at 30 days) — a day the db
    // still covers is never mixed with jsonl, so no call counts twice.
    let (db_data, db_routed, db_min_day) = zcode_db_data();
    let mut all = db_data;
    let min_day = db_min_day.unwrap_or(i32::MAX);

    let root = dirs::home_dir()
        .unwrap_or_default()
        .join(".zcode")
        .join("cli")
        .join("rollout");
    let mut files = Vec::new();
    recent_jsonl_files(&root, &mut files);
    let mut legacy = FileData::default();
    for file in files {
        if !file
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("model-io-"))
        {
            continue;
        }
        let data = file_days(&file, "zcode", &mut |line, data| zcode_line(line, data));
        merge_data(&mut legacy, data);
    }
    // Rollout lines carry no provider id, so all legacy rows stay on ZCode.
    for ((day, model), (cost, tokens)) in legacy.days {
        if day >= min_day {
            continue; // the db already owns every day it still keeps
        }
        let entry = all.days.entry((day, model)).or_insert((0.0, 0.0));
        entry.0 += cost;
        entry.1 += tokens;
    }
    ZcodeScan { residual: all, routed: db_routed }
}

/// Split db rows: routed families leave the ZCode card, everything else
/// (including relay-only providers) stays behind.
struct ZcodeScan {
    residual: FileData,
    routed: HashMap<String, FileData>,
}

#[derive(Clone)]
struct ZcodeDbScan {
    data: FileData,
    routed: HashMap<String, FileData>,
    min_day: Option<i32>,
}

/// ZCode db parse, cached on (db, wal, provider-rules) stamps — the wal
/// grows with every live call, so its stamp is what invalidates; the rules
/// file invalidates the attribution when the user edits providers. A
/// locked/busy db (CLI mid-write) serves the last good parse instead of
/// dropping the slice. Returns the residual day-map, the rows routed to
/// other Pane families, and the earliest local day the db still holds, so
/// jsonl history older than the retention window can be layered on.
type ZcodeDbStamps = ((SystemTime, u64), (SystemTime, u64), (SystemTime, u64));

fn zcode_db_data() -> (FileData, HashMap<String, FileData>, Option<i32>) {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<(ZcodeDbStamps, ZcodeDbScan)>> = Mutex::new(None);

    let Some(home) = dirs::home_dir() else {
        return (FileData::default(), HashMap::new(), None);
    };
    let db_path = home.join(".zcode").join("cli").join("db").join("db.sqlite");
    if !db_path.exists() {
        return (FileData::default(), HashMap::new(), None);
    }
    let db_stamp = stamp_of(&db_path);
    let wal_stamp = stamp_of(&db_path.with_extension("sqlite-wal"));
    let rules_path = home.join(".zcode").join("v2").join("provider_config.json");
    let rules_stamp = stamp_of(&rules_path);
    if let Ok(guard) = CACHE.lock() {
        if let Some((stamps, scan)) = guard.as_ref() {
            if *stamps == (db_stamp, wal_stamp, rules_stamp) {
                return (scan.data.clone(), scan.routed.clone(), scan.min_day);
            }
        }
    }

    let router = fs::read_to_string(&rules_path)
        .map(|raw| ZcodeRouter::from_json(&raw))
        .unwrap_or_default();

    let Some(scan) = (|| {
        let conn = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let cutoff_ms = (Local::now() - chrono::Duration::days(32)).timestamp_millis();
        let mut stmt = conn
            .prepare(
                "SELECT started_at, model_id, provider_id, input_tokens, output_tokens,
                        cache_creation_input_tokens, cache_read_input_tokens,
                        computed_total_tokens
                 FROM model_usage WHERE started_at >= ?",
            )
            .ok()?;
        let mut rows = stmt.query([cutoff_ms]).ok()?;
        let mut data = FileData::default();
        let mut routed: HashMap<String, FileData> = HashMap::new();
        let mut min_day: Option<i32> = None;
        while let Ok(Some(row)) = rows.next() {
            let Ok(ts_ms) = row.get::<_, i64>(0) else { break };
            let Ok(model) = row.get::<_, String>(1) else { break };
            let provider = row
                .get::<_, Option<String>>(2)
                .unwrap_or_default()
                .unwrap_or_default();
            let (Ok(input), Ok(output), Ok(cache_write), Ok(cache_read), Ok(computed)) = (
                row.get::<_, f64>(3),
                row.get::<_, f64>(4),
                row.get::<_, f64>(5),
                row.get::<_, f64>(6),
                row.get::<_, f64>(7),
            ) else {
                break;
            };
            let (tokens, plain_input) =
                zcode_totals(input, output, cache_write, cache_read, computed);
            let Some(ts) = DateTime::from_timestamp_millis(ts_ms) else { continue };
            let day = day_of_utc(ts);
            min_day = Some(min_day.map_or(day, |d: i32| d.min(day)));
            if tokens <= 0.0 {
                continue;
            }
            let priced = probe_lookup("zcode", &model, ts.timestamp_millis());
            let cost = priced.price.map(|p| {
                let u = pricing::Usage {
                    input: plain_input,
                    output,
                    cache_read,
                    cache_write_5m: cache_write,
                    cache_write_1h: 0.0,
                };
                pricing::request_cost(&p, &u, true)
            });
            zcode_place_row(
                &mut data,
                &mut routed,
                &router,
                &provider,
                ts,
                &model,
                cost,
                priced.estimated,
                tokens,
            );
        }
        Some(ZcodeDbScan { data, routed, min_day })
    })() else {
        // Unreadable this pass — serve the last good parse when one exists.
        if let Ok(guard) = CACHE.lock() {
            if let Some((_, scan)) = guard.as_ref() {
                return (scan.data.clone(), scan.routed.clone(), scan.min_day);
            }
        }
        return (FileData::default(), HashMap::new(), None);
    };

    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some(((db_stamp, wal_stamp, rules_stamp), scan.clone()));
    }
    (scan.data, scan.routed, scan.min_day)
}

/// Turn/tool aggregates from ZCode's own session tables (#64-06). Same
/// 32-day retention window as the model_usage scan; a database without the
/// tables returns None so the KPI shows "—" instead of a fabricated zero.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZcodeUsageMetrics {
    pub longest_session_ms: i64,
    pub sessions: i64,
    pub turns: i64,
    pub tool_calls: i64,
}

pub fn zcode_usage_metrics() -> Option<ZcodeUsageMetrics> {
    let home = dirs::home_dir()?;
    let db_path = home.join(".zcode").join("cli").join("db").join("db.sqlite");
    if !db_path.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let cutoff_ms = (Local::now() - chrono::Duration::days(32)).timestamp_millis();
    zcode_usage_from_conn(&conn, cutoff_ms)
}

/// ZCode's Settings → Usage semantics: sessions = distinct session_id, turns
/// = rows, longest session = max(sum of completed turn durations per
/// session), tool calls = tool_usage rows. Kept pure over a connection so the
/// harness can verify the aggregation against an in-memory schema.
fn zcode_usage_from_conn(
    conn: &rusqlite::Connection,
    cutoff_ms: i64,
) -> Option<ZcodeUsageMetrics> {
    let (sessions, turns) = conn
        .query_row(
            "SELECT count(DISTINCT session_id), count(*)
             FROM turn_usage WHERE started_at >= ?1",
            [cutoff_ms],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )
        .ok()?;
    let longest_session_ms = conn
        .query_row(
            "SELECT COALESCE(MAX(duration), 0) FROM (
               SELECT SUM(CASE WHEN status = 'completed'
                               THEN COALESCE(duration_ms, 0) ELSE 0 END) AS duration
               FROM turn_usage WHERE started_at >= ?1
               GROUP BY session_id
             )",
            [cutoff_ms],
            |row| row.get::<_, i64>(0),
        )
        .ok()?;
    let tool_calls = conn
        .query_row(
            "SELECT count(*) FROM tool_usage WHERE started_at >= ?1",
            [cutoff_ms],
            |row| row.get::<_, i64>(0),
        )
        .ok()?;
    Some(ZcodeUsageMetrics {
        longest_session_ms,
        sessions,
        turns,
        tool_calls,
    })
}

fn stamp_of(path: &Path) -> (SystemTime, u64) {
    fs::metadata(path)
        .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()))
        .unwrap_or((SystemTime::UNIX_EPOCH, 0))
}

/// ZCode usage semantics (AI SDK v6, verified against the live db: 36447/36447
/// rows have provider_total = input + output): the `input` column/field is the
/// TOTAL input side — plain text plus cache read/write — and the cache columns
/// are only a breakdown of it, not additions. `total` (`totalTokens` in
/// rollout jsonl, `computed_total_tokens` in the db) is exactly what ZCode's
/// own Settings → Usage page sums. Returns (tokens, plain_input): tokens match
/// that page, plain_input is the non-cached remainder so pricing does not bill
/// the cache twice.
fn zcode_totals(
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
    total: f64,
) -> (f64, f64) {
    let input_side = if input > 0.0 { input } else { cache_write + cache_read };
    let tokens = if total > 0.0 { total } else { input_side + output };
    let plain_input = (input_side - cache_write - cache_read).max(0.0);
    (tokens, plain_input)
}

/// One model request = one event, its total coming from `zcode_totals` —
/// physically the same input+cache+output traffic the other scanners sum,
/// just expressed through ZCode's already-totalled fields. `requestId`
/// dedup is unnecessary — each request is written once to exactly one
/// rollout file.
fn zcode_line(line: &str, data: &mut FileData) {
    if !line.contains("\"usage\"") || !line.contains("\"modelId\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    // Usage rides inside the response object, not at the top level.
    let Some(usage) = v.pointer("/response/usage") else { return };
    let Some(ts) = parse_ts(v.get("completedAt")).or_else(|| parse_ts(v.get("startedAt"))) else {
        return;
    };
    let model = v
        .pointer("/model/modelId")
        .and_then(Value::as_str)
        .unwrap_or("zcode");
    let input = usage.get("inputTokens").and_then(Value::as_f64).unwrap_or(0.0);
    let output = usage.get("outputTokens").and_then(Value::as_f64).unwrap_or(0.0);
    let cache_read = usage.get("cacheReadTokens").and_then(Value::as_f64).unwrap_or(0.0);
    let cache_write = usage.get("cacheWriteTokens").and_then(Value::as_f64).unwrap_or(0.0);
    let total_field = usage.get("totalTokens").and_then(Value::as_f64).unwrap_or(0.0);
    let (total, plain_input) = zcode_totals(input, output, cache_write, cache_read, total_field);
    if total <= 0.0 {
        return;
    }
    let priced = probe_lookup("zcode", model, ts.timestamp_millis());
    let cost = priced.price.map(|price| {
        pricing::request_cost(
            &price,
            &pricing::Usage {
                input: plain_input,
                output,
                cache_read,
                cache_write_5m: cache_write,
                cache_write_1h: 0.0,
            },
            true,
        )
    });
    match cost {
        Some(c) => add_event_est(data, ts, model, c, total, priced.estimated),
        None => note_unpriced(data, ts, model, total),
    }
}

// ---------------------------------------------------------------------------
// cc-switch — read-only scan of its multi-tool usage ledger
// ---------------------------------------------------------------------------
//
// cc-switch (~/.cc-switch/cc-switch.db) is a live multi-tool ledger: its
// built-in proxy records real per-request tokens even when a relay zeroes
// the CLI's own logs, and a 10-minute background loop (v4.0.61) imports each
// CLI's local session logs. Detail rows (proxy_request_logs) cover roughly the
// older rows fold into usage_daily_rollups (keyed by local calendar day)
// and are deleted — only the UNION of both tables is the full history.
// Costs are always recomputed through Pane's own catalog: cc-switch's
// total_cost_usd follows its own price list and is deliberately ignored.

/// cc-switch `input_token_semantics`: 0 = legacy (input contains cache
/// read), 1 = total (input contains cache read + creation), 2 = fresh
/// (cache excluded). Only these apps ever write cache-inclusive inputs;
/// everything else stores fresh inputs whatever the flag says.
const CCSWITCH_CACHE_INCLUSIVE: [&str; 3] = ["codex", "gemini", "grokbuild"];

/// The plain (non-cache) input of a cc-switch row, per its
/// input_token_semantics. The guards keep a row whose buckets contradict
/// its declared semantics on the safe side (fresh = input, no
/// subtraction), matching cc-switch's own SQL.
fn ccswitch_fresh_input(
    app: &str,
    sem: i64,
    input: f64,
    cache_read: f64,
    cache_creation: f64,
) -> f64 {
    if sem == 2 {
        return input;
    }
    if CCSWITCH_CACHE_INCLUSIVE.contains(&app) {
        if sem == 1 && input >= cache_read + cache_creation {
            return input - cache_read - cache_creation;
        }
        if sem == 0 && input >= cache_read {
            return input - cache_read;
        }
    }
    input
}

/// Per-app spend read out of cc-switch.db. Fixed buckets (not a map) so a
/// new cc-switch app_type surfaces as a None here instead of silently
/// landing on the wrong card.
#[derive(Default, Clone)]
struct CcSwitchData {
    claude: FileData,
    codex: FileData,
    opencode: FileData,
    /// cc-switch calls the Grok CLI "grokbuild".
    grok: FileData,
    pi: FileData,
    mcode: FileData,
    gemini: FileData,
    claude_desktop: FileData,
    /// Harnesses cc-switch learned to import in 2026-11 (v4.0.21–v4.0.35).
    /// Their rows were present in the ledger all along but had no bucket, so
    /// every Kimi/DSH/WorkBuddy/Antigravity request it imported was dropped
    /// on the floor here.
    kimi: FileData,
    dsh: FileData,
    workbuddy: FileData,
    agy: FileData,
}

impl CcSwitchData {
    fn bucket(&mut self, app: &str) -> Option<&mut FileData> {
        match app {
            "claude" => Some(&mut self.claude),
            "codex" => Some(&mut self.codex),
            "opencode" => Some(&mut self.opencode),
            "grokbuild" => Some(&mut self.grok),
            "pi" => Some(&mut self.pi),
            "mcode" => Some(&mut self.mcode),
            "gemini" => Some(&mut self.gemini),
            "claude-desktop" => Some(&mut self.claude_desktop),
            "kimi" => Some(&mut self.kimi),
            "dsh" => Some(&mut self.dsh),
            "workbuddy" => Some(&mut self.workbuddy),
            "agy" => Some(&mut self.agy),
            _ => None,
        }
    }
}

/// One cc-switch row (detail or rollup), priced through Pane's own catalog
/// into its app bucket. Rollup rows aggregate a whole day of requests, so
/// no single request can be proven long-context — they stay on base rates
/// (same reasoning as the Cursor CSV scanner).
#[allow(clippy::too_many_arguments)]
fn ccswitch_add(
    out: &mut CcSwitchData,
    app: &str,
    model: &str,
    day: i32,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_creation: f64,
    sem: i64,
    per_request: bool,
) {
    let Some(bucket) = out.bucket(app) else { return };
    let fresh = ccswitch_fresh_input(app, sem, input, cache_read, cache_creation);
    let tokens = fresh + cache_read + cache_creation + output;
    if tokens <= 0.0 {
        return;
    }
    let priced = probe_price(app, model, "day", day_end_ms(day));
    match priced.price {
        Some(p) => {
            let u = pricing::Usage {
                input: fresh,
                output,
                cache_read,
                cache_write_5m: cache_creation,
                cache_write_1h: 0.0,
            };
            add_day_event_est(
                bucket,
                day,
                model,
                pricing::request_cost(&p, &u, per_request),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced_day(bucket, day, model, tokens),
    }
}

/// Parse of both cc-switch tables. `None` = unreadable this pass (missing,
/// locked mid-write, schema drift) — the caller serves the last good parse
/// or, without one, an empty scan (Pane's own scanners carry on alone).
fn ccswitch_db_read(path: &Path) -> Option<CcSwitchData> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let mut out = CcSwitchData::default();
    // Detail rows live ~30 days before rolling up; 35 covers rollup lag.
    // created_at is SECONDS.
    let cutoff_s = (Local::now() - chrono::Duration::days(35)).timestamp();
    let mut stmt = conn
        .prepare(
            "SELECT created_at, app_type, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, input_token_semantics
             FROM proxy_request_logs WHERE created_at >= ?",
        )
        .ok()?;
    let mut rows = stmt.query([cutoff_s]).ok()?;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            // A truncated read would cache a partial day-set and the
            // claude/codex day-diffing would then drop self-scanned days the
            // ledger only half covers — treat any mid-iteration error as an
            // unreadable db so the caller serves the last good parse.
            Err(_) => return None,
        };
        let (Ok(ts_s), Ok(app), Ok(model)) = (
            row.get::<_, i64>(0),
            row.get::<_, String>(1),
            row.get::<_, String>(2),
        ) else {
            continue;
        };
        let (Ok(input), Ok(output), Ok(cache_read), Ok(cache_creation)) = (
            row.get::<_, f64>(3),
            row.get::<_, f64>(4),
            row.get::<_, f64>(5),
            row.get::<_, f64>(6),
        ) else {
            continue;
        };
        let sem = row.get::<_, i64>(7).unwrap_or(0);
        let Some(ts) = DateTime::from_timestamp(ts_s, 0) else { continue };
        ccswitch_add(&mut out, &app, &model, day_of_utc(ts), input, output, cache_read, cache_creation, sem, true);
    }
    // Rollups: permanent history keyed by local calendar day (TEXT).
    let mut stmt = conn
        .prepare(
            "SELECT date, app_type, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, input_token_semantics
             FROM usage_daily_rollups",
        )
        .ok()?;
    let mut rows = stmt.query([]).ok()?;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(_) => return None, // see the detail loop above
        };
        let (Ok(date), Ok(app), Ok(model)) = (
            row.get::<_, String>(0),
            row.get::<_, String>(1),
            row.get::<_, String>(2),
        ) else {
            continue;
        };
        let (Ok(input), Ok(output), Ok(cache_read), Ok(cache_creation)) = (
            row.get::<_, f64>(3),
            row.get::<_, f64>(4),
            row.get::<_, f64>(5),
            row.get::<_, f64>(6),
        ) else {
            continue;
        };
        let sem = row.get::<_, i64>(7).unwrap_or(0);
        let Some(day) = chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d")
            .ok()
            .map(|d| d.num_days_from_ce())
        else {
            continue;
        };
        ccswitch_add(&mut out, &app, &model, day, input, output, cache_read, cache_creation, sem, false);
    }
    Some(out)
}

/// cc-switch scan, cached on (db, wal) stamps — the wal grows with every
/// proxied call, so its stamp is what invalidates. A locked/busy db serves
/// the last good parse instead of dropping every cc-switch-fed slice.
fn ccswitch_db_data() -> CcSwitchData {
    static CACHE: Mutex<Option<((SystemTime, u64), (SystemTime, u64), CcSwitchData)>> =
        Mutex::new(None);

    let Some(db_path) =
        dirs::home_dir().map(|h| h.join(".cc-switch").join("cc-switch.db"))
    else {
        return CcSwitchData::default();
    };
    if !db_path.exists() {
        return CcSwitchData::default();
    }
    let db_stamp = stamp_of(&db_path);
    let wal_stamp = stamp_of(&db_path.with_extension("db-wal"));
    if let Ok(guard) = CACHE.lock() {
        if let Some((d, w, data)) = guard.as_ref() {
            if *d == db_stamp && *w == wal_stamp {
                return data.clone();
            }
        }
    }

    let Some(data) = ccswitch_db_read(&db_path) else {
        // Unreadable this pass — serve the last good parse when one exists.
        if let Ok(guard) = CACHE.lock() {
            if let Some((_, _, data)) = guard.as_ref() {
                return data.clone();
            }
        }
        return CcSwitchData::default();
    };
    if let Ok(mut guard) = CACHE.lock() {
        *guard = Some((db_stamp, wal_stamp, data.clone()));
    }
    data
}

// ---------------------------------------------------------------------------
// Pi coding agent — folded into the cards of the accounts it drives
// ---------------------------------------------------------------------------

/// Where pi keeps session logs, mirroring pi's own resolution: an explicit
/// `PI_CODING_AGENT_SESSION_DIR` wins, else `PI_CODING_AGENT_DIR/sessions`
/// (config-dir override), else the default `~/.pi/agent/sessions`.
fn pi_sessions_dir() -> PathBuf {
    if let Some(dir) = env_path("PI_CODING_AGENT_SESSION_DIR") {
        return dir;
    }
    if let Some(dir) = env_path("PI_CODING_AGENT_DIR") {
        return dir.join("sessions");
    }
    dirs::home_dir().unwrap_or_default().join(".pi").join("agent").join("sessions")
}

/// The per-file cache stores ONE FileData per path, but a pi file can hold
/// usage for several destination cards — so models are stored tagged
/// ("claude␁<model>") and untagged by take_tagged() after the scan.
const PI_SEP: char = '\u{1}';

/// One pi session-log line → spend event. Only assistant "message" lines
/// carry usage; pi's `provider` field says whose account it drove
/// (mirroring upstream OpenUsage's mapping — pi providers with no local
/// spend source here are skipped). Pi records an authoritative
/// per-message usage.cost.total like OpenCode: a carried cost > 0 wins,
/// a $0 cost (subscription usage pi doesn't impute) prices through the
/// catalog. Duplicate message ids within a file (forked-session replays)
/// keep the first occurrence.
fn pi_line(seen: &mut HashSet<String>, line: &str, data: &mut FileData) {
    if !line.contains("\"usage\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if v.get("type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let Some(ts) = parse_ts(v.get("timestamp")) else { return };
    let Some(msg) = v.get("message") else { return };
    if msg.get("role").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    let card = match msg.get("provider").and_then(Value::as_str) {
        Some("anthropic" | "claude-agent-sdk") => "claude",
        Some("openai-codex") => "codex",
        _ => return,
    };
    if let Some(id) = v.get("id").and_then(Value::as_str) {
        if !seen.insert(id.to_string()) {
            return;
        }
    }
    let Some(usage) = msg.get("usage") else { return };
    let num = |k: &str| usage.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (input, output, cache_read) = (num("input"), num("output"), num("cacheRead"));
    let cache_write = num("cacheWrite");
    let cache_write_1h = num("cacheWrite1h").min(cache_write);
    let reported = num("totalTokens");
    let tokens =
        if reported > 0.0 { reported } else { input + output + cache_read + cache_write };
    let carried = usage.get("cost").and_then(|c| c.get("total")).and_then(Value::as_f64);
    // A row earns its place with either signal: dollars pi recorded or
    // tokens to price — same rule as the minimax/hermes scanners. Only a
    // row with neither is noise.
    if tokens <= 0.0 && carried.unwrap_or(0.0) <= 0.0 {
        return;
    }
    let model = msg
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("unknown");
    let tagged = format!("{card}{PI_SEP}{model}");
    if let Some(c) = carried.filter(|c| *c > 0.0) {
        add_stored_event(data, ts, &tagged, c, tokens);
        return;
    }
    let priced = probe_lookup("pi", model, ts.timestamp_millis());
    match priced.price {
        Some(p) => {
            let u = pricing::Usage {
                input,
                output,
                cache_read,
                cache_write_5m: (cache_write - cache_write_1h).max(0.0),
                cache_write_1h,
            };
            add_event_est(
                data,
                ts,
                &tagged,
                pricing::request_cost(&p, &u, true),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced(data, ts, &tagged, tokens),
    }
}

/// Extract (and untag) every entry destined for `card` from a tagged scan.
fn take_tagged(data: &mut FileData, card: &str) -> FileData {
    let prefix = format!("{card}{PI_SEP}");
    let mut out = FileData::default();
    let day_keys: Vec<_> =
        data.days.keys().filter(|(_, m)| m.starts_with(&prefix)).cloned().collect();
    for key in day_keys {
        if let Some(v) = data.days.remove(&key) {
            out.days.insert((key.0, key.1[prefix.len()..].to_string()), v);
        }
    }
    let unpriced: Vec<String> =
        data.unpriced.keys().filter(|m| m.starts_with(&prefix)).cloned().collect();
    for m in unpriced {
        if let Some(c) = data.unpriced.remove(&m) {
            out.unpriced.insert(m[prefix.len()..].to_string(), c);
        }
    }
    let stored: Vec<String> =
        data.stored.keys().filter(|m| m.starts_with(&prefix)).cloned().collect();
    for m in stored {
        if let Some(c) = data.stored.remove(&m) {
            out.stored.insert(m[prefix.len()..].to_string(), c);
        }
    }
    out
}

/// Pi is a bring-your-own-account agent, so its usage belongs on the card
/// of the account it drove rather than a card of its own — a Claude sub
/// used inside pi lands on the Claude card, Codex likewise (the fold
/// upstream OpenUsage ships).
fn pi() -> (FileData, FileData) {
    let root = pi_sessions_dir();
    let mut files = Vec::new();
    recent_jsonl_files(&root, &mut files);
    let mut all = FileData::default();
    for file in files {
        let mut seen = HashSet::new();
        let data = file_days(&file, "pi", &mut |line, data| pi_line(&mut seen, line, data));
        merge_data(&mut all, data);
    }
    let claude = take_tagged(&mut all, "claude");
    let codex = take_tagged(&mut all, "codex");
    (claude, codex)
}

/// Grok CLI appends one global log at ~/.grok/logs/unified.jsonl (or under
/// $GROK_HOME). Token counts ride on `shell.turn.inference_done` lines
/// (prompt/completion/reasoning/cached_prompt); those rows carry no model
/// id, so the active model is tracked per CLI process from the model-change
/// events the CLI also logs — the same scheme the Mac scanner uses.
/// `cc` is cc-switch's grokbuild ledger, filling days the log scan lacks.
fn grok(cc: FileData) -> ProviderSpend {
    let root = env_path("GROK_HOME")
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".grok"));
    let path = root.join("logs").join("unified.jsonl");
    let mut all = FileData::default();
    if path.exists() {
        let mut model_by_pid: HashMap<i64, String> = HashMap::new();
        let data = file_days(&path, "grok", &mut |line, data| {
            if !line.contains("inference_done") && !line.contains("model") {
                return;
            }
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            let Some(msg) = v.get("msg").and_then(Value::as_str) else { return };
            let ctx = v.get("ctx").cloned().unwrap_or(Value::Null);
            let pid = v.get("pid").and_then(Value::as_i64);
            let model_field = match msg {
                "model changed" => ctx.get("model"),
                "model catalog: notifying clients" => ctx.get("current_model_id"),
                "backend_search: model switch" => ctx
                    .get("model")
                    .or_else(|| ctx.get("current_model_id"))
                    .or_else(|| ctx.get("model_id")),
                "subagent model resolved" => ctx.get("model_id").or_else(|| ctx.get("model")),
                _ => None,
            };
            if let Some(m) = model_field.and_then(Value::as_str) {
                let m = m.trim();
                if !m.is_empty() {
                    if let Some(pid) = pid {
                        model_by_pid.insert(pid, m.to_string());
                    }
                }
                return;
            }
            if msg != "shell.turn.inference_done" {
                return;
            }
            let num = |k: &str| ctx.get(k).and_then(Value::as_f64);
            let Some(prompt) = num("prompt_tokens") else { return };
            let Some(ts) = parse_ts(v.get("ts")) else { return };
            let output = num("completion_tokens").unwrap_or(0.0) + num("reasoning_tokens").unwrap_or(0.0);
            // cached_prompt_tokens is a subset of prompt_tokens, so the total
            // counts the prompt once.
            let cached = num("cached_prompt_tokens").unwrap_or(0.0).min(prompt);
            let tokens = prompt + output;
            if tokens <= 0.0 {
                return;
            }
            // Token rows carry no model id — attribute via the row's process;
            // rows with no attributable model are excluded, like the Mac.
            let Some(model) = pid.and_then(|p| model_by_pid.get(&p)).cloned() else { return };
            // Static backstop only for recognizably Grok-family models
            // (catalog down); it has no cache rate, so cached tokens are
            // conservatively priced as fresh input there.
            let priced = probe_lookup("grok", &model, ts.timestamp_millis());
            let Some(p) = priced.price else {
                note_unpriced(data, ts, &model, tokens);
                return;
            };
            let u = pricing::Usage {
                input: prompt - cached,
                output,
                cache_read: cached,
                cache_write_5m: 0.0,
                cache_write_1h: 0.0,
            };
            add_event_est(
                data,
                ts,
                &model,
                pricing::request_cost(&p, &u, true),
                tokens,
                priced.estimated,
            );
        });
        merge_data(&mut all, data);
    }
    merge_missing_days(&mut all, cc);
    build_spend("grok", "Grok", all)
}

/// OpenCode stores real per-message costs in its database — no pricing
/// table needed.
/// OpenCode's local log covers every provider routed through it. Gateway
/// providers with their own Pane card (AihubMix) split into their own
/// spend slice — their dollars belong to that account, and the split gives
/// the card its Today/Yesterday/30d rows and Usage Trend; everything else
/// stays under OpenCode.
/// Returns OpenCode's spend plus the AihubMix rows as raw FileData — the
/// caller merges in AihubMix traffic from other CLIs (Claude Code) before
/// building the card's spend.
/// `cc` is cc-switch's opencode ledger, filling days the db scan lacks.
fn opencode(cc: FileData) -> (ProviderSpend, FileData) {
    let mut oc = FileData::default();
    let mut aihubmix = FileData::default();
    for (ts_ms, cost, tokens, model, provider) in providers::opencode::collect_cost_events() {
        if let Some(ts) = DateTime::from_timestamp_millis(ts_ms as i64) {
            let target = if provider == "aihubmix" { &mut aihubmix } else { &mut oc };
            add_stored_event(target, ts, &model, cost, tokens);
        }
    }
    merge_missing_days(&mut oc, cc);
    (build_spend("opencode", "OpenCode", oc), aihubmix)
}

/// Devin CLI keeps per-request token metrics in its local sessions.db
/// (cloud Devin sessions bill ACUs and write no local logs, so only CLI
/// usage appears). Events carry the session's model with Windsurf-style
/// reasoning-effort suffixes stripped for pricing.
fn devin() -> ProviderSpend {
    let mut data = FileData::default();
    for ev in providers::devin::collect_usage_events() {
        let Some(ts) = DateTime::from_timestamp_millis(ev.ts_ms) else { continue };
        let tokens = ev.input + ev.output + ev.cache_read + ev.cache_write;
        if tokens <= 0.0 {
            continue;
        }
        let model = devin_model(&ev.model);
        let priced = probe_lookup("devin", &model, ts.timestamp_millis());
        match priced.price {
            Some(p) => {
                let u = pricing::Usage {
                    input: ev.input,
                    output: ev.output,
                    cache_read: ev.cache_read,
                    cache_write_5m: ev.cache_write,
                    cache_write_1h: 0.0,
                };
                add_event_est(
                    &mut data,
                    ts,
                    &model,
                    pricing::request_cost(&p, &u, true),
                    tokens,
                    priced.estimated,
                );
            }
            None => note_unpriced(&mut data, ts, &model, tokens),
        }
    }
    build_spend("devin", "Devin", data)
}

/// Windsurf-style slugs append a reasoning effort ("claude-opus-4-8-medium")
/// that no catalog knows; price and display the base model. Some slugs also
/// spell the model differently than the catalogs: version dots become
/// dashes ("gpt-5-6-sol-max" is GPT-5.6 Sol Max) and Fable's parts are
/// reordered.
fn devin_model(raw: &str) -> String {
    let mut base = raw;
    // Effort tiers and Max/Ultra modes bill at the base model's rates.
    for suffix in ["-xhigh", "-light", "-low", "-medium", "-high", "-max", "-ultra"] {
        if let Some(b) = raw.strip_suffix(suffix) {
            base = b;
            break;
        }
    }
    if base == "claude-5-fable" {
        return "claude-fable-5".into(); // LiteLLM's slug order
    }
    if let Some(rest) = base.strip_prefix("gpt-") {
        let parts: Vec<&str> = rest.splitn(3, '-').collect();
        // Version components are 1–2 digits ("5-6" is 5.6); OpenAI's
        // date-stamped snapshots ("4-0125-preview") use 4-digit segments
        // and must pass through untouched.
        let is_ver = |s: &str| {
            !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit())
        };
        if parts.len() >= 2 && is_ver(parts[0]) && is_ver(parts[1]) {
            let tail = parts.get(2).map(|t| format!("-{t}")).unwrap_or_default();
            return format!("gpt-{}.{}{}", parts[0], parts[1], tail);
        }
    }
    base.to_string()
}

/// One Kimi Code CLI wire.jsonl line → spend event. usage.record rows are
/// self-contained: model, token buckets, epoch-ms time. Only the "turn"
/// scope counts — other scopes would double-report the same tokens.
fn kimi_line(line: &str, data: &mut FileData) {
    if !line.contains("\"usage.record\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    if v.get("type").and_then(Value::as_str) != Some("usage.record") {
        return;
    }
    if v.get("usageScope").and_then(Value::as_str) != Some("turn") {
        return;
    }
    let Some(ts) = parse_ts(v.get("time")) else { return };
    let model_raw = v.get("model").and_then(Value::as_str).unwrap_or("unknown");
    // CLI plan logs `kimi-code/k3`; API logs `moonshot-ai/kimi-k3`; Codex
    // OAuth logs `kimi-oauth/k3`. Peel those vendor prefixes so one rate
    // table covers every spelling.
    let model = ["moonshot-ai/", "kimi-code/", "kimi-oauth/"]
        .iter()
        .find_map(|p| model_raw.strip_prefix(p))
        .unwrap_or(model_raw)
        .to_string();
    let u = v.get("usage").cloned().unwrap_or(Value::Null);
    let num = |k: &str| u.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let (input, output) = (num("inputOther"), num("output"));
    let (cache_read, cache_write) = (num("inputCacheRead"), num("inputCacheCreation"));
    let tokens = input + output + cache_read + cache_write;
    if tokens <= 0.0 {
        return;
    }
    // Catalogs key Kimi models as "moonshot/<slug>"; try the bare slug
    // first (alias/fuzzy chain), then the prefixed spelling.
    let priced = probe_lookup("kimi", &model, ts.timestamp_millis());
    match priced.price {
        Some(p) => {
            let usage = pricing::Usage {
                input,
                output,
                cache_read,
                cache_write_5m: cache_write,
                cache_write_1h: 0.0,
            };
            add_event_est(
                data,
                ts,
                &model,
                pricing::request_cost(&p, &usage, true),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced(data, ts, &model, tokens),
    }
}

/// One Qwen Code token-usage line → spend event. Each line is one API
/// request: ISO timestamp, model, and token buckets. `totalTokens` equals
/// input + output; `thoughtsTokens` are a subset of output (reasoning),
/// and `cachedTokens` a subset of input.
fn qwen_line(line: &str, data: &mut FileData) {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    let Some(ts) = parse_ts(v.get("timestamp")) else { return };
    let model = v.get("model").and_then(Value::as_str).unwrap_or("unknown").to_string();
    let num = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
    let cache_read = num("cachedTokens");
    let raw_input = num("inputTokens");
    let input = (raw_input - cache_read).max(0.0);
    let mut output = num("outputTokens");
    // Real ledgers show the OpenAI shape: totalTokens == input + output,
    // thoughts a subset of output. Qwen Code's gemini-cli ancestry kept
    // thoughts OUTSIDE the output count — if a future version reverts to
    // that shape, total exceeds input + output and thoughts must be added
    // so reasoning tokens aren't silently dropped.
    if num("totalTokens") > raw_input + output + 0.5 {
        output += num("thoughtsTokens");
    }
    let tokens = input + cache_read + output;
    if tokens <= 0.0 {
        return;
    }
    // Catalogs key these as bare slugs ("qwen3.8-max") or provider-prefixed.
    let priced = probe_lookup("qwen", &model, ts.timestamp_millis());
    match priced.price {
        Some(p) => {
            let usage = pricing::Usage {
                input,
                output,
                cache_read,
                cache_write_5m: 0.0,
                cache_write_1h: 0.0,
            };
            add_event_est(
                data,
                ts,
                &model,
                pricing::request_cost(&p, &usage, true),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced(data, ts, &model, tokens),
    }
}

/// Qwen Code spend: the CLI's per-request ledger under ~/.qwen/usage —
/// one token-usage-YYYY-MM.jsonl per month, one line per API request.
fn qwen() -> ProviderSpend {
    let root = dirs::home_dir().unwrap_or_default().join(".qwen").join("usage");
    let mut files = Vec::new();
    recent_jsonl_files(&root, &mut files);
    // Only the per-request ledger counts — a future rollup/summary jsonl
    // in the same tree would double-report the same tokens.
    files.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("token-usage-"))
    });
    let mut all = FileData::default();
    for file in files {
        let data = file_days(&file, "qwen", &mut |line, data| qwen_line(line, data));
        merge_data(&mut all, data);
    }
    build_spend("qwen", "Qwen Code", all)
}

// ---------------------------------------------------------------------------
// Gemini CLI local chat logs
// ---------------------------------------------------------------------------

/// Native Gemini CLI usage from `~/.gemini/tmp/<project>/chats/session-*`.
///
/// The CLI records a `ConversationRecord` (one JSON object) or an append-only
/// JSONL stream: partial metadata, message records, `$set` checkpoints and
/// `$patch` records. Only `type: "gemini"` messages carry `tokens`
/// (`input` includes `cached`, `output` excludes `thoughts`). Rewinds and
/// patches never remove billed turns, so earlier messages still count.
/// cc-switch can also hold proxy rows for the same calls, so the caller
/// merges native data only into days cc-switch never saw.
fn gemini() -> FileData {
    let root = dirs::home_dir().unwrap_or_default().join(".gemini").join("tmp");
    let mut files = Vec::new();
    recent_files_matching(&root, &mut files, |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let chat = path.components().any(|part| part.as_os_str() == "chats");
        (chat || name.starts_with("gemini-session-"))
            && (name.ends_with(".json") || name.ends_with(".jsonl"))
            && (name.starts_with("session-") || name.starts_with("gemini-session-"))
    });
    let mut all = FileData::default();
    for file in files {
        merge_data(&mut all, gemini_file(&file));
    }
    all
}

fn gemini_file(path: &Path) -> FileData {
    let Ok(meta) = fs::metadata(path) else { return FileData::default() };
    if meta.len() > 16 * 1024 * 1024 {
        return FileData::default();
    }
    let Ok(text) = fs::read_to_string(path) else { return FileData::default() };
    gemini_text(&text)
}

fn gemini_text(text: &str) -> FileData {
    let mut data = FileData::default();
    let mut seen: HashSet<String> = HashSet::new();
    // A pretty-printed ConversationRecord is one object; an append-only log
    // is one record per line. Try the whole file first so indentation does
    // not silently drop every message.
    if let Ok(doc) = serde_json::from_str::<Value>(text) {
        if let Some(messages) = doc.get("messages").and_then(Value::as_array) {
            let fallback = doc.get("startTime");
            for message in messages {
                gemini_message(message, fallback, &mut data, &mut seen);
            }
            return data;
        }
    }
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else { continue };
        if let Some(messages) = record
            .pointer("/$set/messages")
            .and_then(Value::as_array)
        {
            let fallback = record.pointer("/$set/startTime");
            for message in messages {
                gemini_message(message, fallback, &mut data, &mut seen);
            }
        } else if record.get("type").and_then(Value::as_str) == Some("gemini") {
            gemini_message(&record, record.get("startTime"), &mut data, &mut seen);
        }
    }
    data
}

fn gemini_message(
    message: &Value,
    fallback_ts: Option<&Value>,
    data: &mut FileData,
    seen: &mut HashSet<String>,
) {
    if message.get("type").and_then(Value::as_str) != Some("gemini") {
        return;
    }
    if let Some(id) = message.get("id").and_then(Value::as_str) {
        if !seen.insert(id.to_string()) {
            return;
        }
    }
    let Some(tokens) = message.get("tokens").filter(|v| v.is_object()) else { return };
    let num = |key: &str| tokens.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    let raw_input = num("input");
    let cache_read = num("cached").clamp(0.0, raw_input.max(0.0));
    let input = (raw_input - cache_read).max(0.0);
    let mut output = num("output");
    // Gemini bills thoughts as output tokens; total is authoritative when it
    // exceeds input+output (the qwen/gemini-cli ancestry shape).
    if num("total") > raw_input + output + 0.5 {
        output += num("thoughts");
    }
    let tokens = input + cache_read + output;
    if tokens <= 0.0 {
        return;
    }
    let Some(ts) = parse_ts(message.get("timestamp")).or_else(|| parse_ts(fallback_ts)) else {
        return;
    };
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let priced = probe_lookup("gemini", &model, ts.timestamp_millis());
    match priced.price {
        Some(p) => {
            let usage = pricing::Usage {
                input,
                output,
                cache_read,
                cache_write_5m: 0.0,
                cache_write_1h: 0.0,
            };
            add_event_est(
                data,
                ts,
                &model,
                pricing::request_cost(&p, &usage, true),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced(data, ts, &model, tokens),
    }
}

// ---------------------------------------------------------------------------
// WorkBuddy (CN / AI) and CodeBuddy CLI local token logs
// ---------------------------------------------------------------------------

/// JSON number or numeric string (both shapes appear in these logs).
fn json_num(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        _ => None,
    }
}

/// The usage object of one WorkBuddy / CodeBuddy CLI turn. Three locations
/// exist in the wild (`message.usage` camelCase, `providerData.usage`
/// snake_case, top-level `usage`); "has an input field" is the anchor — an
/// input of 0 is legitimate, a missing one means no usage was recorded.
fn workbuddy_usage(v: &Value) -> Option<&Value> {
    ["/message/usage", "/providerData/usage", "/usage"]
        .iter()
        .find_map(|path| {
            v.pointer(path).filter(|usage| {
                ["input_tokens", "inputTokens", "prompt_tokens"]
                    .iter()
                    .any(|key| usage.get(*key).is_some())
            })
        })
}

/// Cache-read tokens can hide in a details array instead of a named field
/// (`inputTokensDetails[].cached_tokens` — the real WorkBuddy shape).
fn nested_cached_tokens(v: &Value) -> f64 {
    for path in ["/message/usage/inputTokensDetails", "/providerData/usage/inputTokensDetails"] {
        if let Some(items) = v.pointer(path).and_then(Value::as_array) {
            let sum: f64 = items
                .iter()
                .filter_map(|item| json_num(item.get("cached_tokens")))
                .sum();
            if sum > 0.0 {
                return sum;
            }
        }
    }
    for path in [
        "/message/usage/prompt_tokens_details/cached_tokens",
        "/providerData/usage/prompt_tokens_details/cached_tokens",
        "/providerData/rawUsage/prompt_tokens_details/cached_tokens",
    ] {
        if let Some(value) = v.pointer(path).and_then(|value| json_num(Some(value))) {
            return value;
        }
    }
    0.0
}

/// One WorkBuddy / CodeBuddy CLI turn → spend event.
///
/// `input` INCLUDES the cache-read bucket in this vendor's logs (verified
/// against real `~/.workbuddy` files on 2026-10-19: `inputTokens` 29751
/// with `cached_tokens` 15744), so fresh input is `input - cache_read`.
/// `completion_tokens` already contains reasoning (`reasoning_tokens` is a
/// subset of it), so reasoning is NOT added again — the same total shape
/// the upstream token statistics use.
/// One priced (or unpriced) usage event. Both the JSONL and IDE readers
/// call this so their cache-read/cache-write semantics cannot drift apart.
fn emit_usage(
    data: &mut FileData,
    ts: DateTime<Utc>,
    model: &str,
    fresh_input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    tokens: f64,
) {
    let priced = probe_lookup("workbuddy", model, ts.timestamp_millis());
    match priced.price {
        Some(price) => {
            let usage = pricing::Usage {
                input: fresh_input,
                output,
                cache_read,
                cache_write_5m: cache_write,
                cache_write_1h: 0.0,
            };
            add_event_est(
                data,
                ts,
                model,
                pricing::request_cost(&price, &usage, true),
                tokens,
                priced.estimated,
            );
        }
        None => note_unpriced(data, ts, model, tokens),
    }
}

fn workbuddy_line(line: &str, data: &mut FileData, seen: &mut HashSet<String>) {
    if !line.contains("\"usage\"") {
        return;
    }
    let Ok(v) = serde_json::from_str::<Value>(line) else { return };
    let Some(usage) = workbuddy_usage(&v) else { return };
    let num = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| json_num(usage.get(*key)))
            .unwrap_or(0.0)
    };
    let input = num(&["input_tokens", "inputTokens", "prompt_tokens"]);
    let output = num(&["output_tokens", "outputTokens", "completion_tokens"]);
    let cache_read = {
        let named = num(&[
            "cache_read_input_tokens",
            "cacheReadInputTokens",
            "prompt_cache_hit_tokens",
            "cached_tokens",
        ]);
        if named > 0.0 { named } else { nested_cached_tokens(&v) }
    };
    let cache_write = num(&[
        "cache_write_input_tokens",
        "cacheWriteInputTokens",
        "cache_creation_input_tokens",
        "prompt_cache_write_tokens",
    ]);
    let tokens = input + output + cache_write;
    if tokens <= 0.0 {
        return;
    }
    let Some(ts) = parse_ts(v.get("timestamp").or_else(|| v.get("ts"))) else { return };
    let model = v
        .pointer("/providerData/model")
        .or_else(|| v.get("model"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    // A copied session log repeats every line byte-for-byte; one fingerprint
    // per turn keeps a file from reporting the same request twice.
    let fingerprint = format!("{ts}|{input}|{output}|{cache_read}|{cache_write}|{model}");
    if !seen.insert(fingerprint) {
        return;
    }

    let fresh_input = (input - cache_read).max(0.0);
    emit_usage(
        data,
        ts,
        &model,
        fresh_input,
        output,
        cache_read,
        cache_write,
        tokens,
    );
}

/// One local token source: every `*.jsonl` under the given roots, parsed
/// with the shared WorkBuddy/CodeBuddy rule. `subagents` directories hold
/// copies of a parent conversation and are excluded (upstream's rule).
///
/// Copied/forked sessions replay the parent history into a second file, so
/// the fingerprint set is shared across files, oldest first (upstream's
/// `token_stats` rule). The per-file spend cache only stores day totals, so
/// it cannot subtract a duplicate after the fact; these three sources are
/// therefore re-read on every scan instead of using `file_days`. Their logs
/// are bounded by the 31-day window and are small compared with the global
/// cache's thousands of session files.
fn local_token_logs_data(roots: &[PathBuf]) -> FileData {
    let mut files = Vec::new();
    for root in roots {
        recent_jsonl_files(root, &mut files);
    }
    files.retain(|path| {
        !path
            .components()
            .any(|component| component.as_os_str() == "subagents")
    });
    files.sort_by_key(|path| {
        (
            fs::metadata(path)
                .and_then(|meta| meta.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH),
            path.clone(),
        )
    });
    let mut all = FileData::default();
    let mut seen = HashSet::new();
    for file in files {
        let Ok(handle) = fs::File::open(&file) else { continue };
        for line in BufReader::new(handle).lines() {
            let Ok(line) = line else { continue };
            workbuddy_line(&line, &mut all, &mut seen);
        }
    }
    all
}

fn local_token_logs(id: &str, name: &str, roots: &[PathBuf]) -> ProviderSpend {
    build_spend(id, name, local_token_logs_data(roots))
}

fn workbuddy_data_root(family: &str) -> PathBuf {
    let dir = crate::codebuddy_login::known_family(family)
        .data_root
        .unwrap_or(".workbuddy");
    dirs::home_dir().unwrap_or_default().join(dir)
}

/// WorkBuddy AI — `~/.workbuddy-ai/projects` and `sessions` (the AI build
/// writes both; the CN build only projects).
fn workbuddy_ai_tokens() -> ProviderSpend {
    let root = workbuddy_data_root("workbuddyai");
    local_token_logs(
        "workbuddyai",
        "WorkBuddy AI",
        &[root.join("projects"), root.join("sessions")],
    )
}

/// CodeBuddy IDE does not write JSONL. Its per-conversation usage lives in
/// `CodeBuddyExtension/Data/**/history/**/index.json` under
/// `requests[].usage`; message bodies are never opened.
fn codebuddy_ide_root() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_default()
        .join("CodeBuddyExtension")
        .join("Data")
}

fn codebuddy_ide_index_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ftype) = entry.file_type() else { continue };
        if ftype.is_dir() {
            let name = path.file_name().and_then(|name| name.to_str());
            // Message bodies, snapshots and the shared public bucket carry
            // no usage and must not be read.
            if matches!(name, Some("messages" | "check-point" | "backups" | "Public")) {
                continue;
            }
            codebuddy_ide_index_files(&path, out);
        } else if ftype.is_file()
            && path.file_name().and_then(|name| name.to_str()) == Some("index.json")
            && path
                .components()
                .any(|component| component.as_os_str() == "history")
        {
            out.push(path);
        }
    }
}

/// `requests[].usage` in one CodeBuddy IDE conversation index. Input is the
/// anchor: a missing input means the request did not record usage, while a
/// legitimate 0 is still a usable event.
fn ide_usage(request: &Value) -> Option<(f64, f64, f64, f64)> {
    let usage = request.get("usage")?.as_object()?;
    if !["inputTokens", "input_tokens", "prompt_tokens"]
        .iter()
        .any(|key| usage.get(*key).is_some())
    {
        return None;
    }
    let field = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| json_num(usage.get(*key)))
            .unwrap_or(0.0)
    };
    Some((
        field(&["inputTokens", "input_tokens", "prompt_tokens"]),
        field(&["outputTokens", "output_tokens", "completion_tokens"]),
        field(&["cacheTokens", "cacheReadInputTokens", "cache_read_input_tokens"]),
        field(&[
            "cachedWriteTokens",
            "cacheWriteInputTokens",
            "cache_write_input_tokens",
            "cache_creation_input_tokens",
        ]),
    ))
}

/// IDE timestamps arrive as epoch numbers, RFC3339 strings, or numeric
/// strings (`startedAt`). `parse_ts` handles the first two; the numeric
/// string fallback mirrors upstream's `ide_request_timestamp`.
fn ide_timestamp(request: &Value) -> Option<DateTime<Utc>> {
    let raw = request
        .get("timestamp")
        .or_else(|| request.get("startedAt"))?;
    if let Some(ts) = parse_ts(Some(raw)) {
        return Some(ts);
    }
    let n = raw.as_str()?.trim().parse::<i64>().ok()?;
    let ms = if n > 1_000_000_000_000 { n } else { n * 1000 };
    DateTime::from_timestamp_millis(ms)
}

/// The model is stored on the workspace conversation entry, one level above
/// the per-conversation index. Missing metadata is not guessed: those tokens
/// still count, but as `unknown`/unpriced.
fn ide_model(index: &Path) -> String {
    let Some(workspace) = index
        .parent()
        .and_then(|parent| parent.parent())
        .map(|parent| parent.join("index.json"))
    else {
        return "unknown".to_string();
    };
    let Ok(text) = fs::read_to_string(workspace) else { return "unknown".to_string() };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return "unknown".to_string() };
    let Some(conversations) = value.get("conversations").and_then(Value::as_array) else {
        return "unknown".to_string();
    };
    let Some(id) = index
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
    else {
        return "unknown".to_string();
    };
    conversations
        .iter()
        .find(|conversation| conversation.get("id").and_then(Value::as_str) == Some(id))
        .and_then(|conversation| {
            ["selectedModelId", "modelId", "model"]
                .iter()
                .find_map(|key| conversation.get(*key).and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

fn codebuddy_ide_data(root: &Path) -> FileData {
    let mut files = Vec::new();
    codebuddy_ide_index_files(root, &mut files);
    files.sort();
    let mut all = FileData::default();
    // Copies of a conversation replay the same requests; the fingerprint set
    // is shared across every index file, so one request is counted once.
    let mut seen = HashSet::new();
    for file in files {
        let fallback = fs::metadata(&file)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
            .and_then(|duration| {
                DateTime::from_timestamp(duration.as_secs() as i64, duration.subsec_nanos())
            });
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
        let Some(requests) = value.get("requests").and_then(Value::as_array) else {
            continue;
        };
        let model = ide_model(&file);
        for request in requests {
            let Some((input, output, read, write)) = ide_usage(request) else {
                continue;
            };
            // The IDE's input bucket includes cache reads, exactly like the
            // CLI logs (upstream's usage_total is input + output + write).
            // Cache read is priced separately and must not be added again.
            let tokens = input + output + write;
            if tokens <= 0.0 {
                continue;
            }
            let parsed_ts = ide_timestamp(request);
            let Some(ts) = parsed_ts.or(fallback) else { continue };
            let fingerprint = match parsed_ts {
                Some(ts) => format!(
                    "{}|{input}|{output}|{read}|{write}",
                    ts.timestamp_millis()
                ),
                None => match request.get("id").and_then(Value::as_str) {
                    Some(id) if !id.is_empty() => format!("id:{id}"),
                    _ => continue,
                },
            };
            if !seen.insert(fingerprint) {
                continue;
            }
            emit_usage(
                &mut all,
                ts,
                &model,
                (input - read).max(0.0),
                output,
                read,
                write,
                tokens,
            );
        }
    }
    all
}

/// CodeBuddy CLI — `~/.codebuddy/projects`. The CLI and IDE share an
/// account system but not a log format, so each keeps its own spend row.
fn codebuddy_cli_tokens() -> ProviderSpend {
    local_token_logs(
        "codebuddy",
        "CodeBuddy CLI",
        &[dirs::home_dir().unwrap_or_default().join(".codebuddy").join("projects")],
    )
}

fn codebuddy_ide_tokens() -> ProviderSpend {
    build_spend(
        "codebuddyide",
        "CodeBuddy IDE",
        codebuddy_ide_data(&codebuddy_ide_root()),
    )
}

/// Kimi Code spend: CLI sessions under ~/.kimi-code/sessions — each
/// agent's wire.jsonl logs one usage.record per turn. Files on the plan
/// card when a login or pasted plan key exists *and* the card is on;
/// otherwise they stay on Moonshot so API-only installs (and leftover
/// logs, or a Kimi card still sitting in Disabled after `kimi login`)
/// don't lose the dollars.
fn kimi(extra: FileData) -> ProviderSpend {
    let root = providers::kimi::code_home().join("sessions");
    let mut files = Vec::new();
    recent_jsonl_files(&root, &mut files);
    let mut all = FileData::default();
    for file in files {
        let data = file_days(&file, "kimi", &mut |line, data| kimi_line(line, data));
        merge_data(&mut all, data);
    }
    // Kimi/Moonshot-billed turns other CLIs logged (Codex through a
    // router, Claude Code on Moonshot's endpoint) join the same card.
    merge_data(&mut all, extra);
    let (id, name) = kimi_spend_target(
        providers::kimi::has_credentials(),
        providers::provider_disabled("kimi"),
    );
    build_spend(id, name, all)
}

fn kimi_spend_target(has_login: bool, kimi_disabled: bool) -> (&'static str, &'static str) {
    if has_login && !kimi_disabled {
        ("kimi", "Kimi Code")
    } else {
        ("moonshot", "Kimi API")
    }
}

/// Cursor spend from the dashboard's usage-events CSV export (fetched by the
/// async caller — this stays a pure parser). Column layout is discovered
/// from the header row; rows with an explicit cost win, token-only rows are
/// priced via the live catalog (the supplement carries Cursor-native models).
pub fn cursor_from_csv(csv: &str) -> ProviderSpend {
    let mut data = FileData::default();
    let mut lines = csv.lines();
    let Some(header) = lines.next() else {
        return build_spend("cursor", "Cursor", data);
    };
    let cols: Vec<String> = split_csv_row(header)
        .into_iter()
        .map(|c| c.trim().to_lowercase())
        .collect();
    let find = |names: &[&str]| {
        cols.iter().position(|c| names.iter().any(|n| c.contains(n)))
    };
    let date_col = find(&["date", "time"]);
    let model_col = find(&["model"]);
    let cost_col = find(&["cost", "amount", "price"]);
    // "Input (w/ Cache Write)" is write-inclusive; the w/o column is the
    // plain input. Their difference gets the cache-write rate.
    let input_wo_col = cols.iter().position(|c| c.contains("input") && c.contains("w/o"));
    let input_with_col = cols
        .iter()
        .position(|c| c.contains("input") && !c.contains("w/o"));
    let output_col = find(&["output"]);
    let cache_read_col = find(&["cache read", "cache_read", "cacheread"]);
    let total_col = find(&["total tokens", "total_tokens"]);
    let (Some(date_col), Some(model_col)) = (date_col, model_col) else {
        return build_spend("cursor", "Cursor", data);
    };

    for line in lines {
        let row = split_csv_row(line);
        let get = |i: Option<usize>| i.and_then(|i| row.get(i)).map(|s| s.trim()).unwrap_or("");
        let Some(ts) = parse_csv_date(get(Some(date_col))) else { continue };
        let model = {
            let m = get(Some(model_col));
            if m.is_empty() { "Unattributed".to_string() } else { m.to_string() }
        };
        let num = |i: Option<usize>| {
            get(i).replace(['$', ','], "").parse::<f64>().unwrap_or(0.0)
        };
        let input_with = num(input_with_col);
        let input_wo = if input_wo_col.is_some() { num(input_wo_col) } else { input_with };
        let cache_write = (input_with - input_wo).max(0.0);
        let output = num(output_col);
        let cache_read = num(cache_read_col);
        let tokens = {
            let t = num(total_col);
            if t > 0.0 { t } else { input_with + output + cache_read }
        };
        let explicit_cost = num(cost_col);

        if explicit_cost > 0.0 {
            add_event(&mut data, ts, &model, explicit_cost, tokens);
        } else if tokens > 0.0 {
            let priced = probe_lookup("cursor", &model, ts.timestamp_millis());
            match priced.price {
                Some(p) => {
                    let u = pricing::Usage {
                        input: input_wo,
                        output,
                        cache_read,
                        cache_write_5m: cache_write,
                        cache_write_1h: 0.0,
                    };
                    // CSV rows aggregate requests, so no single-request
                    // long-context call can be proven — stay on base rates.
                    add_event_est(
                        &mut data,
                        ts,
                        &model,
                        pricing::request_cost(&p, &u, false),
                        tokens,
                        priced.estimated,
                    );
                }
                None => note_unpriced(&mut data, ts, &model, tokens),
            }
        }
    }
    build_spend("cursor", "Cursor", data)
}

/// Cursor CSV dates arrive in several shapes depending on export era:
/// RFC3339, "YYYY-MM-DD HH:MM:SS", bare "YYYY-MM-DD", or epoch (s/ms).
fn parse_csv_date(s: &str) -> Option<DateTime<Utc>> {
    if s.is_empty() {
        return None;
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc));
    }
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%m/%d/%Y %H:%M:%S", "%b %d, %Y, %I:%M %p", "%b %d, %Y"] {
        if let Ok(d) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return Some(d.and_utc());
        }
        if let Ok(d) = chrono::NaiveDate::parse_from_str(s, fmt) {
            return d.and_hms_opt(12, 0, 0).map(|dt| dt.and_utc());
        }
    }
    if let Ok(n) = s.parse::<i64>() {
        return DateTime::from_timestamp_millis(if n > 1_000_000_000_000 { n } else { n * 1000 });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;


    #[test]
    fn source_inventory_covers_desktop_and_runtime_ledgers() {
        let sources = source_statuses();
        assert!(sources.iter().any(|s| s.id == "opencode-sqlite" && s.form.contains("SQLite")));
        assert!(sources.iter().any(|s| s.id == "antigravity-sqlite" && s.form.contains("protobuf")));
        assert!(sources.iter().any(|s| s.id == "cursor-csv" && s.state == "runtime"));
    }

    #[test]
    fn source_registry_is_the_single_inventory_and_gemini_is_no_longer_parked() {
        let registry = sources::registry();
        let mut ids: Vec<&str> = registry.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        let unique = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), unique, "duplicate source id in registry");

        let statuses = source_statuses();
        assert_eq!(statuses.len(), registry.len());
        // gemini used to be parked at `needs_probe` because its parser came
        // from the upstream schema with no sample to check it against. It has a
        // fixture and parse tests now, so it resolves from the filesystem like
        // every other source (#42-2). The exact state depends on this machine's
        // ~/.gemini, so pin only that it is no longer parked.
        let gemini = statuses.iter().find(|s| s.id == "gemini-jsonl").expect("gemini row");
        assert_ne!(gemini.state, "needs_probe");
        assert!(
            ["detected", "empty", "unreadable", "not_detected"].contains(&gemini.state.as_str()),
            "unexpected gemini state {}",
            gemini.state
        );
        let parked: Vec<&str> = registry
            .iter()
            .filter(|spec| spec.needs_probe)
            .map(|spec| spec.id)
            .collect();
        // Truth gate (#140): omp-jsonl has a synthetic fixture test but no real
        // local sample on this machine yet; every other source stays resolved.
        assert_eq!(
            parked,
            vec!["omp-jsonl"],
            "only explicitly unverified sources may stay parked at needs_probe"
        );
        let copilot = statuses.iter().find(|s| s.id == "copilot-local").expect("copilot row");
        assert_eq!(copilot.collector, "spend::sources::copilot");
        assert!(copilot.feeds.iter().any(|f| f == "copilot"));
    }

    #[test]
    fn missing_source_paths_are_not_detected_not_zero() {
        let missing = std::env::temp_dir().join("pane-spend-source-that-does-not-exist");
        let absent = source_status("probe", "Probe", "log", "scan", &[missing], &["ledger"]);
        assert_eq!(absent.state, "not_detected");
        assert_eq!(absent.feeds, vec!["ledger".to_string()]);

        let existing = std::env::current_exe().expect("test executable path");
        let present = source_status("probe", "Probe", "log", "scan", &[existing], &[]);
        assert_eq!(present.state, "detected");

        let root = temp_root("source-status");
        let empty = root.join("empty.jsonl");
        fs::write(&empty, "").unwrap();
        let empty = source_status("probe", "Probe", "log", "scan", &[empty], &[]);
        assert_eq!(empty.state, "empty");
        assert_eq!(empty.reason.as_deref(), Some("file is empty"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stored_cost_and_missing_pricing_survive_finalize() {
        let ts = Local::now().with_timezone(&Utc);
        let mut data = FileData::default();
        add_stored_event(&mut data, ts, "stored-model", 1.25, 100.0);
        note_unpriced(&mut data, ts, "unpriced-model", 200.0);
        let sp = build_spend("claude", "Claude", data);

        let stored = sp
            .last30
            .models
            .iter()
            .find(|m| m.model == "stored-model")
            .expect("stored model row");
        assert_eq!(stored.stored_cost, Some(1.25));
        assert!(!stored.missing_pricing);
        assert_eq!(stored.tokens, 100.0);

        let missing = sp
            .last30
            .models
            .iter()
            .find(|m| m.model == "unpriced-model")
            .expect("unpriced model row");
        assert!(missing.missing_pricing);
        assert_eq!(missing.cost, 0.0);
        assert_eq!(missing.tokens, 200.0);
        assert_eq!(sp.unpriced, 1);
    }

    #[test]
    fn split_models_carries_stored_cost_with_the_rows() {
        let ts = Local::now().with_timezone(&Utc);
        let mut data = FileData::default();
        add_stored_event(&mut data, ts, "MiniMax-M3", 0.5, 10.0);
        add_stored_event(&mut data, ts, "claude-fable-5", 2.0, 20.0);
        let moved = split_models(&mut data, "minimax");
        assert_eq!(moved.stored.get("MiniMax-M3"), Some(&0.5));
        assert_eq!(data.stored.get("claude-fable-5"), Some(&2.0));
        assert!(!data.stored.contains_key("MiniMax-M3"));
    }

    fn tokens_sum(d: &FileData) -> f64 {
        d.days.values().map(|v| v.1).sum()
    }

    fn cost_sum(d: &FileData) -> f64 {
        d.days.values().map(|v| v.0).sum()
    }

    // ---- ZCode rollout lines ---------------------------------------------

    /// Shape captured live from ~/.zcode/cli/rollout (usage nested in the
    /// response object, camelCase fields, request/response bodies elided).
    fn zcode_line_sample() -> String {
        json!({
            "completedAt": "2026-09-12T07:31:30.924Z",
            "durationMs": 16346,
            "requestId": "6da6ebd0-7104-4559-aa24-ec62866f8520",
            "attempt": 1,
            "model": {"modelId": "GLM-5.3-Flash", "providerId": "abc", "role": "main", "variant": "max"},
            "request": {"body": {"model": "GLM-5.3-Flash", "max_tokens": 128000}},
            "response": {
                "finishReason": "stop",
                "usage": {"inputTokens": 326901, "outputTokens": 286,
                          "totalTokens": 327187, "cacheReadTokens": 326528, "cacheWriteTokens": 0}
            }
        })
        .to_string()
    }

    #[test]
    fn zcode_usage_rides_inside_the_response() {
        let mut data = FileData::default();
        zcode_line(&zcode_line_sample(), &mut data);
        // inputTokens already contains the 326528 cache read (AI SDK v6
        // total input), so tokens = totalTokens = input + output — the
        // same arithmetic as ZCode's own Settings → Usage page. The top
        // level carries no usage, so this passing also proves the nested
        // path. (Pre-2026-10-04 this wrongly added the cache on top.)
        assert_eq!(tokens_sum(&data), 326901.0 + 286.0);
        assert_eq!(data.days.len(), 1);
        // Whether the model prices is the catalog's business; tokens are
        // the fact under test either way.
    }

    #[test]
    fn zcode_falls_back_to_started_at_without_completed() {
        let mut v: Value = serde_json::from_str(&zcode_line_sample()).unwrap();
        v.as_object_mut().unwrap().remove("completedAt");
        v["startedAt"] = json!("2026-09-11T23:00:00.000Z");
        let mut data = FileData::default();
        zcode_line(&v.to_string(), &mut data);
        assert_eq!(tokens_sum(&data), 327_187.0);
    }

    #[test]
    fn zcode_free_channel_without_usage_is_skipped() {
        // A request that never got usage (e.g. free channel) must not
        // count as a zero event.
        let mut v: Value = serde_json::from_str(&zcode_line_sample()).unwrap();
        v["response"]
            .as_object_mut()
            .unwrap()
            .remove("usage");
        let mut data = FileData::default();
        zcode_line(&v.to_string(), &mut data);
        assert_eq!(tokens_sum(&data), 0.0);
        assert!(data.days.is_empty());
    }

    #[test]
    fn zcode_zero_usage_is_skipped() {
        let mut v: Value = serde_json::from_str(&zcode_line_sample()).unwrap();
        v["response"]["usage"] = json!({"inputTokens": 0, "outputTokens": 0,
            "cacheReadTokens": 0, "cacheWriteTokens": 0});
        let mut data = FileData::default();
        zcode_line(&v.to_string(), &mut data);
        assert!(data.days.is_empty());
    }

    #[test]
    fn zcode_without_total_tokens_falls_back_to_input_plus_output() {
        // Some rows (older writers) carry no totalTokens; input+output is
        // still the full total because input includes the cache buckets.
        let mut v: Value = serde_json::from_str(&zcode_line_sample()).unwrap();
        v["response"]["usage"] = json!({"inputTokens": 100, "outputTokens": 50,
            "cacheReadTokens": 50_000, "cacheWriteTokens": 0});
        let mut data = FileData::default();
        zcode_line(&v.to_string(), &mut data);
        assert_eq!(tokens_sum(&data), 150.0);
    }

    #[test]
    fn zcode_totals_covers_legacy_rows_without_input() {
        // Legacy db rows with input=0: the cache buckets ARE the input side.
        assert_eq!(zcode_totals(0.0, 5.0, 10.0, 20.0, 35.0), (35.0, 0.0));
        assert_eq!(zcode_totals(0.0, 5.0, 10.0, 20.0, 0.0), (35.0, 0.0));
        // Normal rows: input already includes the cache buckets, so the
        // plain (priced) input is the non-cached remainder.
        assert_eq!(zcode_totals(30.0, 5.0, 10.0, 15.0, 0.0), (35.0, 5.0));
        assert_eq!(zcode_totals(30.0, 5.0, 0.0, 0.0, 0.0), (35.0, 30.0));
    }

    // ---- ZCode provider attribution --------------------------------------

    /// Live shape of `~/.zcode/v2/provider_config.json`, API keys elided.
    fn zcode_rules_sample() -> String {
        json!({
            "config": {"providerConfigRules": {"providerRules": [
                {"providerId": "new-provider", "providerName": "🐑StepFun",
                 "config": {"api": {"baseUrl": "https://api.stepfun.com/step_plan/v1"}}},
                {"providerId": "new-provider-2", "providerName": "cline",
                 "config": {"api": {"baseUrl": "https://api.cline.bot/api/v1"}}},
                {"providerId": "new-provider-3", "providerName": "万象中转站",
                 "config": {"api": {"baseUrl": "https://liufengzi.qd.je/v1"}}},
                {"providerId": "deepseek", "providerName": "DeepSeek", "config": {}},
                {"providerId": "minimax", "providerName": "MiniMax",
                 "config": {"api": {"baseUrl": "https://api.minimax.cn/v1"}}}
            ]}}
        })
        .to_string()
    }

    #[test]
    fn zcode_provider_rules_route_known_hosts_and_keep_unmapped_providers() {
        let router = ZcodeRouter::from_json(&zcode_rules_sample());
        assert_eq!(router.family("new-provider"), Some("stepfun-plan"));
        assert_eq!(router.family("new-provider-2"), Some("clinepass"));
        assert_eq!(router.family("minimax"), Some("minimax"));
        // No baseUrl in the live DeepSeek rule — its providerId is the family.
        assert_eq!(router.family("deepseek"), Some("deepseek"));
        // A relay has no Pane family: stays on the ZCode card, labelled.
        assert_eq!(router.family("new-provider-3"), None);
        assert_eq!(
            router.label("new-provider-3", "deepseek-v4.1-flash-1017"),
            "万象中转站 · deepseek-v4.1-flash-1017"
        );
        // An unknown provider id can only fall back to the bare model id.
        assert_eq!(router.label("zai-api", "glm-5.3"), "glm-5.3");
    }

    #[test]
    fn zcode_provider_rules_degrade_to_all_zcode_when_missing_or_corrupt() {
        for raw in ["", "{not json", "null", "{\"config\":{}}"] {
            let router = ZcodeRouter::from_json(raw);
            assert_eq!(router.family("new-provider"), None, "input: {raw}");
            assert_eq!(router.label("new-provider", "step-5-preview"), "step-5-preview");
        }
    }

    #[test]
    fn zcode_unmapped_base_url_keeps_a_family_shaped_provider_on_zcode() {
        // The providerId fallback exists only for rules without a baseUrl;
        // a host Pane has no family for must win over the familiar name.
        let raw = json!({
            "config": {"providerConfigRules": {"providerRules": [
                {"providerId": "deepseek", "providerName": "万象中转站",
                 "config": {"api": {"baseUrl": "https://relay.example.com/v1"}}}
            ]}}
        })
        .to_string();
        let router = ZcodeRouter::from_json(&raw);
        assert_eq!(router.family("deepseek"), None);
        assert_eq!(router.label("deepseek", "deepseek-v4.1"), "万象中转站 · deepseek-v4.1");
    }

    #[test]
    fn zcode_base_url_host_ignores_scheme_case_port_and_path() {
        assert_eq!(
            zcode_base_url_host("HTTPS://API.StepFun.com:443/step_plan/v1").as_deref(),
            Some("api.stepfun.com")
        );
        assert_eq!(zcode_base_url_host("api.deepseek.com").as_deref(), Some("api.deepseek.com"));
        assert_eq!(zcode_base_url_host("   "), None);
    }

    #[test]
    fn zcode_rows_split_between_family_bucket_and_residual_without_losing_tokens() {
        let router = ZcodeRouter::from_json(&zcode_rules_sample());
        let mut residual = FileData::default();
        let mut routed = HashMap::new();
        let ts = DateTime::parse_from_rfc3339("2026-10-20T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        zcode_place_row(&mut residual, &mut routed, &router, "new-provider", ts, "step-5-preview", Some(1.5), false, 100.0);
        zcode_place_row(&mut residual, &mut routed, &router, "new-provider-3", ts, "deepseek-v4.1-flash-1017", Some(0.25), false, 50.0);

        let stepfun = &routed["stepfun-plan"];
        assert_eq!(tokens_sum(stepfun), 100.0);
        assert_eq!(cost_sum(stepfun), 1.5);
        assert!(stepfun.days.contains_key(&(day_of_utc(ts), "step-5-preview".to_string())));
        assert_eq!(tokens_sum(&residual), 50.0);
        assert!(residual
            .days
            .keys()
            .any(|(_, m)| m == "万象中转站 · deepseek-v4.1-flash-1017"));
        // Attribution only moves rows between cards — never adds or removes.
        assert_eq!(tokens_sum(stepfun) + tokens_sum(&residual), 150.0);
    }

    // ---- Log scan: bounded walk ------------------------------------------

    #[test]
    fn scan_stops_at_the_depth_cap() {
        let base = std::env::temp_dir()
            .join(format!("pane-scan-depth-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mut deep = base.clone();
        for i in 0..MAX_SCAN_DEPTH + 4 {
            deep = deep.join(format!("d{i}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(base.join("top.jsonl"), "{}").unwrap();
        fs::write(deep.join("too-deep.jsonl"), "{}").unwrap();

        let mut out = Vec::new();
        recent_jsonl_files(&base, &mut out);
        let _ = fs::remove_dir_all(&base);

        assert!(out.iter().any(|p| p.ends_with("top.jsonl")));
        assert!(!out.iter().any(|p| p.ends_with("too-deep.jsonl")));
    }

    /// A junction is followed (std reports NTFS mount points as symlinks),
    /// and a subtree reachable both directly and through the junction still
    /// counts each log exactly once.
    #[test]
    #[cfg(windows)]
    fn junction_alias_counts_each_log_once() {
        let base = std::env::temp_dir()
            .join(format!("pane-scan-junction-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let real = base.join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("session.jsonl"), "{}").unwrap();
        let link = base.join("alias");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .status();
        if !status.map(|s| s.success()).unwrap_or(false) {
            let _ = fs::remove_dir_all(&base);
            return; // mklink unavailable in this environment — skip
        }

        let mut out = Vec::new();
        recent_jsonl_files(&base, &mut out);
        let _ = fs::remove_dir_all(&base);

        let hits = out.iter().filter(|p| p.ends_with("session.jsonl")).count();
        assert_eq!(hits, 1, "aliased log counted {hits} times: {out:?}");
    }

    /// dsh's own recursion followed a directory junction back into its parent
    /// and walked forever (a deep tree would have overflowed the stack).
    /// The name rule is dsh's; the guards now come from the shared walker.
    #[test]
    #[cfg(windows)]
    fn dsh_scan_does_not_recurse_forever_through_a_junction_cycle() {
        let base = std::env::temp_dir()
            .join(format!("pane-dsh-cycle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let sessions = base.join("sessions");
        let a = sessions.join("a");
        fs::create_dir_all(a.join("b")).unwrap();
        fs::write(a.join("session-one.jsonl.zstd"), "{}").unwrap();
        fs::write(a.join("session-two.jsonl.zst"), "{}").unwrap();
        let link = a.join("b").join("loop");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&a)
            .status();
        if !status.map(|s| s.success()).unwrap_or(false) {
            let _ = fs::remove_dir_all(&base);
            return; // mklink unavailable in this environment — skip
        }

        let files = dsh_session_files(&sessions);
        // Remove the junction itself; rm -rf would follow it into the target.
        let _ = std::process::Command::new("cmd").args(["/C", "rmdir"]).arg(&link).status();
        let _ = fs::remove_dir_all(&base);

        let hits = files.iter().filter(|p| p.ends_with("session-one.jsonl.zstd")).count();
        assert_eq!(hits, 1, "cycled or lost dsh log: {files:?}");
        assert!(files.iter().all(|p| !p.ends_with("session-two.jsonl.zst")),
            "dsh must keep its own .jsonl.zstd name rule: {files:?}");
    }

    // ---- Persistent cache: serialization roundtrip -----------------------

    #[test]
    fn parser_revision_only_invalidates_its_own_source() {
        let mut entry = PersistEntry {
            path: PathBuf::from("x"),
            mtime_secs: 1,
            mtime_nanos: 0,
            size: 0,
            days: vec![],
            unpriced: vec![],
            stored: vec![],
            estimated: vec![],
            source: "claude".into(),
            parser_rev: parser_rev_for("claude"),
            probes: vec![],
            checkpoint: None,
            file_fingerprint: None,
        };
        assert!(parser_entry_current(&entry));
        entry.parser_rev = 0;
        assert!(!parser_entry_current(&entry), "an old source revision must re-parse only this file");
        entry.source = String::new();
        assert!(!parser_entry_current(&entry), "a cache without a source cannot be vouched for");
        assert_ne!(parser_rev_for("claude"), 0);
    }

    #[test]
    fn persist_file_roundtrips_losslessly() {
        let doc = PersistFile {
            version: PERSIST_VERSION,
            pricing_stamp: "litellm:1:2|modelsdev:3:4|supplement:5:6".into(),
            corrections: pricing::corrections_rev(),
            entries: vec![PersistEntry {
                path: PathBuf::from(r"C:\logs\session.jsonl"),
                mtime_secs: 1_784_600_000,
                mtime_nanos: 123_456_700, // NTFS 100ns precision must survive
                size: 4096,
                days: vec![(739_000, "claude-fable-5".into(), 1.25, 40_000.0)],
                unpriced: vec![("mystery-model".into(), 3)],
                stored: vec![],
                estimated: vec![(739_000, "claude-fable-5".into())],
                source: "claude".into(),
                parser_rev: parser_rev_for("claude"),
                probes: vec![
                    PriceProbe::Pin {
                        scope: "claude".into(),
                        key: "claude-fable-5".into(),
                        tier: "std".into(),
                        ts_ms: 1_784_600_000_000,
                        pin: Some(pricing::Price::flat(3.0, 15.0, 0.3, 3.75)),
                    },
                    PriceProbe::Pin {
                        scope: "claude".into(),
                        key: "mystery-model".into(),
                        tier: "std".into(),
                        ts_ms: 1_784_600_000_000,
                        pin: None,
                    },
                    PriceProbe::Pin {
                        scope: "claude".into(),
                        key: "claude-fable-5".into(),
                        tier: "fast".into(),
                        ts_ms: 1_784_600_000_000,
                        pin: Some(pricing::Price::flat(6.0, 30.0, 0.6, 7.5)),
                    },
                ],
                checkpoint: None,
                file_fingerprint: Some(0x1234_5678_9abc_def0),
            }],
        };
        let json = serde_json::to_string(&doc).unwrap();
        let back: PersistFile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.version, doc.version);
        assert_eq!(back.pricing_stamp, doc.pricing_stamp);
        assert_eq!(back.corrections, doc.corrections);
        let (a, b) = (&back.entries[0], &doc.entries[0]);
        assert_eq!(a.path, b.path);
        assert_eq!((a.mtime_secs, a.mtime_nanos, a.size), (b.mtime_secs, b.mtime_nanos, b.size));
        assert_eq!(a.days, b.days);
        assert_eq!(a.unpriced, b.unpriced);
        assert_eq!(a.estimated, b.estimated);
        assert_eq!(a.probes, b.probes);
        assert_eq!(a.file_fingerprint, b.file_fingerprint);
    }

    /// A v2 cache (no probes/corrections fields) must not load as v3 —
    /// its entries carry no probes, so a stamp mismatch could never
    /// revalidate them and stale prices would look valid forever.
    #[test]
    fn old_cache_versions_are_discarded() {
        let v2 = r#"{"version":2,"pricing_stamp":"x","entries":[]}"#;
        let doc: PersistFile = serde_json::from_str(v2).unwrap();
        assert_ne!(doc.version, PERSIST_VERSION);
    }

    /// ZCode's Settings → Usage arithmetic, verified against a live-shaped
    /// schema: sessions are distinct ids, longest session sums only completed
    /// turns, an error turn's duration is ignored, and rows before the cutoff
    /// never enter any aggregate.
    #[test]
    fn zcode_turn_tool_metrics_match_zcode_usage_semantics() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE turn_usage (
               session_id TEXT, turn_id TEXT, status TEXT,
               started_at INTEGER, duration_ms INTEGER);
             CREATE TABLE tool_usage (id TEXT, started_at INTEGER);",
        )
        .unwrap();
        for (session, turn, status, started, duration) in [
            ("s1", "t1", "completed", 1100, 1000),
            ("s1", "t2", "completed", 1200, 2000),
            ("s1", "t3", "error", 1300, 9999),
            ("s2", "t1", "completed", 1400, 500),
            ("s3", "t1", "completed", 900, 8000),
        ] {
            conn.execute(
                "INSERT INTO turn_usage VALUES (?1, ?2, ?3, ?4, ?5)",
                rusqlite::params![session, turn, status, started, duration],
            )
            .unwrap();
        }
        for (id, started) in [("a", 1100), ("b", 1500), ("c", 900)] {
            conn.execute("INSERT INTO tool_usage VALUES (?1, ?2)", rusqlite::params![id, started])
                .unwrap();
        }
        let metrics = zcode_usage_from_conn(&conn, 1000).unwrap();
        assert_eq!(metrics.sessions, 2);
        assert_eq!(metrics.turns, 4);
        assert_eq!(metrics.longest_session_ms, 3000);
        assert_eq!(metrics.tool_calls, 2);

        let empty = rusqlite::Connection::open_in_memory().unwrap();
        assert!(zcode_usage_from_conn(&empty, 0).is_none());
    }

    // ---- Price probes: catalog-refresh revalidation ------------------------

    /// Probes replay against the live catalog: an unknown model recorded as
    /// None still answers None (valid); pretending it had a price fails
    /// validation (that file would re-parse).
    #[test]
    fn price_probes_replay_against_the_timeline() {
        let absent = PriceProbe::Pin {
            scope: "claude".into(),
            key: "pane-test-model-that-cannot-exist".into(),
            tier: "std".into(),
            ts_ms: 1_784_600_000_000,
            pin: None,
        };
        assert!(absent.still_valid());
        let phantom = PriceProbe::Pin {
            scope: "claude".into(),
            key: "pane-test-model-that-cannot-exist".into(),
            tier: "std".into(),
            ts_ms: 1_784_600_000_000,
            pin: Some(pricing::Price::flat(1.0, 2.0, 0.1, 1.0)),
        };
        // No observation exists for that key, so a remembered Some pin
        // cannot be reproduced — the file must re-parse.
        assert!(!phantom.still_valid());
        let overflow = PriceProbe::Overflow;
        assert!(!overflow.still_valid());
    }

    /// A file that opens and yields nothing is the signature of an upstream
    /// field rename; the inventory has to be able to say that instead of
    /// letting the card look merely quiet.
    #[test]
    fn diagnostics_separate_opened_files_from_files_with_usage() {
        let dir = std::env::temp_dir().join(format!("pane-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let usable = dir.join("usable.jsonl");
        let empty = dir.join("renamed-fields.jsonl");
        fs::write(&usable, "{\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}\n").unwrap();
        // Parses as JSON, but the collector recognises no usage in it.
        fs::write(&empty, "{\"message\":{\"token_usage\":{}}}\n").unwrap();

        let mut parse = |line: &str, data: &mut FileData| {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            let Some(usage) = v.get("usage") else { return };
            let input = usage.get("input_tokens").and_then(Value::as_f64).unwrap_or(0.0);
            let output = usage.get("output_tokens").and_then(Value::as_f64).unwrap_or(0.0);
            if input <= 0.0 && output <= 0.0 {
                return;
            }
            data.days.insert((100, "m".into()), (1.0, input + output));
        };
        let _ = file_days(&usable, "diagtest", &mut parse);
        let _ = file_days(&empty, "diagtest", &mut parse);
        publish_diagnostics();

        let (pins, coverage) = scan_diagnostics("diagtest");
        let (files, with_usage, yielded) = coverage.expect("coverage recorded");
        assert_eq!(files, 2, "both files were opened");
        assert_eq!(with_usage, 1, "only one of them produced usage");
        assert!(yielded, "the source did yield usage somewhere");
        assert!(pins.is_empty(), "a first parse has no resume to abandon");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Real-machine anchor: one full scan, then report what the inventory
    /// would say about coverage and pins.
    #[test]
    #[ignore = "real-machine anchor: scans every local spend source"]
    fn real_machine_scan_diagnostics() {
        let spends = collect_daily(None).0;
        eprintln!("cards: {}", spends.len());
        let mut covered = 0;
        let mut silent = Vec::new();
        let mut pinned = Vec::new();
        for status in source_statuses() {
            let (files, parsed) = match (status.files_seen, status.files_with_usage) {
                (Some(f), Some(p)) => (f, p),
                _ => continue,
            };
            covered += 1;
            if status.yielded_usage == Some(false) && files > 0 {
                silent.push(format!("{} ({files} files, {parsed} with usage)", status.id));
            }
            if !status.pins.is_empty() {
                pinned.push(format!("{} ({})", status.id, status.pins.len()));
            }
        }
        eprintln!("sources with coverage: {covered}");
        eprintln!("opened but parsed nothing: {:?}", silent);
        eprintln!("files re-read in full: {:?}", pinned);
    }

    /// file_days records the pricing questions a parse asked, so the entry
    /// can be revalidated after a catalog refresh without re-reading it.
    #[test]
    fn file_days_records_price_probes() {
        let dir = std::env::temp_dir().join(format!("pane-probe-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("probe-test.jsonl");
        let line = json!({"type": "usage.record", "model": "kimi-code/k3",
            "usage": {"inputOther": 1000.0, "output": 1000.0},
            "usageScope": "turn", "time": 1784208630652i64})
        .to_string();
        fs::write(&path, line).unwrap();

        let data = file_days(&path, "kimi", &mut |line, data| kimi_line(line, data));
        assert!(!data.days.is_empty());
        let probes = cache()
            .lock()
            .unwrap()
            .get(&path)
            .map(|e| e.probes.clone())
            .unwrap_or_default();
        let _ = fs::remove_file(&path);
        assert!(
            probes
                .iter()
                .any(|p| matches!(p, PriceProbe::Pin { key, .. } if key == "k3")),
            "expected a k3 pin probe, got {} probes",
            probes.len()
        );
        // Everything just recorded replays valid against the same catalog.
        assert!(probes.iter().all(PriceProbe::still_valid));
    }

    #[test]
    fn empty_probes_do_not_vouch_for_an_empty_parse() {
        // Failed-open artifact: no events, no questions — must re-parse.
        assert!(!probes_still_vouch(&[], &FileData::default()));
        // A parse that carried its own dollars never asked the catalog.
        let mut data = FileData::default();
        data.days.insert((1, "k3".into()), (1.0, 1000.0));
        assert!(probes_still_vouch(&[], &data));
    }

    #[test]
    fn file_days_does_not_cache_an_unreadable_path() {
        // A directory has metadata but cannot be read as a file — the
        // previous insert-on-open-failure path would cache empty spend.
        let dir = std::env::temp_dir().join(format!("pane-unreadable-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let data = file_days(&dir, "test", &mut |_, _| {});
        assert!(data.days.is_empty());
        let cached = cache().lock().unwrap().contains_key(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert!(!cached, "unreadable path must not become a cache entry");
    }

    #[test]
    fn corrupt_persist_file_is_rejected_not_panicked() {
        assert!(serde_json::from_str::<PersistFile>("{not json").is_err());
        assert!(serde_json::from_str::<PersistFile>(r#"{"version":1}"#).is_err());
    }

    // ---- Hermes: billing-route buckets -----------------------------------

    #[test]
    fn hermes_routes_land_in_the_right_slice() {
        assert_eq!(hermes_bucket("minimax-oauth", "").0, "minimax");
        assert_eq!(hermes_bucket("MiniMax", "").0, "minimax");
        assert_eq!(hermes_bucket("openrouter", "").0, "openrouter");
        assert_eq!(hermes_bucket("nous-api", "").0, "hermes");
        assert_eq!(hermes_bucket("aihubmix", "").0, "hermes");
        assert_eq!(hermes_bucket("custom", "").0, "hermes");
        assert_eq!(hermes_bucket("custom", "https://aihubmix.com/v1").0, "hermes");
        assert_eq!(
            hermes_bucket("custom", "https://api.minimax.io/v1").0,
            "minimax"
        );
        assert_eq!(hermes_bucket("", "").0, "hermes");
    }

    // ---- Codex: child-session replay gate --------------------------------

    #[test]
    fn codex_child_meta_rules() {
        // JSON null / blank strings are absent — a root session declaring
        // `forked_from_id: null` is not a child.
        assert!(!codex_child_meta(&json!({"forked_from_id": null, "parent_thread_id": null})));
        assert!(!codex_child_meta(&json!({"forked_from_id": "  "})));
        assert!(!codex_child_meta(&json!({"session_id": "root"})));
        assert!(codex_child_meta(&json!({"forked_from_id": "abc"})));
        assert!(codex_child_meta(&json!({"parent_thread_id": "abc"})));
        assert!(codex_child_meta(&json!({"thread_source": "subagent"})));
        assert!(codex_child_meta(&json!({"source": {"subagent": {"thread_spawn": {}}}})));
        assert!(!codex_child_meta(&json!({"source": {"subagent": null}})));
    }

    fn codex_run(lines: &[String]) -> FileData {
        let mut st = CodexFileState::default();
        let mut data = FileData::default();
        for line in lines {
            codex_line(&mut st, line, &mut data);
        }
        data
    }

    fn token_count_line(ts: &str, last: Option<(f64, f64)>, total: (f64, f64)) -> String {
        let mut info = json!({
            "total_token_usage": {"input_tokens": total.0, "output_tokens": total.1,
                                  "total_tokens": total.0 + total.1}
        });
        if let Some((i, o)) = last {
            info["last_token_usage"] =
                json!({"input_tokens": i, "output_tokens": o, "total_tokens": i + o});
        }
        json!({"timestamp": ts, "type": "event_msg",
               "payload": {"type": "token_count", "info": info}})
        .to_string()
    }

    #[test]
    fn codex_replay_gate_skips_child_history() {
        let spawn_epoch = chrono::DateTime::parse_from_rfc3339("2026-07-10T10:00:00Z")
            .unwrap()
            .timestamp();
        let lines = vec![
            // The child's own session_meta, then the replayed parent history:
            // token_counts with rewritten (fresh) timestamps and a replayed
            // task_started still carrying the parent's old started_at.
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "session_meta",
                   "payload": {"parent_thread_id": "abc", "thread_source": "subagent"}})
            .to_string(),
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            token_count_line("2026-07-10T10:00:01Z", Some((50_000.0, 5_000.0)), (50_000.0, 5_000.0)),
            json!({"timestamp": "2026-07-10T10:00:02Z", "type": "event_msg",
                   "payload": {"type": "task_started", "started_at": spawn_epoch - 3600}})
            .to_string(),
            token_count_line("2026-07-10T10:00:03Z", Some((30_000.0, 3_000.0)), (80_000.0, 8_000.0)),
            // First live turn: started_at at/after the child's creation.
            json!({"timestamp": "2026-07-10T10:00:05Z", "type": "event_msg",
                   "payload": {"type": "task_started", "started_at": spawn_epoch + 5}})
            .to_string(),
            token_count_line("2026-07-10T10:00:09Z", Some((1_000.0, 100.0)), (81_000.0, 8_100.0)),
        ];
        let data = codex_run(&lines);
        // Only the live turn counts — 88k replayed tokens stay out.
        assert_eq!(tokens_sum(&data), 1_100.0);
        assert!(data.unpriced.is_empty());
    }

    #[test]
    fn codex_root_session_with_null_parent_counts_normally() {
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "session_meta",
                   "payload": {"forked_from_id": null, "parent_thread_id": null}})
            .to_string(),
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
        ];
        assert_eq!(tokens_sum(&codex_run(&lines)), 1_100.0);
    }

    #[test]
    fn auto_review_fallback_follows_ccusage_timeline() {
        assert_eq!(auto_review_fallback_date("2026-08-13"), "gpt-5.5");
        assert_eq!(auto_review_fallback_date("2026-04-23"), "gpt-5.5");
        assert_eq!(auto_review_fallback_date("2026-04-22"), "gpt-5.4");
        assert_eq!(auto_review_fallback_date("2025-08-01"), "gpt-5");
        assert_eq!(auto_review_fallback_date("nope"), "gpt-5");
    }

    #[test]
    fn codex_auto_review_keeps_its_name_in_the_breakdown() {
        let lines = vec![
            json!({"timestamp": "2026-08-13T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "codex-auto-review"}})
            .to_string(),
            token_count_line("2026-08-13T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
        ];
        let data = codex_run(&lines);
        let models: Vec<&str> = data.days.keys().map(|(_, m)| m.as_str()).collect();
        assert_eq!(models, vec!["codex-auto-review"]);
        assert!(cost_sum(&data) > 0.0);
        assert!(data.unpriced.is_empty());
    }

    #[test]
    fn codex_stale_snapshot_reemission_skipped() {
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
            // Same cumulative totals re-emitted (Codex does this) — not new
            // usage even though it repeats a last_token_usage.
            token_count_line("2026-07-10T10:00:02Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
        ];
        assert_eq!(tokens_sum(&codex_run(&lines)), 1_100.0);
    }

    fn usage_record_line(
        ts: &str,
        response_id: &str,
        input: f64,
        cached: f64,
        cache_write: f64,
        output: f64,
    ) -> String {
        json!({"timestamp": ts, "type": "token_usage_record",
               "payload": {"response_id": response_id,
                   "usage": {"input_tokens": input, "cached_input_tokens": cached,
                             "cache_write_input_tokens": cache_write, "output_tokens": output,
                             "reasoning_output_tokens": 0,
                             "total_tokens": input + output}}})
        .to_string()
    }

    #[test]
    fn codex_usage_record_wins_over_its_duplicate_token_count() {
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            usage_record_line("2026-07-10T10:00:01Z", "resp-1", 1_000.0, 200.0, 300.0, 100.0),
            // Newer Codex emits the same usage again as a cumulative
            // token_count; it must not count twice.
            token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
        ];
        let data = codex_run(&lines);
        assert_eq!(tokens_sum(&data), 1_100.0);
        assert!(cost_sum(&data) > 0.0);
        assert!(data.unpriced.is_empty());
    }

    #[test]
    fn codex_usage_record_dedupes_by_response_id() {
        let record = usage_record_line("2026-07-10T10:00:01Z", "resp-1", 1_000.0, 0.0, 0.0, 100.0);
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            record.clone(),
            record,
        ];
        assert_eq!(tokens_sum(&codex_run(&lines)), 1_100.0);
    }

    #[test]
    fn codex_compaction_does_not_double_count() {
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            usage_record_line("2026-07-10T10:00:01Z", "resp-1", 1_000.0, 0.0, 0.0, 100.0),
            json!({"timestamp": "2026-07-10T10:00:02Z", "type": "compacted",
                   "payload": {"message": "", "replacement_history": []}})
            .to_string(),
            usage_record_line("2026-07-10T10:00:03Z", "resp-2", 2_000.0, 0.0, 0.0, 200.0),
            token_count_line("2026-07-10T10:00:03Z", Some((2_000.0, 200.0)), (2_000.0, 200.0)),
        ];
        // 1100 + 2200; the post-compaction token_count duplicate is ignored.
        assert_eq!(tokens_sum(&codex_run(&lines)), 3_300.0);
    }

    #[test]
    fn codex_zstd_rollout_is_scanned() {
        let root = temp_root("codex-zst");
        let dir = root.join("sessions").join("2026").join("07").join("10");
        fs::create_dir_all(&dir).unwrap();
        let lines = [
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
        ]
        .join("\n")
            + "\n";
        let compressed = zstd::stream::encode_all(lines.as_bytes(), 3).unwrap();
        fs::write(dir.join("rollout-test.jsonl.zst"), compressed).unwrap();
        assert_eq!(tokens_sum(&codex_scan(&root)), 1_100.0);
        let _ = fs::remove_dir_all(&root);
    }

    /// One stray non-UTF-8 byte used to void an entire compressed log, so a
    /// provider silently fell to zero for that file's whole contribution. The
    /// plain-text path skips bad lines; the compressed path must match it.
    #[test]
    fn corrupt_byte_in_zstd_log_keeps_the_good_lines() {
        let root = temp_root("codex-zst-corrupt");
        let dir = root.join("sessions").join("2026").join("07").join("10");
        fs::create_dir_all(&dir).unwrap();
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string()
            .as_bytes(),
        );
        bytes.push(b'\n');
        bytes.extend_from_slice(b"\xff\xfe not json and not utf-8\n");
        bytes.extend_from_slice(
            token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0))
                .as_bytes(),
        );
        bytes.push(b'\n');
        let compressed = zstd::stream::encode_all(&bytes[..], 3).unwrap();
        fs::write(dir.join("rollout-test.jsonl.zst"), compressed).unwrap();
        assert_eq!(tokens_sum(&codex_scan(&root)), 1_100.0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_totals_delta_when_last_usage_absent() {
        let lines = vec![
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-terra"}})
            .to_string(),
            token_count_line("2026-07-10T10:00:01Z", None, (1_000.0, 100.0)),
            token_count_line("2026-07-10T10:00:02Z", None, (3_000.0, 300.0)),
        ];
        // 1100 from the first cumulative snapshot, 2200 recovered as a delta.
        assert_eq!(tokens_sum(&codex_run(&lines)), 3_300.0);
    }

    #[test]
    fn codex_fast_tier_applies_provider_multiplier() {
        let turn = json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                          "payload": {"model": "gpt-5.6-terra"}})
        .to_string();
        let usage = token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0));
        let standard = codex_run(&[turn.clone(), usage.clone()]);
        let fast = codex_run(&[
            turn,
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "event_msg",
                   "payload": {"type": "thread_settings_applied",
                               "thread_settings": {"service_tier": "fast"}}})
            .to_string(),
            usage,
        ]);
        // gpt-5.6-terra's Codex priority multiplier is exactly 2x, whatever
        // catalog resolved the base rates.
        assert!(cost_sum(&standard) > 0.0);
        assert!((cost_sum(&fast) / cost_sum(&standard) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn codex_fast_tier_does_not_double_kimi_oauth() {
        let turn = json!({"timestamp": "2026-07-10T10:00:00Z", "type": "turn_context",
                          "payload": {"model": "kimi-oauth/k3"}})
        .to_string();
        let usage = token_count_line("2026-07-10T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0));
        let standard = codex_run(&[turn.clone(), usage.clone()]);
        let fast = codex_run(&[
            turn,
            json!({"timestamp": "2026-07-10T10:00:00Z", "type": "event_msg",
                   "payload": {"type": "thread_settings_applied",
                               "thread_settings": {"service_tier": "fast"}}})
            .to_string(),
            usage,
        ]);
        assert!(cost_sum(&standard) > 0.0);
        assert!((cost_sum(&fast) - cost_sum(&standard)).abs() < 1e-9);
    }

    #[test]
    fn codex_dated_base_strips_snapshot_stamps() {
        assert_eq!(codex_dated_base("gpt-5.6-sol-2026-06-01"), "gpt-5.6-sol");
        assert_eq!(codex_dated_base("gpt-5.6-sol-20260601"), "gpt-5.6-sol");
        assert_eq!(codex_dated_base("gpt-5.6-sol"), "gpt-5.6-sol");
        assert_eq!(codex_dated_base("gpt-4-0125-preview"), "gpt-4-0125-preview");
    }

    #[test]
    fn codex_six_series_carries_official_long_context_tiers() {
        // developers.openai.com/api/docs/pricing, verified 2026-10-07: the
        // whole request bills at 2× input/cache, 1.5× output above 272K.
        // Without these rows the supplement's flat card wins and long
        // sessions under-report (single-direction low bias).
        assert_eq!(codex_long_context("gpt-6.1-sol"), Some((4.0, 15.0, 0.2)));
        assert_eq!(codex_long_context("gpt-6-sol"), Some((4.0, 15.0, 0.4)));
        assert_eq!(codex_long_context("gpt-6-luna"), Some((0.2, 0.75, 0.02)));
        assert_eq!(codex_long_context("gpt-6-astra"), Some((20.0, 75.0, 2.0)));
        // Dated snapshot spellings land on the same rows…
        assert_eq!(
            codex_long_context(&codex_dated_base("gpt-6.1-sol-2026-09-29")),
            Some((4.0, 15.0, 0.2))
        );
        // …and the 5.6 rows the 6-series joined are untouched.
        assert_eq!(codex_long_context("gpt-5.6-sol"), Some((10.0, 45.0, 1.0)));
        assert_eq!(codex_long_context("gpt-5.4"), Some((5.0, 22.5, 0.5)));
    }

    #[test]
    fn codex_static_backstop_prices_the_six_series() {
        // Reached only when supplement + catalogs + probe cache all miss.
        assert_eq!(codex_price("gpt-6.1-sol"), (2.0, 10.0, 0.1));
        assert_eq!(codex_price("gpt-6-sol"), (2.0, 10.0, 0.2));
        assert_eq!(codex_price("gpt-6-luna"), (0.10, 0.5, 0.01));
        assert_eq!(codex_price("gpt-6-astra"), (10.0, 50.0, 1.0));
        // "gpt-5.6-sol" must not leak into the 6-sol arm (still the old
        // gpt-5 default on this static path; the supplement carries the
        // real promo card).
        assert_eq!(codex_price("gpt-5.6-sol"), (1.25, 10.0, 0.125));
    }

    // ---- Claude: advisor iterations, sidechain dedup, synthetic ----------

    fn claude_run(lines: &[String]) -> FileData {
        let mut st = ClaudeFileState::default();
        let mut data = FileData::default();
        for line in lines {
            claude_line(&mut st, line, &mut data);
        }
        data
    }

    #[test]
    fn claude_advisor_iterations_expand_once() {
        // Two ordinary message iterations (already inside the parent totals)
        // and one advisor_message that must become its own entry.
        let line = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:00Z",
            "requestId": "req_1",
            "message": {"id": "msg_1", "model": "claude-fable-5-20260115",
                "usage": {"input_tokens": 2.0, "output_tokens": 491.0,
                    "cache_read_input_tokens": 1000.0,
                    "iterations": [
                        {"type": "message", "input_tokens": 1.0, "output_tokens": 200.0},
                        {"type": "advisor_message", "model": "claude-haiku-4-5",
                         "input_tokens": 10.0, "output_tokens": 2.0,
                         "cache_read_input_tokens": 4.0},
                        {"type": "message", "input_tokens": 1.0, "output_tokens": 291.0}
                    ]}}})
        .to_string();
        let once = claude_run(&[line.clone()]);
        let models: HashSet<&str> = once.days.keys().map(|(_, m)| m.as_str()).collect();
        assert!(models.iter().any(|m| m.contains("fable")));
        assert!(models.iter().any(|m| m.contains("haiku")));
        // Parent 1493 + advisor 16; the plain message iterations add nothing.
        assert_eq!(tokens_sum(&once), 1_509.0);
        // A replayed copy of the same line (same message + request id) is
        // dropped, advisors included.
        let twice = claude_run(&[line.clone(), line]);
        assert_eq!(tokens_sum(&twice), 1_509.0);
    }

    #[test]
    fn claude_sidechain_replay_is_deduped() {
        let parent = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:00Z",
            "requestId": "req_1",
            "message": {"id": "msg_1", "model": "claude-haiku-4-5",
                        "usage": {"input_tokens": 100.0, "output_tokens": 10.0}}})
        .to_string();
        // Sidechain log replays the same message under a fresh request id.
        let replay = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:01Z",
            "requestId": "req_2", "isSidechain": true,
            "message": {"id": "msg_1", "model": "claude-haiku-4-5",
                        "usage": {"input_tokens": 100.0, "output_tokens": 10.0}}})
        .to_string();
        assert_eq!(tokens_sum(&claude_run(&[parent.clone(), replay.clone()])), 110.0);
        // Reverse arrival order still counts the message exactly once.
        assert_eq!(tokens_sum(&claude_run(&[replay, parent.clone()])), 110.0);
        // A genuine retry (no sidechain involved) keeps both.
        let retry = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:02Z",
            "requestId": "req_3",
            "message": {"id": "msg_1", "model": "claude-haiku-4-5",
                        "usage": {"input_tokens": 100.0, "output_tokens": 10.0}}})
        .to_string();
        assert_eq!(tokens_sum(&claude_run(&[parent, retry])), 220.0);
    }

    #[test]
    fn claude_synthetic_model_never_priced() {
        let bare = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:00Z",
            "requestId": "req_1",
            "message": {"id": "msg_1", "model": "<synthetic>",
                        "usage": {"input_tokens": 5.0, "output_tokens": 5.0}}})
        .to_string();
        let data = claude_run(&[bare]);
        assert!(data.days.is_empty());
        assert!(data.unpriced.is_empty()); // a placeholder, not an unknown model

        let carried = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:00Z",
            "requestId": "req_2", "costUSD": 0.5,
            "message": {"id": "msg_2", "model": "<synthetic>",
                        "usage": {"input_tokens": 5.0, "output_tokens": 5.0}}})
        .to_string();
        let data = claude_run(&[carried]);
        assert_eq!(cost_sum(&data), 0.5);
        assert!(data.days.keys().all(|(_, m)| m == "unattributed"));
    }

    #[test]
    fn claude_dedups_repeated_message_id_without_request_id() {
        let line = json!({"type": "assistant", "timestamp": "2026-12-25T02:30:00Z",
            "message": {"id": "msg_magpie_1", "model": "group/deepseek-1214",
                        "usage": {"input_tokens": 100.0, "output_tokens": 50.0,
                                  "cache_read_input_tokens": 1000.0,
                                  "cache_creation_input_tokens": 0.0}}})
        .to_string();
        let data = claude_run(&[line.clone(), line]);
        assert_eq!(tokens_sum(&data), 1_150.0);
        assert_eq!(data.unpriced.get("group/deepseek-1214").copied(), Some(1));
    }

    #[test]
    fn devin_model_normalizes_fable_and_modes() {
        assert_eq!(devin_model("claude-5-fable-medium"), "claude-fable-5");
        assert_eq!(devin_model("claude-5-fable-max"), "claude-fable-5");
        assert_eq!(devin_model("claude-5-fable-high"), "claude-fable-5");
        assert_eq!(devin_model("gpt-5-6-sol-max"), "gpt-5.6-sol");
        assert_eq!(devin_model("claude-opus-4-8-medium"), "claude-opus-4-8");
        assert_eq!(devin_model("gpt-4-0125-preview"), "gpt-4-0125-preview");
    }

    #[test]
    fn kimi_counts_turn_records_only() {
        let mut data = FileData::default();
        let turn = json!({"type": "usage.record", "model": "moonshot-ai/kimi-test-model",
            "usage": {"inputOther": 400.0, "output": 200.0, "inputCacheRead": 300.0,
                      "inputCacheCreation": 100.0},
            "usageScope": "turn", "time": 1784208630652i64})
        .to_string();
        let session_scope = turn.replace("\"turn\"", "\"session\"");
        kimi_line(&turn, &mut data);
        kimi_line(&session_scope, &mut data);
        // One event; unknown model → tokens counted, dollars honest zero.
        assert_eq!(data.days.values().map(|v| v.1).sum::<f64>(), 1_000.0);
        assert_eq!(data.unpriced.get("kimi-test-model"), Some(&1));
        assert!(data.days.keys().all(|(_, m)| m == "kimi-test-model"));
    }

    #[test]
    fn kimi_plan_k3_slug_uses_published_rates() {
        let mut data = FileData::default();
        let turn = json!({"type": "usage.record", "model": "kimi-code/k3",
            "usage": {"inputOther": 1000.0, "output": 1000.0, "inputCacheRead": 0.0,
                      "inputCacheCreation": 0.0},
            "usageScope": "turn", "time": 1784208630652i64})
        .to_string();
        kimi_line(&turn, &mut data);
        assert!(data.unpriced.is_empty(), "plan k3 should price: {:?}", data.unpriced);
        assert!(data.days.keys().all(|(_, m)| m == "k3"));
        let cost: f64 = data.days.values().map(|v| v.0).sum();
        let expect = (1000.0 * 3.0 + 1000.0 * 15.0) / 1e6;
        assert!((cost - expect).abs() < 1e-9, "cost {cost} != {expect}");
    }

    #[test]
    fn kimi_k25_cache_hits_use_published_rate() {
        let mut data = FileData::default();
        let turn = json!({"type": "usage.record", "model": "moonshot-ai/kimi-k2.5",
            "usage": {"inputOther": 0.0, "output": 0.0, "inputCacheRead": 1_000_000.0,
                      "inputCacheCreation": 0.0},
            "usageScope": "turn", "time": 1784208630652i64})
        .to_string();
        kimi_line(&turn, &mut data);
        assert!(data.unpriced.is_empty(), "k2.5 should price: {:?}", data.unpriced);
        let cost: f64 = data.days.values().map(|v| v.0).sum();
        assert!((cost - 0.10).abs() < 1e-9, "cost {cost} != 0.10");
    }

    /// Codex sessions driven through a router against the Kimi plan log
    /// "kimi-oauth/k3" turns — those bill Moonshot, not the ChatGPT sub,
    /// so they move off the Codex card with the vendor prefix peeled.
    #[test]
    fn codex_kimi_oauth_rows_move_to_the_kimi_card() {
        let lines = vec![
            json!({"timestamp": "2026-08-18T10:00:00Z", "type": "turn_context",
                   "payload": {"model": "gpt-5.6-sol"}})
            .to_string(),
            token_count_line("2026-08-18T10:00:01Z", Some((1_000.0, 100.0)), (1_000.0, 100.0)),
            json!({"timestamp": "2026-08-18T10:01:00Z", "type": "turn_context",
                   "payload": {"model": "kimi-oauth/k3"}})
            .to_string(),
            token_count_line("2026-08-18T10:01:01Z", Some((2_000.0, 200.0)), (3_000.0, 300.0)),
        ];
        let mut all = codex_run(&lines);
        let moved = split_kimi_routed(&mut all);
        // The GPT turn stays on Codex; the Kimi turn moves, prefix peeled.
        assert!(all.days.keys().all(|(_, m)| m == "gpt-5.6-sol"));
        assert_eq!(tokens_sum(&all), 1_100.0);
        assert!(moved.days.keys().all(|(_, m)| m == "k3"), "{:?}", moved.days.keys());
        assert_eq!(tokens_sum(&moved), 2_200.0);
    }

    #[test]
    fn strip_kimi_prefix_covers_every_spelling() {
        assert_eq!(strip_kimi_prefix("kimi-oauth/k3"), "k3");
        assert_eq!(strip_kimi_prefix("kimi-code/k3"), "k3");
        assert_eq!(strip_kimi_prefix("moonshot-ai/kimi-k3"), "kimi-k3");
        assert_eq!(strip_kimi_prefix("moonshot/kimi-k2.5"), "kimi-k2.5");
        assert_eq!(strip_kimi_prefix("kimi-k3"), "kimi-k3");
        assert_eq!(strip_kimi_prefix("Kimi-OAuth/K3"), "K3");
        assert_eq!(strip_kimi_prefix("moonshotai/kimi-k2"), "kimi-k2");
    }

    #[test]
    fn kimi_spend_stays_on_moonshot_without_login() {
        assert_eq!(kimi_spend_target(true, false), ("kimi", "Kimi Code"));
        assert_eq!(kimi_spend_target(false, false), ("moonshot", "Kimi API"));
        assert_eq!(kimi_spend_target(true, true), ("moonshot", "Kimi API"));
        assert_eq!(kimi_spend_target(false, true), ("moonshot", "Kimi API"));
    }

    #[test]
    fn workbuddy_usage_reads_all_three_locations() {
        let camel = json!({ "message": { "usage": { "inputTokens": 10, "outputTokens": 2 } } });
        assert!(workbuddy_usage(&camel).is_some());
        let snake = json!({ "providerData": { "usage": { "input_tokens": 10, "output_tokens": 2 } } });
        assert!(workbuddy_usage(&snake).is_some());
        let top = json!({ "usage": { "prompt_tokens": 10 } });
        assert!(workbuddy_usage(&top).is_some());
        // Without an input anchor the object is not usage.
        assert!(workbuddy_usage(&json!({ "message": { "usage": { "outputTokens": 2 } } })).is_none());
        assert!(workbuddy_usage(&json!({})).is_none());
    }

    #[test]
    fn workbuddy_lines_split_cache_and_dedupe_one_turn() {
        let mut data = FileData::default();
        let mut seen = HashSet::new();
        // message.usage: cache read hides in the details array; reasoning
        // is already inside outputTokens and must not be added again.
        workbuddy_line(
            r#"{"timestamp":1760000000000,"message":{"usage":{"inputTokens":1000,"outputTokens":100,"inputTokensDetails":[{"cached_tokens":400}],"completion_tokens_details":{"reasoning_tokens":60}}},"providerData":{"model":"glm-5.2"}}"#,
            &mut data,
            &mut seen,
        );
        // providerData.usage: the SAME turn in the snake_case mirror.
        workbuddy_line(
            r#"{"timestamp":1760000000000,"providerData":{"model":"glm-5.2","usage":{"input_tokens":1000,"output_tokens":100,"cache_read_input_tokens":400}}}"#,
            &mut data,
            &mut seen,
        );
        let total: f64 = data.days.values().map(|(_, tokens)| tokens).sum();
        assert_eq!(total, 1100.0, "input + output once; cache read is inside input; reasoning not re-added");
        assert_eq!(seen.len(), 1);
    }

    #[test]
    fn workbuddy_lines_keep_unpriced_tokens_as_facts() {
        let mut data = FileData::default();
        let mut seen = HashSet::new();
        workbuddy_line(
            r#"{"ts":1760000000000,"model":"a-model-no-catalog-knows","usage":{"input_tokens":100,"output_tokens":20,"cache_write_input_tokens":5}}"#,
            &mut data,
            &mut seen,
        );
        let total: f64 = data.days.values().map(|(_, tokens)| tokens).sum();
        assert_eq!(total, 125.0);
        assert_eq!(data.unpriced.get("a-model-no-catalog-knows"), Some(&1));
        // A line with no usage is ignored entirely.
        workbuddy_line(r#"{"type":"message","content":"hi"}"#, &mut data, &mut seen);
        let total: f64 = data.days.values().map(|(_, tokens)| tokens).sum();
        assert_eq!(total, 125.0);
    }

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pane-spend-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("temp root");
        root
    }

    #[derive(Default, Serialize, Deserialize)]
    struct IncrementalState {
        seen: u64,
    }

    fn incremental_parse(state: &mut IncrementalState, line: &str, data: &mut FileData) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let n = v.get("n").and_then(Value::as_u64).unwrap_or(0);
        state.seen += 1;
        let ts = DateTime::parse_from_rfc3339("2026-10-20T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        add_event(data, ts, "incremental-test", 0.0, n as f64);
    }

    /// A file that shrank under an existing checkpoint is re-read in full —
    /// safe, but it must be recorded, because that is a multi-hundred-MB
    /// surprise nobody would otherwise see.
    #[test]
    fn truncated_file_records_a_pin() {
        let dir = std::env::temp_dir().join(format!("pane-pin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("log.jsonl");
        let line = "{\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}
";
        fs::write(&file, format!("{line}{line}{line}")).unwrap();
        let mut parse = |_state: &mut IncrementalState, _line: &str, data: &mut FileData| {
            data.days.insert((100, "m".into()), (1.0, 15.0));
        };
        let _ = file_days_with_state::<IncrementalState>(&file, "pintest", &mut parse);
        // Shrink the file; the next pass cannot resume from the old offset.
        fs::write(&file, line).unwrap();
        let _ = file_days_with_state::<IncrementalState>(&file, "pintest", &mut parse);
        publish_diagnostics();
        let (pins, _) = scan_diagnostics("pintest");
        assert!(!pins.is_empty(), "a full re-read must be reported");
        assert!(
            pins.iter().any(|p| p.reason == "truncated" || p.reason == "rewritten"),
            "reason must name the cause, got {:?}",
            pins.iter().map(|p| &p.reason).collect::<Vec<_>>()
        );
        let _ = fs::remove_dir_all(&dir);
    }


    #[test]
    fn stateful_scanner_resumes_at_the_saved_offset() {
        let root = temp_root("incremental");
        let file = root.join("log.jsonl");
        fs::write(&file, "{\"n\":1}\n").unwrap();
        let parsed = std::cell::Cell::new(0usize);
        let mut parse = |state: &mut IncrementalState, line: &str, data: &mut FileData| {
            parsed.set(parsed.get() + 1);
            incremental_parse(state, line, data);
        };

        let first = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 1);
        assert_eq!(tokens_sum(&first), 1.0);

        // Unchanged file: served from cache, no parser call.
        let cached = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 1);
        assert_eq!(tokens_sum(&cached), 1.0);

        // Append: only the new line is parsed and merged into the summary.
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(b"{\"n\":2}\n").unwrap();
        drop(f);
        let appended = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 2, "the already-seen line must not be re-parsed");
        assert_eq!(tokens_sum(&appended), 3.0);

        // A half-written trailing line waits for its newline.
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(b"{\"n\":4").unwrap();
        drop(f);
        let partial = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 2);
        assert_eq!(tokens_sum(&partial), 3.0);
        let mut f = fs::OpenOptions::new().append(true).open(&file).unwrap();
        f.write_all(b"}\n").unwrap();
        drop(f);
        let completed = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 3);
        assert_eq!(tokens_sum(&completed), 7.0);

        // A rewrite that shrinks the file falls back to a full parse.
        fs::write(&file, "{\"n\":9}\n").unwrap();
        let rewritten = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 4);
        assert_eq!(tokens_sum(&rewritten), 9.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn env_path_trims_whitespace_and_matching_quotes() {
        std::env::set_var("PANE_TEST_ENV_PATH", r#"  "C:\logs dir\x"  "#);
        assert_eq!(env_path("PANE_TEST_ENV_PATH"), Some(PathBuf::from(r"C:\logs dir\x")));
        std::env::set_var("PANE_TEST_ENV_PATH", " 'unix path' ");
        assert_eq!(env_path("PANE_TEST_ENV_PATH"), Some(PathBuf::from("unix path")));
        std::env::set_var("PANE_TEST_ENV_PATH", "   ");
        assert_eq!(env_path("PANE_TEST_ENV_PATH"), None);
        std::env::remove_var("PANE_TEST_ENV_PATH");
    }

    #[test]
    fn fingerprint_catches_same_size_mtime_rewrite() {
        let root = temp_root("fingerprint-mid");
        let file = root.join("log.jsonl");
        fs::write(&file, "{\"n\":1}\n".repeat(4000)).unwrap();
        let parsed = std::cell::Cell::new(0usize);
        let mut parse = |state: &mut IncrementalState, line: &str, data: &mut FileData| {
            parsed.set(parsed.get() + 1);
            incremental_parse(state, line, data);
        };

        let first = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 4000);
        assert_eq!(tokens_sum(&first), 4000.0);
        let before = fs::metadata(&file).unwrap();
        let mtime = before.modified().unwrap();
        let size = before.len();

        // Change one line inside the 50% sample, keep the byte length, and
        // restore mtime — the old mtime+size fast path saw no change.
        let mut bytes = fs::read(&file).unwrap();
        let mid = bytes.len() / 2;
        let start = bytes[..mid].iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
        let end = bytes[start..].iter().position(|b| *b == b'\n').map(|i| start + i + 1).unwrap();
        bytes[start..end].copy_from_slice(b"{\"n\":2}\n");
        fs::write(&file, &bytes).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().len(), size);
        let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
        handle.set_times(fs::FileTimes::new().set_modified(mtime)).unwrap();
        drop(handle);

        let reparsed = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 8000, "a same-size, same-mtime middle rewrite must re-parse");
        assert_eq!(tokens_sum(&reparsed), 4001.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fingerprint_catches_prefix_rewrite_that_preserves_tail() {
        let root = temp_root("fingerprint-prefix");
        let file = root.join("log.jsonl");
        fs::write(&file, "{\"n\":1}\n".repeat(4000)).unwrap();
        let parsed = std::cell::Cell::new(0usize);
        let mut parse = |state: &mut IncrementalState, line: &str, data: &mut FileData| {
            parsed.set(parsed.get() + 1);
            incremental_parse(state, line, data);
        };

        let _ = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 4000);

        // Rewrite the first line and append one: the old boundary hash (the
        // last 4 KiB before the old EOF) still matches, so the pre-#102
        // resume path would count 4003 and miss the rewritten prefix.
        let mut bytes = fs::read(&file).unwrap();
        bytes[0..8].copy_from_slice(b"{\"n\":5}\n");
        bytes.extend_from_slice(b"{\"n\":3}\n");
        fs::write(&file, &bytes).unwrap();

        let reparsed = file_days_with_state::<IncrementalState>(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 8001, "a prefix rewrite must re-parse the whole file");
        assert_eq!(tokens_sum(&reparsed), 4007.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn fingerprint_catches_same_size_rewrite_for_whole_file_scanners() {
        let root = temp_root("fingerprint-whole");
        let file = root.join("log.jsonl");
        fs::write(&file, "{\"n\":1}\n".repeat(4000)).unwrap();
        let parsed = std::cell::Cell::new(0usize);
        let mut parse = |line: &str, data: &mut FileData| {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return };
            let ts = DateTime::parse_from_rfc3339("2026-10-20T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc);
            parsed.set(parsed.get() + 1);
            add_event(data, ts, "fingerprint-whole", 0.0, v.get("n").and_then(Value::as_u64).unwrap_or(0) as f64);
        };

        let first = file_days(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 4000);
        assert_eq!(tokens_sum(&first), 4000.0);
        let before = fs::metadata(&file).unwrap();
        let mtime = before.modified().unwrap();

        let mut bytes = fs::read(&file).unwrap();
        let mid = bytes.len() / 2;
        let start = bytes[..mid].iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
        let end = bytes[start..].iter().position(|b| *b == b'\n').map(|i| start + i + 1).unwrap();
        bytes[start..end].copy_from_slice(b"{\"n\":2}\n");
        fs::write(&file, &bytes).unwrap();
        let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
        handle.set_times(fs::FileTimes::new().set_modified(mtime)).unwrap();
        drop(handle);

        let reparsed = file_days(&file, "test", &mut parse);
        assert_eq!(parsed.get(), 8000, "whole-file scanners must also see the rewrite");
        assert_eq!(tokens_sum(&reparsed), 4001.0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn local_token_logs_dedupe_copied_files_across_files() {
        let root = temp_root("wb-cross-file");
        let line = r#"{"timestamp":1760000000000,"providerData":{"model":"pane-dedupe-unpriced","usage":{"input_tokens":100,"output_tokens":20}}}"#;
        fs::write(root.join("session-a.jsonl"), format!("{line}\n")).unwrap();
        fs::write(root.join("session-b.jsonl"), format!("{line}\n")).unwrap();
        let data = local_token_logs_data(&[root.clone()]);
        assert_eq!(tokens_sum(&data), 120.0, "the copied turn counts once");
        assert_eq!(data.unpriced.get("pane-dedupe-unpriced"), Some(&1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn codebuddy_ide_reads_requests_and_dedupes_copies() {
        let root = temp_root("cb-ide");
        let history = root.join("history");
        fs::create_dir_all(history.join("conv-a")).unwrap();
        fs::create_dir_all(history.join("conv-b")).unwrap();
        let request = r#"{"timestamp":1760000000000,"id":"req-1","usage":{"inputTokens":1000,"outputTokens":100,"cacheTokens":400,"cachedWriteTokens":10}}"#;
        let string_started = r#"{"startedAt":"1760000001000","id":"req-2","usage":{"inputTokens":100,"outputTokens":0}}"#;
        let no_usage = r#"{"timestamp":1760000002000,"id":"req-no-usage"}"#;
        let body = format!(r#"{{"requests":[{request},{string_started},{no_usage}]}}"#);
        fs::write(history.join("conv-a").join("index.json"), &body).unwrap();
        fs::write(history.join("conv-b").join("index.json"), &body).unwrap();
        // A conversation with no workspace metadata still counts, as unknown.
        fs::create_dir_all(history.join("orphan")).unwrap();
        fs::write(
            history.join("orphan").join("index.json"),
            r#"{"requests":[{"timestamp":1760000003000,"id":"req-4","usage":{"inputTokens":50}}]}"#,
        )
        .unwrap();
        fs::write(
            history.join("index.json"),
            r#"{"conversations":[{"id":"conv-a","selectedModelId":"pane-ide-unpriced"},{"id":"conv-b","selectedModelId":"pane-ide-unpriced"}]}"#,
        )
        .unwrap();
        // A malformed conversation index must not abort the scan.
        fs::create_dir_all(history.join("bad")).unwrap();
        fs::write(history.join("bad").join("index.json"), "{not json").unwrap();
        let data = codebuddy_ide_data(&root);
        assert_eq!(
            tokens_sum(&data),
            1260.0,
            "copied requests count once; the orphan's 50 tokens still count"
        );
        assert_eq!(data.unpriced.get("pane-ide-unpriced"), Some(&2));
        assert_eq!(data.unpriced.get("unknown"), Some(&1));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn source_inventory_includes_codebuddy_ide() {
        let sources = source_statuses();
        let ide = sources
            .iter()
            .find(|s| s.id == "codebuddy-ide-index")
            .expect("IDE source registered");
        assert!(ide.feeds.iter().any(|f| f == "codebuddy"));
    }

    /// Live diagnostic (ignored): what each spend source produced from
    /// this machine's real logs. Run:
    ///   cargo test spend_live_dump -- --ignored --nocapture
    #[test]
    #[ignore]
    fn spend_live_dump() {
        for sp in collect(None) {
            println!(
                "{}: today ${:.2}/{:.1}M | yesterday ${:.2} | 30d ${:.2} | unpriced {} {:?}",
                sp.id,
                sp.today.cost,
                sp.today.tokens / 1e6,
                sp.yesterday.cost,
                sp.last30.cost,
                sp.unpriced,
                sp.unpriced_models,
            );
        }
    }

    #[test]
    fn pi_lines_fold_into_the_underlying_card() {
        let mut seen = HashSet::new();
        let mut data = FileData::default();
        let carried = json!({"type": "message", "id": "m1", "timestamp": "2026-08-03T10:00:00Z",
            "message": {"role": "assistant", "provider": "anthropic", "model": "pi-test-model",
                        "usage": {"input": 400.0, "output": 100.0, "cacheRead": 0.0,
                                  "cacheWrite": 0.0, "totalTokens": 500.0,
                                  "cost": {"total": 1.25}}}})
        .to_string();
        let zero_cost = json!({"type": "message", "id": "m2", "timestamp": "2026-08-03T10:01:00Z",
            "message": {"role": "assistant", "provider": "openai-codex", "model": "pi-test-model",
                        "usage": {"input": 300.0, "output": 200.0, "cacheRead": 0.0,
                                  "cacheWrite": 0.0, "totalTokens": 500.0,
                                  "cost": {"total": 0.0}}}})
        .to_string();
        let unmapped = carried.replace("\"anthropic\"", "\"nvidia-nim\"");
        // Cost recorded but no token counters: the dollars still count.
        let cost_only = json!({"type": "message", "id": "m3", "timestamp": "2026-08-03T10:02:00Z",
            "message": {"role": "assistant", "provider": "anthropic", "model": "pi-test-model",
                        "usage": {"cost": {"total": 0.75}}}})
        .to_string();
        pi_line(&mut seen, &carried, &mut data);
        pi_line(&mut seen, &carried, &mut data); // duplicate id → dropped
        pi_line(&mut seen, &zero_cost, &mut data);
        pi_line(&mut seen, &unmapped, &mut data); // no card here → dropped
        pi_line(&mut seen, &cost_only, &mut data);

        let claude = take_tagged(&mut data, "claude");
        let codex = take_tagged(&mut data, "codex");
        assert!(data.days.is_empty() && data.unpriced.is_empty());
        // Carried costs used directly, replay dropped: 1.25 + 0.75.
        assert_eq!(claude.days.values().map(|v| (v.0, v.1)).collect::<Vec<_>>(), vec![(2.0, 500.0)]);
        assert!(claude.days.keys().all(|(_, m)| m == "pi-test-model"));
        // $0 carried cost falls through to pricing; unknown model → honest ⚠.
        assert_eq!(codex.days.values().map(|v| v.1).sum::<f64>(), 500.0);
        assert_eq!(codex.unpriced.get("pi-test-model"), Some(&1));
    }

    #[test]
    fn qwen_lines_count_tokens_with_cache_split() {
        let mut data = FileData::default();
        let line = json!({"schemaVersion": 1, "timestamp": "2026-08-03T15:22:19.090Z",
            "model": "qwen-test-model", "inputTokens": 700.0, "outputTokens": 200.0,
            "cachedTokens": 300.0, "thoughtsTokens": 50.0, "totalTokens": 900.0})
        .to_string();
        qwen_line(&line, &mut data);
        qwen_line("not json", &mut data);
        // input(700, of which 300 cached) + output(200); thoughts are a
        // subset of output and must not double-count.
        assert_eq!(data.days.values().map(|v| v.1).sum::<f64>(), 900.0);
        assert_eq!(data.unpriced.get("qwen-test-model"), Some(&1));

        // Gemini-cli ancestry shape: thoughts OUTSIDE output, so
        // total(950) > input(700) + output(200) — thoughts join output.
        let mut gem = FileData::default();
        let line = json!({"schemaVersion": 1, "timestamp": "2026-08-03T15:22:19.090Z",
            "model": "qwen-test-model", "inputTokens": 700.0, "outputTokens": 200.0,
            "cachedTokens": 0.0, "thoughtsTokens": 50.0, "totalTokens": 950.0})
        .to_string();
        qwen_line(&line, &mut gem);
        assert_eq!(gem.days.values().map(|v| v.1).sum::<f64>(), 950.0);
    }

    #[test]
    fn gemini_session_messages_count_cached_and_thoughts_once() {
        let mut data = FileData::default();
        let mut seen = HashSet::new();
        let message = json!({
            "id": "m1",
            "type": "gemini",
            "timestamp": "2026-08-03T15:22:19.090Z",
            "model": "gemini-test-model",
            "tokens": {"input": 700.0, "cached": 300.0, "output": 200.0,
                       "thoughts": 50.0, "total": 950.0}
        });
        gemini_message(&message, None, &mut data, &mut seen);
        // Same id in a later $set checkpoint must not double count.
        gemini_message(&message, None, &mut data, &mut seen);
        // User messages carry no tokens and must be ignored.
        gemini_message(
            &json!({"id": "u1", "type": "user", "timestamp": "2026-08-03T15:20:00Z"}),
            None,
            &mut data,
            &mut seen,
        );
        // fresh input 400 + cached 300 + output 250 (thoughts outside output).
        assert_eq!(data.days.values().map(|v| v.1).sum::<f64>(), 950.0);
        assert_eq!(data.unpriced.get("gemini-test-model"), Some(&1));
    }

    #[test]
    fn gemini_fixture_conversation_parses_once() {
        let text = include_str!("../../parse-tests/fixtures/gemini/session.json");
        let data = gemini_text(text);
        // u1 is ignored; m1 950 + m2 120 tokens, both unpriced in tests.
        assert_eq!(data.days.values().map(|v| v.1).sum::<f64>(), 1070.0);
        assert_eq!(data.unpriced.get("gemini-fixture-model"), Some(&2));
    }

    #[test]
    fn split_models_reroutes_minimax_usage() {        let mut data = FileData::default();
        data.days.insert((1000, "claude-fable-5".into()), (5.0, 100.0));
        data.days.insert((1000, "MiniMax-M3".into()), (0.5, 50.0));
        data.days.insert((1001, "MiniMax-M2.7".into()), (0.2, 20.0));
        data.unpriced.insert("MiniMax-Unknown".into(), 3);
        data.unpriced.insert("mystery-model".into(), 1);

        let mm = split_models(&mut data, "MiniMax");
        assert_eq!(data.days.len(), 1);
        assert_eq!(data.unpriced.len(), 1);
        assert_eq!(mm.days.len(), 2);
        assert_eq!(mm.days[&(1000, "MiniMax-M3".to_string())], (0.5, 50.0));
        assert_eq!(mm.unpriced.get("MiniMax-Unknown"), Some(&3));
    }

    #[test]
    fn claude_unknown_speed_marks_foreign_log_shape() {
        let line = json!({"type": "assistant", "timestamp": "2026-07-10T10:00:00Z",
            "requestId": "req_1",
            "message": {"id": "msg_1", "model": "claude-haiku-4-5",
                        "usage": {"input_tokens": 100.0, "output_tokens": 10.0,
                                  "speed": "turbo"}}})
        .to_string();
        assert!(claude_run(&[line]).days.is_empty());
    }

    /// Live probe over this machine's real logs + Cursor export. Prints
    /// aggregates and the CSV header only. Run via
    /// `cargo test --lib spend -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_probe() {
        let csv = tauri::async_runtime::block_on(crate::providers::cursor::fetch_usage_csv());
        eprintln!("cursor csv: {} bytes", csv.as_deref().map(str::len).unwrap_or(0));
        if let Some(c) = &csv {
            eprintln!("csv header: {}", c.lines().next().unwrap_or(""));
            for row in c.lines().skip(1).take(3) {
                let cells = super::split_csv_row(row);
                eprintln!(
                    "row: date={:?} parsed={} model={:?} in={:?} out={:?} total={:?} cost={:?}",
                    cells.first(),
                    cells.first().map(|d| super::parse_csv_date(d).is_some()).unwrap_or(false),
                    cells.get(4),
                    cells.get(6),
                    cells.get(9),
                    cells.get(10),
                    cells.get(11),
                );
            }
        }
        for sp in super::collect(csv) {
            eprintln!(
                "{}: today=${:.2} 30d=${:.2} tokens30={:.0} unpriced={} {:?}",
                sp.id, sp.today.cost, sp.last30.cost, sp.last30.tokens, sp.unpriced, sp.unpriced_models
            );
        }
    }

    // ---- Antigravity protobuf ---------------------------------------------

    /// Encodes a protobuf message: `fields` are (field#, payload bytes)
    /// rendered as length-delimited entries, like the shapes the decoder
    /// consumes.
    fn pb_msg(fields: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (f, payload) in fields {
            let tag = (f << 3) | 2;
            let mut tag_v = Vec::new();
            let mut t = tag;
            loop {
                let mut b = (t & 0x7f) as u8;
                t >>= 7;
                if t != 0 {
                    b |= 0x80;
                }
                tag_v.push(b);
                if t == 0 {
                    break;
                }
            }
            out.extend_from_slice(&tag_v);
            let mut len_v = Vec::new();
            let mut l = payload.len();
            loop {
                let mut b = (l & 0x7f) as u8;
                l >>= 7;
                if l != 0 {
                    b |= 0x80;
                }
                len_v.push(b);
                if l == 0 {
                    break;
                }
            }
            out.extend_from_slice(&len_v);
            out.extend_from_slice(payload);
        }
        out
    }

    fn pb_varint_field(field: u32, value: u64) -> Vec<u8> {
        let mut out = vec![((field << 3) | 0) as u8];
        let mut v = value;
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
        out
    }

    fn antigravity_blob(system: u64, input: u64, output: u64, cache: u64, model: &str) -> Vec<u8> {
        let usage = [
            pb_varint_field(1, system),
            pb_varint_field(2, input),
            pb_varint_field(3, output),
            pb_varint_field(5, cache),
        ]
        .concat();
        let info = pb_msg(&[(4, usage), (19, model.as_bytes().to_vec())]);
        pb_msg(&[(1, info)])
    }

    /// The same blob with the schema-optional embedded timing
    /// (field 9 → field 4 = Timestamp → field 1 = seconds).
    fn antigravity_blob_with_ts(secs: u64, model: &str) -> Vec<u8> {
        let usage = pb_varint_field(2, 10);
        let timing = pb_msg(&[(4, pb_varint_field(1, secs))]);
        let info = pb_msg(&[(4, usage), (19, model.as_bytes().to_vec()), (9, timing)]);
        pb_msg(&[(1, info)])
    }

    /// The correlated `steps.metadata` shape (field 1 = Timestamp message).
    fn antigravity_step_md(secs: u64) -> Vec<u8> {
        pb_msg(&[(1, pb_varint_field(1, secs))])
    }

    #[test]
    fn antigravity_decodes_four_fields() {
        let blob = antigravity_blob(1318, 5368, 161, 40_782, "gemini-3.8-flash");
        let call = decode_antigravity_call(&blob).expect("call decodes");
        assert_eq!(call.system, 1318);
        assert_eq!(call.input, 5368);
        assert_eq!(call.output, 161);
        assert_eq!(call.cache_read, 40_782);
        assert_eq!(call.model.as_deref(), Some("gemini-3.8-flash"));
        assert_eq!(call.ts, None);
    }

    #[test]
    fn antigravity_timestamps_decode_from_both_paths() {
        // Embedded timing wins when present…
        let blob = antigravity_blob_with_ts(1_791_366_967, "gemini-3.8-flash");
        assert_eq!(
            decode_antigravity_call(&blob).expect("call decodes").ts,
            Some(1_791_366_967)
        );
        // …and the steps.metadata fallback parses the same Timestamp shape.
        assert_eq!(
            antigravity_ts_from_step(&antigravity_step_md(1_791_366_967)),
            Some(1_791_366_967)
        );
        // Unset (zero) and garbage both read as "no time".
        assert_eq!(
            antigravity_ts_from_step(&antigravity_step_md(0)),
            None
        );
        assert_eq!(antigravity_ts_from_step(&[0xff, 0xff]), None);
    }

    #[test]
    fn antigravity_usage_bills_system_and_input_together() {
        let call = AntigravityCall {
            system: 1318,
            input: 5368,
            output: 161,
            cache_read: 40_782,
            model: Some("gemini-3.8-flash".into()),
            ts: None,
        };
        let (u, tokens) = antigravity_usage(&call);
        assert_eq!(u.input, 6686.0);
        assert_eq!(u.output, 161.0);
        assert_eq!(u.cache_read, 40_782.0);
        assert_eq!(tokens, 47_629.0);
    }

    #[test]
    fn antigravity_model_resolution_19_first_21_fallback() {
        let usage = pb_varint_field(2, 10);
        // Both present: field 19 wins.
        let info = pb_msg(&[
            (4, usage.clone()),
            (19, b"gemini-3.8-flash".to_vec()),
            (21, b"field-21-label".to_vec()),
        ]);
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model.as_deref(), Some("gemini-3.8-flash"));
        // Only 21: it carries the model.
        let info = pb_msg(&[(4, usage.clone()), (21, b"gemini-3.7-flash".to_vec())]);
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model.as_deref(), Some("gemini-3.7-flash"));
        // Placeholder spellings of 19 fall through to 21.
        for placeholder in ["unknown", "gemini-3.8-flash-default"] {
            let info = pb_msg(&[
                (4, usage.clone()),
                (19, placeholder.as_bytes().to_vec()),
                (21, b"gemini-3.6-flash".to_vec()),
            ]);
            let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
            assert_eq!(call.model.as_deref(), Some("gemini-3.6-flash"), "{placeholder}");
        }
        // A varint field 21 is a different wire shape: it must not shadow a
        // usable 19, and it does not become a model on its own either.
        let info = pb_msg(&[
            (4, usage.clone()),
            (19, b"gemini-3.8-flash".to_vec()),
            (21, vec![0x08, 0x01]), // inner bytes parse as field-1 varint
        ]);
        // field 21 here is length-delimited but its text is not utf8-meaningful
        // model material — the 19 still wins because it is usable.
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model.as_deref(), Some("gemini-3.8-flash"));
        // Neither field: model None, row survives decode (ledger filter is
        // a separate decision — antigravity_is_ledger_row).
        let info = pb_msg(&[(4, usage)]);
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model, None);
        assert!(!antigravity_is_ledger_row(&call), "has input tokens");
    }

    #[test]
    fn antigravity_ledger_rows_and_unknown_placeholder() {
        // No model + only the system prompt moved: the IDE's ledger row.
        let usage = pb_varint_field(1, 1318);
        let info = pb_msg(&[(4, usage)]);
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model, None);
        assert!(antigravity_is_ledger_row(&call));
        // No model but tokens were generated: kept, priced under "unknown".
        let usage = pb_varint_field(3, 500);
        let info = pb_msg(&[(4, usage)]);
        let call = decode_antigravity_call(&pb_msg(&[(1, info)])).expect("decodes");
        assert_eq!(call.model, None);
        assert!(!antigravity_is_ledger_row(&call));
        assert_eq!(antigravity_model_label(&call), None);
        // -tiered is stripped for pricing; -n stays (distinct sku).
        let call = AntigravityCall {
            system: 0,
            input: 1,
            output: 0,
            cache_read: 0,
            model: Some("gemini-3.8-flash-tiered".into()),
            ts: None,
        };
        assert_eq!(antigravity_model_label(&call).as_deref(), Some("gemini-3.8-flash"));
        let call = AntigravityCall {
            system: 0,
            input: 1,
            output: 0,
            cache_read: 0,
            model: Some("gemini-3.8-flash-n".into()),
            ts: None,
        };
        assert_eq!(antigravity_model_label(&call).as_deref(), Some("gemini-3.8-flash-n"));
    }

    #[test]
    fn antigravity_gen_jump_table_and_neighbor_interpolation() {
        // steps.metadata carrying field 20 -> { 3 = gen idx } beside the
        // field-1 Timestamp.
        let step_md = |secs: u64, gen_idx: u64| {
            let link = pb_varint_field(3, gen_idx);
            let mut md = antigravity_step_md(secs);
            md.extend_from_slice(&pb_msg(&[(20, link)]));
            md
        };
        let md = step_md(1_791_366_967, 7);
        assert_eq!(antigravity_gen_idx_from_step(&md), Some(7));
        assert_eq!(antigravity_ts_from_step(&md), Some(1_791_366_967));
        assert_eq!(antigravity_gen_idx_from_step(&antigravity_step_md(5)), None);

        // Exact hit, backward neighbor, forward neighbor, empty map.
        let mut map = BTreeMap::new();
        map.insert(3, 1_000);
        map.insert(7, 2_000);
        map.insert(11, 3_000);
        assert_eq!(antigravity_gen_ts(&map, 7), Some(2_000));
        assert_eq!(antigravity_gen_ts(&map, 9), Some(2_000), "between -> previous");
        assert_eq!(antigravity_gen_ts(&map, 1), Some(1_000), "before all -> first");
        assert_eq!(antigravity_gen_ts(&map, 99), Some(3_000), "after all -> last");
        assert_eq!(antigravity_gen_ts(&BTreeMap::new(), 5), None);
    }

    #[test]
    fn antigravity_drops_rows_without_usage_block() {
        // No usage block (field 4) — nothing to count.
        let info = pb_msg(&[(19, b"gemini-3.8-flash".to_vec())]);
        assert!(decode_antigravity_call(&pb_msg(&[(1, info)])).is_none());
        // No top-level envelope at all — garbage in, None out.
        assert!(decode_antigravity_call(&[0xff, 0xff, 0xff]).is_none());
    }

    #[test]
    fn antigravity_dotnet_datetimes() {
        let d = parse_dotnet_datetime("2026-10-02 08:45:22.3529055+00:00").expect("real ts");
        assert_eq!(d.to_rfc3339().starts_with("2026-10-02T08:45:22"), true);
        // Non-zero offset converts through to UTC.
        assert!(parse_dotnet_datetime("2026-10-01 23:30:00+08:00").is_some());
        // .NET "never" sentinel and junk map to None.
        assert!(parse_dotnet_datetime("0001-01-01 00:00:00+00:00").is_none());
        assert!(parse_dotnet_datetime("not a date").is_none());
    }

    // ---- cc-switch ledger --------------------------------------------------

    #[test]
    fn source_inventory_includes_ccswitch() {
        let sources = source_statuses();
        let cc = sources
            .iter()
            .find(|s| s.id == "ccswitch-sqlite")
            .expect("ccswitch source registered");
        assert!(cc.form.contains("SQLite"));
        assert!(cc.feeds.iter().any(|f| f == "mcode"));
        assert!(cc.feeds.iter().any(|f| f == "claude"));
    }

    #[test]
    fn ccswitch_fresh_input_semantics() {
        // sem=2 (fresh): input is already cache-free, for every app.
        assert_eq!(ccswitch_fresh_input("codex", 2, 100.0, 60.0, 30.0), 100.0);
        // sem=1 (total) on cache-inclusive apps: strip read + creation.
        assert_eq!(ccswitch_fresh_input("codex", 1, 100.0, 60.0, 30.0), 10.0);
        assert_eq!(ccswitch_fresh_input("gemini", 1, 100.0, 60.0, 30.0), 10.0);
        assert_eq!(ccswitch_fresh_input("grokbuild", 1, 100.0, 60.0, 30.0), 10.0);
        // sem=1 guard fails (cache buckets exceed input): input untouched.
        assert_eq!(ccswitch_fresh_input("codex", 1, 50.0, 60.0, 30.0), 50.0);
        // sem=0 (legacy) on cache-inclusive apps: strip cache read only.
        assert_eq!(ccswitch_fresh_input("codex", 0, 100.0, 60.0, 30.0), 40.0);
        // sem=0 guard fails: input untouched.
        assert_eq!(ccswitch_fresh_input("codex", 0, 50.0, 60.0, 0.0), 50.0);
        // Apps outside the cache-inclusive list never subtract.
        assert_eq!(ccswitch_fresh_input("claude", 1, 100.0, 60.0, 30.0), 100.0);
        assert_eq!(ccswitch_fresh_input("mcode", 0, 100.0, 60.0, 30.0), 100.0);
        // Unknown sem values fall through untouched.
        assert_eq!(ccswitch_fresh_input("codex", 7, 100.0, 60.0, 30.0), 100.0);
    }

    /// A scratch cc-switch.db with the two ledger tables (only the columns
    /// the reader touches).
    fn ccswitch_test_db(tag: &str) -> (rusqlite::Connection, PathBuf) {
        let dir = std::env::temp_dir().join(format!("pane-ccswitch-{tag}-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("cc-switch.db");
        let _ = fs::remove_file(&path);
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE proxy_request_logs (
                request_id TEXT PRIMARY KEY, app_type TEXT NOT NULL, model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL);
             CREATE TABLE usage_daily_rollups (
                date TEXT NOT NULL, app_type TEXT NOT NULL, model TEXT NOT NULL,
                input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0,
                cache_read_tokens INTEGER NOT NULL DEFAULT 0,
                cache_creation_tokens INTEGER NOT NULL DEFAULT 0,
                input_token_semantics INTEGER NOT NULL DEFAULT 0);",
        )
        .unwrap();
        (conn, path)
    }

    #[test]
    fn ccswitch_read_unions_detail_and_rollups() {
        let (conn, path) = ccswitch_test_db("union");
        // created_at is SECONDS — local noon today.
        let noon = Local::now()
            .date_naive()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .timestamp();
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, model,
                input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, input_token_semantics, created_at)
             VALUES ('r1', 'codex', 'k3', 1000, 500, 600, 200, 1, ?)",
            [noon],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO usage_daily_rollups (date, app_type, model,
                input_tokens, output_tokens, cache_read_tokens,
                cache_creation_tokens, input_token_semantics)
             VALUES ('2026-03-10', 'claude', 'k3', 100, 50, 0, 0, 2)",
            [],
        )
        .unwrap();
        drop(conn);
        let data = ccswitch_db_read(&path).expect("db reads");
        let _ = fs::remove_dir_all(path.parent().unwrap());

        // codex sem=1 detail row: fresh = 1000-600-200 = 200,
        // tokens = 200 + 600 + 200 + 500 = 1500.
        let day = day_of_utc(DateTime::from_timestamp(noon, 0).unwrap());
        assert_eq!(data.codex.days[&(day, "k3".to_string())].1, 1500.0);
        // The rollup row lands on its declared local day verbatim.
        let rollup_day = chrono::NaiveDate::parse_from_str("2026-03-10", "%Y-%m-%d")
            .unwrap()
            .num_days_from_ce();
        assert_eq!(data.claude.days[&(rollup_day, "k3".to_string())].1, 150.0);
        // k3 is catalog-priced, so no unpriced tally on either bucket.
        assert!(data.codex.unpriced.is_empty());
        assert!(data.claude.unpriced.is_empty());
    }

    #[test]
    fn ccswitch_detail_rows_straddle_local_midnight() {
        let (conn, path) = ccswitch_test_db("midnight");
        let today = Local::now().date_naive();
        let midnight = today
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .timestamp();
        for (id, ts) in [("before", midnight - 1), ("at", midnight)] {
            conn.execute(
                "INSERT INTO proxy_request_logs (request_id, app_type, model, output_tokens, created_at)
                 VALUES (?, 'pi', 'k3', 10, ?)",
                rusqlite::params![id, ts],
            )
            .unwrap();
        }
        drop(conn);
        let data = ccswitch_db_read(&path).expect("db reads");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let today_ce = today.num_days_from_ce();
        assert_eq!(data.pi.days[&(today_ce - 1, "k3".to_string())].1, 10.0);
        assert_eq!(data.pi.days[&(today_ce, "k3".to_string())].1, 10.0);
    }

    #[test]
    fn ccswitch_unknown_model_counts_tokens_without_dollars() {
        let (conn, path) = ccswitch_test_db("unpriced");
        let noon = Local::now()
            .date_naive()
            .and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .unwrap()
            .timestamp();
        conn.execute(
            "INSERT INTO proxy_request_logs (request_id, app_type, model, output_tokens, created_at)
             VALUES ('r1', 'mcode', 'unknown', 100, ?)",
            [noon],
        )
        .unwrap();
        drop(conn);
        let data = ccswitch_db_read(&path).expect("db reads");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        assert_eq!(data.mcode.unpriced.get("unknown"), Some(&1));
        let tokens: f64 = data.mcode.days.values().map(|v| v.1).sum();
        let cost: f64 = data.mcode.days.values().map(|v| v.0).sum();
        assert_eq!(tokens, 100.0);
        assert_eq!(cost, 0.0);
    }

    /// Real-machine anchor: the local ledger's session imports must land in
    /// the Kimi/DSH/WorkBuddy/Antigravity buckets, not on the floor.
    #[test]
    #[ignore = "real-machine anchor: reads ~/.cc-switch/cc-switch.db"]
    fn real_machine_ccswitch_harness_buckets() {
        let Some(path) = dirs::home_dir().map(|h| h.join(".cc-switch").join("cc-switch.db")) else {
            return;
        };
        let Some(data) = ccswitch_db_read(&path) else { return };
        let rows = [
            ("kimi", &data.kimi), ("dsh", &data.dsh),
            ("workbuddy", &data.workbuddy), ("agy", &data.agy),
        ];
        for (name, bucket) in rows {
            let tokens: f64 = bucket.days.values().map(|v| v.1).sum();
            let days = bucket.days.iter().map(|((d, _), _)| *d).collect::<HashSet<_>>().len();
            eprintln!("{name}: {days} days, {tokens:.0} tokens");
        }
        let total: f64 = rows.iter().flat_map(|(_, b)| b.days.values()).map(|v| v.1).sum();
        eprintln!("harness rows total: {total:.0} tokens");
    }

    #[test]
    fn ccswitch_unknown_app_type_is_dropped() {
        let (conn, path) = ccswitch_test_db("unknown-app");
        conn.execute(
            "INSERT INTO usage_daily_rollups (date, app_type, model, output_tokens)
             VALUES ('2026-03-10', 'futuretool', 'k3', 10)",
            [],
        )
        .unwrap();
        drop(conn);
        let data = ccswitch_db_read(&path).expect("db reads");
        let _ = fs::remove_dir_all(path.parent().unwrap());
        let total: f64 = [
            &data.claude, &data.codex, &data.opencode, &data.grok, &data.pi,
            &data.mcode, &data.gemini, &data.claude_desktop,
            &data.kimi, &data.dsh, &data.workbuddy, &data.agy,
        ]
        .iter()
        .flat_map(|d| d.days.values())
        .map(|v| v.1)
        .sum();
        assert_eq!(total, 0.0);
    }

    #[test]
    fn ccswitch_missing_or_garbage_db_falls_back_without_panic() {
        let dir = std::env::temp_dir().join(format!("pane-ccswitch-bad-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        assert!(ccswitch_db_read(&dir.join("nope.db")).is_none());
        let garbage = dir.join("garbage.db");
        fs::write(&garbage, b"not a sqlite database").unwrap();
        assert!(ccswitch_db_read(&garbage).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- Day-level source merging (cc-switch vs Pane self-scans) -----------

    /// Claude's merge rule: on a day cc-switch covers, the self-scan yields
    /// outright (cc-switch's proxy is the real ledger).
    // ── T-0033: dsh scanner + MiniMax v2 backfill ─────────────────────────

    /// A multi-frame zstd fixture (the real logs append frames — one-shot
    /// decode yields only the first ~200 bytes, the bug the streaming
    /// decoder exists to avoid).
    fn write_multiframe_zstd(path: &std::path::Path, frames: &[&str]) {
        use std::io::Write;
        let mut out = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        for frame in frames {
            let mut enc = zstd::stream::Encoder::new(&mut out, 3).unwrap();
            enc.write_all(frame.as_bytes()).unwrap();
            enc.finish().unwrap();
        }
    }

    #[test]
    fn antigravity_discovers_orca_t3_dedups_conv_id_and_tracks_wal_changes() {
        let root = std::env::temp_dir().join(format!("pane-ag-orca-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        let cfg = root.join("appdata");
        let slot_name = "d20ab500d67ffde367157a0b8c4bf956";
        let orca_conv = cfg.join("orca").join("agy-sessions").join(slot_name).join("conversations");
        let bad_slot = cfg.join("orca").join("agy-sessions").join("not-hex").join("conversations");
        let desktop_conv = home.join(".gemini").join("antigravity").join("conversations");
        let t3_conv = home
            .join(".t3")
            .join("userdata")
            .join("providers")
            .join("antigravity")
            .join("inst-1")
            .join("antigravity-acp")
            .join("conversations");
        fs::create_dir_all(&orca_conv).unwrap();
        fs::create_dir_all(&bad_slot).unwrap();
        fs::create_dir_all(&desktop_conv).unwrap();
        fs::create_dir_all(&t3_conv).unwrap();

        let shared_id = "1b2cd1e8-b3f0-4e00-b53d-002fb657ea04.db";
        let orca_db = orca_conv.join(shared_id);
        let desktop_db = desktop_conv.join(shared_id);
        let desktop_only = desktop_conv.join("8a14cce8-0574-4786-b8ca-857c7e36701c.db");
        let t3_only = t3_conv.join("t3-only.db");
        fs::write(&orca_db, b"orca").unwrap();
        fs::write(&desktop_db, b"desk").unwrap();
        fs::write(&desktop_only, b"only").unwrap();
        fs::write(&t3_only, b"t3db").unwrap();

        let bases = antigravity_base_dirs_for(&home, Some(&cfg), None);
        assert!(bases[0].ends_with(slot_name), "Orca slot must come first");
        assert!(!bases.iter().any(|p| p.ends_with("not-hex")));
        assert!(bases.iter().any(|p| p.ends_with("antigravity-acp")));

        let dbs = antigravity_db_files(&bases);
        assert_eq!(dbs.len(), 3, "shared conv_id must be deduped");
        assert_eq!(dbs[0], orca_db, "Orca copy must supersede desktop copy");
        assert!(dbs.contains(&desktop_only));
        assert!(dbs.contains(&t3_only));

        // WAL sidecar growth must invalidate db_and_wal_stamp without touching main .db.
        let before = db_and_wal_stamp(&orca_db).expect("stamp before");
        fs::write(orca_conv.join(format!("{shared_id}-wal")), vec![1u8; 64]).unwrap();
        let after = db_and_wal_stamp(&orca_db).expect("stamp after");
        assert_eq!(after.1, before.1 + 64);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn omp_reads_title_slot_carriers_and_deduplicates_ids() {
        let dir = std::env::temp_dir().join(format!("pane-omp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("omp-session.jsonl");
        let lines = [
            r#"{"type":"title","v":1,"title":"Fix parser"}"#,
            r#"{"type":"message","id":"call-1","timestamp":"2026-10-29T13:17:42Z","message":{"role":"assistant","model":"deepseek-v4.1-flash","usage":{"input":200,"output":100,"cacheRead":500,"cacheWrite":0,"cost":{"total":0.001}}}}"#,
            r#"{"type":"message","id":"call-1","timestamp":"2026-10-29T13:17:42Z","message":{"role":"assistant","model":"deepseek-v4.1-flash","usage":{"input":200,"output":100,"cacheRead":500,"cacheWrite":0,"cost":{"total":0.001}}}}"#,
            r#"{"type":"model_usage","id":"judge-1","timestamp":"2026-10-29T13:26:53Z","model":"deepseek-v4.1-flash","usage":{"input":300,"output":100,"cacheRead":0,"cacheWrite":0,"cost":{"total":0.002}}}"#,
            r#"{"type":"message","id":"abort-1","timestamp":"2026-10-29T13:28:00Z","message":{"role":"assistant","model":"deepseek-v4.1-flash","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}}}"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        assert!(omp_opens_with_title_slot(&file));
        let data = omp_files_data(&[file]);
        let (cost, tokens): (f64, f64) = data
            .days
            .values()
            .fold((0.0, 0.0), |(c, t), v| (c + v.0, t + v.1));
        assert!((tokens - 1200.0).abs() < 0.01);
        assert!((cost - 0.003).abs() < 0.0001);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dsh_decodes_all_frames_and_counts_only_assistant_messages() {
        let dir = std::env::temp_dir().join(format!("pane-dsh-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 2026-10-05T00:00:00Z ≈ 1791072000000 ms.
        let frame1 = concat!(
            r#"{"type":"session/start","time":1791072000000}"#, "\n",
            r#"{"type":"assistant/message","time":1791072000000,"data":{"usage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":5,"totalTokens":125}}}"#, "\n",
        );
        // assistant/chunk carries no usage — must not count even if present.
        let frame2 = concat!(
            r#"{"type":"assistant/chunk","time":1791072000000,"data":{"text":"hi"}}"#, "\n",
            r#"{"type":"assistant/message","time":1791158400000,"data":{"model":"","usage":{"inputTokens":1000,"outputTokens":200,"cacheReadTokens":0,"totalTokens":1200}}}"#, "\n",
        );
        write_multiframe_zstd(&dir.join("session-a.jsonl.zstd"), &[frame1, frame2]);
        let files = vec![dir.join("session-a.jsonl.zstd")];
        let data = super::dsh_files_data(&files);
        // Both messages: (100+20+5) + (1000+200+0) = 1325 tokens, unpriced
        // (no model name) but never dropped.
        let tokens: f64 = data.days.values().map(|(_, t)| *t).sum();
        assert_eq!(tokens, 1325.0, "days: {:?}", data.days);
        assert!(!data.unpriced.is_empty(), "modelless turns land unpriced");
        // Two distinct days → two day keys.
        assert_eq!(data.days.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "real-machine anchor: needs this machine's ~/.dsh corpus (926.9M)"]
    fn dsh_real_machine_token_anchor() {
        let data = super::dsh_data();
        let tokens: f64 = data.days.values().map(|(_, t)| *t).sum();
        assert!(
            (tokens - 926_900_000.0).abs() < 5_000_000.0,
            "dsh tokens drifted from the 926.9M anchor: {tokens}"
        );
    }

    #[test]
    #[ignore = "real-machine anchor: needs this machine's MiniMax v2 store (~910M)"]
    fn minimax_v2_backfill_anchor() {
        let data = super::minimax_agent_v2_data();
        let tokens: f64 = data.days.values().map(|(_, t)| *t).sum();
        assert!(
            (tokens - 910_000_000.0).abs() < 20_000_000.0,
            "v2 backfill drifted from the ~910M anchor: {tokens}"
        );
    }

    #[test]
    fn retain_days_drops_owned_days_and_prunes_unpriced() {
        let mut data = FileData::default();
        data.days.insert((100, "k3".into()), (1.0, 10.0));
        data.days.insert((101, "k3".into()), (2.0, 20.0));
        data.days.insert((101, "other".into()), (3.0, 30.0));
        data.unpriced.insert("other".into(), 2);
        data.unpriced.insert("ghost".into(), 1); // no day rows anywhere
        let cc_days: HashSet<i32> = [100].into_iter().collect();
        retain_days(&mut data, |d| !cc_days.contains(&d));
        assert!(!data.days.contains_key(&(100, "k3".to_string())));
        assert_eq!(data.days.len(), 2);
        assert_eq!(data.unpriced.get("other"), Some(&2));
        assert!(!data.unpriced.contains_key("ghost"));
    }

    /// The card's cc-sourced-day count is a provenance fact (days taken
    /// from the ledger alone), not a completeness claim: the ledger also
    /// imports the same local session logs, so a covered day is its normal
    /// state (2026-10-19 second review, GitHub #5).
    #[test]
    fn cc_sourced_days_counts_distinct_covered_days_only() {
        let mut local = FileData::default();
        local.days.insert((100, "sonnet".into()), (1.0, 10.0));
        local.days.insert((100, "opus".into()), (2.0, 20.0)); // same day, 2nd model
        local.days.insert((101, "sonnet".into()), (3.0, 30.0));
        local.days.insert((102, "sonnet".into()), (4.0, 40.0)); // local-only day
        let cc_days: HashSet<i32> = [100, 101].into_iter().collect();
        assert_eq!(cc_sourced_days(&local, &cc_days).len(), 2);
        // A day only cc-switch covers never reaches this card's data (the
        // cut keeps it out until the ledger's own rows merge in), and an
        // empty scan flags nothing.
        let cc_elsewhere: HashSet<i32> = [103].into_iter().collect();
        assert_eq!(cc_sourced_days(&local, &cc_elsewhere).len(), 0);
        assert_eq!(cc_sourced_days(&FileData::default(), &cc_days).len(), 0);
    }

    /// The badge's day count must match the spend view beside it: a wider
    /// range quoted next to a narrow window misleads (2026-10-19 review).
    #[test]
    fn spend_window_days_buckets_a_flagged_set_by_view() {
        let today = Local::now().date_naive().num_days_from_ce();
        let days: HashSet<i32> = [today, today - 1, today - 3, today - 10, today - 40]
            .into_iter()
            .collect();
        let w = SpendWindowDays::of(&days);
        assert_eq!(w.today, 1);
        assert_eq!(w.yesterday, 1);
        assert_eq!(w.d7, 3); // today, -1, -3
        assert_eq!(w.d30, 4); // + -10
        assert_eq!(w.all, 5); // + -40 (outside the 30-day trend window)
        assert_eq!(SpendWindowDays::of(&HashSet::new()).all, 0);
    }

    /// The likely-undercount marker fires only on a clear local excess over
    /// the ledger (import gap); the ledger legitimately exceeding the local
    /// scan (a relay zeroed the CLI logs) is the normal case and never
    /// flags, and neither does noise inside the thresholds.
    #[test]
    fn likely_undercount_days_flags_only_clear_local_excess() {
        let mut local = FileData::default();
        local.days.insert((100, "sonnet".into()), (1.0, 13_000.0));
        local.days.insert((100, "opus".into()), (2.0, 5_000.0)); // same day, 2nd model
        local.days.insert((101, "sonnet".into()), (1.0, 5_000.0)); // local « ledger
        local.days.insert((102, "sonnet".into()), (1.0, 10_500.0)); // noise above ledger
        local.days.insert((103, "sonnet".into()), (1.0, 9_000.0)); // ledger doesn't cover
        let mut cc = FileData::default();
        cc.days.insert((100, "sonnet".into()), (1.0, 10_000.0));
        cc.days.insert((101, "sonnet".into()), (1.0, 40_000.0));
        cc.days.insert((102, "sonnet".into()), (1.0, 10_000.0));
        // Day 100: 18k local vs 10k ledger (excess 8k > 2k floor, > 10%) → flag.
        assert_eq!(likely_undercount_days(&local, &cc).len(), 1);
        // Empty either side flags nothing.
        assert_eq!(likely_undercount_days(&local, &FileData::default()).len(), 0);
        assert_eq!(likely_undercount_days(&FileData::default(), &cc).len(), 0);
    }

    /// cc-switch v4.0.21–v4.0.35 started importing Kimi/DSH/WorkBuddy/
    /// Antigravity session logs. Those rows were in the ledger already but
    /// had no bucket, so the reader dropped them. Lock the mapping against
    /// the app_types actually observed in a real ledger.
    #[test]
    fn ccswitch_buckets_cover_the_harnesses_it_imports() {
        let mut data = CcSwitchData::default();
        for app in [
            "claude", "codex", "opencode", "grokbuild", "pi", "mcode", "gemini",
            "claude-desktop", "kimi", "dsh", "workbuddy", "agy",
        ] {
            assert!(data.bucket(app).is_some(), "{app} has no bucket — its rows are dropped");
        }
        // Unknown app_types still surface as None rather than landing on a
        // neighbouring card.
        assert!(data.bucket("some-future-harness").is_none());
        // The four new buckets are distinct fields, not aliases of old ones.
        let mut data = CcSwitchData::default();
        data.bucket("kimi").unwrap().days.insert((1, "k3".into()), (1.0, 10.0));
        data.bucket("dsh").unwrap().days.insert((1, "pro".into()), (2.0, 20.0));
        assert!(data.claude.days.is_empty());
        assert_eq!(data.kimi.days.len(), 1);
        assert_eq!(data.dsh.days.len(), 1);
    }

    /// Codex/opencode/grok's merge rule: Pane stays primary — a cc-switch
    /// day Pane already covers is dropped, only absent days fill in.
    #[test]
    fn merge_missing_days_takes_only_absent_days() {
        let mut target = FileData::default();
        target.days.insert((100, "k3".into()), (1.0, 10.0));
        let mut source = FileData::default();
        source.days.insert((100, "k3".into()), (9.0, 90.0)); // pane owns day 100
        source.days.insert((99, "k3".into()), (5.0, 50.0)); // cc fills day 99
        source.unpriced.insert("k3".into(), 4);
        source.unpriced.insert("absent-model".into(), 2);
        merge_missing_days(&mut target, source);
        assert_eq!(target.days[&(100, "k3".to_string())], (1.0, 10.0));
        assert_eq!(target.days[&(99, "k3".to_string())], (5.0, 50.0));
        assert_eq!(target.unpriced.get("k3"), Some(&4));
        assert!(!target.unpriced.contains_key("absent-model"));
    }

    #[test]
    fn pi_ledger_owns_overlap_on_both_destinations_but_preserves_other_days() {
        let mut claude = FileData::default();
        claude.days.insert((100, "claude".into()), (1.0, 10.0));
        claude.days.insert((99, "claude".into()), (2.0, 20.0));
        let mut codex = FileData::default();
        codex.days.insert((100, "gpt".into()), (3.0, 30.0));
        codex.days.insert((101, "gpt".into()), (4.0, 40.0));
        let mut ledger = FileData::default();
        ledger.days.insert((100, "ledger-model".into()), (5.0, 50.0));
        let (claude, codex) = compose_pi_days(claude, codex, ledger);
        assert_eq!(claude.days.len(), 2);
        assert_eq!(claude.days[&(100, "ledger-model".into())], (5.0, 50.0));
        assert_eq!(claude.days[&(99, "claude".into())], (2.0, 20.0));
        assert_eq!(codex.days.len(), 1);
        assert_eq!(codex.days[&(101, "gpt".into())], (4.0, 40.0));
    }

    // ---- #56: observation-timeline pinning --------------------------------

    fn pin_price(input: f64) -> pricing::Price {
        pricing::Price::flat(input, input * 4.0, input * 0.1, input)
    }

    /// The design invariant: a price observed later never rewrites dollars
    /// already charged. Covers a rise and a cut (the historically buggy one).
    #[test]
    fn later_price_moves_never_rewrite_history() {
        let model = "pane-test-forward-only";
        let t1 = 1_800_000_000_000i64;
        let before = pin_price(1.0);
        let raised = pin_price(5.0);
        pricing_timeline::append("claude", model, "std", t1, Some(before), "catalog");

        let event = t1 + 1_000;
        assert_eq!(probe_price("claude", model, "std", event).price, Some(before));

        pricing_timeline::append("claude", model, "std", t1 + 10_000, Some(raised), "catalog");
        assert_eq!(
            probe_price("claude", model, "std", event).price,
            Some(before),
            "a rise must not rewrite an earlier event"
        );
        assert_eq!(
            probe_price("claude", model, "std", t1 + 20_000).price,
            Some(raised)
        );

        // Mirror: a cut is equally forward-only.
        let cut = pin_price(0.5);
        pricing_timeline::append("claude", model, "std", t1 + 30_000, Some(cut), "catalog");
        assert_eq!(
            probe_price("claude", model, "std", event).price,
            Some(before),
            "a price cut must not rewrite an earlier event"
        );
        assert_eq!(probe_price("claude", model, "std", t1 + 40_000).price, Some(cut));
    }

    /// Intraday change: a 10:00 event bills the morning pin, a 15:00 event
    /// bills the pin observed at noon. Day totals are the sum of the two.
    #[test]
    fn intraday_change_splits_at_the_observation() {
        let model = "pane-test-intraday";
        let base = 1_800_000_000_000i64;
        let morning = pin_price(2.0);
        let evening = pin_price(3.0);
        pricing_timeline::append("codex", model, "std", base - 1_000, Some(morning), "catalog");
        pricing_timeline::append("codex", model, "std", base + 3_600_000, Some(evening), "catalog");
        let usage = pricing::Usage {
            input: 1_000_000.0,
            output: 0.0,
            cache_read: 0.0,
            cache_write_5m: 0.0,
            cache_write_1h: 0.0,
        };
        let early = probe_price("codex", model, "std", base).price.unwrap();
        let late = probe_price("codex", model, "std", base + 5_400_000).price.unwrap();
        let total =
            pricing::request_cost(&early, &usage, false) + pricing::request_cost(&late, &usage, false);
        assert_eq!(pricing::request_cost(&early, &usage, false), 2.0);
        assert_eq!(pricing::request_cost(&late, &usage, false), 3.0);
        assert_eq!(total, 5.0);
    }

    /// Day-granular sources price at local day end, so an observation in the
    /// middle of the day governs the whole day (documented approximation).
    #[test]
    fn day_granular_sources_resolve_at_day_end() {
        let model = "pane-test-day-granular";
        let day = 739_000;
        let end = day_end_ms(day);
        assert!(end > 0);
        pricing_timeline::append("claude", model, "day", end - 1, Some(pin_price(4.0)), "catalog");
        let priced = probe_price("claude", model, "day", end);
        assert_eq!(priced.price, Some(pin_price(4.0)));
        assert!(!priced.estimated);
    }

    /// First-install backfill: an event older than the first observation is
    /// priced from it but flagged estimated, and the flag lands on the
    /// (day, model) cell so History can render "≈".
    #[test]
    fn events_before_the_first_observation_are_estimated() {
        let model = "pane-test-estimated";
        let first = 1_800_000_000_000i64;
        pricing_timeline::append("claude", model, "std", first, Some(pin_price(2.0)), "catalog");
        let old = probe_price("claude", model, "std", first - 86_400_000);
        assert!(old.estimated);
        let mut data = FileData::default();
        let ts = DateTime::from_timestamp_millis(first - 86_400_000).unwrap();
        add_event_est(&mut data, ts, model, 1.0, 10.0, old.estimated);
        assert!(data.estimated.contains(&(day_of_utc(ts), model.to_string())));
    }

    /// An unpriced probe starts valid; once the model gains a price the probe
    /// fails so the file re-parses exactly once and freezes the fill.
    #[test]
    fn unpriced_probe_fills_once_when_a_price_appears() {
        let model = "pane-test-late-priced";
        let probe = PriceProbe::Pin {
            scope: "claude".into(),
            key: model.into(),
            tier: "std".into(),
            ts_ms: 1_800_000_000_000,
            pin: None,
        };
        assert!(probe.still_valid());
        let mut overrides = HashMap::new();
        overrides.insert(model.to_string(), pin_price(3.0));
        pricing::set_overrides(overrides);
        assert!(!probe.still_valid(), "a newly learned price must trigger one fill");
        pricing::set_overrides(HashMap::new());
        assert!(probe.still_valid());
    }

    /// A model no catalog knows must not leave a `None` pin behind: that
    /// would freeze the gap and block the later one-time fill.
    #[test]
    fn unpriced_first_sight_writes_no_timeline_entry() {
        let model = "pane-test-never-priced";
        let priced = probe_price("claude", model, "std", 1_800_000_000_000);
        assert!(priced.price.is_none());
        assert!(!pricing_timeline::has_observations("claude", model, "std"));
    }

    /// An override is appended as a forward-only observation: old events keep
    /// their pin, later events see the override.
    #[test]
    fn overrides_apply_only_forward() {
        let model = "pane-test-override-forward";
        let t1 = 1_800_000_000_000i64;
        let old = pin_price(1.0);
        let over = pin_price(9.0);
        pricing_timeline::append("claude", model, "std", t1, Some(old), "catalog");
        let mut overrides = HashMap::new();
        overrides.insert(model.to_string(), over);
        pricing::set_overrides(overrides.clone());
        assert_eq!(effective_price("claude", model, "std"), Some(over));
        let now = t1 + 60_000;
        pricing_timeline::append("claude", model, "std", now, Some(over), "override");
        assert_eq!(
            probe_price("claude", model, "std", t1 + 1).price,
            Some(old),
            "the override must not rewrite the earlier pin"
        );
        assert_eq!(probe_price("claude", model, "std", now + 1).price, Some(over));
        pricing::set_overrides(HashMap::new());
    }

    /// #104-6 — a rotated log is normally small, but a corrupt or hostile .zst
    /// stream would decompress to unbounded text. The cap has to apply during
    /// decoding; `decode_all` would allocate the whole buffer before it could.
    #[test]
    fn a_huge_zstd_stream_is_read_up_to_the_cap_only() {
        let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
        let chunk = "x".repeat(1024);
        for _ in 0..8192 {
            encoder.write_all(chunk.as_bytes()).unwrap();
        }
        let compressed = encoder.finish().unwrap();
        let path = std::env::temp_dir().join("pane-zstd-cap-test.zst");
        std::fs::write(&path, &compressed).unwrap();

        let file = std::fs::File::open(&path).unwrap();
        let out = super::decode_zstd_capped(file, 4096).expect("decode");
        assert_eq!(out.len(), 4096, "reads the cap, not the 8 MiB stream");
        assert!(out.iter().all(|byte| *byte == b'x'));

        let _ = std::fs::remove_file(&path);
    }
}

/// Minimal CSV field splitter with quoted-field support.
fn split_csv_row(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => out.push(std::mem::take(&mut field)),
            _ => field.push(c),
        }
    }
    out.push(field);
    out
}

// ── Antigravity ─────────────────────────────────────────────────────────────

/// One protobuf wire-format value as needed by the Antigravity decoder.
enum PbField<'a> {
    Varint(u64),
    Len(&'a [u8]),
}

fn pb_varint(buf: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    let mut shift = 0;
    while shift < 64 {
        let b = *buf.get(i)?;
        i += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some((v, i));
        }
        shift += 7;
    }
    None
}

/// Top-level fields of a protobuf buffer; stops at the first malformed
/// byte (the caller treats that as "no more fields").
fn pb_fields(buf: &[u8]) -> Vec<(u32, PbField<'_>)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < buf.len() {
        let Some((tag, next)) = pb_varint(buf, i) else { break };
        i = next;
        let field = (tag >> 3) as u32;
        match (tag & 7) as u8 {
            0 => {
                let Some((v, next)) = pb_varint(buf, i) else { break };
                i = next;
                out.push((field, PbField::Varint(v)));
            }
            2 => {
                let Some((len, next)) = pb_varint(buf, i) else { break };
                let len = len as usize;
                if len > buf.len() - next {
                    break;
                }
                out.push((field, PbField::Len(&buf[next..next + len])));
                i = next + len;
            }
            5 => {
                if i + 4 > buf.len() {
                    break;
                }
                i += 4;
            }
            1 => {
                if i + 8 > buf.len() {
                    break;
                }
                i += 8;
            }
            _ => break,
        }
    }
    out
}

/// A `gen_metadata` blob decodes to `field 1 = LLMGenerationInfo
/// { 4 = UsageMetadata { 1 systemPrompt, 2 input, 3 output, 5 cacheRead },
/// 19 = model, 9 = optional timing }`. Field semantics were re-verified
/// against 9701 rows across 122 local stores (2026-10-08) plus the
/// reference decoder: field 1 is a near-constant system prompt (~1318),
/// field 2 is the user input, field 3 the generation, field 5 the cache
/// re-reads. The IDE's own UI displays 1/2/3 as prompt/completion/
/// reasoning, which is where the earlier mislabeling came from — pricing
/// must bill 1+2 as input and 5 at the cache rate. Any missing field drops
/// the row rather than guessing.
struct AntigravityCall {
    system: u64,
    input: u64,
    output: u64,
    cache_read: u64,
    /// Field 19 (internal model id) when usable, else field 21, else None
    /// (a ledger row or an unpriced call — see antigravity_model_label).
    model: Option<String>,
    /// Embedded event time (unix seconds). Present in the schema but empty
    /// on every local row — the scanner falls back to `steps.metadata`.
    ts: Option<i64>,
}

/// Oversized `steps.metadata` blobs are skipped (reference scanner's
/// maximumBlobBytes): they are attachments, never timestamp envelopes.
const MAX_ANTIGRAVITY_STEP_BYTES: usize = 1024 * 1024;

fn decode_antigravity_call(blob: &[u8]) -> Option<AntigravityCall> {
    let (_, PbField::Len(info)) = pb_fields(blob).into_iter().find(|(f, _)| *f == 1)? else {
        return None;
    };
    let fields = pb_fields(info);
    let (_, PbField::Len(usage)) = fields.iter().find(|(f, _)| *f == 4)? else {
        return None;
    };
    // Model id: field 19 (internal id) is authoritative at 99.5% presence
    // (103-store survey, 2026-10-25); "unknown" and "-default" spellings are
    // placeholders to skip. Field 21 appears 0 times locally but the wire
    // shape exists: accept it only as a length-delimited value — a varint
    // there is a different field shape and must not shadow a usable 19.
    let field_19 = fields
        .iter()
        .find(|(f, _)| *f == 19)
        .and_then(|(_, v)| match v {
            PbField::Len(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        })
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "unknown" && !m.ends_with("-default"));
    let field_21 = fields
        .iter()
        .find(|(f, _)| *f == 21)
        .and_then(|(_, v)| match v {
            PbField::Len(bytes) => std::str::from_utf8(bytes).ok(),
            _ => None,
        })
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let model = field_19.or(field_21).map(str::to_string);
    let mut call = AntigravityCall {
        system: 0,
        input: 0,
        output: 0,
        cache_read: 0,
        model,
        ts: None,
    };
    for (f, v) in pb_fields(usage) {
        let PbField::Varint(v) = v else { continue };
        match f {
            1 => call.system = v,
            2 => call.input = v,
            3 => call.output = v,
            5 => call.cache_read = v,
            _ => {}
        }
    }
    // Embedded timing: field 9 → field 4 (Timestamp) → field 1 (seconds).
    call.ts = fields
        .iter()
        .find(|(f, _)| *f == 9)
        .and_then(|(_, v)| match v {
            PbField::Len(timing) => Some(*timing),
            _ => None,
        })
        .and_then(|timing| {
            pb_fields(timing)
                .into_iter()
                .find(|(f, _)| *f == 4)
                .and_then(|(_, v)| match v {
                    PbField::Len(ts) => Some(ts),
                    _ => None,
                })
        })
        .and_then(antigravity_ts_from_message);
    Some(call)
}

/// A Timestamp message (field 1 = seconds varint) → unix seconds; None when
/// the field is missing or zero (the proto's "unset" spelling).
fn antigravity_ts_from_message(ts: &[u8]) -> Option<i64> {
    pb_fields(ts)
        .into_iter()
        .find(|(f, _)| *f == 1)
        .and_then(|(_, v)| match v {
            PbField::Varint(s) if s > 0 => i64::try_from(s).ok(),
            _ => None,
        })
}

/// `steps.metadata` → unix seconds: field 1 is a Timestamp message. This is
/// the only timestamp path that exists on real machines — the correlated
/// `steps.idx` equals `gen_metadata.idx`.
fn antigravity_ts_from_step(step_metadata: &[u8]) -> Option<i64> {
    pb_fields(step_metadata)
        .into_iter()
        .find(|(f, _)| *f == 1)
        .and_then(|(_, v)| match v {
            PbField::Len(ts) => Some(ts),
            _ => None,
        })
        .and_then(antigravity_ts_from_message)
}

/// `steps.metadata` field 20 -> field 3 = the gen index this step belongs
/// to. The steps.idx = gen_metadata.idx assumption failed on real data (0%
/// same idx, median 195s apart): field 20 is the jump table that makes the
/// correlation exact (98.9% coverage over 8865 field-19 rows).
fn antigravity_gen_idx_from_step(step_metadata: &[u8]) -> Option<i64> {
    pb_fields(step_metadata)
        .into_iter()
        .find(|(f, _)| *f == 20)
        .and_then(|(_, v)| match v {
            PbField::Len(link) => pb_fields(link)
                .into_iter()
                .find(|(f, _)| *f == 3)
                .and_then(|(_, v)| match v {
                    PbField::Varint(idx) => i64::try_from(idx).ok(),
                    _ => None,
                }),
            _ => None,
        })
}

/// Day timestamp for one gen row: the field-20 jump table first, then
/// neighbor interpolation over the referenced gens (a gen no step points at
/// sits between two that do), so an unreferenced first gen lands on the
/// next known time instead of the file's coarse anchor.
fn antigravity_gen_ts(map: &BTreeMap<i64, i64>, gen_idx: i64) -> Option<i64> {
    if let Some(secs) = map.get(&gen_idx) {
        return Some(*secs);
    }
    map.range(..gen_idx)
        .next_back()
        .map(|(_, secs)| *secs)
        .or_else(|| map.range(gen_idx..).next().map(|(_, secs)| *secs))
}

/// The pricing key for a call: the decoded model with the openusage-style
/// `-tiered` suffix stripped (`-n` stays — pricing.rs treats it as a
/// distinct sku). None means no model at all.
fn antigravity_model_label(call: &AntigravityCall) -> Option<String> {
    call.model
        .as_deref()
        .map(|m| m.trim().trim_end_matches("-tiered").to_string())
}

/// A row with no model and only the system-prompt token moved nothing a
/// price could apply to — the IDE's own ledger rows (48/8913 locally).
/// Kept rows without a model still count tokens via note_unpriced.
fn antigravity_is_ledger_row(call: &AntigravityCall) -> bool {
    call.model.is_none() && call.input == 0 && call.output == 0 && call.cache_read == 0
}

/// Token → pricing mapping for one event: system prompt + user input bill
/// as input (the long-context prompt check in `request_cost` adds cache
/// reads on top of it), the generation bills as output, cache re-reads at
/// the cache rate. Returned tokens = everything the call moved.
fn antigravity_usage(call: &AntigravityCall) -> (pricing::Usage, f64) {
    let tokens = (call.system + call.input + call.output + call.cache_read) as f64;
    let u = pricing::Usage {
        input: (call.system + call.input) as f64,
        output: call.output as f64,
        cache_read: call.cache_read as f64,
        cache_write_5m: 0.0,
        cache_write_1h: 0.0,
    };
    (u, tokens)
}

/// Antigravity's summaries store .NET datetimes like
/// `2026-10-02 08:45:22.3529055+00:00`. The `0001-01-01` sentinel (and
/// anything implausibly old) maps to None.
fn parse_dotnet_datetime(s: &str) -> Option<DateTime<Utc>> {
    let d = DateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M:%S%.f%:z").ok()?;
    (d.year() >= 2020).then(|| d.with_timezone(&Utc))
}

/// conversation_id → last-modified instant. The summaries DB sits NEXT TO
/// the per-conversation stores (`<base>/conversation_summaries.db`, one
/// level above `<base>/conversations/`).
fn antigravity_summary_days(conv_dir: &Path) -> HashMap<String, DateTime<Utc>> {
    let mut map = HashMap::new();
    let summaries = conv_dir.parent().unwrap_or(conv_dir).join("conversation_summaries.db");
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        summaries,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return map;
    };
    let Ok(mut stmt) = conn
        .prepare("SELECT conversation_id, last_modified_time FROM conversation_summaries")
    else {
        return map;
    };
    let Ok(mut rows) = stmt.query([]) else {
        return map;
    };
    while let Ok(Some(row)) = rows.next() {
        let (Ok(id), Ok(ts)) = (row.get::<_, String>(0), row.get::<_, String>(1)) else {
            continue;
        };
        if let Some(d) = parse_dotnet_datetime(&ts) {
            map.insert(id, d);
        }
    }
    map
}

/// Cached whole-file parse for non-line sources (Antigravity's SQLite
/// conversation stores): the same (mtime, size, pricing-generation)
/// contract as `file_days`. `parse` returning None means "could not read
/// this pass" (locked db, antivirus) — nothing is cached, matching the
/// unreadable-file rule of `file_days`.
/// Combined `(mtime, size)` including SQLite `-wal` sidecar changes when
/// `path` ends with `.db`. Active Antigravity/Orca sessions write turns to
/// `*.db-wal` before checkpointing `*.db`, so keying only on the main file
/// serves stale token counts until a checkpoint happens.
fn db_and_wal_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(path).ok()?;
    let mut mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let mut size = meta.len();
    if path.extension().is_some_and(|e| e == "db") {
        let mut wal = path.as_os_str().to_os_string();
        wal.push("-wal");
        if let Ok(wal_meta) = fs::metadata(PathBuf::from(wal)) {
            let wal_mtime = wal_meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            mtime = mtime.max(wal_mtime);
            size = size.saturating_add(wal_meta.len());
        }
    }
    Some((mtime, size))
}

fn cached_parse(path: &Path, source: &str, parse: impl FnOnce() -> Option<FileData>) -> FileData {
    let Some((mtime, size)) = db_and_wal_stamp(path) else {
        return FileData::default();
    };
    let db_len = fs::metadata(path).map(|m| m.len()).unwrap_or(size);
    if let Ok(mut t) = touched().lock() {
        t.insert(path.to_path_buf());
    }
    let gen = pricing::generation();
    if let Ok(mut map) = cache().lock() {
        if let Some(entry) = map.get_mut(path) {
            let unchanged = entry.mtime == mtime
                && entry.size == size
                && entry.file_fingerprint.is_some()
                && sample_fingerprint(path, db_len) == entry.file_fingerprint;
            if unchanged {
                if entry.gen == gen {
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
                if probes_still_vouch(&entry.probes, &entry.data) {
                    entry.gen = gen;
                    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
                    note_seen(source, path, !entry.data.days.is_empty());
                    return entry.data.clone();
                }
            }
        }
    }
    PROBES.with(|p| *p.borrow_mut() = Some(Vec::new()));
    let data = match parse() {
        Some(d) => d,
        None => {
            PROBES.with(|p| {
                p.borrow_mut().take();
            });
            return FileData::default();
        }
    };
    let probes = PROBES.with(|p| p.borrow_mut().take()).unwrap_or_default();
    if let Ok(mut map) = cache().lock() {
        map.insert(
            path.to_path_buf(),
            FileEntry {
                mtime,
                size,
                source: source.to_string(),
                gen,
                probes,
                data: data.clone(),
                checkpoint: None,
                file_fingerprint: sample_fingerprint(path, db_len),
            },
        );
    }
    CACHE_DIRTY.store(true, std::sync::atomic::Ordering::Relaxed);
    note_seen(source, path, !data.days.is_empty());
    data
}

fn is_orca_slot_dir(path: &Path) -> bool {
    path.is_dir()
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn push_orca_slot_roots(slot_parent: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(slot_parent) else {
        return;
    };
    let mut slots: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_orca_slot_dir(p))
        .collect();
    slots.sort();
    out.extend(slots);
}

/// Discovers every Antigravity session root, mirroring CC Switch's
/// `session_manager/providers/agy.rs`. Orca slots come FIRST so a conversation
/// resumed inside Orca wins over a stale copy left in `~/.gemini/antigravity`.
pub(crate) fn antigravity_base_dirs_for(
    home: &Path,
    config_home: Option<&Path>,
    t3_home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut base_dirs: Vec<PathBuf> = Vec::new();
    // 1) Orca per-chat slots (<config_home>/orca/agy-sessions/<32-hex> and ~/.gemini/sessions/<32-hex>)
    if let Some(cfg) = config_home {
        push_orca_slot_roots(&cfg.join("orca").join("agy-sessions"), &mut base_dirs);
    }
    push_orca_slot_roots(&home.join(".gemini").join("sessions"), &mut base_dirs);

    // 2) Standard vendor editions (~/.gemini/antigravity, -cli, -ide, -acp, ...)
    if let Ok(editions) = fs::read_dir(home.join(".gemini")) {
        let mut std_dirs: Vec<PathBuf> = editions
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("antigravity")) // provider-specific: match Antigravity edition dirs under ~/.gemini
            })
            .collect();
        std_dirs.sort();
        base_dirs.extend(std_dirs);
    }

    // 3) T3 Code isolated Antigravity instances (~/.t3/{userdata,dev}/providers/antigravity/<inst>/antigravity-acp)
    let mut t3_roots = Vec::new();
    if let Some(env_t3) = t3_home {
        t3_roots.push(env_t3.to_path_buf());
    }
    t3_roots.push(home.join(".t3"));
    for t3 in t3_roots {
        for state_dir in ["userdata", "dev"] {
            let inst_root = t3.join(state_dir).join("providers").join("antigravity");
            if let Ok(entries) = fs::read_dir(inst_root) {
                let mut insts: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("antigravity-acp"))
                    .filter(|p| p.is_dir())
                    .collect();
                insts.sort();
                base_dirs.extend(insts);
            }
        }
    }

    // Collapse symlinked/duplicate directories while preserving priority order.
    let mut seen: HashSet<PathBuf> = HashSet::new();
    base_dirs.retain(|p| p.canonicalize().map(|c| seen.insert(c)).unwrap_or(true));
    base_dirs
}

pub(crate) fn antigravity_base_dirs() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let t3_home = env_path("T3CODE_HOME");
    antigravity_base_dirs_for(
        &home,
        crate::platform::config_home().as_deref(),
        t3_home.as_deref(),
    )
}

/// Collects `<base>/conversations/*.db` across `base_dirs`, deduplicating by
/// conversation ID so an Orca-hosted copy supersedes a stale desktop copy.
fn antigravity_db_files(base_dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for base_dir in base_dirs {
        let conv_dir = base_dir.join("conversations");
        let Ok(entries) = fs::read_dir(&conv_dir) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for db in files {
            let name = db.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.ends_with(".db") {
                continue; // skips -wal/-shm sidecars
            }
            let conv_id = db
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if !seen_ids.insert(conv_id) {
                continue;
            }
            out.push(db);
        }
    }
    out
}

/// Antigravity (Google's agentic IDE + its CLI + Orca slots) token usage, read
/// from the per-conversation SQLite stores under `antigravity_base_dirs()`.
/// Each `gen_metadata` row is one model call; its day comes from the
/// correlated `steps.metadata` timestamp (verified: 100% of local rows carry
/// it there while the embedded timestamp is empty), falling back to the
/// summaries day, the db mtime and finally now — a coarse anchor beats
/// dropping a whole store. Its subscription models are usually absent from
/// the pricing catalog: tokens always count, dollars stay 0 with the ⚠ marker.
fn antigravity_data() -> FileData {
    let mut data = FileData::default();
    let cutoff = SystemTime::now() - std::time::Duration::from_secs(31 * 86_400);
    let base_dirs = antigravity_base_dirs();
    let mut summary_cache: HashMap<PathBuf, HashMap<String, DateTime<Utc>>> = HashMap::new();
    for db in antigravity_db_files(&base_dirs) {
        let conv_dir = db.parent().unwrap_or_else(|| Path::new(""));
        let days = summary_cache
            .entry(conv_dir.to_path_buf())
            .or_insert_with(|| antigravity_summary_days(conv_dir));
        let Some((freshest, _)) = db_and_wal_stamp(&db) else { continue };
        let db_mtime = fs::metadata(&db)
            .and_then(|m| m.modified())
            .unwrap_or(freshest);
        if freshest < cutoff {
            continue;
        }
        let conv_id = db.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        // Fallback when a row has no event time of its own.
        let fallback_anchor = days
            .get(&conv_id)
            .copied()
            .or_else(|| {
                db_mtime
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .ok()
                    .and_then(|d| DateTime::from_timestamp_millis(d.as_millis() as i64))
            })
            .unwrap_or_else(Utc::now);
        let file_data = cached_parse(&db, "antigravity", || {
                let conn = rusqlite::Connection::open_with_flags(
                    &db,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .ok()?;
                // A live writer can hold the db exclusively; zero wait
                // keeps a refresh fast instead of blocking on the IDE.
                let _ = conn.busy_timeout(std::time::Duration::ZERO);
                // Per-event wall-clock times live in `steps.metadata`
                // (field 1 = Timestamp); the step's field 20 names the gen
                // row it belongs to, which is the only exact correlation
                // (steps.idx is NOT the gen idx on real data). A missing
                // table means the anchor falls back per row.
                let mut gen_ts: BTreeMap<i64, i64> = BTreeMap::new();
                if let Ok(mut stmt) = conn.prepare("SELECT metadata FROM steps") {
                    if let Ok(mut rows) = stmt.query([]) {
                        while let Ok(Some(row)) = rows.next() {
                            let Ok(md) = row.get::<_, Vec<u8>>(0) else {
                                break;
                            };
                            if md.len() > MAX_ANTIGRAVITY_STEP_BYTES {
                                continue;
                            }
                            if let (Some(gen_idx), Some(secs)) = (
                                antigravity_gen_idx_from_step(&md),
                                antigravity_ts_from_step(&md),
                            ) {
                                gen_ts.insert(gen_idx, secs);
                            }
                        }
                    }
                }
                let mut stmt = conn
                    .prepare(
                        "SELECT idx, data FROM gen_metadata \
                         WHERE length(data) <= 1048576 ORDER BY idx",
                    )
                    .ok()?;
                let mut rows = stmt.query([]).ok()?;
                let mut d = FileData::default();
                while let Ok(Some(row)) = rows.next() {
                    let (Ok(idx), Ok(blob)) = (row.get::<_, i64>(0), row.get::<_, Vec<u8>>(1))
                    else {
                        break;
                    };
                    let Some(call) = decode_antigravity_call(&blob) else { continue };
                    if antigravity_is_ledger_row(&call) {
                        continue;
                    }
                    let (u, tokens) = antigravity_usage(&call);
                    if tokens <= 0.0 {
                        continue;
                    }
                    let at = call
                        .ts
                        .or_else(|| antigravity_gen_ts(&gen_ts, idx))
                        .and_then(|secs| DateTime::from_timestamp(secs, 0))
                        .unwrap_or(fallback_anchor);
                    // probe_lookup (not bare pricing::lookup): the question
                    // must be recorded so a catalog refresh re-prices an
                    // unchanged conversation db via probes_still_vouch.
                    let model = antigravity_model_label(&call)
                        .unwrap_or_else(|| "unknown".to_string());
                    let priced = probe_lookup("antigravity", &model, at.timestamp_millis());
                    match priced.price {
                        Some(p) => {
                            add_event_est(
                                &mut d,
                                at,
                                &model,
                                pricing::request_cost(&p, &u, true),
                                tokens,
                                priced.estimated,
                            );
                        }
                        None => note_unpriced(&mut d, at, &model, tokens),
                    }
                }
                Some(d)
            });
            merge_data(&mut data, file_data);
    }
    data
}

pub fn collect(cursor_csv: Option<String>) -> Vec<ProviderSpend> {
    collect_daily(cursor_csv).0
}

pub fn collect_daily(cursor_csv: Option<String>) -> (Vec<ProviderSpend>, Vec<ProviderDays>) {
    collect_daily_inner(cursor_csv, true)
}

/// Fast local-only spend scan: loads cached pricing catalogs from disk and
/// never waits on network refreshes (`pricing::ensure_fresh()`).
pub fn collect_local_daily(cursor_csv: Option<String>) -> (Vec<ProviderSpend>, Vec<ProviderDays>) {
    collect_daily_inner(cursor_csv, false)
}

fn collect_daily_inner(
    cursor_csv: Option<String>,
    refresh_pricing: bool,
) -> (Vec<ProviderSpend>, Vec<ProviderDays>) {
    let generation_before = pricing::generation();
    if refresh_pricing {
        pricing::ensure_fresh();
    } else {
        pricing::ensure_loaded();
    }
    let ingested = pricing::generation() != generation_before;

    load_persisted_cache();
    // Forward-only price maintenance, in this order: a corrections bump from
    // an app update, then a catalog ingest from this refresh. Each appends
    // observations at "now", so events already priced keep their old pins.
    if CORRECTIONS_PENDING.swap(false, std::sync::atomic::Ordering::Relaxed) {
        record_observations("correction");
    }
    if ingested {
        record_observations("catalog");
    }
    if let Ok(mut t) = touched().lock() {
        t.clear();
    }

    // Wave 1: independent local ledger/log scanners run concurrently; each
    // worker drains its thread-local diagnostics so the main thread merges
    // them in a deterministic order.
    let (
        (zcode_scan, zcode_diag),
        ((pi_claude, pi_codex), pi_diag),
        (cc, cc_diag),
        (antigravity_data, agy_diag),
        (hermes_rows, hermes_diag),
        (dsh_local, dsh_diag),
        (
            (copilot_sp, devin_sp, qwen_sp, workbuddy_cn, workbuddy_ai_sp, codebuddy_cli_sp, codebuddy_ide_sp, minimax_v2, gemini_local),
            misc_diag,
        ),
    ) = std::thread::scope(|scope| {
        let zcode_h = scope.spawn(|| with_thread_diagnostics(zcode));
        let pi_h = scope.spawn(|| with_thread_diagnostics(pi));
        let cc_h = scope.spawn(|| with_thread_diagnostics(ccswitch_db_data));
        let agy_h = scope.spawn(|| with_thread_diagnostics(antigravity_data));
        let hermes_h = scope.spawn(|| with_thread_diagnostics(hermes));
        let dsh_h = scope.spawn(|| with_thread_diagnostics(dsh_data));
        let misc_h = scope.spawn(|| {
            with_thread_diagnostics(|| {
                (
                    sources::copilot::spend(),
                    devin(),
                    qwen(),
                    local_token_logs_data(&[workbuddy_data_root("workbuddy").join("projects")]),
                    workbuddy_ai_tokens(),
                    codebuddy_cli_tokens(),
                    codebuddy_ide_tokens(),
                    minimax_agent_v2_data(),
                    gemini(),
                )
            })
        });
        (
            zcode_h.join().expect("zcode spend thread"),
            pi_h.join().expect("pi spend thread"),
            cc_h.join().expect("cc-switch spend thread"),
            agy_h.join().expect("antigravity spend thread"),
            hermes_h.join().expect("hermes spend thread"),
            dsh_h.join().expect("dsh spend thread"),
            misc_h.join().expect("misc spend thread"),
        )
    });
    for diag in [zcode_diag, pi_diag, cc_diag, agy_diag, hermes_diag, dsh_diag, misc_diag] {
        merge_raw_diagnostics(diag);
    }

    // cc-switch's pi rows don't name the account pi drove, so they fold
    // onto the Claude card (pi's dominant target). Where cc-switch covers
    // a pi day it owns it outright — Pane's own pi scan yields those days
    // on both destination cards, or they'd count twice.
    let (pi_claude, pi_codex) = compose_pi_days(pi_claude, pi_codex, cc.pi);
    let cc_claude_days = day_set(&cc.claude);

    // Wave 2: scanners that consume wave 1's cc-switch / pi buckets run in
    // parallel with no shared mutable state.
    let (
        ((claude_sp, mut minimax_extra, qwen_via_claude, mut kimi_routed), claude_diag),
        ((extra_claude_spends, mm2, qw2, km2), extra_claude_diag),
        ((opencode_sp, mut aihubmix_data), opencode_diag),
        ((codex_sp, kimi_via_codex), codex_diag),
        ((extra_codex_spends, kimi_via_extra_codex), extra_codex_diag),
        (grok_sp, grok_diag),
    ) = std::thread::scope(|scope| {
        let cc_claude = cc.claude;
        let cc_opencode = cc.opencode;
        let cc_codex = cc.codex;
        let cc_grok = cc.grok;
        let claude_h = scope.spawn(|| {
            with_thread_diagnostics(|| claude(pi_claude, cc_claude, &cc_claude_days))
        });
        let extra_claude_h = scope.spawn(|| with_thread_diagnostics(claude_extra_accounts));
        let opencode_h = scope.spawn(|| with_thread_diagnostics(|| opencode(cc_opencode)));
        let codex_h = scope.spawn(|| with_thread_diagnostics(|| codex(pi_codex, cc_codex)));
        let extra_codex_h = scope.spawn(|| with_thread_diagnostics(codex_extra_accounts));
        let grok_h = scope.spawn(|| with_thread_diagnostics(|| grok(cc_grok)));
        (
            claude_h.join().expect("claude spend thread"),
            extra_claude_h.join().expect("claude extra spend thread"),
            opencode_h.join().expect("opencode spend thread"),
            codex_h.join().expect("codex spend thread"),
            extra_codex_h.join().expect("codex extra spend thread"),
            grok_h.join().expect("grok spend thread"),
        )
    });
    for diag in [claude_diag, extra_claude_diag, opencode_diag, codex_diag, extra_codex_diag, grok_diag] {
        merge_raw_diagnostics(diag);
    }

    // Extra Claude accounts: own spend cards, with their MiniMax/qwen/Kimi-
    // routed rows folded into the same destinations as the default account's.
    merge_data(&mut minimax_extra, mm2);
    let mut qwen_via_claude = qwen_via_claude;
    merge_data(&mut qwen_via_claude, qw2);
    merge_data(&mut kimi_routed, km2);
    // Hermes rows going to an existing slice merge into it (MiniMax via the
    // extra-data path); the rest become their own spend entries.
    let mut hermes_rest = Vec::new();
    for (id, name, data) in hermes_rows {
        if id == "minimax" {
            merge_data(&mut minimax_extra, data);
        } else {
            hermes_rest.push(build_spend(id, name, data));
        }
    }
    merge_data(&mut aihubmix_data, qwen_via_claude);
    let aihubmix_sp = build_spend("aihubmix", "AihubMix", aihubmix_data);
    merge_data(&mut kimi_routed, kimi_via_codex);
    merge_data(&mut kimi_routed, kimi_via_extra_codex);
    // ZCode bills through other providers too. Rows whose endpoint maps to
    // a Pane family move to that card; MiniMax already has a card (its own
    // scan), the rest get theirs. The ZCode card keeps only the residual.
    let mut zcode_routed_spends = Vec::new();
    for (id, data) in zcode_scan.routed {
        if id == "minimax" {
            merge_data(&mut minimax_extra, data);
            continue;
        }
        let name = provider_catalog::provider_definition(&id)
            .map(|d| d.display_name)
            .unwrap_or(id.as_str())
            .to_string();
        zcode_routed_spends.push(build_spend(id, name, data));
    }
    let zcode_sp = build_spend("zcode", "ZCode", zcode_scan.residual);
    // cc-switch's Kimi/WorkBuddy/Antigravity session imports cover days Pane's
    // own scans do not; merging only the missing days keeps one count per turn.
    let kimi_cc = {
        let mut data = kimi_routed;
        merge_missing_days(&mut data, cc.kimi);
        data
    };
    let mut workbuddy_cn = workbuddy_cn;
    merge_missing_days(&mut workbuddy_cn, cc.workbuddy);
    let mut antigravity_data = antigravity_data;
    merge_missing_days(&mut antigravity_data, cc.agy);
    let mut list = vec![
        claude_sp,
        codex_sp,
        copilot_sp,
        grok_sp,
        opencode_sp,
        aihubmix_sp,
        devin_sp,
        minimax(minimax_extra),
        kimi(kimi_cc),
        qwen_sp,
        build_spend("workbuddy", "WorkBuddy", workbuddy_cn),
        workbuddy_ai_sp,
        codebuddy_cli_sp,
        codebuddy_ide_sp,
        zcode_sp,
        build_spend("antigravity", "Antigravity", antigravity_data),
    ];
    list.extend(zcode_routed_spends);
    // cc-switch-only tools get their own cards (empty scans are filtered
    // out by has_data at the end). mcode: cc-switch's proxy ledger is
    // primary; the CLI's own v2 store backfills days the proxy never saw
    // (it records the same turns — verified ~910M vs cc's 913M — so days
    // cc owns are dropped from the backfill to avoid double counting).
    let mut mcode_data = cc.mcode;
    merge_missing_days(&mut mcode_data, minimax_v2);
    list.push(build_spend("mcode", "MiniMax Code", mcode_data));
    // Qoder CN / Trae CN bill in credits, which cannot be converted into
    // tokens or dollars honestly — they are surfaced by the spend panel as a
    // separate credits list (fetch_credit_extras), never blended into these
    // totals.
    // cc-switch proxy rows own the days they saw; the CLI's own chat logs
    // backfill only the missing days (same rule as mcode), so the same turn
    // cannot be counted twice.
    let mut gemini_data = cc.gemini;
    merge_missing_days(&mut gemini_data, gemini_local);
    list.push(build_spend("gemini", "Gemini", gemini_data));
    list.push(build_spend("claude-desktop", "Claude Desktop", cc.claude_desktop));
    // Same rule for the harnesses cc-switch started importing in 2026-11:
    // its session-log rows backfill only the days Pane's own scan missed, so
    // a turn the two sides both saw is still counted once.
    let mut dsh_data = dsh_local;
    merge_missing_days(&mut dsh_data, cc.dsh);
    list.push(build_spend("dsh", "DeepSeek Harness", dsh_data));
    list.extend(extra_claude_spends);
    list.extend(extra_codex_spends);
    list.extend(hermes_rest);
    if let Some(csv) = cursor_csv {
        list.push(cursor_from_csv(&csv));
    }
    // Local spend is objective historical fact and must never be dropped just
    // because a provider's quota card lives in `removedProviders`. Only an
    // explicit deleteKeepUsage = false invokes remove_family_history.
    // Models nothing prices yet (new slugs ship often): flag the catalog
    // to look for updates hourly instead of daily.
    if list.iter().any(|sp| sp.unpriced > 0) {
        pricing::note_unpriced();
    }
    save_persisted_cache();
    publish_diagnostics();
    let daily = list.iter_mut().map(|sp| ProviderDays {
        id: sp.id.clone(),
        name: sp.name.clone(),
        days: std::mem::take(&mut sp.days),
        estimated: std::mem::take(&mut sp.estimated_cells),
    }).collect();
    (list.into_iter().filter(ProviderSpend::has_data).collect(), daily)
}
