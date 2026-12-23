use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

const ORIGIN: &str = "https://modeldial.com";
const PAGE: &str = "https://modeldial.com/subscriptions";
const SOURCE_URL: &str = "https://modeldial.com/subscriptions";
const MAX_RESPONSE: usize = 6 * 1024 * 1024;
const MAX_REFERENCE_AGE_DAYS: i64 = 45;
const CACHE_FILE: &str = "modeldial-reference.json";
/// Bump when catalog_keys() or the parsed record set changes, so a cached
/// copy from the same publication date is re-parsed instead of hiding new
/// plans (e.g. StepFun Step Plan monthly pools).
const CATALOG_VERSION: u32 = 3;
const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(15 * 60);
const BUNDLED_REFERENCE: &str = include_str!("modeldial_reference.json");

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Bounds {
    low: f64,
    high: f64,
    /// Conservative single baseline used for point estimates. The range stays
    /// available for diagnostics, but the product never shows it as a quota.
    standard: f64,
    high_known: bool,
    samples: u32,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PlanQuota {
    five_hour: Option<Bounds>,
    weekly: Option<Bounds>,
    monthly: Option<Bounds>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct QuotaReference {
    source: String,
    source_url: String,
    published: String,
    retrieved_at: String,
    plans: BTreeMap<String, PlanQuota>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredReference {
    reference: QuotaReference,
    #[serde(default)]
    checked_at_ms: i64,
    #[serde(default)]
    catalog_version: u32,
    #[serde(default)]
    page_signature: String,
    #[serde(default)]
    dataset_chunk: Option<String>,
    #[serde(default)]
    scanned_chunks: Vec<String>,
}

struct ReferenceState {
    stored: Option<StoredReference>,
    current: Option<QuotaReference>,
    last_checked: Option<Instant>,
    last_failed: bool,
}

#[derive(Deserialize)]
struct QuotaRecord {
    provider: String,
    plan: String,
    model_en: String,
    record_status: String,
    kind: String,
    token_basis: String,
    archive: bool,
    conflict: bool,
    five_hour_limit: Option<String>,
    five_hour_tokens: Option<f64>,
    five_hour_tokens_high: Option<f64>,
    weekly_tokens: Option<f64>,
    weekly_tokens_high: Option<f64>,
    weekly_limit: Option<String>,
    tokens: Option<f64>,
    tokens_high: Option<f64>,
    quota_pool: Option<String>,
}

static SCRIPTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<script\b[^>]*\bsrc="(/_next/static/chunks/[\w.-]+\.js)""#).unwrap());
static CHUNKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(/_next/static/chunks/[\w.-]+\.js)"#).unwrap());
static PUBLISHED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"ModelDial 实测与公开样本（(\d{4}-\d{2}-\d{2})）").unwrap());
static DATASETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"JSON\.parse\('((?:[^'\\]|\\.)+)'\)"#).unwrap());
static JS_ESCAPES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\\(['\\])"#).unwrap());
static CACHE: Mutex<Option<ReferenceState>> = Mutex::const_new(None);
static SYNC: Mutex<()> = Mutex::const_new(());

fn add_bounds(bounds: &mut Option<Bounds>, low: Option<f64>, high: Option<f64>) {
    let Some(low) = low.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1e12) else {
        return;
    };
    let (high, high_known) = match high.filter(|value| value.is_finite() && *value >= low && *value <= 1e12) {
        Some(value) => (value, true),
        None => (low, false),
    };
    *bounds = Some(match *bounds {
        Some(previous) => Bounds {
            low: previous.low.min(low),
            high: previous.high.max(high),
            standard: previous.standard.min(low),
            high_known: previous.high_known && high_known,
            samples: previous.samples.saturating_add(1),
        },
        None => Bounds { low, high, standard: low, high_known, samples: 1 },
    });
}

fn published_age_days(published: &str, today: chrono::NaiveDate) -> Result<i64, String> {
    let date = chrono::NaiveDate::parse_from_str(published, "%Y-%m-%d")
        .map_err(|error| error.to_string())?;
    Ok((today - date).num_days())
}

fn reference_is_fresh(reference: &QuotaReference, today: chrono::NaiveDate) -> bool {
    published_age_days(&reference.published, today)
        .map(|age| (0..=MAX_REFERENCE_AGE_DAYS).contains(&age))
        .unwrap_or(false)
}

fn catalog_keys(record: &QuotaRecord) -> Vec<String> {
    let plan = &record.plan;
    match record.provider.as_str() {
        "openai" if record.model_en.starts_with("GPT-")
            && matches!(plan.as_str(), "Plus" | "Pro 100" | "Pro 200" | "Pro 500") => vec![plan.clone()],
        "anthropic" => {
            let title = plan.split(" · ").next().unwrap_or(plan);
            if !matches!(title, "Pro" | "Max 5x" | "Max 20x" | "Ultra") {
                return Vec::new();
            }
            ["Sonnet", "Opus", "Fable"].into_iter()
                .find(|family| record.model_en.starts_with(family))
                .map(|family| {
                    let specific = format!("Claude · {title} · {family}");
                    if family == "Fable" { vec![specific] } else { vec![format!("Claude · {title}"), specific] }
                }).unwrap_or_default()
        }
        "google-antigravity" => {
            let tier = plan.strip_suffix(" · Antigravity").unwrap_or(plan);
            match record.quota_pool.as_deref() {
                Some("gemini-shared") => vec![format!("Antigravity · {tier}")],
                Some("argon-weekly") => vec![format!("Antigravity · {tier} · Argon")],
                _ => Vec::new(),
            }
        }
        "glm-cn" | "zai" => vec![format!("GLM · {plan}")],
        "kimi-cn-new" => vec![format!("Kimi CN · {plan}")],
        "minimax" | "minimax-cn" => vec![format!("MiniMax · {plan} · {}", record.model_en)],
        "mimo" | "mimo-cn" => vec![format!("MiMo · {plan}")],
        "stepfun-cn" => vec![format!("StepFun · {}", plan.split(" · ").next().unwrap_or(plan))],
        _ => Vec::new(),
    }
}

/// ModelDial's subscription page also carries plan-level monthly token
/// estimates for products whose quota is sold as a credit/spend cap
/// (OpenDesign Go). Its dataset array does not include them, so read the
/// rendered plan list too. Values are literal medians of published samples:
/// resolve a number literal or the page's `Y([a,b])` median helper, never
/// arbitrary JavaScript.
fn plan_budget_references(script: &str) -> BTreeMap<String, PlanQuota> {
    static PLAN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"id:"opendesign-([a-z0-9-]+)",platform:"opendesign".{0,500}?monthlyTokens:([A-Za-z0-9_$.]+)"#).unwrap()
    });
    let mut out = BTreeMap::new();
    for capture in PLAN.captures_iter(script) {
        let tier = &capture[1];
        let expr = &capture[2];
        let Some(tokens) = plan_token_value(script, expr) else { continue };
        let mut name = tier.to_owned();
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let key = format!("OpenDesign · {name}");
        // ModelDial's own OpenDesign note derives the monthly figure as a
        // four-week multiple of the weekly progress projection. Use that
        // same ratio for the weekly window so Pane's existing
        // remaining-percent scaling stays honest.
        let week = tokens / 4.0;
        let bounds = |value: f64| Bounds {
            low: value, high: value, standard: value, high_known: false, samples: 2,
        };
        out.insert(key, PlanQuota {
            five_hour: None,
            weekly: Some(bounds(week)),
            monthly: Some(bounds(tokens)),
        });
    }
    out
}

fn plan_token_value(script: &str, expr: &str) -> Option<f64> {
    if let Ok(value) = expr.parse::<f64>() {
        return (value.is_finite() && value > 0.0).then_some(value);
    }
    let median = Regex::new(&format!(r#"\b{}=Y\(\[([^\]]+)\]\)"#, regex::escape(expr))).ok()?;
    let values: Vec<f64> = median.captures(script)?.get(1)?.as_str()
        .split(',')
        .map(|item| item.trim().parse::<f64>())
        .collect::<Result<_, _>>().ok()?;
    if values.is_empty() || values.iter().any(|value| !value.is_finite() || *value <= 0.0) {
        return None;
    }
    let mut sorted = values;
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    })
}

fn parse_reference(script: &str, published: &str, retrieved_at: &str) -> Option<QuotaReference> {
    for data in DATASETS.captures_iter(script).filter_map(|capture| capture.get(1)) {
        let raw = data.as_str();
        if !raw.starts_with("[{") || !raw.contains(r#""weekly_tokens""#) {
            continue;
        }
        let json = JS_ESCAPES.replace_all(raw, "$1");
        let Ok(records) = serde_json::from_str::<Vec<serde_json::Value>>(&json) else {
            continue;
        };
        let records: Vec<_> = records.into_iter().filter_map(|record| serde_json::from_value::<QuotaRecord>(record).ok()).collect();
        let mut plans = std::collections::BTreeMap::<String, PlanQuota>::new();
        for record in &records {
            if record.archive
                || record.conflict
                || record.record_status != "current"
                || record.kind != "estimate"
                || record.token_basis.trim().is_empty()
            {
                continue;
            }
            for key in catalog_keys(record) {
                let quota = plans.entry(key).or_default();
                if !matches!(record.five_hour_limit.as_deref(), Some("none" | "verified-none")) {
                    add_bounds(&mut quota.five_hour, record.five_hour_tokens, record.five_hour_tokens_high);
                }
                if record.weekly_limit.as_deref() != Some("none") {
                    add_bounds(&mut quota.weekly, record.weekly_tokens, record.weekly_tokens_high);
                }
                if matches!(record.provider.as_str(), "mimo" | "mimo-cn" | "stepfun-cn")
                    || (record.provider == "kimi-cn-new" && record.weekly_limit.as_deref() == Some("none"))
                {
                    add_bounds(&mut quota.monthly, record.tokens, record.tokens_high);
                }
            }
        }
        plans.retain(|_, quota| quota.five_hour.is_some() || quota.weekly.is_some() || quota.monthly.is_some());
        if plans.get("Plus").is_some_and(|quota| quota.weekly.is_some()) {
            for (key, quota) in plan_budget_references(script) {
                plans.entry(key).or_insert(quota);
            }
            return Some(QuotaReference {
                source: "ModelDial".to_owned(),
                source_url: SOURCE_URL.to_owned(),
                published: published.to_owned(),
                retrieved_at: retrieved_at.to_owned(),
                plans,
            });
        }
    }
    None
}

async fn read_public_text(mut response: reqwest::Response, host: &str) -> Result<Result<String, String>, reqwest::Error> {
    if response.url().scheme() != "https" || response.url().host_str() != Some(host) {
        return Ok(Err("Quota reference redirected outside its public site".into()));
    }
    if !response.status().is_success() {
        return Ok(Err(format!("ModelDial returned HTTP {}", response.status().as_u16())));
    }
    if response.content_length().is_some_and(|size| size > MAX_RESPONSE as u64) {
        return Ok(Err("ModelDial response exceeded the size limit".into()));
    }
    let gzip = response.headers().get(reqwest::header::CONTENT_ENCODING)
        .is_some_and(|encoding| encoding == "gzip");
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Ok(Err("ModelDial response exceeded the size limit".into()));
        }
        body.extend_from_slice(&chunk);
    }
    if gzip {
        let mut decoded = Vec::new();
        let reader = flate2::read::MultiGzDecoder::new(body.as_slice());
        if let Err(error) = reader.take(MAX_RESPONSE as u64 + 1).read_to_end(&mut decoded) {
            return Ok(Err(format!("could not decompress ModelDial response: {error}")));
        }
        if decoded.len() > MAX_RESPONSE {
            return Ok(Err("ModelDial response exceeded the decoded size limit".into()));
        }
        body = decoded;
    }
    Ok(String::from_utf8(body).map_err(|error| error.to_string()))
}

pub(crate) async fn get_public_text(url: &str) -> Result<String, String> {
    fetch_public_text(url, "modeldial.com").await
}

async fn fetch_public_text(url: &str, host: &str) -> Result<String, String> {
    let timeout = Duration::from_secs(15);
    let request = |client: &reqwest::Client| {
        client.get(url).header(reqwest::header::ACCEPT_ENCODING, "gzip").timeout(timeout)
    };
    let response = crate::providers::send_with_direct_fallback(request).await?;
    match read_public_text(response, host).await {
        Ok(text) => text,
        Err(_) => {
            let direct = request(&crate::providers::http_direct()).send().await
                .map_err(|error| crate::providers::error_chain(&error))?;
            read_public_text(direct, host).await.map_err(|error| crate::providers::error_chain(&error))?
        }
    }
}

fn page_scripts(page: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut scripts: Vec<String> = SCRIPTS
        .captures_iter(page)
        .chain(CHUNKS.captures_iter(page))
        .filter_map(|capture| capture.get(1).map(|path| path.as_str().to_owned()))
        .filter(|path| seen.insert(path.clone()))
        .take(40)
        .collect();
    scripts.sort();
    scripts.dedup();
    scripts
}

fn page_published(page: &str) -> Result<String, String> {
    let published = PUBLISHED
        .captures(page)
        .and_then(|capture| capture.get(1))
        .ok_or("ModelDial did not publish a quota reference date")?
        .as_str();
    let age_days = published_age_days(published, chrono::Utc::now().date_naive())?;
    if !(0..=MAX_REFERENCE_AGE_DAYS).contains(&age_days) {
        return Err(format!("ModelDial quota reference is {age_days} days old; refusing a stale estimate"));
    }
    Ok(published.to_owned())
}

fn page_signature(published: &str, scripts: &[String]) -> String {
    format!("{published}\n{}", scripts.join("\n"))
}

fn reusable_cache(cache: &StoredReference, scripts: &[String], published: &str) -> bool {
    cache.catalog_version == CATALOG_VERSION
        && cache.reference.published == published
        && cache
            .dataset_chunk
            .as_deref()
            .is_some_and(|chunk| scripts.iter().any(|script| script == chunk))
}

fn chunks_to_scan(
    scripts: &[String],
    cache: Option<&StoredReference>,
    published: &str,
) -> Vec<String> {
    let Some(cache) = cache else {
        return scripts.to_vec();
    };
    if reusable_cache(cache, scripts, published) {
        return Vec::new();
    }
    let scanned: BTreeSet<&str> = cache.scanned_chunks.iter().map(String::as_str).collect();
    let mut todo: Vec<String> = scripts
        .iter()
        .filter(|script| !scanned.contains(script.as_str()))
        .cloned()
        .collect();
    if cache.reference.published != published {
        if let Some(dataset) = cache.dataset_chunk.as_deref() {
            if scripts.iter().any(|script| script == dataset)
                && !todo.iter().any(|script| script == dataset)
            {
                todo.push(dataset.to_owned());
            }
        }
    }
    if todo.is_empty() {
        scripts.to_vec()
    } else {
        todo
    }
}

async fn sync_reference_from_page(
    page: &str,
    cached: Option<StoredReference>,
) -> Result<StoredReference, String> {
    let published = page_published(page)?;
    let scripts = page_scripts(page);
    let signature = page_signature(&published, &scripts);
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Some(cache) = &cached {
        if cache.catalog_version == CATALOG_VERSION && cache.page_signature == signature {
            let mut next = cache.clone();
            next.checked_at_ms = now_ms;
            return Ok(next);
        }
        if reusable_cache(cache, &scripts, &published) {
            let mut next = cache.clone();
            next.checked_at_ms = now_ms;
            next.page_signature = signature;
            next.scanned_chunks.retain(|chunk| scripts.contains(chunk));
            return Ok(next);
        }
    }
    let retrieved_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let to_scan = chunks_to_scan(&scripts, cached.as_ref(), &published);
    let mut requests = JoinSet::new();
    for path in &to_scan {
        let path = path.clone();
        let url = format!("{ORIGIN}{path}");
        requests.spawn(async move {
            let script = get_public_text(&url).await;
            (path, script)
        });
    }
    let mut dataset: Option<(String, String)> = None;
    let mut fetched = Vec::new();
    let mut last_error = None;
    while let Some(result) = requests.join_next().await {
        match result {
            Ok((path, Ok(script))) => {
                fetched.push(path.clone());
                if dataset.is_none()
                    && script.contains(r#""weekly_tokens""#)
                    && script.contains("JSON.parse('")
                {
                    dataset = Some((path, script));
                }
            }
            Ok((_, Err(error))) => last_error = Some(error),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    let scanned_chunks: Vec<String> = {
        let mut set: BTreeSet<String> = cached
            .iter()
            .flat_map(|cache| cache.scanned_chunks.iter().cloned())
            .filter(|chunk| scripts.contains(chunk))
            .collect();
        set.extend(fetched);
        set.into_iter().collect()
    };
    if let Some((dataset_chunk, script)) = dataset {
        let reference = parse_reference(&script, &published, &retrieved_at)
            .ok_or_else(|| format!("ModelDial dataset in {dataset_chunk} could not be parsed"))?;
        return Ok(StoredReference {
            reference,
            checked_at_ms: now_ms,
            catalog_version: CATALOG_VERSION,
            page_signature: signature,
            dataset_chunk: Some(dataset_chunk),
            scanned_chunks,
        });
    }
    if let Some(cache) = cached {
        if reusable_cache(&cache, &scripts, &published) {
            let mut next = cache;
            next.checked_at_ms = now_ms;
            next.page_signature = signature;
            next.scanned_chunks.retain(|chunk| scripts.contains(chunk));
            return Ok(next);
        }
    }
    let suffix = last_error
        .map(|error| format!("; last fetch error: {error}"))
        .unwrap_or_default();
    Err(format!(
        "no subscription quota dataset in {} ModelDial assets{suffix}",
        scripts.len()
    ))
}

async fn sync_reference(cached: Option<StoredReference>) -> Result<StoredReference, String> {
    let page = get_public_text(PAGE).await?;
    sync_reference_from_page(&page, cached).await
}

async fn fetch_reference() -> Result<QuotaReference, String> {
    Ok(sync_reference(None).await?.reference)
}

fn cache_path() -> PathBuf {
    crate::providers::config_dir().join(CACHE_FILE)
}

fn load_stored_reference() -> Option<StoredReference> {
    let raw = std::fs::read_to_string(cache_path()).ok()?;
    let stored: StoredReference = serde_json::from_str(&raw).ok()?;
    (!stored.reference.published.is_empty() && !stored.reference.plans.is_empty()).then_some(stored)
}

fn persist_stored_reference(stored: &StoredReference) -> Result<(), String> {
    let body = serde_json::to_string_pretty(stored).map_err(|error| error.to_string())?;
    crate::state_file::write_json_atomic(&cache_path(), body)
}

fn bundled_reference() -> Option<QuotaReference> {
    static BUNDLED: LazyLock<Option<QuotaReference>> =
        LazyLock::new(|| serde_json::from_str(BUNDLED_REFERENCE).ok());
    BUNDLED.clone()
}

fn choose_current(
    cached: Option<&StoredReference>,
    bundled: Option<QuotaReference>,
) -> Option<QuotaReference> {
    match (cached.map(|entry| entry.reference.clone()), bundled) {
        (Some(cached), Some(bundled)) => Some(if bundled.published > cached.published {
            bundled
        } else {
            cached
        }),
        (Some(cached), None) => Some(cached),
        (None, Some(bundled)) => Some(bundled),
        (None, None) => None,
    }
}

fn new_state() -> ReferenceState {
    let stored = load_stored_reference();
    let today = chrono::Utc::now().date_naive();
    let current = choose_current(
        stored
            .as_ref()
            .filter(|entry| entry.catalog_version == CATALOG_VERSION)
            .filter(|entry| reference_is_fresh(&entry.reference, today)),
        bundled_reference().filter(|reference| reference_is_fresh(reference, today)),
    );
    ReferenceState {
        stored,
        current,
        last_checked: None,
        last_failed: false,
    }
}

async fn sync_and_store(force: bool) -> Option<QuotaReference> {
    let _guard = SYNC.lock().await;
    {
        let guard = CACHE.lock().await;
        if !force {
            if let Some(state) = guard.as_ref() {
                let ttl = if state.last_failed { RETRY_INTERVAL } else { CHECK_INTERVAL };
                if state.last_checked.is_some_and(|at| at.elapsed() < ttl) {
                    let today = chrono::Utc::now().date_naive();
                    return state
                        .current
                        .clone()
                        .filter(|reference| reference_is_fresh(reference, today));
                }
            }
        }
    }
    let cached = CACHE.lock().await.as_ref().and_then(|state| state.stored.clone());
    let outcome = sync_reference(cached).await;
    let checked = Instant::now();
    match outcome {
        Ok(stored) => {
            if let Err(error) = persist_stored_reference(&stored) {
                eprintln!("[modeldial] cache write: {error}");
            }
            let mut guard = CACHE.lock().await;
            let state = guard.get_or_insert_with(new_state);
            state.current = Some(stored.reference.clone());
            state.stored = Some(stored);
            state.last_checked = Some(checked);
            state.last_failed = false;
            state.current.clone()
        }
        Err(error) => {
            eprintln!("[modeldial] {error}");
            let _ = std::fs::remove_file(cache_path());
            let mut guard = CACHE.lock().await;
            let state = guard.get_or_insert_with(new_state);
            state.current = None;
            state.stored = None;
            state.last_checked = Some(checked);
            state.last_failed = true;
            None
        }
    }
}

pub(crate) async fn cached_reference(force: bool) -> Option<QuotaReference> {
    let mut guard = CACHE.lock().await;
    if guard.is_none() {
        *guard = Some(new_state());
    }
    let (current, due) = {
        let state = guard.as_ref().unwrap();
        let ttl = if state.last_failed { RETRY_INTERVAL } else { CHECK_INTERVAL };
        let due = state.last_checked.map_or(true, |at| at.elapsed() >= ttl);
        let today = chrono::Utc::now().date_naive();
        let current = state
            .current
            .clone()
            .filter(|reference| reference_is_fresh(reference, today));
        (current, due)
    };
    drop(guard);
    if force || current.is_none() {
        return sync_and_store(force).await;
    }
    if due {
        tokio::spawn(async {
            let _ = sync_and_store(false).await;
        });
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_current_openai_ranges_and_ignores_missing_five_hour_pools() {
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"five_hour_tokens":10,"weekly_tokens":60},{"provider":"openai","plan":"Plus","model_en":"GPT-6.1 Terra","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"five_hour_tokens":20,"weekly_tokens":100,"weekly_tokens_high":120,"note":"vendor\'s estimate"},{"provider":"openai","plan":"Plus","model_en":"GPT-5 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":true,"conflict":false,"five_hour_tokens":1,"weekly_tokens":1},{"provider":"openai","plan":"Pro 100","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"five_hour_limit":"none","five_hour_tokens":100,"weekly_tokens":1000}]')"#;
        let reference = parse_reference(script, "2026-11-25", "2026-12-05T00:00:00Z").expect("published dataset");
        assert_eq!(reference.published, "2026-11-25");
        assert_eq!(reference.source, "ModelDial");
        assert_eq!(reference.plans["Plus"].weekly.expect("week").samples, 2);
        assert_eq!(reference.plans["Plus"].weekly.expect("week").low, 60.0);
        assert_eq!(reference.plans["Plus"].weekly.expect("week").high, 120.0);
        assert!(!reference.plans["Plus"].weekly.expect("week").high_known);
        assert!(!reference.plans["Plus"].five_hour.expect("five hour").high_known);
        assert_eq!(reference.plans["Plus"].five_hour.expect("five hour").high, 20.0);
        assert!(reference.plans["Pro 100"].five_hour.is_none());
        assert!(parse_reference("use a different data format", "2026-11-25", "2026-12-05T00:00:00Z").is_none());
    }

    #[test]
    fn reads_weekly_pools_with_a_cache_read_token_mix() {
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60},{"provider":"google-antigravity","plan":"AI Pro · Antigravity","model_en":"Gemini 4 Argon","kind":"estimate","token_basis":"measured_quota_delta","record_status":"current","archive":false,"conflict":false,"weekly_tokens":100,"five_hour_limit":"none","quota_pool":"argon-weekly","calculation":{"token_mix":{"uncached_input":0.6,"cache_read":0.0,"output":0.4}}}]')"#;
        let reference = parse_reference(script, "2026-11-25", "2026-12-05T00:00:00Z").expect("published dataset");
        let argon = &reference.plans["Antigravity · AI Pro · Argon"];
        assert_eq!(argon.weekly.expect("week").low, 100.0);
        assert!(argon.five_hour.is_none());
    }

    #[test]
    fn reports_a_closed_upper_bound_only_when_every_record_has_one() {
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60,"weekly_tokens_high":80},{"provider":"openai","plan":"Plus","model_en":"GPT-6.1 Terra","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":100,"weekly_tokens_high":120}]')"#;
        let reference = parse_reference(script, "2026-11-25", "2026-12-05T00:00:00Z").expect("dataset");
        let weekly = reference.plans["Plus"].weekly.expect("week");
        assert!(weekly.high_known);
        assert_eq!(weekly.high, 120.0);
    }

    #[test]
    fn rejects_invalid_or_stale_reference_dates() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        assert_eq!(published_age_days("2026-11-25", today).unwrap(), 10);
        assert!(published_age_days("2026-10-01", today).unwrap() > MAX_REFERENCE_AGE_DAYS);
        assert!(published_age_days("not-a-date", today).is_err());
        assert!(published_age_days("2026-10-21", today).unwrap() == MAX_REFERENCE_AGE_DAYS);
        assert!(published_age_days("2026-10-20", today).unwrap() > MAX_REFERENCE_AGE_DAYS);
        let reference = parse_reference(
            r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60}]')"#,
            "2026-10-21",
            "2026-12-05T00:00:00Z",
        ).expect("dataset");
        assert!(reference_is_fresh(&reference, today));
        let stale = QuotaReference { published: "2026-10-20".into(), ..reference };
        assert!(!reference_is_fresh(&stale, today));
    }

    #[tokio::test]
    #[ignore = "live public ModelDial smoke test"]
    async fn reads_live_modeldial_catalog() {
        let reference = fetch_reference().await.expect("live subscription dataset");
        assert!(reference.plans["Plus"].five_hour.is_some());
        assert!(reference.plans["Plus"].weekly.is_some());
        assert!(reference.plans["Pro 100"].five_hour.is_none());
        assert!(reference.plans["Claude · Max 5x · Fable"].weekly.is_some());
        assert!(reference.plans["Antigravity · AI Pro"].five_hour.is_some());
        assert!(reference.plans["GLM · Pro · International"].five_hour.is_some());
        assert!(reference.plans["Kimi CN · Max"].monthly.is_some());
        assert!(reference.plans["MiniMax · CN Scale · MiniMax M4"].weekly.is_some());
        assert!(reference.plans["MiMo · CN Pro"].monthly.is_some());
        assert!(reference.plans["MiMo · Pro"].weekly.is_none());
        assert!(reference.plans["StepFun · Plus"].monthly.is_some());
        assert!(reference.plans["StepFun · Plus"].five_hour.is_none());
        assert_eq!(reference.plans["OpenDesign · Go"].monthly.expect("opendesign").standard, 5_871_850_000.0);
        assert_eq!(reference.plans["OpenDesign · Go"].weekly.expect("opendesign week").standard, 1_467_962_500.0);
        assert_eq!(reference.source_url, SOURCE_URL);
        assert!(!reference.retrieved_at.is_empty());
        println!("{} · {} plan and pool references", reference.published, reference.plans.len());
    }

    #[tokio::test]
    #[ignore = "maintenance: refresh the bundled ModelDial reference from the live public catalog"]
    async fn refresh_bundled_reference() {
        let reference = fetch_reference().await.expect("live subscription dataset");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/modeldial_reference.json");
        let body = serde_json::to_string_pretty(&reference).expect("serialize reference");
        crate::state_file::write_json_atomic(&path, body).expect("write bundled reference");
    }

    #[test]
    fn reads_stepfun_monthly_pools_without_weekly_windows() {
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60},{"provider":"stepfun-cn","plan":"Plus · China","model_en":"Step 5","kind":"estimate","token_basis":"verified_formula_coding_mix_estimate","record_status":"current","archive":false,"conflict":false,"tokens":1677148846.9601676,"five_hour_limit":"none","weekly_limit":"none"},{"provider":"stepfun-cn","plan":"Max · China","model_en":"Step 5","kind":"estimate","token_basis":"verified_formula_coding_mix_estimate","record_status":"current","archive":false,"conflict":false,"tokens":20964360587.002094,"five_hour_limit":"none","weekly_limit":"none"}]')"#;
        let reference = parse_reference(script, "2026-12-19", "2026-12-19T00:00:00Z").expect("dataset");
        let plus = reference.plans["StepFun · Plus"].monthly.expect("monthly");
        assert_eq!(plus.low, 1677148846.9601676);
        assert!(!plus.high_known);
        assert!(reference.plans["StepFun · Plus"].five_hour.is_none());
        assert!(reference.plans["StepFun · Plus"].weekly.is_none());
        assert_eq!(reference.plans["StepFun · Max"].monthly.expect("monthly").standard, 20964360587.002094);
    }

    #[test]
    fn reads_opendesign_plan_budget_tokens_from_the_subscription_script() {
        let script = r#"var Y=function(v){return v[0]},e5=1;et=Y([57437e5,6e9]);JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60}]');var plans=[{id:"opendesign-go",platform:"opendesign",name:{zh:"Go",en:"Go"},price:10,currency:"USD",monthlyTokens:et,basis:{zh:"2 位作者 · 周进度与月自报"}},{id:"ollama-pro",platform:"ollama",name:{zh:"Pro",en:"Pro"},monthlyTokens:1364e5/1.52*60}];"#;
        let reference = parse_reference(script, "2026-12-19", "2026-12-19T00:00:00Z").expect("dataset");
        let go = &reference.plans["OpenDesign · Go"];
        assert_eq!(go.monthly.expect("monthly").standard, 5_871_850_000.0);
        assert_eq!(go.weekly.expect("weekly").standard, 1_467_962_500.0);
        assert!(!go.monthly.expect("monthly").high_known);
        assert!(go.five_hour.is_none());
        // Arithmetic expressions for other platforms are ignored, not guessed.
        assert!(!reference.plans.contains_key("Ollama · Pro"));
    }

    #[test]
    fn ignores_malformed_opendesign_plan_expressions() {
        let script = r#"et=Y([0,6e9]);JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","kind":"estimate","token_basis":"scenario","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60}]');var plans=[{id:"opendesign-go",platform:"opendesign",name:{zh:"Go",en:"Go"},monthlyTokens:et}];"#;
        let reference = parse_reference(script, "2026-12-19", "2026-12-19T00:00:00Z").expect("dataset");
        assert!(!reference.plans.contains_key("OpenDesign · Go"));
    }

    #[test]
    fn incremental_cache_reuses_known_dataset_and_only_rescans_changed_pages() {
        let scripts = vec!["/_next/a.js".to_owned(), "/_next/b.js".to_owned()];
        let cache = StoredReference {
            reference: QuotaReference {
                source: "ModelDial".into(),
                source_url: SOURCE_URL.into(),
                published: "2026-12-19".into(),
                retrieved_at: "2026-12-19T00:00:00Z".into(),
                plans: BTreeMap::new(),
            },
            checked_at_ms: 1,
            catalog_version: CATALOG_VERSION,
            page_signature: page_signature("2026-12-19", &scripts),
            dataset_chunk: Some("/_next/a.js".into()),
            scanned_chunks: scripts.clone(),
        };
        let mut with_new = scripts.clone();
        with_new.push("/_next/c.js".into());
        with_new.sort();
        assert!(reusable_cache(&cache, &with_new, "2026-12-19"));
        assert!(chunks_to_scan(&with_new, Some(&cache), "2026-12-19").is_empty());
        let todo = chunks_to_scan(&with_new, Some(&cache), "2026-12-20");
        assert!(todo.contains(&"/_next/c.js".to_owned()));
        assert!(todo.contains(&"/_next/a.js".to_owned()));
        assert!(!todo.contains(&"/_next/b.js".to_owned()));
    }

    #[test]
    fn chooses_the_newer_reference_between_cache_and_bundled_snapshot() {
        let cached = StoredReference {
            reference: QuotaReference {
                source: "ModelDial".into(),
                source_url: SOURCE_URL.into(),
                published: "2026-12-18".into(),
                retrieved_at: "2026-12-18T00:00:00Z".into(),
                plans: BTreeMap::new(),
            },
            checked_at_ms: 1,
            catalog_version: CATALOG_VERSION,
            page_signature: String::new(),
            dataset_chunk: None,
            scanned_chunks: Vec::new(),
        };
        let bundled = QuotaReference {
            source: "ModelDial".into(),
            source_url: SOURCE_URL.into(),
            published: "2026-12-19".into(),
            retrieved_at: "2026-12-19T00:00:00Z".into(),
            plans: BTreeMap::new(),
        };
        assert_eq!(
            choose_current(Some(&cached), Some(bundled))
                .expect("reference")
                .published,
            "2026-12-19"
        );
    }
}
