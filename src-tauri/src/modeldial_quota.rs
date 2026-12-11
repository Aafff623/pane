use regex::Regex;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

const ORIGIN: &str = "https://modeldial.com";
const PAGE: &str = "https://modeldial.com/subscriptions";
const SOURCE_URL: &str = "https://modeldial.com/subscriptions";
const MAX_RESPONSE: usize = 6 * 1024 * 1024;
const MAX_REFERENCE_AGE_DAYS: i64 = 45;

#[derive(Clone, Copy, Serialize)]
struct Bounds {
    low: f64,
    high: f64,
    /// Conservative single baseline used for point estimates. The range stays
    /// available for diagnostics, but the product never shows it as a quota.
    standard: f64,
    high_known: bool,
    samples: u32,
}

#[derive(Clone, Default, Serialize)]
struct PlanQuota {
    five_hour: Option<Bounds>,
    weekly: Option<Bounds>,
    monthly: Option<Bounds>,
}

#[derive(Clone, Serialize)]
pub(crate) struct QuotaReference {
    source: &'static str,
    source_url: &'static str,
    published: String,
    retrieved_at: String,
    plans: std::collections::BTreeMap<String, PlanQuota>,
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
static CACHE: Mutex<Option<(Instant, Option<QuotaReference>)>> = Mutex::const_new(None);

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
        _ => Vec::new(),
    }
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
                source: "ModelDial",
                source_url: SOURCE_URL,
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

async fn fetch_reference() -> Result<QuotaReference, String> {
    let page = get_public_text(PAGE).await?;
    let published = PUBLISHED.captures(&page).and_then(|capture| capture.get(1))
        .ok_or("ModelDial did not publish a quota reference date")?.as_str();
    let age_days = published_age_days(published, chrono::Utc::now().date_naive())?;
    if !(0..=MAX_REFERENCE_AGE_DAYS).contains(&age_days) {
        return Err(format!("ModelDial quota reference is {age_days} days old; refusing a stale estimate"));
    }
    let retrieved_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let mut seen = std::collections::HashSet::new();
    let paths: Vec<String> = SCRIPTS.captures_iter(&page)
        .chain(CHUNKS.captures_iter(&page))
        .filter_map(|capture| capture.get(1).map(|path| path.as_str().to_owned()))
        .filter(|path| seen.insert(path.clone()))
        .take(40)
        .collect();
    let mut requests = JoinSet::new();
    for path in &paths {
        let url = format!("{ORIGIN}{}", path.as_str());
        let published = published.to_owned();
        let retrieved_at = retrieved_at.clone();
        requests.spawn(async move {
            let script = get_public_text(&url).await?;
            Ok::<_, String>(parse_reference(&script, &published, &retrieved_at))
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
            match state {
                Some(reference) if reference_is_fresh(reference, chrono::Utc::now().date_naive()) => {
                    return Some(reference.clone());
                }
                None => return None,
                _ => {}
            }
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
        assert!(reference.plans["Antigravity · AI Pro · Argon"].five_hour.is_none());
        assert!(reference.plans["GLM · Pro · International"].five_hour.is_some());
        assert!(reference.plans["Kimi CN · Max"].monthly.is_some());
        assert!(reference.plans["MiniMax · CN Scale · MiniMax M4"].weekly.is_some());
        assert!(reference.plans["MiMo · CN Pro"].monthly.is_some());
        assert!(reference.plans["MiMo · Pro"].weekly.is_none());
        assert_eq!(reference.source_url, SOURCE_URL);
        assert!(!reference.retrieved_at.is_empty());
        println!("{} · {} plan and pool references", reference.published, reference.plans.len());
    }
}
