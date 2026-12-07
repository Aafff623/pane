use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

const ORIGIN: &str = "https://modeldial.com";
const PAGE: &str = "https://modeldial.com/subscriptions";
const ENTERPRISE_RATE_CARD: &str =
    "https://help.openai.com/en/articles/20001415-chatgpt-rate-card-enterprise-token-based-pricing";
const MAX_RESPONSE: usize = 6 * 1024 * 1024;

#[derive(Clone, Copy, Serialize)]
struct Bounds {
    low: f64,
    high: f64,
    /// Conservative single baseline used for point estimates. The range stays
    /// available for diagnostics, but the product never shows it as a quota.
    standard: f64,
}

#[derive(Clone, Default, Serialize)]
struct PlanQuota {
    five_hour: Option<Bounds>,
    weekly: Option<Bounds>,
    monthly: Option<Bounds>,
}

#[derive(Clone, Serialize)]
pub(crate) struct QuotaReference {
    published: String,
    plans: std::collections::BTreeMap<String, PlanQuota>,
    enterprise_tokens_per_usd: Option<Bounds>,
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
static RATE_TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<table\b[^>]*>.*?</table>").unwrap());
static RATE_ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(
    r"<tr><td><span>([^<]+)</span></td><td><span>\$([0-9.]+)</span></td><td><span>\$([0-9.]+)</span></td><td><span>\$([0-9.]+)</span></td></tr>"
).unwrap());
static CACHE: Mutex<Option<(Instant, Option<QuotaReference>)>> = Mutex::const_new(None);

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
        let rates: EnterpriseRates = RATE_ROW.captures_iter(table.as_str()).filter_map(|row| {
            let input = row[2].parse::<f64>().ok()?;
            let cached = row[3].parse::<f64>().ok()?;
            let output = row[4].parse::<f64>().ok()?;
            [input, cached, output].into_iter().all(|rate| rate.is_finite() && rate > 0.0)
                .then(|| (row[1].to_owned(), [input, cached, output]))
        }).collect();
        (rates.contains_key("GPT-6.2 Astra") && rates.contains_key("GPT-6.1 Terra")).then_some(rates)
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

async fn fetch_reference() -> Result<QuotaReference, String> {
    let (page, rate_card) = tokio::join!(get_public_text(PAGE), fetch_public_text(ENTERPRISE_RATE_CARD, "help.openai.com"));
    let page = page?;
    let rates = rate_card.and_then(|html| enterprise_rate_card(&html).ok_or_else(|| "Enterprise USD rate table was not recognized".into()));
    if let Err(error) = &rates {
        eprintln!("[modeldial] Enterprise rate card: {error}");
    }
    let rates = std::sync::Arc::new(rates.ok());
    let published = PUBLISHED.captures(&page).and_then(|capture| capture.get(1))
        .ok_or("ModelDial did not publish a quota reference date")?.as_str();
    chrono::NaiveDate::parse_from_str(published, "%Y-%m-%d").map_err(|error| error.to_string())?;
    let paths: Vec<_> = SCRIPTS.captures_iter(&page).filter_map(|capture| capture.get(1)).take(24).collect();
    let mut requests = JoinSet::new();
    for path in &paths {
        let url = format!("{ORIGIN}{}", path.as_str());
        let published = published.to_owned();
        let rates = rates.clone();
        requests.spawn(async move {
            let script = get_public_text(&url).await?;
            Ok::<_, String>(parse_reference_with_rates(&script, &published, rates.as_ref().as_ref()))
        });
    }
    let mut loaded = 0;
    let mut last_error = None;
    while let Some(result) = requests.join_next().await {
        match result {
            Ok(Ok(Some(reference))) => return Ok(reference),
            Ok(Ok(None)) => loaded += 1,
            Ok(Err(error)) => last_error = Some(error),
            Err(error) => last_error = Some(error.to_string()),
        }
    }
    let suffix = last_error.map(|error| format!("; last fetch error: {error}")).unwrap_or_default();
    Err(format!("no subscription quota dataset in {} of {} ModelDial assets{suffix}", loaded, paths.len()))
}

pub(crate) async fn cached_reference() -> Option<QuotaReference> {
    let mut cache = CACHE.lock().await;
    if let Some((fetched, state)) = &*cache {
        let ttl = Duration::from_secs(if state.is_some() { 6 * 3600 } else { 15 * 60 });
        if fetched.elapsed() < ttl {
            return state.clone();
        }
    }
    let reference = fetch_reference().await.map_err(|error| eprintln!("[modeldial] {error}")).ok();
    *cache = Some((Instant::now(), reference.clone()));
    reference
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
        assert!(reference.plans["Antigravity · AI Pro · Argon"].five_hour.is_none());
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
}
