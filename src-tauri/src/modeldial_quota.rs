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
const ENTERPRISE_RATE_CARD: &str =
    "https://help.openai.com/en/articles/20001415-chatgpt-rate-card-for-enterprise-usd-pricing";
const MAX_RESPONSE: usize = 6 * 1024 * 1024;
const CACHE_FILE: &str = "modeldial-reference.json";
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
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct PlanQuota {
    five_hour: Option<Bounds>,
    weekly: Option<Bounds>,
    monthly: Option<Bounds>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct QuotaReference {
    published: String,
    plans: BTreeMap<String, PlanQuota>,
    enterprise_tokens_per_usd: Option<Bounds>,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredReference {
    reference: QuotaReference,
    #[serde(default)]
    checked_at_ms: i64,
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
    id: Option<String>,
    provider: String,
    plan: String,
    model_en: String,
    record_status: String,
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
    calculation: Option<Calculation>,
}

#[derive(Deserialize)]
struct Calculation {
    token_mix: Option<TokenMix>,
    reference_record_id: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
struct TokenMix {
    uncached_input: f64,
    #[serde(alias = "cache_read")]
    cached_input: f64,
    output: f64,
}

static SCRIPTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<script\b[^>]*\bsrc="(/_next/static/chunks/[\w.-]+\.js)""#).unwrap());
static PUBLISHED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"ModelDial 实测与公开样本（(\d{4}-\d{2}-\d{2})）").unwrap());
static DATASETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"JSON\.parse\('((?:[^'\\]|\\.)+)'\)"#).unwrap());
static JS_ESCAPES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\\(['\\])"#).unwrap());
static RATE_TABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<table\b[^>]*>.*?</table>").unwrap());
static RATE_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<tr\b[^>]*>(.*?)</tr>").unwrap());
static RATE_CELL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<td\b[^>]*>(.*?)</td>").unwrap());
static HTML_TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static CACHE: Mutex<Option<ReferenceState>> = Mutex::const_new(None);
static SYNC: Mutex<()> = Mutex::const_new(());

fn add_bounds(bounds: &mut Option<Bounds>, low: Option<f64>, high: Option<f64>) {
    let Some(low) = low.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1e12) else {
        return;
    };
    let high = high.filter(|value| value.is_finite() && *value >= low && *value <= 1e12).unwrap_or(low);
    *bounds = Some(match *bounds {
        Some(previous) => Bounds {
            low: previous.low.min(low),
            high: previous.high.max(high),
            standard: previous.standard.min(low),
        },
        None => Bounds { low, high, standard: low },
    });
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
        _ => Vec::new(),
    }
}

type EnterpriseRates = std::collections::BTreeMap<String, [f64; 3]>;

fn enterprise_rate_card(html: &str) -> Option<EnterpriseRates> {
    RATE_TABLE.find_iter(html).find_map(|table| {
        let mut rates: EnterpriseRates = BTreeMap::new();
        for row in RATE_ROW.captures_iter(table.as_str()) {
            let cells: Vec<String> = RATE_CELL
                .captures_iter(&row[1])
                .map(|cell| {
                    HTML_TAGS
                        .replace_all(&cell[1], " ")
                        .replace("&amp;", "&")
                        .replace("&#x27;", "'")
                        .replace("&nbsp;", " ")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            if cells.len() < 4 {
                continue;
            }
            let price_cells = &cells[cells.len() - 3..];
            let Some(prices) = price_cells
                .iter()
                .map(|cell| cell.trim().strip_prefix('$')?.trim().parse::<f64>().ok())
                .collect::<Option<Vec<f64>>>()
            else {
                continue;
            };
            if prices.iter().any(|rate| !rate.is_finite() || *rate <= 0.0) {
                continue;
            }
            for part in cells[0].split('/') {
                let base = part.split('(').next().unwrap_or(part);
                let name = base.trim().trim_end_matches(|c| matches!(c, '*' | '†' | '‡')).trim();
                if !name.is_empty() {
                    rates.insert(name.to_owned(), [prices[0], prices[1], prices[2]]);
                }
            }
        }
        (rates.contains_key("GPT-6.3 Astra")
            || (rates.contains_key("GPT-6.2 Astra") && rates.contains_key("GPT-6.1 Terra")))
            .then_some(rates)
    })
}

fn enterprise_token_rates(records: &[QuotaRecord], rates: &EnterpriseRates) -> Option<Bounds> {
    let mut bounds = None;
    let models = records.iter().filter(|record| {
        record.provider == "openai" && !record.archive && !record.conflict && record.record_status == "current"
    });
    for record in models.clone() {
        let Some(&[input_usd, cached_usd, output_usd]) = rates.get(&record.model_en) else { continue };
        let Some(calculation) = &record.calculation else { continue };
        let mix = calculation.token_mix.or_else(|| {
            if record.model_en != "GPT-6.1 Terra" {
                return None;
            }
            let source_id = calculation.reference_record_id.as_deref()?;
            models.clone().find(|source| {
                source.id.as_deref() == Some(source_id) && source.model_en == "GPT-6.1 Sol"
            })?.calculation.as_ref()?.token_mix
        });
        let Some(mix) = mix else { continue };
        let parts = [mix.uncached_input, mix.cached_input, mix.output];
        if !parts.iter().all(|part| (0.0..=1.0).contains(part))
            || (parts.iter().sum::<f64>() - 1.0).abs() > 0.000_001
        {
            continue;
        }
        let cost = mix.uncached_input * input_usd + mix.cached_input * cached_usd + mix.output * output_usd;
        add_bounds(&mut bounds, Some(1_000_000.0 / cost), None);
    }
    bounds
}

fn parse_reference_with_rates(script: &str, published: &str, rates: Option<&EnterpriseRates>) -> Option<QuotaReference> {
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
            if record.archive || record.conflict || record.record_status != "current" {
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
                if matches!(record.provider.as_str(), "mimo" | "mimo-cn")
                    || (record.provider == "kimi-cn-new" && record.weekly_limit.as_deref() == Some("none"))
                {
                    add_bounds(&mut quota.monthly, record.tokens, record.tokens_high);
                }
            }
        }
        plans.retain(|_, quota| quota.five_hour.is_some() || quota.weekly.is_some() || quota.monthly.is_some());
        if plans.get("Plus").is_some_and(|quota| quota.weekly.is_some()) {
            return Some(QuotaReference {
                published: published.to_owned(), plans,
                enterprise_tokens_per_usd: rates.and_then(|rates| enterprise_token_rates(&records, rates)),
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
    let mut scripts: Vec<String> = SCRIPTS
        .captures_iter(page)
        .filter_map(|capture| capture.get(1))
        .take(24)
        .map(|capture| capture.as_str().to_owned())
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
    chrono::NaiveDate::parse_from_str(published, "%Y-%m-%d").map_err(|error| error.to_string())?;
    Ok(published.to_owned())
}

fn page_signature(published: &str, scripts: &[String]) -> String {
    format!("{published}\n{}", scripts.join("\n"))
}

fn reusable_cache(cache: &StoredReference, scripts: &[String], published: &str) -> bool {
    cache.reference.published == published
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

async fn fetch_enterprise_rates() -> Option<EnterpriseRates> {
    match fetch_public_text(ENTERPRISE_RATE_CARD, "help.openai.com").await {
        Ok(html) => {
            let rates = enterprise_rate_card(&html);
            if rates.is_none() {
                eprintln!("[modeldial] Enterprise rate card: Enterprise USD rate table was not recognized");
            }
            rates
        }
        Err(error) => {
            eprintln!("[modeldial] Enterprise rate card: {error}");
            None
        }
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
        if cache.page_signature == signature {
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
    let to_scan = chunks_to_scan(&scripts, cached.as_ref(), &published);
    let mut requests = JoinSet::new();
    for path in &to_scan {
        let url = format!("{ORIGIN}{path}");
        requests.spawn(async move {
            let script = get_public_text(&url).await;
            (url, script)
        });
    }
    let mut dataset: Option<(String, String)> = None;
    let mut fetched = Vec::new();
    let mut last_error = None;
    while let Some(result) = requests.join_next().await {
        match result {
            Ok((url, Ok(script))) => {
                fetched.push(url.clone());
                if dataset.is_none()
                    && script.contains(r#""weekly_tokens""#)
                    && script.contains("JSON.parse('")
                {
                    dataset = Some((url, script));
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
        let rates = fetch_enterprise_rates().await;
        let reference = parse_reference_with_rates(&script, &published, rates.as_ref())
            .ok_or_else(|| format!("ModelDial dataset in {dataset_chunk} could not be parsed"))?;
        return Ok(StoredReference {
            reference,
            checked_at_ms: now_ms,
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
    let current = choose_current(stored.as_ref(), bundled_reference());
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
                    return state.current.clone();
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
            let mut guard = CACHE.lock().await;
            let state = guard.get_or_insert_with(new_state);
            state.last_checked = Some(checked);
            state.last_failed = true;
            state.current.clone()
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
        (state.current.clone(), due)
    };
    drop(guard);
    if force || current.is_none() {
        return sync_and_store(force).await.or(current);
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
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","record_status":"current","archive":false,"conflict":false,"five_hour_tokens":10,"weekly_tokens":60},{"provider":"openai","plan":"Plus","model_en":"GPT-6.1 Terra","record_status":"current","archive":false,"conflict":false,"five_hour_tokens":20,"weekly_tokens":100,"weekly_tokens_high":120,"note":"vendor\'s estimate"},{"provider":"openai","plan":"Plus","model_en":"GPT-5 Sol","record_status":"current","archive":true,"conflict":false,"five_hour_tokens":1,"weekly_tokens":1},{"provider":"openai","plan":"Pro 100","model_en":"GPT-6 Sol","record_status":"current","archive":false,"conflict":false,"five_hour_limit":"none","five_hour_tokens":100,"weekly_tokens":1000}]')"#;
        let reference = parse_reference_with_rates(script, "2026-11-25", None).expect("published dataset");
        assert_eq!(reference.published, "2026-11-25");
        assert_eq!(reference.plans["Plus"].weekly.expect("week").low, 60.0);
        assert_eq!(reference.plans["Plus"].weekly.expect("week").high, 120.0);
        assert_eq!(reference.plans["Plus"].five_hour.expect("five hour").high, 20.0);
        assert!(reference.plans["Pro 100"].five_hour.is_none());
        assert!(parse_reference_with_rates("use a different data format", "2026-11-25", None).is_none());
    }

    #[test]
    fn reads_weekly_pools_with_a_cache_read_token_mix() {
        let script = r#"JSON.parse('[{"provider":"openai","plan":"Plus","model_en":"GPT-6 Sol","record_status":"current","archive":false,"conflict":false,"weekly_tokens":60},{"provider":"google-antigravity","plan":"AI Pro · Antigravity","model_en":"Gemini 4 Argon","record_status":"current","archive":false,"conflict":false,"weekly_tokens":100,"five_hour_limit":"none","quota_pool":"argon-weekly","calculation":{"token_mix":{"uncached_input":0.6,"cache_read":0.0,"output":0.4}}}]')"#;
        let reference = parse_reference_with_rates(script, "2026-11-25", None).expect("published dataset");
        let argon = &reference.plans["Antigravity · AI Pro · Argon"];
        assert_eq!(argon.weekly.expect("week").low, 100.0);
        assert!(argon.five_hour.is_none());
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
        let rates = reference.enterprise_tokens_per_usd.expect("published Enterprise USD rates and ModelDial token mix");
        assert!(rates.high > rates.low);
        println!("Enterprise Standard tokens per USD: {:.0}–{:.0}", rates.low, rates.high);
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
    fn parses_enterprise_rate_card_with_availability_column_and_combined_model_rows() {
        let html = r#"<table>
<tr><th><span>Model</span></th><th><span>Available in</span></th><th><span>Input</span></th><th><span>Cached input</span></th><th><span>Output</span></th></tr>
<tr><td><span>GPT-6.3 Astra</span></td><td><span>Work, Codex</span></td><td><span>$8.00</span></td><td><span>$0.40</span></td><td><span>$40.00</span></td></tr>
<tr><td><span>GPT-6.2 Sol / GPT-6.2 Sol Work</span></td><td><span>Chat, Work, Codex</span></td><td><span>$2.00</span></td><td><span>$0.10</span></td><td><span>$10.00</span></td></tr>
<tr><td><span>GPT-6.1 Terra</span></td><td><span>Work, Codex</span></td><td><span>$1.00</span></td><td><span>$0.05</span></td><td><span>$5.00</span></td></tr>
</table>"#;
        let rates = enterprise_rate_card(html).expect("rate table");
        assert_eq!(rates["GPT-6.3 Astra"], [8.0, 0.4, 40.0]);
        assert_eq!(rates["GPT-6.2 Sol"], [2.0, 0.1, 10.0]);
        assert_eq!(rates["GPT-6.2 Sol Work"], [2.0, 0.1, 10.0]);
        assert_eq!(rates["GPT-6.1 Terra"], [1.0, 0.05, 5.0]);
    }

    #[test]
    fn incremental_cache_reuses_known_dataset_and_only_rescans_changed_pages() {
        let scripts = vec!["/_next/a.js".to_owned(), "/_next/b.js".to_owned()];
        let cache = StoredReference {
            reference: QuotaReference {
                published: "2026-12-19".into(),
                plans: BTreeMap::new(),
                enterprise_tokens_per_usd: None,
            },
            checked_at_ms: 1,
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
                published: "2026-12-18".into(),
                plans: BTreeMap::new(),
                enterprise_tokens_per_usd: None,
            },
            checked_at_ms: 1,
            page_signature: String::new(),
            dataset_chunk: None,
            scanned_chunks: Vec::new(),
        };
        let bundled = QuotaReference {
            published: "2026-12-19".into(),
            plans: BTreeMap::new(),
            enterprise_tokens_per_usd: None,
        };
        assert_eq!(
            choose_current(Some(&cached), Some(bundled))
                .expect("reference")
                .published,
            "2026-12-19"
        );
    }
}
