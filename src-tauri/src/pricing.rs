//! Live model pricing — a port of the Mac app's ModelPricingStore.
//!
//! Three sources, most-authoritative first at lookup time:
//!   1. Robin's pricing supplement (Cursor-native models, fast multipliers,
//!      alias regexes mapping log slugs to canonical keys) — updates land
//!      without an app release.
//!   2. LiteLLM's model_prices catalog (USD per token — converted here).
//!   3. models.dev (USD per million; exact-match only — fuzzy-matching a
//!      reseller rate would fabricate dollars).
//!
//! Each source is cached at %APPDATA%\Pane\pricing\ and refreshed at
//! most every 24h (30-minute retry after a failure) with ETag revalidation.
//! `lookup()` never touches the network; `ensure_fresh()` runs on the spend
//! engine's blocking thread. The old hardcoded prices in spend.rs remain
//! the last-resort fallback when a model is missing everywhere.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::providers;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    /// Rates for requests whose prompt crosses 200k tokens — 1M-context
    /// models bill the whole request at a higher tier. None = no tier.
    pub input_200k: Option<f64>,
    pub output_200k: Option<f64>,
    pub cache_read_200k: Option<f64>,
    pub cache_write_200k: Option<f64>,
    /// Explicit 1-hour cache-write rates; absent, 1h writes bill at
    /// twice the (tier-selected) input rate.
    pub cache_write_1h: Option<f64>,
    pub cache_write_1h_200k: Option<f64>,
}

impl Price {
    /// A price with no long-context tier and no explicit 1h rate — what
    /// models.dev, the supplement, and the static fallbacks provide.
    pub fn flat(input: f64, output: f64, cache_read: f64, cache_write: f64) -> Self {
        Price {
            input,
            output,
            cache_read,
            cache_write,
            input_200k: None,
            output_200k: None,
            cache_read_200k: None,
            cache_write_200k: None,
            cache_write_1h: None,
            cache_write_1h_200k: None,
        }
    }
}

/// One request's token counts, cache writes split by lifetime.
pub struct Usage {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
}

/// Dollar cost of one request. Vendors bill the *whole* request (output
/// included) at the >200k tier once the prompt — everything except output —
/// crosses 200k tokens; aggregated sources (Cursor's CSV) opt out because
/// their rows don't preserve request boundaries. 1-hour cache writes bill
/// at twice the tier-selected input rate unless the catalog carries an
/// explicit rate.
pub fn request_cost(p: &Price, u: &Usage, apply_long_context: bool) -> f64 {
    request_cost_at(p, u, if apply_long_context { 200_000.0 } else { f64::INFINITY })
}

/// Like `request_cost`, with an explicit long-context threshold — the tier
/// boundary is vendor-specific (Anthropic switches at 200k prompt tokens,
/// OpenAI's Codex models at 272k).
pub fn request_cost_at(p: &Price, u: &Usage, threshold: f64) -> f64 {
    let prompt = u.input + u.cache_read + u.cache_write_5m + u.cache_write_1h;
    let long = prompt > threshold;
    let pick = |base: f64, above: Option<f64>| if long { above.unwrap_or(base) } else { base };
    let input = pick(p.input, p.input_200k);
    let w1h = if long {
        p.cache_write_1h_200k
            .or(p.input_200k.map(|i| i * 2.0))
            .unwrap_or_else(|| p.cache_write_1h.unwrap_or(p.input * 2.0))
    } else {
        p.cache_write_1h.unwrap_or(p.input * 2.0)
    };
    (u.input * input
        + u.output * pick(p.output, p.output_200k)
        + u.cache_read * pick(p.cache_read, p.cache_read_200k)
        + u.cache_write_5m * pick(p.cache_write, p.cache_write_200k)
        + u.cache_write_1h * w1h)
        / 1e6
}

/// The supplement's fast multiplier for a model, 1.0 when none is
/// published — a fast-flagged request without data bills at standard
/// rates rather than a guessed premium (Mac behavior).
pub fn fast_multiplier(model: &str) -> f64 {
    let s = store().lock().unwrap_or_else(|e| e.into_inner());
    s.fast_multipliers.get(model).copied().unwrap_or(1.0)
}

/// One owner for provider service-tier pricing. `dated` is the normalized
/// Codex model name; `rate_model` is the model key used by the live catalog.
pub(crate) fn priority_multiplier_with(
    dated: &str,
    rate_model: &str,
    supplement: impl FnOnce() -> f64,
) -> f64 {
    let lower = rate_model.to_ascii_lowercase();
    if lower.contains("kimi") || lower.contains("moonshot") {
        return 1.0;
    }
    match dated {
        "gpt-5.5" | "gpt-5.5-pro" => 2.5,
        "gpt-5.4" | "gpt-5.4-pro" | "gpt-5.6-sol" | "gpt-5.6-terra" | "gpt-5.6-luna" => 2.0,
        _ => {
            let multiplier = supplement();
            if multiplier == 1.0 { 2.0 } else { multiplier }
        }
    }
}

const SOURCES: [(&str, &str); 3] = [
    (
        "litellm",
        "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json",
    ),
    ("modelsdev", "https://models.dev/api.json"),
    (
        "supplement",
        "https://robinebers.github.io/openusage/pricing_supplement.json",
    ),
];
const REFRESH_MS: i64 = 24 * 3600 * 1000;
const RETRY_MS: i64 = 30 * 60 * 1000;
/// The catalogs are third-party feeds; a compromised one must not be able
/// to fill memory (and then the disk cache) with an arbitrarily large
/// response. Largest legitimate source today is LiteLLM at ~3 MB — 32 MB
/// leaves room to grow while still bounding the damage.
const MAX_CATALOG_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct ModelsdevTrust {
    owners: std::collections::HashSet<String>,
    resellers: std::collections::HashSet<String>,
}

/// Official first-party providers in models.dev. Its entries carry no owner
/// field (232 providers, verified), so Pane maintains the list. Unknown
/// providers stay at tier 2 and explicit resellers drop to tier 1.
const MODELSDEV_OWNERS: &[&str] = &[
    "anthropic",
    "openai",
    "google",
    "google-vertex",
    "azure",
    "amazon",
    "meta",
    "mistralai",
    "cohere",
    "ai21",
    "xai",
    "deepseek",
    "moonshotai",
    "zhipuai",
    "zai",
    "alibaba",
    "minimax",
    "stepfun",
    "volcengine",
    "bytedance",
    "baidu",
    "tencent",
    "nvidia",
    "microsoft",
];

impl Default for ModelsdevTrust {
    fn default() -> Self {
        Self {
            owners: MODELSDEV_OWNERS.iter().map(|name| name.to_string()).collect(),
            resellers: std::collections::HashSet::new(),
        }
    }
}

impl ModelsdevTrust {
    fn tier(&self, provider: &str) -> u8 {
        let key = provider.to_ascii_lowercase();
        if self.owners.contains(&key) {
            3
        } else if self.resellers.contains(&key) {
            1
        } else {
            2
        }
    }
}

#[derive(Default)]
struct Store {
    litellm: HashMap<String, Price>,
    modelsdev: HashMap<String, Price>,
    supplement: HashMap<String, Price>,
    modelsdev_trust: ModelsdevTrust,
    fast_multipliers: HashMap<String, f64>,
    alias_rules: Vec<(regex::Regex, String)>,
    memo: HashMap<String, Option<Price>>,
    loaded_from_disk: bool,
}

fn store() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Set when the spend engine met models no catalog prices — sources are
/// then retried hourly instead of daily, so a newly shipped model (e.g. a
/// fresh Cursor slug) prices as soon as the supplement learns it.
static UNPRICED_HINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Bumped whenever a source ingests a new document; spend's per-file cache
/// keys on it so already-parsed logs re-price under the new catalog.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// When the live catalog last changed (a successful non-304 ingest). Scan-time
/// first sightings of a model are recorded at this moment, not at `now`, so a
/// whole refresh observes one price instant. 0 = derive from state.json.
static LAST_INGEST_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

pub fn note_unpriced() {
    UNPRICED_HINT.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Moment the live catalog was last observed to change. First sightings use
/// it as `observed_at`; when it is unknown (fresh install, catalogs already
/// cached), the newest `fetchedAt` in state.json stands in, then wall clock.
pub fn catalog_epoch_ms() -> i64 {
    let set = LAST_INGEST_MS.load(std::sync::atomic::Ordering::Relaxed);
    if set > 0 {
        return set;
    }
    let fetched = load_state()
        .as_object()
        .map(|sources| {
            sources
                .values()
                .filter_map(|v| v.get("fetchedAt").and_then(Value::as_i64))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let epoch = if fetched > 0 { fetched } else { now_ms() };
    let _ = LAST_INGEST_MS.compare_exchange(
        0,
        epoch,
        std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed,
    );
    LAST_INGEST_MS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Test/boot seam: pin the catalog epoch (0 = derive from state.json again).
pub fn set_catalog_epoch_ms(ms: i64) {
    LAST_INGEST_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// Bump whenever the baked-in pricing behavior changes (stale-catalog
/// corrections, builtin fallbacks, long-context tables): the persisted
/// spend cache holds pre-priced totals, and only the catalog *files* are
/// fingerprinted below — an app update that reprices the same files would
/// otherwise leave history at the old dollars until upstream happens to
/// rewrite a catalog.
const CORRECTIONS_REV: u32 = 16; // 16: gemini-4-argon baked card (2026-12-01 aware)
                                  // 15: Tencent Hy3 / Hy4 preview official prices

/// The corrections revision on its own — the spend cache treats a changed
/// revision as a hard discard (the *code* that prices changed), while a
/// changed catalog file only re-prices files whose recorded price probes
/// no longer replay identically.
///
/// Bump this whenever baked rates *or* spend.rs's own pricing tables change
/// (`claude_price`, `codex_price`, `grok_price`, `codex_long_context`,
/// `priority_multiplier_with` hardcoded arms, `codex_no_cache_discount`,
/// `request_cost` thresholds). Probes only witness catalog lookups — they
/// cannot vouch for that code. A forgotten bump used to get papered over
/// within a day by catalog-stamp churn; it now leaves stale dollars until
/// the next bump.
///
/// Parser-logic changes (`claude_line`, `codex_line`, `pi_line`, token
/// field spellings, dedup rules) bump `PERSIST_VERSION` in spend.rs
/// instead — probes cannot see those either.
pub fn corrections_rev() -> u32 {
    CORRECTIONS_REV
}
/// The live OpenUsage supplement is ~105 alias rules (Daybreak, Cursor
/// Router prose names, GPT-5.3–5.6 effort slugs). 64 silently dropped
/// everything after `gpt-5.2`. Per-rule caps below still bound memory.
const MAX_ALIAS_RULES: usize = 256;

/// Stable fingerprint of the effective pricing inputs: the on-disk catalog
/// files plus this binary's corrections revision. The persistent spend
/// cache stores costs priced under a specific catalog set; when the stamp
/// changes (a refresh rewrote a catalog, or an update shipped changed baked
/// pricing) the cache revalidates each file's recorded price probes and
/// re-parses only the files whose prices actually moved — never serving
/// stale dollars, never re-reading gigabytes because a catalog mtime ticked.
pub fn catalog_stamp() -> String {
    let files = SOURCES
        .iter()
        .map(|(source, _)| {
            let path = dir().join(format!("{source}.json"));
            match std::fs::metadata(&path) {
                Ok(m) => {
                    let ms = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    format!("{source}:{ms}:{}", m.len())
                }
                Err(_) => format!("{source}:absent"),
            }
        })
        .collect::<Vec<_>>()
        .join("|");
    format!("{files}|corrections:{CORRECTIONS_REV}")
}

fn dir() -> PathBuf {
    providers::config_dir().join("pricing")
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// Parsing (each source's shape → HashMap<model, Price> per million tokens)
// ---------------------------------------------------------------------------

fn parse_litellm(doc: &Value) -> HashMap<String, Price> {
    let mut out = HashMap::new();
    let Some(obj) = doc.as_object() else { return out };
    for (model, entry) in obj {
        let per_tok = |key: &str| entry.get(key).and_then(Value::as_f64);
        let (Some(input), Some(output)) =
            (per_tok("input_cost_per_token"), per_tok("output_cost_per_token"))
        else {
            continue;
        };
        let per_m = |key: &str| per_tok(key).map(|v| v * 1e6);
        out.insert(
            normalize_model_key(model),
            Price {
                input: input * 1e6,
                output: output * 1e6,
                cache_read: per_m("cache_read_input_token_cost").unwrap_or(input * 1e6),
                cache_write: per_m("cache_creation_input_token_cost").unwrap_or(input * 1e6),
                input_200k: per_m("input_cost_per_token_above_200k_tokens"),
                output_200k: per_m("output_cost_per_token_above_200k_tokens"),
                cache_read_200k: per_m("cache_read_input_token_cost_above_200k_tokens"),
                cache_write_200k: per_m("cache_creation_input_token_cost_above_200k_tokens"),
                cache_write_1h: per_m("cache_creation_input_token_cost_above_1hr"),
                cache_write_1h_200k: per_m("cache_creation_input_token_cost_above_1hr_above_200k_tokens"),
            },
        );
    }
    out
}

fn parse_modelsdev(doc: &Value, trust: &ModelsdevTrust) -> HashMap<String, Price> {
    // models.dev repeats ids across resellers with varying completeness.
    // Arbitration is (trust, score): an official owner remains above a more
    // complete reseller, and an explicit reseller stays below unknown
    // providers. Equal ranks keep the first entry.
    let mut out: HashMap<String, (Price, u8, u8)> = HashMap::new();
    let Some(providers) = doc.as_object() else { return HashMap::new() };
    for (provider_key, provider) in providers {
        let tier = trust.tier(provider_key);
        let Some(models) = provider.get("models").and_then(Value::as_object) else { continue };
        for (id, m) in models {
            let Some(cost) = m.get("cost") else { continue };
            let get = |key: &str| cost.get(key).and_then(Value::as_f64);
            let (Some(input), Some(output)) = (get("input"), get("output")) else { continue };
            let score =
                get("cache_read").is_some() as u8 + get("cache_write").is_some() as u8;
            let price = Price::flat(
                input,
                output,
                get("cache_read").unwrap_or(input),
                get("cache_write").unwrap_or(input),
            );
            match out.entry(id.clone()) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert((price, tier, score));
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let current = e.get();
                    if (tier, score) > (current.1, current.2) {
                        e.insert((price, tier, score));
                    }
                }
            }
        }
    }
    out.into_iter().map(|(k, (p, _, _))| (k, p)).collect()
}

fn apply_supplement(store: &mut Store, doc: &Value) {
    store.supplement.clear();
    store.fast_multipliers.clear();
    store.alias_rules.clear();
    store.modelsdev_trust = ModelsdevTrust::default();
    // An optional supplement key can add resellers or override the baked
    // owner list; absence keeps the default tiers.
    if let Some(trust) = doc.get("modelsdev_trust") {
        store.modelsdev_trust.owners.clear();
        let cap = 64;
        let mut read = |key: &str| -> std::collections::HashSet<String> {
            trust
                .get(key)
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(Value::as_str)
                        .filter(|row| !row.trim().is_empty())
                        .take(cap)
                        .map(|row| row.trim().to_ascii_lowercase())
                        .collect()
                })
                .unwrap_or_default()
        };
        store.modelsdev_trust.owners = read("owners");
        store.modelsdev_trust.resellers = read("resellers");
    }
    if let Some(pricing) = doc.get("pricing").and_then(Value::as_object) {
        for (model, entry) in pricing {
            let get = |key: &str| entry.get(key).and_then(Value::as_f64);
            let (Some(input), Some(output)) =
                (get("input_per_million"), get("output_per_million"))
            else {
                continue;
            };
            store.supplement.insert(
                normalize_model_key(model),
                Price::flat(
                    input,
                    output,
                    get("cache_read_per_million").unwrap_or(input),
                    get("cache_write_per_million").unwrap_or(input),
                ),
            );
        }
    }
    correct_stale_supplement(&mut store.supplement);
    if let Some(mults) = doc.get("fast_multipliers").and_then(Value::as_object) {
        for (model, v) in mults {
            if let Some(m) = v.as_f64() {
                store.fast_multipliers.insert(normalize_model_key(model), m);
            }
        }
    }
    // 2026-07-31: OpenAI cut gpt-5.6-terra/-luna prices and both public
    // catalogs (and the supplement, which outranks them here) still carry
    // launch pricing. Correct ONLY the exact known-stale values — a
    // self-retiring override: the moment the supplement publishes any new
    // number for these models, its data wins again untouched. Remove this
    // whole function once upstream catches up.
    fn correct_stale_supplement(supplement: &mut HashMap<String, Price>) {
        let corrections: [(&str, f64, Price); 2] = [
            ("gpt-5.6-terra", 2.5, Price::flat(2.0, 12.0, 0.2, 2.5)),
            ("gpt-5.6-luna", 1.0, Price::flat(0.2, 1.2, 0.02, 0.25)),
        ];
        for (model, stale_input, corrected) in corrections {
            if let Some(p) = supplement.get_mut(model) {
                if (p.input - stale_input).abs() < 1e-9 {
                    *p = corrected;
                }
            }
        }
    }

    // The supplement is fetched from a third-party URL, so cap what it can
    // feed us: at most MAX_ALIAS_RULES of at most 256 chars each, compiled
    // with a bounded size. (Rust's regex engine is linear-time by design,
    // so ReDoS-style backtracking blowups aren't possible; the caps bound
    // memory and compile cost.)
    if let Some(rules) = doc.get("alias_rules").and_then(Value::as_array) {
        for rule in rules.iter().take(MAX_ALIAS_RULES) {
            let (Some(pattern), Some(canonical)) = (
                rule.get("pattern").and_then(Value::as_str),
                rule.get("canonical").and_then(Value::as_str),
            ) else {
                continue;
            };
            if pattern.len() > 256 || canonical.len() > 128 {
                continue;
            }
            if let Ok(re) = regex::RegexBuilder::new(pattern)
                .size_limit(1 << 20)
                // Third-party alias rules meet logs whose casing varies by
                // vendor; the folded-key rule applies to matchers too.
                .case_insensitive(true)
                .build()
            {
                store.alias_rules.push((re, normalize_model_key(&canonical)));
            }
        }
    }
}

fn ingest(store: &mut Store, source: &str, doc: &Value) {
    match source {
        "litellm" => store.litellm = parse_litellm(doc),
        "modelsdev" => store.modelsdev = parse_modelsdev(doc, &store.modelsdev_trust),
        "supplement" => {
            let before = store.modelsdev_trust.clone();
            apply_supplement(store, doc);
            if before != store.modelsdev_trust {
                // The cached models.dev document is still valid; only the
                // arbitration changed. Reparse it now instead of waiting for
                // the 24h refresh, then invalidate memo + spend caches.
                if let Ok(raw) = std::fs::read_to_string(dir().join("modelsdev.json")) {
                    if let Ok(doc) = serde_json::from_str::<Value>(&raw) {
                        store.modelsdev = parse_modelsdev(&doc, &store.modelsdev_trust);
                    }
                }
                GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                LAST_INGEST_MS.store(
                    chrono::Utc::now().timestamp_millis(),
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
        }
        _ => {}
    }
    store.memo.clear();
}

// ---------------------------------------------------------------------------
// Disk cache + refresh
// ---------------------------------------------------------------------------

fn load_state() -> Value {
    std::fs::read_to_string(dir().join("state.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}))
}

fn save_state(state: &Value) {
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(dir().join("state.json"), state.to_string());
}

fn load_from_disk(store: &mut Store) {
    for (source, _) in SOURCES {
        if let Ok(raw) = std::fs::read_to_string(dir().join(format!("{source}.json"))) {
            if let Ok(doc) = serde_json::from_str::<Value>(&raw) {
                ingest(store, source, &doc);
            }
        }
    }
    store.loaded_from_disk = true;
}

/// Ensures disk-cached catalogs are loaded into memory without touching the
/// network. Used by fast local spend scans decoupled from `ensure_fresh()`.
pub fn ensure_loaded() {
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    if !s.loaded_from_disk {
        load_from_disk(&mut s);
    }
}

/// Refreshes stale sources (blocking; called from the spend engine's
/// blocking thread). Network failures leave the cached/parsed data in place.
pub fn ensure_fresh() {
    ensure_loaded();

    // Boot grace: a successful catalog download changes catalog_stamp(),
    // which discards the whole persisted spend cache and re-parses every
    // session log (gigabytes on long-lived installs). With autostart, the
    // daily refresh was landing exactly at Windows login — the one moment
    // the disk is already saturated. Serve yesterday's copy of any catalog
    // already on disk and refresh once the boot storm has passed; prices
    // are at most a day + grace stale. Gated per source: a catalog with no
    // file yet (first run, or a feed this machine can never reach) still
    // fetches immediately — no prices at all is worse, and one dead feed
    // must not disable the deferral for the others.
    static FIRST_CALL: OnceLock<std::time::Instant> = OnceLock::new();
    const BOOT_GRACE: std::time::Duration = std::time::Duration::from_secs(10 * 60);
    let in_grace =
        FIRST_CALL.get_or_init(std::time::Instant::now).elapsed() < BOOT_GRACE;

    let mut state = load_state();
    let now = now_ms();
    let refresh_ms = if UNPRICED_HINT.load(std::sync::atomic::Ordering::Relaxed) {
        3_600_000 // unpriced models seen: look for catalog updates hourly
    } else {
        REFRESH_MS
    };
    for (source, url) in SOURCES {
        let entry = state.get(source).cloned().unwrap_or_else(|| json!({}));
        let fetched_at = entry.get("fetchedAt").and_then(Value::as_i64).unwrap_or(0);
        let failed_at = entry.get("failedAt").and_then(Value::as_i64).unwrap_or(0);
        let due = now - fetched_at > refresh_ms && now - failed_at > RETRY_MS;
        if !due {
            continue;
        }
        if in_grace && dir().join(format!("{source}.json")).exists() {
            continue;
        }
        let etag = entry.get("etag").and_then(Value::as_str).unwrap_or("").to_string();

        let result = tauri::async_runtime::block_on(async {
            let mut req = providers::http().get(url);
            if !etag.is_empty() {
                req = req.header("If-None-Match", etag.clone());
            }
            let mut resp = req.send().await.map_err(|e| e.to_string())?;
            let status = resp.status().as_u16();
            if status == 304 {
                return Ok((304u16, String::new(), String::new()));
            }
            if !(200..300).contains(&status) {
                return Err(format!("HTTP {status}"));
            }
            let new_etag = resp
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            // Read with a hard byte cap instead of resp.text() — the
            // declared Content-Length check alone wouldn't bound a
            // chunked/lying response.
            if resp.content_length().is_some_and(|l| l as usize > MAX_CATALOG_BYTES) {
                return Err("catalog larger than the size cap".into());
            }
            let mut bytes: Vec<u8> = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
                if bytes.len() + chunk.len() > MAX_CATALOG_BYTES {
                    return Err("catalog larger than the size cap".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            let body = String::from_utf8(bytes).map_err(|e| e.to_string())?;
            Ok((status, body, new_etag))
        });

        match result {
            Ok((304, _, _)) => {
                state[source] = json!({ "etag": etag, "fetchedAt": now, "failedAt": 0 });
            }
            Ok((_, body, new_etag)) => match serde_json::from_str::<Value>(&body) {
                Ok(doc) => {
                    let _ = std::fs::create_dir_all(dir());
                    let _ = std::fs::write(dir().join(format!("{source}.json")), &body);
                    ingest(&mut store().lock().unwrap_or_else(|e| e.into_inner()), source, &doc);
                    state[source] = json!({ "etag": new_etag, "fetchedAt": now, "failedAt": 0 });
                    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    LAST_INGEST_MS.store(now, std::sync::atomic::Ordering::Relaxed);
                    UNPRICED_HINT.store(false, std::sync::atomic::Ordering::Relaxed);
                    eprintln!("[pane] pricing: refreshed {source}");
                }
                Err(e) => {
                    eprintln!("[pane] pricing: {source} parse failed ({e})");
                    state[source] = json!({ "etag": etag, "fetchedAt": fetched_at, "failedAt": now });
                }
            },
            Err(e) => {
                eprintln!("[pane] pricing: {source} fetch failed ({e})");
                state[source] = json!({ "etag": etag, "fetchedAt": fetched_at, "failedAt": now });
            }
        }
    }
    save_state(&state);
}

// ---------------------------------------------------------------------------
// Lookup
// ---------------------------------------------------------------------------

/// USD per million tokens for `model`, or None if no source prices it.
/// Memoized; disk-cache only (call ensure_fresh() beforehand to update).
/// A price that applies only inside a timestamp window. Empty in
/// production until a vendor publishes an official historical schedule;
/// the mechanism is exercised by tests and by the override file.
#[derive(Clone, Copy, Debug)]
pub struct PriceWindow {
    pub model_prefix: &'static str,
    pub start_ms: i64,
    pub end_ms: i64,
    pub price: Price,
}

static SCHEDULES: Mutex<Vec<PriceWindow>> = Mutex::new(Vec::new());

/// Replace the in-memory schedule table (tests / future official data).
pub fn set_schedules(windows: Vec<PriceWindow>) {
    *SCHEDULES.lock().unwrap_or_else(|e| e.into_inner()) = windows;
}

/// Per-model user overrides, USD per million tokens. Loaded once from
/// `%APPDATA%\Pane\pricing_overrides.json`; stored costs still win.
static OVERRIDES: OnceLock<Mutex<HashMap<String, Price>>> = OnceLock::new();
static OVERRIDES_LOADED: OnceLock<()> = OnceLock::new();

fn overrides() -> &'static Mutex<HashMap<String, Price>> {
    OVERRIDES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn set_overrides(map: HashMap<String, Price>) {
    let map: HashMap<String, Price> = map
        .into_iter()
        .map(|(model, price)| (normalize_model_key(&model), price))
        .collect();
    *overrides().lock().unwrap_or_else(|e| e.into_inner()) = map;
    // A saved override must take effect without a restart; memoized catalog
    // answers may be from before the override existed.
    if let Ok(mut store) = store().lock() {
        store.memo.clear();
    }
}

/// Raw JSON for the Settings editor. Missing file = an empty object.
pub fn overrides_text() -> String {
    std::fs::read_to_string(providers::config_dir().join("pricing_overrides.json"))
        .unwrap_or_else(|_| "{
}
".into())
}

/// Validate and save the Settings editor's JSON, then apply it in memory.
/// Strict on purpose: a typo in a model name or a negative rate should fail
/// before the file replaces a working override.
fn parsed_overrides(text: &str) -> Result<(Value, HashMap<String, Price>), String> {
    let doc: Value = serde_json::from_str(text).map_err(|e| format!("JSON: {e}"))?;
    let obj = doc.as_object().ok_or("expected a JSON object of model -> rates")?;
    let mut map = HashMap::new();
    for (model, v) in obj {
        let num = |key: &str| v.get(key).and_then(Value::as_f64);
        let input = num("input").ok_or_else(|| format!("{model}: input is required"))?;
        let output = num("output").ok_or_else(|| format!("{model}: output is required"))?;
        if input < 0.0 || output < 0.0 {
            return Err(format!("{model}: prices cannot be negative"));
        }
        let cache_read = num("cache_read").unwrap_or(input);
        let cache_write = num("cache_write").unwrap_or(input);
        map.insert(model.clone(), Price::flat(input, output, cache_read, cache_write));
    }
    Ok((doc, map))
}

pub fn save_overrides_text(text: &str) -> Result<(), String> {
    let (doc, map) = parsed_overrides(text)?;
    let path = providers::config_dir().join("pricing_overrides.json");
    let pretty = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    crate::state_file::write_json_atomic(&path, pretty)
        .map_err(|e| format!("replace overrides: {e}"))?;
    set_overrides(map);
    Ok(())
}

fn override_for(model: &str) -> Option<Price> {
    overrides()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&normalize_model_key(model))
        .copied()
}

/// Whether a user override currently prices this model (observation basis).
pub fn has_override(model: &str) -> bool {
    load_overrides_from_disk();
    override_for(model).is_some()
}

/// One spelling rule for every model key the pricing layer touches: catalog
/// tables, alias targets, user overrides, historical schedules, the memo, and
/// the log side's `spend::split_models`. Upstream feeds report the same family
/// two ways (`qwen3.8-max` and `Qwen/Qwen3-235B`), and an un-folded key does not
/// look "unknown" — it silently prices at zero, which is what a real log pays.
pub fn normalize_model_key(model: &str) -> String {
    model.trim().to_lowercase()
}

/// User-supplied slug aliases, `PANE_MODEL_ALIASES="logged-slug=table-slug,…"`.
/// Read once per process. This exists because a vendor renaming a model leaves
/// the local logs full of a slug no catalog knows, and the honest outcomes are
/// "price it as the model it obviously is" (the user says so) or "leave it
/// unpriced" — never a guess. An entry pointing at a slug that still does not
/// resolve simply does not resolve; it cannot invent a price.
fn env_aliases() -> &'static HashMap<String, String> {
    static ALIASES: OnceLock<HashMap<String, String>> = OnceLock::new();
    ALIASES.get_or_init(|| {
        let Ok(raw) = std::env::var("PANE_MODEL_ALIASES") else { return HashMap::new() };
        parse_alias_pairs(&raw)
    })
}

/// The `PANE_MODEL_ALIASES` grammar, split out so it can be tested without
/// touching the process environment (which a `OnceLock` would freeze anyway).
fn parse_alias_pairs(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split(',') {
        let Some((from, to)) = pair.split_once('=') else { continue };
        let (from, to) = (normalize_model_key(from), normalize_model_key(to));
        if from.is_empty() || to.is_empty() || from == to {
            continue;
        }
        map.insert(from, to);
    }
    map
}

/// Peel a vendor date stamp — `-YYYYMMDD` or `-YYYY-MM-DD` — off a slug.
/// Vendors publish `claude-sonnet-4-20250514` and `gpt-4o-2024-08-06` for the
/// model the price tables list without the stamp. Left attached, the slug
/// misses every table and prices at zero, which the spend view shows as free
/// rather than unknown. The stamp is validated as a plausible date so a slug
/// that merely ends in digits keeps its own identity.
fn strip_date_suffix(model: &str) -> Option<&str> {
    let tail = model.rsplit_once('-')?.1;
    let plausible = |year: &str, month: &str, day: &str| {
        let number = |text: &str| text.parse::<u32>().ok();
        matches!(number(year), Some(2000..=2099))
            && matches!(number(month), Some(1..=12))
            && matches!(number(day), Some(1..=31))
    };
    // Compact YYYYMMDD.
    if tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_digit()) {
        let base = model.rsplit_once('-')?.0;
        if !base.is_empty() && plausible(&tail[0..4], &tail[4..6], &tail[6..8]) {
            return Some(base);
        }
        return None;
    }
    // Dashed YYYY-MM-DD: peel the day, then the month, then the year, each
    // from what is left — walking from `model` twice would re-read the day as
    // the month and never match.
    if tail.len() == 2 && tail.bytes().all(|b| b.is_ascii_digit()) {
        let (rest, day) = model.rsplit_once('-')?;
        let (rest, month) = rest.rsplit_once('-')?;
        let (base, year) = rest.rsplit_once('-')?;
        if base.is_empty()
            || month.len() != 2
            || !month.bytes().all(|b| b.is_ascii_digit())
            || year.len() != 4
            || !year.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        if plausible(year, month, day) {
            return Some(base);
        }
    }
    None
}

/// Load `pricing_overrides.json` once. The file is optional; malformed
/// entries are ignored rather than poisoning the whole catalog.
fn load_overrides_from_disk() {
    OVERRIDES_LOADED.get_or_init(|| {
        let path = providers::config_dir().join("pricing_overrides.json");
        let Ok(raw) = std::fs::read_to_string(&path) else { return };
        let Ok(doc) = serde_json::from_str::<Value>(&raw) else { return };
        let Some(obj) = doc.as_object() else { return };
        let mut map = HashMap::new();
        for (model, v) in obj {
            let num = |key: &str| v.get(key).and_then(Value::as_f64);
            let (Some(input), Some(output)) = (num("input"), num("output")) else { continue };
            if input < 0.0 || output < 0.0 {
                continue;
            }
            let cache_read = num("cache_read").unwrap_or(input);
            let cache_write = num("cache_write").unwrap_or(input);
            map.insert(model.clone(), Price::flat(input, output, cache_read, cache_write));
        }
        if !map.is_empty() {
            set_overrides(map);
        }
    });
}

/// Time-aware lookup: timestamp window > live catalog. Retained for the
/// legacy schedule table (tests and any vendor-published historical window);
/// production pricing goes through `pricing_timeline` pins instead. A user
/// override is deliberately NOT consulted here — overrides are forward-only
/// observations now, so a saved override can never rewrite old dollars.
pub fn lookup_at(timestamp_ms: i64, model: &str) -> Option<Price> {
    let model = normalize_model_key(model);
    let model = model.as_str();
    load_overrides_from_disk();
    let hit = SCHEDULES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .rev()
        .find(|w| {
            // Folded compare: the table keeps `&'static str` prefixes as
            // published, the incoming key is already normalized.
            model
                .get(..w.model_prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(w.model_prefix))
                && timestamp_ms >= w.start_ms
                && timestamp_ms < w.end_ms
        })
        .map(|w| w.price);
    if hit.is_some() {
        return hit;
    }
    lookup(model)
}

pub fn lookup(model: &str) -> Option<Price> {
    let model = normalize_model_key(model);
    let model = model.as_str();
    load_overrides_from_disk();
    if let Some(p) = override_for(model) {
        return Some(p);
    }
    let mut s = store().lock().unwrap_or_else(|e| e.into_inner());
    if !s.loaded_from_disk {
        load_from_disk(&mut s);
    }
    if let Some(hit) = s.memo.get(model) {
        return *hit;
    }
    let result = resolve(&s, model, 0);
    s.memo.insert(model.to_string(), result);
    result
}

/// Every rate in `p` multiplied by `m` — service tiers (fast, priority)
/// bill at a multiple of the base model's whole rate card.
pub(crate) fn scaled_price(p: &Price, m: f64) -> Price {
    let scale = |v: Option<f64>| v.map(|x| x * m);
    Price {
        input: p.input * m,
        output: p.output * m,
        cache_read: p.cache_read * m,
        cache_write: p.cache_write * m,
        input_200k: scale(p.input_200k),
        output_200k: scale(p.output_200k),
        cache_read_200k: scale(p.cache_read_200k),
        cache_write_200k: scale(p.cache_write_200k),
        cache_write_1h: scale(p.cache_write_1h),
        cache_write_1h_200k: scale(p.cache_write_1h_200k),
    }
}

fn resolve(s: &Store, model: &str, depth: u8) -> Option<Price> {
    // Alias rules come from a third-party URL; a crafted rule set could
    // otherwise bounce a name between an alias and the -max strip below
    // forever ("foo" → "foo-max" → "foo" → …) and overflow the stack.
    if depth >= 4 {
        return None;
    }
    let canonical = s
        .alias_rules
        .iter()
        .find(|(re, _)| re.is_match(model))
        .map(|(_, c)| c.clone())
        .unwrap_or_else(|| model.to_string());
    // Every table below is keyed by the folded spelling, so an alias target
    // that arrives with capitals has to be folded too.
    let canonical = normalize_model_key(&canonical);
    // A user-declared alias outranks every catalog: it is the only source that
    // knows what a locally-logged slug actually is. It still has to resolve to
    // a real price, so an alias cannot invent one.
    let canonical = match env_aliases().get(&canonical) {
        Some(target) => target.clone(),
        None => canonical,
    };

    // A catalog row with zero input AND output rates is ambiguous: brand-new
    // slugs often land as 0/0 placeholders (qwen3.8-max), but free-tier and
    // local models are legitimately 0/0. Resolution order settles it — the
    // filtered chain below only takes entries with real rates, and 0/0
    // entries are reconsidered near the end (after the baked table), so a
    // placeholder loses to real rates anywhere while a model that is 0/0
    // in every source still prices as genuinely free, never as unpriced.
    let real = |p: &&Price| p.input > 0.0 || p.output > 0.0;
    if let Some(p) = s.supplement.get(&canonical).filter(real) {
        return Some(*p);
    }
    // Moonshot bills Pane's Kimi Code / API logs on its own card. LiteLLM
    // and models.dev mix reseller markups and stubs that drop cache-hit
    // rates, so first-party Kimi slugs take the published Moonshot table
    // before those catalogs. Other baked models (DeepSeek, Grok, Qwen)
    // still sit after catalogs so they self-retire.
    if let Some(p) = kimi_vendor_price(&canonical) {
        return Some(p);
    }
    // Kimi HighSpeed is a published 2× serving tier, not a distinct model.
    // Only peel known Kimi bases so an unrelated `-highspeed` slug cannot
    // inherit a 2× multiplier.
    if let Some(base) = canonical.strip_suffix("-highspeed") {
        if kimi_vendor_price(base).is_some() {
            if let Some(p) = resolve(s, base, depth + 1) {
                return Some(scaled_price(&p, 2.0));
            }
        }
    }
    if let Some(p) = s.litellm.get(&canonical).filter(real) {
        return Some(*p);
    }
    // Fast tier: base price × the supplement's multiplier (default 2). The
    // base runs through the whole chain — not a bare map lookup — so
    // composed slugs like "gpt-5.6-sol-max-fast" reach the -max fallback
    // and alias/fuzzy matching too.
    if let Some(base) = canonical.strip_suffix("-fast") {
        // Multipliers are keyed by the plain model name; peel effort/mode
        // tokens off composed bases ("gpt-5.6-sol-max" → "gpt-5.6-sol") so
        // "sol-max-fast" gets sol's real multiplier, not the default.
        let mut mkey = base;
        let m = loop {
            if let Some(m) = s.fast_multipliers.get(mkey) {
                break *m;
            }
            match ["-xhigh", "-light", "-low", "-medium", "-high", "-max", "-ultra"]
                .iter()
                .find_map(|suf| mkey.strip_suffix(suf))
            {
                Some(next) => mkey = next,
                None => break 2.0,
            }
        };
        if let Some(p) = resolve(s, base, depth + 1) {
            return Some(scaled_price(&p, m));
        }
    }
    // Priority processing tier: some CLIs (Devin) bake the service tier
    // into the slug itself ("gpt-5.6-luna-xhigh-priority") instead of
    // flagging it per turn the way Codex rollouts do. OpenAI bills
    // priority at a per-model multiplier over the standard rate. Resolve
    // against this already-locked catalog, using the same policy as spend.
    if let Some(base) = canonical.strip_suffix("-priority") {
        let mut mkey = base;
        while let Some(next) = ["-xhigh", "-light", "-low", "-medium", "-high", "-max", "-ultra"]
            .iter()
            .find_map(|suf| mkey.strip_suffix(suf))
        {
            mkey = next;
        }
        let m = priority_multiplier_with(mkey, mkey, || {
            s.fast_multipliers.get(mkey).copied().unwrap_or(1.0)
        });
        if let Some(p) = resolve(s, base, depth + 1) {
            return Some(scaled_price(&p, m));
        }
    }
    // LiteLLM fuzzy: provider-prefixed keys like "anthropic/claude-…".
    // Prefer an exact segment match; never fuzzy-match models.dev.
    if let Some(p) = s
        .litellm
        .iter()
        .find(|(k, p)| k.rsplit('/').next() == Some(canonical.as_str()) && real(&p))
        .map(|(_, p)| *p)
    {
        return Some(p);
    }
    if let Some(p) = s.modelsdev.get(&canonical).filter(real) {
        return Some(*p);
    }
    // Routing group prefixes (e.g. Magpie's `group/deepseek-1214` or
    // `group/deepseek-v4-flash`): strip for lookup only after every exact,
    // override, alias, and provider-scoped catalog match has missed, and
    // before `builtin_price()`'s last-segment fallback so live catalogs win.
    // Callers keep the raw slug for display and provenance.
    if let Some(rest) = canonical.strip_prefix("group/") {
        if !rest.is_empty() {
            return resolve(s, rest, depth + 1);
        }
    }
    // Vendor-documented rates for models the live catalogs haven't learned
    // yet — consulted after every online source so a real catalog entry
    // always wins the moment one ships. Keep this list tiny and sourced.
    if let Some(p) = builtin_price(&canonical) {
        return Some(p);
    }

    // Dated slugs are the same model the table lists without a stamp
    // (`claude-sonnet-4-20250514`, `gpt-4o-2024-08-06`). This is a fallback, so
    // it runs after every exact source, including the baked table — a dated
    // gateway SKU with its own row (aihubmix/qwen3.8-max-2026-09-02) must keep
    // that row. It recurses, so a peeled base still goes through aliases and
    // the -fast / -highspeed / -priority tiers like any other slug.
    if let Some(base) = strip_date_suffix(&canonical) {
        if let Some(p) = resolve(s, base, depth + 1) {
            return Some(p);
        }
    }
    // DeepSeek ships dated snapshots ("deepseek-v4-pro-0813"): when no
    // source knows the dated form, retry the base slug through the WHOLE
    // chain — a catalog that has learned the base model must outrank the
    // baked table for dated spellings too, or the table would never
    // self-retire for them. Scoped to deepseek slugs with an all-digit
    // ≥4-char tail so version-bearing names never lose a real tail.
    // Last path segment so gateway prefixes (Fireworks, AihubMix, …)
    // still date-trim: Hermes logs
    // `accounts/fireworks/models/deepseek-v4-pro-0813`.
    let slug = canonical.rsplit('/').next().unwrap_or(canonical.as_str());
    if let Some((head, tail)) = slug.rsplit_once('-') {
        if slug.starts_with("deepseek")
            && tail.len() >= 4
            && tail.chars().all(|c| c.is_ascii_digit())
        {
            if let Some(p) = resolve(s, head, depth + 1) {
                return Some(p);
            }
        }
    }
    // Zero-rate entries, reconsidered: nothing anywhere carries real rates
    // for this slug, so a 0/0 catalog row means the model is genuinely
    // free — take it, keeping free models at $0.00 without an unpriced ⚠.
    if let Some(p) = s.supplement.get(&canonical) {
        return Some(*p);
    }
    if let Some(p) = s.litellm.get(&canonical) {
        return Some(*p);
    }
    if let Some(p) = s
        .litellm
        .iter()
        .find(|(k, _)| k.rsplit('/').next() == Some(canonical.as_str()))
        .map(|(_, p)| *p)
    {
        return Some(p);
    }
    if let Some(p) = s.modelsdev.get(&canonical) {
        return Some(*p);
    }
    // Slug tails no catalog carries under their own name, billed at the
    // base model's per-token rates: reasoning-effort tiers (they change how
    // many tokens burn, not the unit price) and Cursor's Max/Ultra modes
    // (token-based at model rates). Only when the whole chain above misses
    // does one trailing token get peeled and the rest rerun — compositions
    // unwind right to left ("…-max-xhigh" → "…-max" → base), the depth cap
    // bounds it, and a real entry for any tail in any source always wins.
    //
    // `-n` is deliberately NOT in this table: Antigravity logs
    // "gemini-3.8-flash-n", but no official price row for that SKU exists
    // (checked 2026-10-07 — search + catalogs all miss; the bare "-n" is
    // an Antigravity-internal tag, not a published Google SKU). Stripping
    // it would silently bill an unverified SKU at flash rates; it stays
    // token-only unpriced until the SKU is confirmed.
    for suffix in ["-xhigh", "-light", "-low", "-medium", "-high", "-max", "-ultra"] {
        if let Some(base) = canonical.strip_suffix(suffix) {
            return resolve(s, base, depth + 1);
        }
    }
    None
}

/// First-party Moonshot / Kimi rates from platform.kimi.ai (USD/MTok).
/// Last-segment match so CLI plan logs (`kimi-code/k3`), API prefixes
/// (`moonshot-ai/kimi-k3`), and Codex OAuth (`kimi-oauth/k3`) share one
/// table. Cache writes unpublished → input rate.
///
/// Generic tails (`k3`, `k2.5`) only match when the slug is bare or under
/// a Kimi/Moonshot prefix — `openrouter/k3` must not steal this card
/// ahead of that provider's catalog row. Tails that already say `kimi-`
/// / `moonshot-` (Fireworks `kimi-k2p7-code`) match under any prefix.
fn kimi_vendor_price(canonical: &str) -> Option<Price> {
    let bare = kimi_vendor_tail(canonical)?.to_ascii_lowercase();
    match bare.as_str() {

        // platform.kimi.ai/docs/pricing/chat-k3 — k3-256k is the same API
        // rate card (the 2× figure on the membership page is plan *quota*,
        // not dollars).
        "k3" | "k3-256k" | "kimi-k3" | "kimi-k3-code" => Some(Price::flat(3.0, 15.0, 0.3, 3.0)),
        // platform.kimi.ai/docs/pricing/chat-k27-code — Kimi Code's
        // `kimi-for-coding` id is this model. HighSpeed is published at 2×.
        // `kimi-k2p7*` is Fireworks' spelling of the same SKU.
        "kimi-for-coding" | "kimi-k2.7-code" | "kimi-k2.7" | "k2.7-code"
        | "kimi-k2p7-code" | "kimi-k2p7" => Some(Price::flat(0.95, 4.0, 0.19, 0.95)),
        "kimi-for-coding-highspeed" | "kimi-k2.7-code-highspeed" | "k2.7-code-highspeed"
        | "kimi-k2p7-code-highspeed" => Some(Price::flat(1.90, 8.0, 0.38, 1.90)),
        // platform.kimi.ai/docs/pricing/chat-k26
        "kimi-k2.6" | "kimi-k2p6" | "k2.6" => Some(Price::flat(0.95, 4.0, 0.16, 0.95)),
        // platform.kimi.ai/docs/pricing/chat-k25
        "kimi-k2.5" | "kimi-k2p5" | "k2.5" => Some(Price::flat(0.60, 3.0, 0.10, 0.60)),
        // platform.kimi.ai/docs/pricing/chat-v1 — no cache-hit column;
        // unpublished cache bills at the input rate. Vision SKUs share
        // the same dollar card as the matching context size.
        "moonshot-v1-8k" | "moonshot-v1-8k-vision-preview" | "moonshot-v1-8k-0430" => {
            Some(Price::flat(0.20, 2.0, 0.20, 0.20))
        }
        "moonshot-v1-32k" | "moonshot-v1-32k-vision-preview" | "moonshot-v1-32k-0430" => {
            Some(Price::flat(1.0, 3.0, 1.0, 1.0))
        }
        "moonshot-v1-128k" | "moonshot-v1-128k-vision-preview" | "moonshot-v1-128k-0430" => {
            Some(Price::flat(2.0, 5.0, 2.0, 2.0))
        }
        _ => None,
    }
}

fn kimi_vendor_tail(canonical: &str) -> Option<&str> {
    let lower = canonical.to_ascii_lowercase();
    let tail = lower.rsplit('/').next().unwrap_or(lower.as_str());
    let named = tail.starts_with("kimi") || tail.starts_with("moonshot");
    let known_prefix = [
        "moonshot-ai/",
        "moonshotai/",
        "kimi-code/",
        "kimi-oauth/",
        "moonshot/",
        "kimi/",
    ]
    .iter()
    .any(|p| lower.starts_with(p));
    if named || known_prefix || !canonical.contains('/') {
        canonical.rsplit('/').next()
    } else {
        None
    }
}

/// Antigravity's `gemini-4-argon` rate card. Google's published change takes
/// effect 2026-12-01: $2 in / $0.10 cache read / $10 out becomes
/// $4 / $0.20 / $20 per MTok. No cache-write rate is published, so writes
/// bill at input. The date check keeps the baked fallback correct even when
/// no catalog ships the new row; spend records the new pin on the timeline at
/// the change instant, so the rise is forward-only rather than retroactive.
const ARGON_CHANGE_RFC3339: &str = "2026-12-01T00:00:00Z";

pub fn argon_price_change_ms() -> i64 {
    static MS: OnceLock<i64> = OnceLock::new();
    *MS.get_or_init(|| {
        chrono::DateTime::parse_from_rfc3339(ARGON_CHANGE_RFC3339)
            .expect("valid Argon change date")
            .timestamp_millis()
    })
}

pub fn argon_price_at(ts_ms: i64) -> Price {
    if ts_ms >= argon_price_change_ms() {
        Price::flat(4.0, 20.0, 0.20, 4.0)
    } else {
        Price::flat(2.0, 10.0, 0.10, 2.0)
    }
}

fn builtin_price(canonical: &str) -> Option<Price> {
    // Gateways prefix the vendor slug (`xai/grok-4.6`, `deepseek/…`,
    // `accounts/fireworks/models/deepseek-v4-pro`). Peel to the last
    // path segment so one arm covers every spelling; catalogs still
    // outrank this table (except Kimi — see kimi_vendor_price) because
    // resolve() consults them first.
    if let Some(p) = kimi_vendor_price(canonical) {
        return Some(p);
    }
    match canonical {
        // Tencent Token Plan official CNY rates (per million tokens):
        // Hy4 preview ¥6 in / ¥18 out / ¥0.3 cache hit; Hy3 ¥1 / ¥4 /
        // ¥0.25. Converted at 7.1 CNY/USD; no cache-write rate is
        // published, so writes bill at the input rate. WorkBuddy logs the
        // bare aliases (`hy3`, `hy4-preview`), which previously fell
        // through to unpriced/zero-dollar rows.
        "hy3" => return Some(Price::flat(0.141, 0.563, 0.0352, 0.141)),
        "hy4-preview" => return Some(Price::flat(0.845, 2.535, 0.04225, 0.845)),
        "aihubmix/hy4-preview" => return Some(Price::flat(0.845, 2.535, 0.04225, 0.845)),
        "aihubmix/qwen3.8-flash" => {
            return Some(Price::flat(0.1126, 0.380025, 0.014075, 0.175937));
        }
        // AihubMix Qwen3.8-Max-0902 (aihubmix.com/model/qwen3.8-max-2026-09-02):
        // $1.69 in / $5.07 out / $0.169 cache read / $2.1125 cache write.
        // Same headline card as their live `qwen3.8-max` page; this SKU is
        // the dated snapshot Hermes logs. Scoped so Alibaba's $2/$6
        // `qwen3.8-max` arm is untouched.
        "aihubmix/qwen3.8-max-2026-09-02" => {
            return Some(Price::flat(1.69, 5.07, 0.169, 2.1125));
        }
        _ => {}
    }
    let bare = canonical.rsplit('/').next().unwrap_or(canonical);
    match bare {
        // AihubMix DeepSeek V4 family — the gateway's OWN rate cards
        // (aihubmix.com/model/deepseek-v4-pro-0813 and /deepseek-v4-flash
        // headline pricing, NOT the cheaper Baidu/Tencent provider rows on
        // the same pages): pro $0.464/$0.928 with $0.004 cache read (yes,
        // ~1/116 of input — the page really says $0.004), flash
        // $0.154/$0.308 with $0.003 cache read. No cache-write rate is
        // published, so writes bill at the input rate. Hermes logs these
        // bare ("deepseek-v4-flash", "deepseek-v4-pro-0813" — verified
        // against a real state.db); public catalogs don't carry them yet.
        // Dated snapshots reach these arms via resolve()'s date-trim
        // retry, so a catalog that learns the base slug outranks them.
        "deepseek-v4-pro" => Some(Price::flat(0.464, 0.928, 0.004, 0.464)),
        "deepseek-v4-flash" => Some(Price::flat(0.154, 0.308, 0.003, 0.154)),
        // Google Antigravity `gemini-4-argon` (#103, openusage + cockpit
        // verified). Date-aware: launch card until 2026-12-01, then Google's
        // announced $4/$0.20/$20 card. Catalogs/supplement still outrank this.
        "gemini-4-argon" => Some(argon_price_at(now_ms())),
        // AihubMix GLM-5.3 preview (aihubmix.com/model/coding-glm-5.3):
        // $0.060 in / $0.220 out per MTok. No cache rate is published, so
        // reads/writes bill at the input rate. Only this gateway SKU is
        // baked — the generic vendor name `glm-5.3` is left unpriced so
        // Z.ai / OpenRouter / other scanners don't inherit the discount.
        // Hermes still prices its AihubMix `glm-5.3` rows by looking up
        // this SKU (see providers::hermes::price_lookup_slug).
        "coding-glm-5.3" => Some(Price::flat(0.06, 0.22, 0.06, 0.06)),
        // Alibaba Model Studio, GA'd 2026-08-03 (USD/MTok): input $2,
        // output $6, implicit cache read $0.25, explicit cache write $2.50.
        // Public catalogs still carry 0/0 placeholders for these slugs.
        "qwen3.8-max" | "qwen3.8-max-preview" => Some(Price::flat(2.0, 6.0, 0.25, 2.5)),
        // MiniMax M3.1 Flash Preview — MiniMax publishes NO per-token price
        // for it (subscription-only via M Plan, verified 2026-10-07), so it
        // would otherwise ride a 0/0 catalog placeholder at $0 on real
        // usage (33.7M tok on this machine alone). Billed at the
        // previous-generation M3 card ($0.30 in / $1.20 out / $0.06 cache
        // read, no published cache-write rate → writes at input) as a
        // labeled ESTIMATE — swap to the official row when MiniMax
        // publishes one.
        "MiniMax-M3.1-Flash-Preview" | "minimax-m3.1-flash-preview" => {
            Some(Price::flat(0.30, 1.2, 0.06, 0.30))
        }
        // Grok 4.6, released 2026-08-12 — docs.x.ai/docs/pricing (USD/MTok):
        // $2 in / $0.50 cached / $6 out; prompts ≥200k bill $4 / $1 / $12
        // for the WHOLE request (xAI's long-context rule matches
        // request_cost's tiering, and Grok spend passes the default 200k
        // threshold). xAI bills no separate cache-write rate — writes are
        // plain input. The announced 2x "-fast" variant needs no entry:
        // the -fast resolution path applies the default 2x multiplier to
        // this rate card. Public catalogs don't carry 4.6 yet.
        // The cursor- spellings are Cursor's CSV branding for the same
        // vendor-billed model ("cursor-grok-4.6-xhigh" on launch day) —
        // matched EXPLICITLY rather than via a generic cursor- prefix
        // strip, so other cursor-branded slugs (which Cursor may bill at
        // its own rates) can never silently price off this baked table.
        "grok-4.6" | "grok-4-6" | "cursor-grok-4.6" | "cursor-grok-4-6" => Some(Price {
            input_200k: Some(4.0),
            output_200k: Some(12.0),
            cache_read_200k: Some(1.0),
            cache_write_200k: Some(4.0),
            ..Price::flat(2.0, 6.0, 0.5, 2.0)
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{request_cost, Price, Usage};

    /// `set_overrides`/`set_schedules` mutate process-wide tables. Without a
    /// shared guard, the two tests that install and clear them race under the
    /// harness's parallel runner and fail intermittently.
    static GLOBAL_STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn usage(input: f64, output: f64, cache_read: f64, w5m: f64, w1h: f64) -> Usage {
        Usage { input, output, cache_read, cache_write_5m: w5m, cache_write_1h: w1h }
    }

    /// Upstream feeds spell one family two ways. An un-folded key does not
    /// report "unknown" — it prices that row at zero, which is what the real
    /// log pays. One folded rule now covers catalog ingest, user overrides,
    /// historical schedules, alias targets and the log-side prefix match.
    #[test]
    fn model_key_spelling_does_not_change_the_price() {
        let _guard = GLOBAL_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::collections::HashMap;
        let price = super::Price::flat(0.8, 2.4, 0.1, 0.8);
        let mut overrides = HashMap::new();
        overrides.insert("GLM-4.6".to_string(), price);
        super::set_overrides(overrides);
        assert_eq!(super::override_for("glm-4.6"), Some(price));

        let mut store = super::store().lock().unwrap_or_else(|e| e.into_inner());
        store.supplement.insert(super::normalize_model_key("MiniMax-M3"), price);
        store.memo.clear();
        drop(store);
        assert_eq!(super::lookup("minimax-m3"), Some(price));
        assert_eq!(super::lookup("MiniMax-M3"), Some(price));

        let mut store = super::store().lock().unwrap_or_else(|e| e.into_inner());
        store.supplement.remove("minimax-m3");
        store.memo.clear();
        drop(store);
        super::set_overrides(HashMap::new());
    }

    #[test]
    fn argon_price_changes_on_december_first() {
        let change = super::argon_price_change_ms();
        let before = super::argon_price_at(change - 1);
        assert_eq!(
            (before.input, before.output, before.cache_read, before.cache_write),
            (2.0, 10.0, 0.10, 2.0),
            "launch card must stay in force through 2026-11-30"
        );
        let after = super::argon_price_at(change);
        assert_eq!(
            (after.input, after.output, after.cache_read, after.cache_write),
            (4.0, 20.0, 0.20, 4.0),
            "Google's 2026-12-01 card"
        );
        assert_eq!(
            super::builtin_price("gemini-4-argon").map(|p| p.input),
            Some(super::argon_price_at(super::now_ms()).input),
            "the baked fallback follows the calendar"
        );
    }

    #[test]
    fn modelsdev_prefers_the_most_complete_reseller_entry() {
        // A stub reseller listing kimi-k3 without cache rates must not
        // shadow a complete entry (alphabetical order made "aaa" win before,
        // silently pricing $0.30 cache hits at the $3.00 input rate).
        let doc = serde_json::json!({
            "aaa-stub": { "models": { "kimi-k3": { "cost": { "input": 3.0, "output": 15.0 } } } },
            "moonshotai": { "models": { "kimi-k3": {
                "cost": { "input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write": 3.0 }
            } } },
        });
        let map = super::parse_modelsdev(&doc, &super::ModelsdevTrust::default());
        let p = map.get("kimi-k3").expect("kimi-k3 parsed");
        assert_eq!((p.input, p.output, p.cache_read, p.cache_write), (3.0, 15.0, 0.3, 3.0));
    }

    #[test]
    fn owner_trust_outranks_a_more_complete_reseller() {
        let doc = serde_json::json!({
            "reseller-x": { "models": { "kimi-k3": {
                "cost": { "input": 4.0, "output": 20.0, "cache_read": 0.4, "cache_write": 4.0 }
            } } },
            "moonshotai": { "models": { "kimi-k3": {
                "cost": { "input": 3.0, "output": 15.0 }
            } } },
        });
        let mut trust = super::ModelsdevTrust::default();
        trust.owners.insert("moonshotai".into());
        trust.resellers.insert("reseller-x".into());
        let map = super::parse_modelsdev(&doc, &trust);
        assert_eq!(map.get("kimi-k3").unwrap().input, 3.0);
    }

    #[test]
    fn supplement_parses_and_folds_the_trust_lists() {
        let mut store = super::Store::default();
        super::apply_supplement(
            &mut store,
            &serde_json::json!({
                "modelsdev_trust": {
                    "owners": ["MoonshotAI", " anthropic "],
                    "resellers": ["Reseller-X"]
                }
            }),
        );
        assert_eq!(store.modelsdev_trust.tier("moonshotai"), 3);
        assert_eq!(store.modelsdev_trust.tier("anthropic"), 3);
        assert_eq!(store.modelsdev_trust.tier("reseller-x"), 1);
        assert_eq!(store.modelsdev_trust.tier("unknown"), 2);
    }

    #[test]
    fn zero_rate_catalog_placeholders_are_skipped() {
        let mut store = super::Store::default();
        store.litellm.insert("qwen-test".into(), super::Price::flat(0.0, 0.0, 0.0, 0.0));
        store.modelsdev.insert("qwen-test".into(), super::Price::flat(1.0, 5.0, 0.1, 1.25));
        // The 0/0 litellm placeholder must not shadow models.dev's real price.
        let p = super::resolve(&store, "qwen-test", 0).unwrap();
        assert!((p.input - 1.0).abs() < 1e-9);

        // Zero in EVERY source → the model is genuinely free: price $0.00
        // (no unpriced ⚠), like ":free" gateway variants and local models.
        store.modelsdev.insert("qwen-test".into(), super::Price::flat(0.0, 0.0, 0.0, 0.0));
        let free = super::resolve(&store, "qwen-test", 0).unwrap();
        assert_eq!((free.input, free.output), (0.0, 0.0));

        // The baked table outranks 0/0 placeholders: a catalog that lists
        // qwen3.8-max as 0/0 must not shadow Alibaba's documented rates.
        store.litellm.insert("qwen3.8-max".into(), super::Price::flat(0.0, 0.0, 0.0, 0.0));
        let baked = super::resolve(&store, "qwen3.8-max", 0).unwrap();
        assert!((baked.input - 2.0).abs() < 1e-9);
    }

    #[test]
    fn priority_slugs_price_at_base_times_priority_multiplier() {
        let mut store = super::Store::default();
        store
            .supplement
            .insert("gpt-5.6-luna".into(), super::Price::flat(0.2, 1.2, 0.02, 0.25));
        // Devin logs the service tier inside the slug; effort tokens between
        // the base and -priority must not break resolution.
        let p = super::resolve(&store, "gpt-5.6-luna-xhigh-priority", 0).unwrap();
        assert!((p.input - 0.4).abs() < 1e-9);
        assert!((p.output - 2.4).abs() < 1e-9);
        assert!((p.cache_read - 0.04).abs() < 1e-9);

        // gpt-5.5's priority tier is 2.5x, not the default 2x.
        store.supplement.insert("gpt-5.5".into(), super::Price::flat(10.0, 45.0, 1.0, 1.25));
        let p55 = super::resolve(&store, "gpt-5.5-priority", 0).unwrap();
        assert!((p55.input - 25.0).abs() < 1e-9);
    }

    #[test]
    fn priority_resolution_uses_the_supplied_catalog_without_relocking() {
        let _guard = super::store().lock().unwrap_or_else(|e| e.into_inner());
        let mut catalog = super::Store::default();
        catalog.supplement.insert("test-model".into(), super::Price::flat(2.0, 4.0, 0.2, 0.0));
        catalog.fast_multipliers.insert("test-model".into(), 3.0);
        let price = super::resolve(&catalog, "test-model-priority", 0).unwrap();
        assert_eq!(price.input, 6.0);
        assert_eq!(price.output, 12.0);
        assert_eq!(
            super::priority_multiplier_with("gpt-5.5", "gpt-5.5", || panic!("fixed tier consulted supplement")),
            2.5
        );
    }

    #[test]
    fn stale_gpt56_supplement_prices_are_corrected_until_upstream_updates() {
        let stale = serde_json::json!({ "pricing": {
            "gpt-5.6-terra": { "input_per_million": 2.5, "output_per_million": 15.0,
                               "cache_read_per_million": 0.25, "cache_write_per_million": 3.125 },
            "gpt-5.6-luna":  { "input_per_million": 1.0, "output_per_million": 6.0,
                               "cache_read_per_million": 0.1, "cache_write_per_million": 1.25 },
        }});
        let mut store = super::Store::default();
        super::apply_supplement(&mut store, &stale);
        let terra = store.supplement.get("gpt-5.6-terra").unwrap();
        assert_eq!((terra.input, terra.output, terra.cache_read), (2.0, 12.0, 0.2));
        let luna = store.supplement.get("gpt-5.6-luna").unwrap();
        assert_eq!((luna.input, luna.output, luna.cache_read), (0.2, 1.2, 0.02));

        // Self-retiring: any NEW upstream number passes through untouched.
        let updated = serde_json::json!({ "pricing": {
            "gpt-5.6-terra": { "input_per_million": 1.75, "output_per_million": 11.0 },
        }});
        super::apply_supplement(&mut store, &updated);
        let terra = store.supplement.get("gpt-5.6-terra").unwrap();
        assert_eq!((terra.input, terra.output), (1.75, 11.0));
    }

    #[test]
    fn deepseek_v4_builtins_price_including_dated_snapshots() {
        let store = super::Store::default();
        // Real Hermes slugs: bare flash, dated pro snapshot, and the
        // deepseek/-prefixed catalog spelling.
        for slug in [
            "deepseek-v4-pro",
            "deepseek-v4-pro-0813",
            "deepseek/deepseek-v4-pro-0813",
            "accounts/fireworks/models/deepseek-v4-pro-0813",
        ] {
            let p = super::resolve(&store, slug, 0).unwrap_or_else(|| panic!("{slug} unpriced"));
            assert!((p.input - 0.464).abs() < 1e-9, "{slug}");
            assert!((p.output - 0.928).abs() < 1e-9, "{slug}");
            // AihubMix really does list $0.004/M cache read for pro —
            // ~1/116 of input is the vendor's number, not a typo.
            assert!((p.cache_read - 0.004).abs() < 1e-9, "{slug}");
        }
        for slug in ["deepseek-v4-flash", "deepseek-v4-flash-0731"] {
            let p = super::resolve(&store, slug, 0).unwrap_or_else(|| panic!("{slug} unpriced"));
            assert!((p.input - 0.154).abs() < 1e-9, "{slug}");
            assert!((p.cache_read - 0.003).abs() < 1e-9, "{slug}");
        }
        // The trimmer never eats non-date tails or other families.
        assert!(super::resolve(&store, "deepseek-v4", 0).is_none());
        assert!(super::resolve(&store, "deepseek-v3.2", 0).is_none());

        // Self-retirement holds for dated spellings too: once any catalog
        // learns the BASE slug, dated snapshots follow the catalog, not
        // the baked table (Devin's find — the trim must run in resolve,
        // where the retry passes through every source, not in builtin).
        let mut store = super::Store::default();
        store.litellm.insert("deepseek-v4-pro".into(), super::Price::flat(0.5, 1.0, 0.05, 0.5));
        let p = super::resolve(&store, "deepseek-v4-pro-0813", 0).unwrap();
        assert!((p.input - 0.5).abs() < 1e-9);
        assert!((p.cache_read - 0.05).abs() < 1e-9);
        let p = super::resolve(&store, "accounts/fireworks/models/deepseek-v4-pro-0813", 0).unwrap();
        assert!((p.input - 0.5).abs() < 1e-9);
    }

    #[test]
    fn group_routing_prefix_strips_for_lookup_only() {
        let mut store = super::Store::default();
        store.litellm.insert("deepseek-v4-flash".into(), super::Price::flat(0.2, 0.8, 0.02, 0.2));
        let bare = super::resolve(&store, "deepseek-v4-flash", 0).unwrap();
        let grouped = super::resolve(&store, "group/deepseek-v4-flash", 0).unwrap();
        assert_eq!(bare, grouped);

        // No authoritative price exists for deepseek-1214 in baked/empty
        // catalogs, so stripping `group/` must remain truthfully None.
        assert!(super::resolve(&store, "group/deepseek-1214", 0).is_none());

        // An exact catalog key with `group/` still wins over the stripped slug.
        store.litellm.insert("group/deepseek-v4-flash".into(), super::Price::flat(0.9, 1.8, 0.09, 0.9));
        let exact = super::resolve(&store, "group/deepseek-v4-flash", 0).unwrap();
        assert!((exact.input - 0.9).abs() < 1e-9);
    }

    #[test]
    fn glm_53_aihubmix_preview_prices() {
        let store = super::Store::default();
        for slug in ["coding-glm-5.3", "aihubmix/coding-glm-5.3"] {
            let p = super::resolve(&store, slug, 0).unwrap_or_else(|| panic!("{slug} unpriced"));
            assert!((p.input - 0.06).abs() < 1e-9, "{slug}");
            assert!((p.output - 0.22).abs() < 1e-9, "{slug}");
            // No cache rate on the vendor page — unpublished → input rate.
            assert!((p.cache_read - 0.06).abs() < 1e-9, "{slug}");
        }
        // Generic vendor name (and gateway prefixes that peel to it) stay
        // unpriced until a catalog learns an official rate.
        assert!(super::resolve(&store, "glm-5.3", 0).is_none());
        assert!(super::resolve(&store, "z-ai/glm-5.3", 0).is_none());
        // A catalog that learns the official commercial slug outranks the
        // preview card (self-retirement).
        let mut store = super::Store::default();
        store.litellm.insert("glm-5.3".into(), super::Price::flat(1.0, 3.0, 0.25, 1.0));
        let p = super::resolve(&store, "glm-5.3", 0).unwrap();
        assert!((p.input - 1.0).abs() < 1e-9);
    }

    #[test]
    fn tencent_hy_prices_cover_bare_aliases_and_gateway_spellings() {
        let store = super::Store::default();
        let hy4 = super::resolve(&store, "hy4-preview", 0).unwrap();
        assert_eq!((hy4.input, hy4.output, hy4.cache_read), (0.845, 2.535, 0.04225));
        let hy3 = super::resolve(&store, "hy3", 0).unwrap();
        assert_eq!((hy3.input, hy3.output, hy3.cache_read), (0.141, 0.563, 0.0352));
        // The gateway SKU keeps the same official-rate card.
        let gateway = super::resolve(&store, "aihubmix/hy4-preview", 0).unwrap();
        assert_eq!((gateway.input, gateway.output, gateway.cache_read), (0.845, 2.535, 0.04225));
        // Unknown vendor prefixes and unrelated models stay unpriced.
        for slug in ["tencent/hy4-preview", "qwen3.8-flash", "qwen/qwen3.8-flash"] {
            assert!(super::resolve(&store, slug, 0).is_none(), "{slug}");
        }
        let qwen = super::resolve(&store, "aihubmix/qwen3.8-flash", 0).unwrap();
        assert_eq!(
            (qwen.input, qwen.output, qwen.cache_read, qwen.cache_write),
            (0.1126, 0.380025, 0.014075, 0.175937)
        );
    }

    #[test]
    fn aihubmix_qwen38_max_0902_uses_gateway_card() {
        let store = super::Store::default();
        let p = super::resolve(&store, "aihubmix/qwen3.8-max-2026-09-02", 0).unwrap();
        assert_eq!(
            (p.input, p.output, p.cache_read, p.cache_write),
            (1.69, 5.07, 0.169, 2.1125)
        );
        // Bare / other-gateway spellings stay off this discount card. The bare
        // *dated* spelling does now price — the general date peel sends it to
        // the base model's own GA card — so it must land on 2.0/6.0, never on
        // the gateway's 1.69/5.07 (#104-7).
        assert!(super::resolve(&store, "qwen3.8-max-0902", 0).is_none());
        let bare_dated = super::resolve(&store, "qwen3.8-max-2026-09-02", 0).unwrap();
        assert_eq!((bare_dated.input, bare_dated.output), (2.0, 6.0));
        // Alibaba's GA card is unchanged.
        let max = super::resolve(&store, "qwen3.8-max", 0).unwrap();
        assert_eq!((max.input, max.output), (2.0, 6.0));
        // A catalog row for the snapshot self-retires the bake.
        let mut store = super::Store::default();
        store.litellm.insert(
            "aihubmix/qwen3.8-max-2026-09-02".into(),
            super::Price::flat(9.0, 9.0, 0.9, 9.0),
        );
        let p = super::resolve(&store, "aihubmix/qwen3.8-max-2026-09-02", 0).unwrap();
        assert_eq!((p.input, p.output), (9.0, 9.0));
    }

    #[test]
    fn minimax_m31_flash_preview_bills_the_m3_fallback_card() {
        // No official per-token price exists (subscription-only M Plan,
        // verified 2026-10-07); the fallback bills at the previous-gen M3
        // card instead of a 0/0 catalog placeholder's silent $0. Empty
        // store = builtin only.
        let store = super::Store::default();
        for slug in ["MiniMax-M3.1-Flash-Preview", "minimax-m3.1-flash-preview"] {
            let p = super::resolve(&store, slug, 0)
                .unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!(
                (p.input, p.output, p.cache_read, p.cache_write),
                (0.30, 1.2, 0.06, 0.30),
                "{slug}"
            );
        }
    }

    #[test]
    fn grok_46_builtin_prices_with_long_context_tier() {
        // Vendor rates (docs.x.ai/docs/pricing): $2/$0.50/$6, doubling for
        // ≥200k prompts — resolvable in every spelling before the public
        // catalogs learn the model. Empty store = builtin only.
        let store = super::Store::default();
        // cursor-grok-4.6-xhigh is the exact slug Cursor's CSV logged on
        // launch day — 20.6M real tokens showed $0.00 until it resolved.
        for slug in
            ["grok-4.6", "grok-4-6", "xai/grok-4.6", "grok-4.6-high", "cursor-grok-4.6-xhigh"]
        {
            let p = super::resolve(&store, slug, 0)
                .unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read, p.cache_write), (2.0, 6.0, 0.5, 2.0), "{slug}");
            assert_eq!(
                (p.input_200k, p.output_200k, p.cache_read_200k),
                (Some(4.0), Some(12.0), Some(1.0)),
                "{slug}"
            );
        }
        // The fast variant is "twice the price" (launch post): the -fast
        // path scales the whole rate card, long-context tier included.
        let fast = super::resolve(&store, "grok-4.6-fast", 0).unwrap();
        assert_eq!((fast.input, fast.output, fast.cache_read), (4.0, 12.0, 1.0));
        assert_eq!(fast.input_200k, Some(8.0));
    }

    #[test]
    fn kimi_k3_builtin_prices_every_spelling() {
        // Vendor-documented rates (platform.kimi.ai): $3 in, $15 out, $0.30
        // cache hit — resolvable however each tool spells the slug.
        for slug in [
            "kimi-k3",                    // Cursor / Devin bare
            "kimi-k3-code",               // Kimi Code CLI variant
            "k3",                         // Kimi Code plan id (`kimi-code/k3`)
            "k3-256k",                    // 256k K3 SKU, same API rates
            "moonshot/kimi-k3",           // catalog-style prefix
            "moonshot-ai/kimi-k3-code",   // Kimi CLI's own prefix
            "kimi-code/k3",               // plan login, last-segment peel
            "kimi-oauth/k3",              // Codex OAuth log
            "kimi-k3-high",               // effort tier → peels to base
            "kimi-k3-max",                // mode → peels to base
        ] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), (3.0, 15.0, 0.3), "{slug}");
        }
    }

    #[test]
    fn kimi_k27_code_and_highspeed_plan_spellings() {
        // platform.kimi.ai/docs/pricing/chat-k27-code
        for slug in [
            "kimi-k2.7-code",
            "kimi-for-coding",
            "kimi-code/kimi-for-coding",
        ] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), (0.95, 4.0, 0.19), "{slug}");
        }
        for slug in [
            "kimi-k2.7-code-highspeed",
            "kimi-for-coding-highspeed",
            "kimi-code/kimi-for-coding-highspeed",
        ] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), (1.90, 8.0, 0.38), "{slug}");
        }
    }

    #[test]
    fn kimi_k26_k25_and_v1_use_published_rates() {
        for slug in ["kimi-k2.6", "moonshot-ai/kimi-k2.6", "kimi-k2p6"] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), (0.95, 4.0, 0.16), "{slug}");
        }
        for slug in ["kimi-k2.5", "moonshot-ai/kimi-k2.5", "kimi-code/k2.5"] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), (0.60, 3.0, 0.10), "{slug}");
        }
        for (slug, want) in [
            ("moonshot-v1-8k", (0.20, 2.0, 0.20)),
            ("moonshot-v1-8k-vision-preview", (0.20, 2.0, 0.20)),
            ("moonshot-v1-32k", (1.0, 3.0, 1.0)),
            ("moonshot-v1-128k", (2.0, 5.0, 2.0)),
            ("moonshot-ai/moonshot-v1-128k-vision-preview", (2.0, 5.0, 2.0)),
        ] {
            let p = super::lookup(slug).unwrap_or_else(|| panic!("{slug} did not price"));
            assert_eq!((p.input, p.output, p.cache_read), want, "{slug}");
        }
    }

    #[test]
    fn kimi_vendor_beats_reseller_catalog_stubs() {
        let mut store = super::Store::default();
        store.litellm.insert("kimi-k2.5".into(), Price::flat(0.60, 3.0, 0.60, 0.60));
        store.modelsdev.insert("kimi-k2.5".into(), Price::flat(0.50, 2.80, 0.125, 0.625));
        let p = super::resolve(&store, "kimi-k2.5", 0).unwrap();
        assert_eq!((p.input, p.output, p.cache_read), (0.60, 3.0, 0.10));
    }

    #[test]
    fn kimi_vendor_ignores_foreign_prefix_on_short_tails() {
        // Generic tails under another vendor must not steal Moonshot rates.
        assert!(super::kimi_vendor_price("openrouter/k3").is_none());
        assert!(super::kimi_vendor_price("acme/k2.5").is_none());
        assert!(super::kimi_vendor_price("groq/k2.7-code").is_none());
        // Bare plan ids and Kimi/Moonshot prefixes still match.
        assert!(super::kimi_vendor_price("k3").is_some());
        assert!(super::kimi_vendor_price("kimi-code/k3").is_some());
        assert!(super::kimi_vendor_price("Kimi-OAuth/K3").is_some());
        // A tail that already says kimi- is unambiguous even under Fireworks.
        assert!(super::kimi_vendor_price("accounts/fireworks/models/kimi-k2p7-code").is_some());
    }

    #[test]
    fn long_context_reprices_the_whole_request() {
        let mut p = Price::flat(3.0, 15.0, 0.3, 3.75);
        p.input_200k = Some(6.0);
        p.output_200k = Some(22.5);
        p.cache_read_200k = Some(0.6);

        // Under the threshold: base rates.
        let small = usage(150_000.0, 10_000.0, 0.0, 0.0, 0.0);
        let expect = (150_000.0 * 3.0 + 10_000.0 * 15.0) / 1e6;
        assert!((request_cost(&p, &small, true) - expect).abs() < 1e-9);

        // Prompt over 200k: every component reprices, output included.
        let big = usage(250_000.0, 10_000.0, 0.0, 0.0, 0.0);
        let expect = (250_000.0 * 6.0 + 10_000.0 * 22.5) / 1e6;
        assert!((request_cost(&p, &big, true) - expect).abs() < 1e-9);

        // Aggregated sources opt out and stay on base rates.
        let expect = (250_000.0 * 3.0 + 10_000.0 * 15.0) / 1e6;
        assert!((request_cost(&p, &big, false) - expect).abs() < 1e-9);

        // Cache reads count toward the threshold even with tiny input.
        let cached = usage(1_000.0, 0.0, 240_000.0, 0.0, 0.0);
        let expect = (1_000.0 * 6.0 + 240_000.0 * 0.6) / 1e6;
        assert!((request_cost(&p, &cached, true) - expect).abs() < 1e-9);
    }

    #[test]
    fn one_hour_cache_writes_bill_twice_input() {
        let p = Price::flat(4.0, 20.0, 0.4, 5.0);
        let u = usage(0.0, 0.0, 0.0, 0.0, 1_000_000.0);
        assert!((request_cost(&p, &u, true) - 8.0).abs() < 1e-9);

        // An explicit catalog rate wins over the ×2 convention.
        let mut p = p;
        p.cache_write_1h = Some(9.0);
        assert!((request_cost(&p, &u, true) - 9.0).abs() < 1e-9);
    }

    #[test]
    fn supplement_keeps_more_than_64_alias_rules() {
        // The live feed is past 100 rules; a 64-cap dropped Daybreak and
        // every Cursor Router "Auto Balanced" prose name.
        let mut rules = Vec::new();
        for i in 0..70 {
            rules.push(serde_json::json!({
                "pattern": format!("^dummy-{i}$"),
                "canonical": "auto"
            }));
        }
        rules.push(serde_json::json!({
            "pattern": "^(?:gpt-)?daybreak-blue-latest$",
            "canonical": "gpt-5.6-sol"
        }));
        let mut store = super::Store::default();
        super::apply_supplement(&mut store, &serde_json::json!({ "alias_rules": rules }));
        assert_eq!(store.alias_rules.len(), 71);
        assert!(store.alias_rules.iter().any(|(_, c)| c == "gpt-5.6-sol"));
    }

    /// Live probe: fetches the three catalogs and resolves a few real slugs.
    /// Run via `cargo test --lib pricing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_probe() {
        super::ensure_fresh();
        let mut matrix: Vec<String> = vec![
            "claude-opus-4-8".into(),
            "gpt-5.1-codex-max-xhigh".into(),
            "composer-2.5".into(),
            "claude-4.5-haiku-thinking".into(),
            "gpt-5".into(),
            "some-unknown-model-xyz".into(),
        ];
        // The full GPT-5.6 family surface Cursor/Devin can emit: every
        // effort tier, Max/Ultra modes, fast tier, and their compositions.
        for base in ["gpt-5.6-luna", "gpt-5.6-terra", "gpt-5.6-sol"] {
            matrix.push(base.to_string());
            for suffix in [
                "-light", "-low", "-medium", "-high", "-xhigh", "-max", "-ultra", "-fast",
                "-max-xhigh", "-ultra-high", "-max-fast", "-fast-high",
                "-light-fast", "-xhigh-fast", "-ultra-fast", "-max-fast-xhigh",
            ] {
                matrix.push(format!("{base}{suffix}"));
            }
        }
        for model in &matrix {
            match super::lookup(model) {
                Some(p) => eprintln!(
                    "{model}: in=${:.2} out=${:.2} cr=${:.3} cw=${:.2} (per 1M)",
                    p.input, p.output, p.cache_read, p.cache_write
                ),
                None => eprintln!("{model}: UNPRICED"),
            }
        }
    }

    #[test]
    fn override_editor_validates_required_rates() {
        assert!(super::parsed_overrides(r#"{"m":{"input":1,"output":2}}"#).is_ok());
        assert!(super::parsed_overrides(r#"{"m":{"input":1}}"#).is_err());
        assert!(super::parsed_overrides(r#"{"m":{"input":-1,"output":2}}"#).is_err());
        assert!(super::parsed_overrides("not json").is_err());
        assert!(super::parsed_overrides("[]").is_err());
    }

    /// Windows stay historical; overrides are forward-only observations now,
    /// so they no longer rewrite an in-window historical lookup. `lookup()`
    /// still prefers the override for new pins.
    #[test]
    fn lookup_at_prefers_window_over_override() {
        let _guard = GLOBAL_STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let window = super::Price::flat(3.0, 4.0, 0.2, 3.0);
        let over = super::Price::flat(5.0, 6.0, 0.3, 5.0);
        super::set_schedules(vec![super::PriceWindow {
            model_prefix: "pane-sched-",
            start_ms: 1_000,
            end_ms: 2_000,
            price: window,
        }]);
        super::set_overrides(
            [("pane-sched-override".to_string(), over)]
                .into_iter()
                .collect(),
        );

        assert_eq!(super::lookup_at(1_500, "pane-sched-model"), Some(window));
        assert_eq!(super::lookup_at(500, "pane-sched-model"), None);
        assert_eq!(super::lookup_at(1_500, "pane-sched-other"), Some(window));
        assert_eq!(super::lookup_at(1_500, "pane-sched-override"), Some(window));
        assert_eq!(super::lookup("pane-sched-override"), Some(over));
        // Outside any window the catalog path still honours the override.
        assert_eq!(super::lookup_at(500, "pane-sched-override"), Some(over));
        assert_eq!(super::lookup_at(1_500, "pane-not-in-catalog"), None);

        super::set_schedules(Vec::new());
        super::set_overrides(std::collections::HashMap::new());
    }

    /// #104-7 — vendors stamp release dates into the slug. Left attached, the
    /// row misses every table and prices at zero, which the spend view shows as
    /// free rather than unknown. Both published spellings must peel.
    #[test]
    fn a_dated_slug_prices_as_its_base_model() {
        let price = super::Price::flat(3.0, 15.0, 0.3, 3.75);
        // A hand-built store keeps this about the resolution rule itself: no
        // live catalogs, no memo, no dependence on which test ran before.
        let mut store = super::Store::default();
        store.supplement.insert("zqx-base".to_string(), price);
        assert_eq!(super::resolve(&store, "zqx-base-20250514", 0), Some(price), "compact YYYYMMDD");
        assert_eq!(super::resolve(&store, "zqx-base-2025-05-14", 0), Some(price), "dashed YYYY-MM-DD");
        assert_eq!(super::resolve(&store, "ZQX-Base-20250514", 0), Some(price), "case folds first");
    }

    /// The peel must not become a licence to guess. A tail that is not a
    /// plausible date keeps its identity, and a real date whose base is unknown
    /// stays unpriced instead of borrowing a neighbour's rates.
    #[test]
    fn an_implausible_or_unknown_date_is_never_guessed_at() {
        let price = super::Price::flat(1.0, 2.0, 0.1, 1.0);
        let mut store = super::Store::default();
        store.supplement.insert("zqx-base".to_string(), price);
        assert_eq!(super::resolve(&store, "zqx-base-99999999", 0), None, "month 99 is not a date");
        assert_eq!(super::resolve(&store, "zqx-base-20251340", 0), None, "month 13 / day 40 is not a date");
        assert_eq!(super::resolve(&store, "zqx-ghost-20250514", 0), None, "a real date with no base stays unpriced");
        assert!(super::strip_date_suffix("zqx-base-20250514").is_some());
        // Only the trailing stamp peels: the segment before it survives.
        assert_eq!(super::strip_date_suffix("zqx-base-2-2025-05-14"), Some("zqx-base-2"));
    }

    /// #104-7 — the env grammar is the only place a user can teach the pricer a
    /// local slug, so malformed entries must be dropped rather than stored.
    #[test]
    fn env_alias_pairs_are_normalised_and_validated() {
        let map = super::parse_alias_pairs("Logged-Slug = Table-Slug , broken, =empty, same=same, a=b");
        assert_eq!(map.get("logged-slug").map(String::as_str), Some("table-slug"));
        assert_eq!(map.get("a").map(String::as_str), Some("b"));
        assert_eq!(map.len(), 2, "broken, empty and self-referential pairs are dropped");
    }
}
