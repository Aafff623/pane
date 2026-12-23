//! Z.ai (GLM Coding Plan) quota. Bearer API key against the undocumented
//! monitor endpoints — parsed tolerantly. The plan runs a 5-hour rolling
//! session window and a weekly window side by side; both come back as
//! TOKENS_LIMIT rows, told apart by their `unit` field (3 = session,
//! 6 = weekly). An idle session window reports no nextResetTime — it only
//! starts counting on first use.
//!
//! Two domains serve the same product: the international api.z.ai (the
//! common case) and the CN open.bigmodel.cn. The account's key decides
//! which host answers — the other rejects it — so a rejection or a
//! metric-less shape on the first domain falls through to the second.
//! Note the gateway reports credential failures as HTTP 200 +
//! `success:false`, so both the status and the body are checked.
//! cc-switch routes the same way; its CN host takes the raw key, no
//! Bearer prefix.
//!
//! Key sources: our Settings pane, ZAI_API_KEY / GLM_API_KEY, or the Z.ai
//! CLI's own key file.

use super::{http, stored_api_key, Metric, Snapshot};
use serde_json::Value;


const ID: &str = "zai";
const NAME: &str = "Z.ai";

const QUOTA_PATH: &str = "/api/monitor/usage/quota/limit";
const PLAN_PATH: &str = "/api/biz/subscription/list";
const BALANCE_PATH: &str = "/api/biz/account/query-customer-account-report";
const MAX_BODY_BYTES: usize = 128 * 1024;
const ZHIPU_CN_BASE: &str = "https://open.bigmodel.cn";
const ZAI_INTL_BASE: &str = "https://api.z.ai";

/// One Zhipu domain. Both hosts share paths and JSON shape; only the auth
/// spelling differs — api.z.ai accepts the Bearer form this module has
/// always sent, open.bigmodel.cn takes the raw key (cc-switch measured).
struct Endpoint {
    base: &'static str,
    bearer: bool,
}

/// Tried in order; the first domain that yields metrics wins.
const ENDPOINTS: [Endpoint; 2] = [
    Endpoint {
        base: "https://api.z.ai",
        bearer: true,
    },
    Endpoint {
        base: "https://open.bigmodel.cn",
        bearer: false,
    },
];

/// How one domain attempt failed — decides whether the next domain gets a
/// turn. Credential rejection (a 401/403 status, or Zhipu's HTTP-200
/// `success:false` body — probed live 2026-10-05) and a metric-less shape
/// are the two "wrong host for this key" signals; everything else
/// (network trouble, 5xx, throttling) is fatal for the refresh cycle.
enum DomainErr {
    Auth,
    Empty,
    Other(String),
}

fn auth_rejected(status: u16) -> bool {
    matches!(status, 401 | 403)
}

/// Zhipu reports credential problems as HTTP 200 + `success:false` — the
/// status alone can't tell a bad key from a working host (probed live
/// 2026-10-05), so the body has to route the domain fallback too.
fn business_error(doc: &Value) -> bool {
    doc.get("success").and_then(Value::as_bool) == Some(false)
}

fn with_auth(req: reqwest::RequestBuilder, ep: &Endpoint, key: &str) -> reqwest::RequestBuilder {
    let req = req.header("Accept-Language", "en-US,en");
    if ep.bearer {
        req.bearer_auth(key)
    } else {
        req.header("Authorization", key)
    }
}

pub(crate) fn find_key() -> Option<String> {
    if let Some(key) = stored_api_key("zai", &["ZAI_API_KEY", "GLM_API_KEY"]) {
        return Some(key);
    }
    // The Z.ai CLI's own key file.
    let path = dirs::home_dir()?
        .join(".config")
        .join("zai")
        .join("key.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let doc: Value = serde_json::from_str(&raw).ok()?;
    doc.get("apiKey")
        .or_else(|| doc.get("api_key"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Pure local probe for the Customize gear panel (no network): the Z.ai
/// CLI's own key file carries a key.
pub fn local_credential_hint() -> Option<String> {
    let path = dirs::home_dir()?
        .join(".config")
        .join("zai")
        .join("key.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let doc: Value = serde_json::from_str(&raw).ok()?;
    doc.get("apiKey")
        .or_else(|| doc.get("api_key"))
        .and_then(Value::as_str)
        .map(|_| "Z.ai CLI key file (~/.config/zai/key.json)".to_string())
}

pub async fn snapshot() -> Snapshot {
    match fetch().await {
        Ok(s) => s,
        Err(e) => Snapshot::error(ID, NAME, e),
    }
}

/// Live test of a user-pasted key, without saving it (Customize "Test").
pub async fn snapshot_with_key(key: &str) -> Snapshot {
    match fetch_with_key(key).await {
        Ok(s) => s,
        Err(e) => Snapshot::error(ID, NAME, e),
    }
}

async fn fetch() -> Result<Snapshot, String> {
    match find_key() {
        Some(key) => fetch_with_key(&key).await,
        // No Z.ai key: this card is the official token-plan surface, so it asks
        // for a key. The local ZCode Start Plan has its own `zcode` card.
        None => Ok(Snapshot::no_credentials(
            ID,
            NAME,
            "Paste a Z.ai API key in Settings (gear icon).",
        )),
    }
}

async fn fetch_with_key(key: &str) -> Result<Snapshot, String> {
    if let Some((api_key, org_id, project_id)) = split_team_credential(key) {
        return fetch_team_at(
            &format!("{ZHIPU_CN_BASE}{QUOTA_PATH}"),
            &api_key,
            &org_id,
            &project_id,
        )
        .await;
    }
    if let (Ok(org_id), Ok(project_id)) = (
        std::env::var("ZAI_ORG_ID"),
        std::env::var("ZAI_PROJECT_ID"),
    ) {
        let (org_id, project_id) = (org_id.trim(), project_id.trim());
        if !org_id.is_empty() && !project_id.is_empty() {
            return fetch_team_at(
                &format!("{ZHIPU_CN_BASE}{QUOTA_PATH}"),
                key,
                org_id,
                project_id,
            )
            .await;
        }
    }

    let mut rejected = 0usize;
    let mut empty = 0usize;
    let mut empty_endpoints: Vec<&Endpoint> = Vec::new();
    for ep in &ENDPOINTS {
        match fetch_from(ep, key).await {
            Ok(snapshot) => return Ok(snapshot),
            Err(DomainErr::Auth) => rejected += 1,
            Err(DomainErr::Empty) => {
                empty += 1;
                empty_endpoints.push(ep);
            }
            Err(DomainErr::Other(e)) => return Err(e),
        }
    }
    if rejected == ENDPOINTS.len() {
        return Err(
            "API key was rejected on both api.z.ai and open.bigmodel.cn — check it in Settings"
                .into(),
        );
    }
    if !empty_endpoints.is_empty() {
        // Prefer CN first for balance fallback: CC Switch comments report CN
        // open.bigmodel.cn was verified (2026-10-18); international api.z.ai
        // currency/schema remains unverified (待实测).
        let mut order = empty_endpoints;
        order.sort_by_key(|ep| if ep.base == ZHIPU_CN_BASE { 0 } else { 1 });
        for ep in order {
            let is_cn = ep.base == ZHIPU_CN_BASE;
            if let Some(snap) = fetch_payg_balance(ep.base, is_cn, key).await? {
                return Ok(snap);
            }
        }
    }
    if let Some(snap) = no_plan_setup(ENDPOINTS.len(), empty) {
        return Ok(snap);
    }
    Err("unexpected quota response shape (endpoint is undocumented)".into())
}

/// Optional manual Team Plan credential syntax: `<api_key>::<org_id>::<project_id>`.
/// Team Plan IDs are never guessed from URLs.
pub(crate) fn split_team_credential(raw: &str) -> Option<(String, String, String)> {
    let mut parts = raw.trim().splitn(3, "::");
    let key = parts.next()?.trim();
    let org = parts.next()?.trim();
    let project = parts.next()?.trim();
    (!key.is_empty() && !org.is_empty() && !project.is_empty())
        .then(|| (key.to_string(), org.to_string(), project.to_string()))
}

/// Explicit Zhipu GLM Team Plan query (CN host only, `?type=2`, raw API key
/// without Bearer prefix, plus `bigmodel-organization` and `bigmodel-project`).
/// Does NOT fall back to personal PAYG balance when Team Plan is empty.
pub async fn snapshot_with_team(api_key: &str, org_id: &str, project_id: &str) -> Snapshot {
    match fetch_team_at(
        &format!("{ZHIPU_CN_BASE}{QUOTA_PATH}"),
        api_key.trim(),
        org_id.trim(),
        project_id.trim(),
    )
    .await
    {
        Ok(s) => s,
        Err(e) => Snapshot::error(ID, NAME, e),
    }
}

async fn fetch_team_at(
    quota_url_base: &str,
    api_key: &str,
    org_id: &str,
    project_id: &str,
) -> Result<Snapshot, String> {
    if api_key.is_empty() || org_id.is_empty() || project_id.is_empty() {
        return Err("Zhipu Team Plan requires api_key, organization_id and project_id".into());
    }
    let url = format!("{quota_url_base}?type=2");
    let req = http()
        .get(&url)
        .header("Authorization", api_key)
        .header("bigmodel-organization", org_id)
        .header("bigmodel-project", project_id)
        .header("Content-Type", "application/json")
        .header("Accept-Language", "en-US,en");
    let doc = match super::send_for_json(req, MAX_BODY_BYTES, "zhipu team quota")
        .await
        .map_err(|e| e.message)?
    {
        super::JsonReply::Body(doc) => doc,
        super::JsonReply::Denied { status, retry_hint, .. } => {
            return Err(format!("Zhipu Team Plan rejected credentials (HTTP {status}){retry_hint}"));
        }
        super::JsonReply::Failed { message, .. } => return Err(message),
    };
    if business_error(&doc) {
        let msg = doc
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("business error");
        return Err(format!("Zhipu Team Plan error: {msg}"));
    }
    let mut other = Vec::new();
    let mut tokens = Vec::new();
    collect_quota_metrics(doc.get("data").unwrap_or(&doc), &mut other, &mut tokens);
    let mut metrics = Vec::new();
    push_token_metrics(tokens, &mut metrics);
    metrics.append(&mut other);
    if metrics.is_empty() {
        return Ok(Snapshot::needs_setup(
            ID,
            NAME,
            Some("Zhipu Team Plan".into()),
            vec![],
            "No active Team Plan quota returned for this organization/project.",
        ));
    }
    metrics.truncate(5);
    Ok(Snapshot::ok(ID, NAME, Some("Zhipu Team Plan".into()), metrics))
}

async fn fetch_payg_balance(base: &str, is_cn: bool, key: &str) -> Result<Option<Snapshot>, String> {
    let url = format!("{base}{BALANCE_PATH}");
    // Raw key without Bearer prefix (matches CC Switch balance.rs).
    let req = http()
        .get(&url)
        .header("Authorization", key)
        .header("Accept", "application/json")
        .header("Accept-Language", "en-US,en");
    let doc = match super::send_for_json(req, MAX_BODY_BYTES, "zhipu balance")
        .await
        .map_err(|e| e.message)?
    {
        super::JsonReply::Body(doc) => doc,
        super::JsonReply::Denied { .. } | super::JsonReply::Failed { .. } => return Ok(None),
    };
    Ok(parse_zhipu_balance(&doc, is_cn))
}

fn parse_zhipu_balance(doc: &Value, is_cn: bool) -> Option<Snapshot> {
    if business_error(doc) {
        return None;
    }
    let data = doc.get("data").filter(|d| d.is_object()).unwrap_or(doc);
    let parse_num = |field: &str| {
        data.get(field)
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
            })
            .filter(|v| v.is_finite())
    };
    let available = parse_num("availableBalance").or_else(|| parse_num("balance"))?;
    let sign = if is_cn { "¥" } else { "$" };
    let label = if is_cn { "Balance" } else { "Balance (unverified USD)" };
    let plan = if is_cn {
        "Zhipu GLM · PAYG"
    } else {
        "Z.ai · PAYG (unverified)"
    };
    let mut metrics = vec![super::balance_metric(sign, available.max(0.0), label, "")?];
    if let Some(frozen) = parse_num("frozenBalance").filter(|v| *v > 0.0) {
        metrics.push(Metric::text("Frozen", format!("{sign}{frozen:.2}")));
    }
    if !is_cn {
        metrics.push(Metric::text(
            "Verification",
            "api.z.ai balance schema/currency pending live check".into(),
        ));
    }
    Some(Snapshot::ok(ID, NAME, Some(plan.into()), metrics))
}

/// A valid key that simply has no Coding Plan is a state, not a broken
/// reading. Answering "unexpected response shape" turned a working
/// pay-as-you-go account into a red card; this routes it to the shared
/// yellow `needs_setup` instead. Balance fallback stays out of scope until
/// an official pay-as-you-go endpoint is confirmed (待确认).
fn no_plan_setup(endpoints: usize, empty: usize) -> Option<Snapshot> {
    (endpoints > 0 && empty == endpoints).then(|| {
        Snapshot::needs_setup(
            ID,
            NAME,
            None,
            vec![],
            "This key has no Coding Plan. Pay-as-you-go balance has no confirmed endpoint (待确认).",
        )
    })
}

async fn fetch_from(ep: &Endpoint, key: &str) -> Result<Snapshot, DomainErr> {
    let quota_req = with_auth(http().get(format!("{}{}", ep.base, QUOTA_PATH)), ep, key).send();
    let plan_req = with_auth(http().get(format!("{}{}", ep.base, PLAN_PATH)), ep, key).send();
    let (quota_resp, plan_resp) = tokio::join!(quota_req, plan_req);

    let quota_resp = quota_resp.map_err(|e| DomainErr::Other(format!("quota request: {e}")))?;
    if auth_rejected(quota_resp.status().as_u16()) {
        return Err(DomainErr::Auth);
    }
    if !quota_resp.status().is_success() {
        return Err(DomainErr::Other(format!(
            "quota endpoint: HTTP {}{}",
            quota_resp.status(),
            super::retry_hint(&quota_resp)
        )));
    }
    let quota: Value = quota_resp
        .json()
        .await
        .map_err(|e| DomainErr::Other(format!("quota parse: {e}")))?;

    // Checked before the metric walk: an error body carries no data, and
    // without this it would masquerade as an empty shape.
    if business_error(&quota) {
        return Err(DomainErr::Auth);
    }

    let mut other = Vec::new();
    let mut tokens = Vec::new();
    collect_quota_metrics(quota.get("data").unwrap_or(&quota), &mut other, &mut tokens);
    // Session/Weekly rows first, then whatever else the endpoint carried.
    let mut metrics = Vec::new();
    push_token_metrics(tokens, &mut metrics);
    metrics.append(&mut other);
    if metrics.is_empty() {
        return Err(DomainErr::Empty);
    }
    metrics.truncate(5);

    let mut plan = None;
    if let Ok(resp) = plan_resp {
        if resp.status().is_success() {
            if let Ok(doc) = resp.json::<Value>().await {
                plan = find_plan_name(doc.get("data").unwrap_or(&doc));
            }
        }
    }

    Ok(Snapshot::ok(ID, NAME, plan, metrics))
}

/// One TOKENS_LIMIT entry from the quota response, staged until the walk
/// finishes: window labels and reset periods come from `unit` across all
/// buckets, so a bucket can't be finalized on its own.
struct TokenBucket {
    used_percent: f64,
    detail: Option<String>,
    unit: Option<i64>,
    resets_at: Option<i64>,
}

/// The quota endpoint is undocumented, so we parse tolerantly: any object
/// carrying a usage/limit pair (or a percentage) becomes a meter.
fn collect_quota_metrics(node: &Value, metrics: &mut Vec<Metric>, tokens: &mut Vec<TokenBucket>) {
    match node {
        Value::Array(items) => {
            for item in items {
                collect_quota_metrics(item, metrics, tokens);
            }
        }
        Value::Object(map) => {
            // TIME_LIMIT is the monthly web-search quota, with inverted field
            // roles vs the other entries: `currentValue` = used, `usage` = cap.
            let type_name = ["type", "name"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_str));
            if type_name == Some("TIME_LIMIT") {
                let Some(used) = map
                    .get("currentValue")
                    .and_then(Value::as_f64)
                    .filter(|v| v.is_finite() && *v >= 0.0)
                else {
                    return;
                };
                let cap = map
                    .get("usage")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    .max(0.0);
                if cap > 0.0 {
                    let resets_at = map
                        .get("nextResetTime")
                        .and_then(Value::as_i64)
                        .filter(|ms| *ms > 0);
                    metrics.push(
                        Metric::progress(
                            "Web Searches",
                            (used / cap * 100.0).clamp(0.0, 100.0),
                            Some(format!("{used:.0} of {cap:.0} searches")),
                        )
                        .with_reset(resets_at, Some(30 * 86_400_000)),
                    );
                }
                return;
            }

            // TOKENS_LIMIT rows are the plan's 5-hour session and weekly
            // windows. They are staged rather than emitted here — the
            // Session/Weekly split is decided by `unit` once every bucket
            // is known (see push_token_metrics).
            if type_name == Some("TOKENS_LIMIT") {
                let percent = ["percentage", "percent", "usagePercent"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_f64));
                let used = ["usage", "used", "currentValue", "current"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_f64));
                let limit = ["limit", "total", "maxValue", "max"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_f64));
                let parsed = if let Some(p) = percent {
                    Some((p, None))
                } else if let (Some(u), Some(l)) = (used, limit) {
                    (l > 0.0).then(|| (u / l * 100.0, Some(format!("{u:.0} of {l:.0}"))))
                } else {
                    None
                };
                if let Some((used_percent, detail)) = parsed {
                    tokens.push(TokenBucket {
                        used_percent,
                        detail,
                        unit: map.get("unit").and_then(Value::as_i64),
                        resets_at: map
                            .get("nextResetTime")
                            .and_then(Value::as_i64)
                            .filter(|ms| *ms > 0),
                    });
                }
                return;
            }

            let label = ["type", "name", "unit", "quotaType"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_str))
                .map(nice_label)
                .unwrap_or_else(|| "Quota".to_string());

            let used = ["usage", "used", "currentValue", "current"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_f64));
            let limit = ["limit", "total", "maxValue", "max"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_f64));
            let percent = ["percentage", "percent", "usagePercent"]
                .iter()
                .find_map(|k| map.get(*k).and_then(Value::as_f64));

            if let Some(p) = percent {
                metrics.push(Metric::progress(&label, p, None));
            } else if let (Some(u), Some(l)) = (used, limit) {
                if l > 0.0 {
                    metrics.push(Metric::progress(
                        &label,
                        u / l * 100.0,
                        Some(format!("{u:.0} of {l:.0}")),
                    ));
                }
            } else {
                for value in map.values() {
                    collect_quota_metrics(value, metrics, tokens);
                }
            }
        }
        _ => {}
    }
}

/// Emits the staged TOKENS_LIMIT buckets as Session (5h) and Weekly rows
/// with their reset times. `unit` is the only trustworthy window marker —
/// 3 = session, 6 = weekly; sorting by nextResetTime to guess the window
/// mislabels the weekly bucket near period end (cc-switch issue #3036).
/// When `unit` is missing, an idle bucket (no nextResetTime — the 5-hour
/// window only starts on first use) becomes the Session row; the rest
/// fill empty slots by ascending reset. Older plans report a single
/// bucket and naturally degrade to just the Session row.
fn push_token_metrics(buckets: Vec<TokenBucket>, metrics: &mut Vec<Metric>) {
    const SESSION_MS: i64 = 5 * 3_600_000;
    const WEEK_MS: i64 = 7 * 86_400_000;
    let mut session: Option<TokenBucket> = None;
    let mut weekly: Option<TokenBucket> = None;
    let mut unassigned: Vec<TokenBucket> = Vec::new();
    for bucket in buckets {
        match bucket.unit {
            Some(3) if session.is_none() => session = Some(bucket),
            Some(6) if weekly.is_none() => weekly = Some(bucket),
            _ => unassigned.push(bucket),
        }
    }
    if session.is_none() {
        if let Some(pos) = unassigned.iter().position(|b| b.resets_at.is_none()) {
            session = Some(unassigned.remove(pos));
        }
    }
    unassigned.sort_by_key(|b| b.resets_at.unwrap_or(i64::MAX));
    for bucket in unassigned {
        if session.is_none() {
            session = Some(bucket);
        } else if weekly.is_none() {
            weekly = Some(bucket);
        }
    }
    for (bucket, label, period_ms) in [
        (session, "Session", SESSION_MS),
        (weekly, "Weekly", WEEK_MS),
    ] {
        if let Some(b) = bucket {
            // An idle session window carries no reset — with_reset(None, …)
            // renders as "not started" instead of a fake countdown.
            metrics.push(
                Metric::progress(label, b.used_percent, b.detail)
                    .with_reset(b.resets_at, Some(period_ms)),
            );
        }
    }
}

fn nice_label(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("5h") || lower.contains("five") || lower.contains("session") {
        "Session".to_string()
    } else if lower.contains("7d") || lower.contains("week") {
        "Weekly".to_string()
    } else if lower.contains("search") {
        "Web searches".to_string()
    } else {
        raw.to_string()
    }
}

fn find_plan_name(node: &Value) -> Option<String> {
    match node {
        Value::Array(items) => items.iter().find_map(find_plan_name),
        Value::Object(map) => ["productName", "planName", "plan", "name"]
            .iter()
            .find_map(|k| map.get(*k).and_then(Value::as_str))
            .map(str::to_string)
            .or_else(|| map.values().find_map(find_plan_name)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION_MS: i64 = 5 * 3_600_000;
    const WEEK_MS: i64 = 7 * 86_400_000;

    /// A pay-as-you-go-only key used to land on "unexpected quota response
    /// shape": a red card claiming a working account was broken. The balance
    /// fallback stays unimplemented until an official endpoint is confirmed
    /// (待确认) — the hint text below is the agreed wording and must not drift.
    #[test]
    fn key_without_a_coding_plan_reports_setup_not_a_broken_reading() {
        let snap = no_plan_setup(2, 2).expect("every endpoint empty reads as needs_setup");
        assert_eq!(snap.status, "needs_setup");
        assert_eq!(snap.id, ID);
        assert_eq!(
            snap.error.as_deref(),
            Some("This key has no Coding Plan. Pay-as-you-go balance has no confirmed endpoint (待确认).")
        );
        assert!(no_plan_setup(2, 1).is_none(), "a mixed answer is not an absent plan");
        assert!(no_plan_setup(0, 0).is_none(), "no endpoints cannot prove absence");
    }

    /// The same pipeline fetch() runs: walk, stage, finalize.
    fn metrics_from_quota(data: &Value) -> Vec<Metric> {
        let mut other = Vec::new();
        let mut tokens = Vec::new();
        collect_quota_metrics(data, &mut other, &mut tokens);
        let mut metrics = Vec::new();
        push_token_metrics(tokens, &mut metrics);
        metrics.append(&mut other);
        metrics
    }

    fn labels(metrics: &[Metric]) -> Vec<&str> {
        metrics.iter().map(|m| m.label.as_str()).collect()
    }

    #[test]
    fn dual_token_limits_split_by_unit_not_reset_order() {
        // unit 3 = 5-hour session, unit 6 = weekly. Note the weekly reset
        // is EARLIER than the session reset — sorting by nextResetTime
        // would swap the labels (cc-switch issue #3036).
        let data = json!({ "limits": [
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 7, "percentage": 45,
              "nextResetTime": 1767830400000i64 },
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 12,
              "nextResetTime": 1767916800000i64 },
            { "type": "TIME_LIMIT", "currentValue": 10, "usage": 100,
              "nextResetTime": 1767830400000i64 }
        ]});
        let metrics = metrics_from_quota(&data);
        assert_eq!(labels(&metrics), ["Session", "Weekly", "Web Searches"]);
        assert_eq!(metrics[0].used_percent, Some(12.0));
        assert_eq!(metrics[0].resets_at, Some(1767916800000));
        assert_eq!(metrics[0].period_ms, Some(SESSION_MS));
        assert_eq!(metrics[1].used_percent, Some(45.0));
        assert_eq!(metrics[1].resets_at, Some(1767830400000));
        assert_eq!(metrics[1].period_ms, Some(WEEK_MS));
        assert_eq!(metrics[2].period_ms, Some(30 * 86_400_000));
    }

    #[test]
    fn legacy_plan_single_token_limit_degrades_to_session() {
        // Pre-2026-02-12 subscriptions return one TOKENS_LIMIT, no unit.
        let data = json!({ "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 30, "nextResetTime": 1767830400000i64 }
        ]});
        let metrics = metrics_from_quota(&data);
        assert_eq!(labels(&metrics), ["Session"]);
        assert_eq!(metrics[0].resets_at, Some(1767830400000));
        assert_eq!(metrics[0].period_ms, Some(SESSION_MS));
    }

    #[test]
    fn idle_session_window_has_no_reset_but_keeps_its_period() {
        // The 5h window starts on first use — an idle account reports no
        // nextResetTime, which the frontend renders as "not started".
        let data = json!({ "limits": [
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5, "percentage": 0 },
            { "type": "TOKENS_LIMIT", "unit": 6, "number": 1, "percentage": 8,
              "nextResetTime": 1767830400000i64 }
        ]});
        let metrics = metrics_from_quota(&data);
        assert_eq!(labels(&metrics), ["Session", "Weekly"]);
        assert_eq!(metrics[0].resets_at, None);
        assert_eq!(metrics[0].period_ms, Some(SESSION_MS));
        assert_eq!(metrics[1].resets_at, Some(1767830400000));
    }

    #[test]
    fn missing_unit_falls_back_to_idle_first_then_ascending_reset() {
        // No unit on either row: the one without a reset is the un-started
        // session window; the other fills the weekly slot.
        let data = json!({ "limits": [
            { "type": "TOKENS_LIMIT", "percentage": 60, "nextResetTime": 1767830400000i64 },
            { "type": "TOKENS_LIMIT", "percentage": 0 }
        ]});
        let metrics = metrics_from_quota(&data);
        assert_eq!(labels(&metrics), ["Session", "Weekly"]);
        assert_eq!(metrics[0].used_percent, Some(0.0));
        assert_eq!(metrics[0].resets_at, None);
        assert_eq!(metrics[0].period_ms, Some(SESSION_MS));
        assert_eq!(metrics[1].used_percent, Some(60.0));
        assert_eq!(metrics[1].period_ms, Some(WEEK_MS));
    }

    #[test]
    fn token_used_limit_pair_without_percentage_still_meters() {
        let data = json!({ "limits": [
            { "type": "TOKENS_LIMIT", "unit": 3, "number": 5,
              "currentValue": 400, "limit": 2000, "nextResetTime": 1767830400000i64 }
        ]});
        let metrics = metrics_from_quota(&data);
        assert_eq!(labels(&metrics), ["Session"]);
        assert_eq!(metrics[0].used_percent, Some(20.0));
        assert_eq!(metrics[0].detail.as_deref(), Some("400 of 2000"));
    }

    #[test]
    fn cn_domain_comes_second_and_uses_the_raw_key() {
        let bases: Vec<&str> = ENDPOINTS.iter().map(|e| e.base).collect();
        assert_eq!(bases, ["https://api.z.ai", "https://open.bigmodel.cn"]);
        assert!(
            ENDPOINTS[0].bearer,
            "international host keeps the Bearer form"
        );
        assert!(!ENDPOINTS[1].bearer, "CN host takes the raw key");
    }

    #[test]
    fn fallback_fires_on_auth_rejection_or_an_empty_shape_only() {
        assert!(auth_rejected(401));
        assert!(auth_rejected(403));
        assert!(
            !auth_rejected(429),
            "throttling is not a credential verdict"
        );
        assert!(!auth_rejected(500));
        // A 200-with-success:false gateway body carries no metrics, so the
        // next domain gets its chance instead of erroring immediately.
        assert!(
            metrics_from_quota(&json!({"success": false, "msg": "Invalid API key"})).is_empty()
        );
    }

    #[test]
    fn http_200_business_errors_route_to_the_next_domain() {
        // Probed live 2026-10-05: a missing/invalid Zhipu key answers
        // HTTP 200 + success:false, not 401 — reading only the status
        // would send the fallback hunting a shape bug.
        let missing_key = json!({
            "code": 1001,
            "msg": "Authentication parameter not received in Header, unable to authenticate",
            "success": false
        });
        assert!(business_error(&missing_key));
        assert!(!business_error(
            &json!({"code": 200, "data": {"limits": []}})
        ));
        assert!(!business_error(&json!({"limits": []})));
    }

    #[test]
    fn payg_balance_parses_available_frozen_and_marks_intl_unverified() {
        let cn = json!({
            "code": 200,
            "success": true,
            "data": { "balance": "120.50", "availableBalance": "100.25", "frozenBalance": "20.25" }
        });
        let snap = parse_zhipu_balance(&cn, true).expect("cn balance");
        assert_eq!(snap.plan.as_deref(), Some("Zhipu GLM · PAYG"));
        assert_eq!(snap.metrics[0].value.as_deref(), Some("¥100.25 left"));
        assert_eq!(snap.metrics[1].label, "Frozen");
        assert_eq!(snap.metrics[1].value.as_deref(), Some("¥20.25"));

        let intl = json!({
            "success": true,
            "data": { "balance": 12.5 }
        });
        let snap_intl = parse_zhipu_balance(&intl, false).expect("intl balance");
        assert_eq!(snap_intl.plan.as_deref(), Some("Z.ai · PAYG (unverified)"));
        assert!(snap_intl.metrics.iter().any(|m| m.label == "Verification"));

        assert!(parse_zhipu_balance(&json!({"success": false, "msg": "nope"}), true).is_none());
        assert!(parse_zhipu_balance(&json!({"success": true, "data": {}}), true).is_none());
        let _ = ZAI_INTL_BASE;
    }

    #[test]
    fn team_credential_parses_manual_org_and_project_only() {
        assert_eq!(
            split_team_credential("k::org1::proj2"),
            Some(("k".into(), "org1".into(), "proj2".into()))
        );
        assert_eq!(split_team_credential("only-key"), None);
        assert_eq!(split_team_credential("k::org1::"), None);
    }

    #[tokio::test]
    async fn team_plan_sends_raw_auth_org_and_project_headers_with_type_2() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = r#"{"code":200,"success":true,"data":{"limits":[{"type":"TOKENS_LIMIT","unit":3,"percentage":25}]}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            req
        });
        let snap = fetch_team_at(
            &format!("http://{addr}/api/monitor/usage/quota/limit"),
            "test-team-key",
            "org-123",
            "proj-456",
        )
        .await
        .expect("team snap");
        let raw_req = server.await.unwrap().to_ascii_lowercase();
        assert!(raw_req.contains("?type=2"));
        assert!(raw_req.contains("authorization: test-team-key\r\n"));
        assert!(!raw_req.contains("authorization: bearer "));
        assert!(raw_req.contains("bigmodel-organization: org-123"));
        assert!(raw_req.contains("bigmodel-project: proj-456"));
        assert_eq!(snap.plan.as_deref(), Some("Zhipu Team Plan"));
        assert_eq!(snap.metrics[0].used_percent, Some(25.0));
    }
}
