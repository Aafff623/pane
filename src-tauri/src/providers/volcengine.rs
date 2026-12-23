//! 火山方舟 (Volcengine Ark) — Coding Plan / Agent Plan quota via Volcengine's
//! V4-signed OpenAPI (signature chain ported from coding-plan-dashboard's
//! `volcengine_sign`; same HMAC/sha2 crates Bedrock uses).
//!
//! Credentials: AccessKeyId + SecretAccessKey from ark.volcengine.com,
//! pasted as `AK:SK` in one slot (or VOLC_ACCESS_KEY / VOLC_SECRET_KEY).
//! Both plan surfaces are probed: GetAgentPlanAFPUsage (AFP 5h/weekly/
//! monthly windows) and GetCodingPlanUsage (per-level Percent windows).
//!
//! A credential or signature rejection is a setup state, not a broken card:
//! the pasted value is the wrong credential type (an Ark API key instead of
//! an AK:SK pair) or the pair does not match. Network trouble, throttling and
//! 5xx are real failures and keep the red card.

use super::{http, stored_api_key, Metric, Snapshot};
use serde_json::Value;

const ID: &str = "volcengine";
const NAME: &str = "Volcengine Ark";
const HOST: &str = "open.volcengineapi.com";
const REGION: &str = "cn-beijing";
const SERVICE: &str = "ark";

/// Stable English hint (translated by `displayCardHint`): what to paste and
/// where the pair lives. Every credential/signature verdict lands here.
const CREDENTIAL_HINT: &str = "Volcengine rejected this credential. Paste the pair as AK:SK — AccessKeyId:SecretAccessKey from the ark.volcengine.com console (API Key account). An Ark API key on its own is not accepted.";

/// What a failed OpenAPI call means for the card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CallFailure {
    /// The credential or its signature was rejected — a setup state.
    Auth,
    /// Network, throttling, 5xx, unreadable body or no plan — a real failure.
    Other,
}

#[derive(Clone, Debug)]
struct CallErr {
    failure: CallFailure,
    message: String,
}

impl CallErr {
    fn other(message: impl Into<String>) -> Self {
        Self {
            failure: CallFailure::Other,
            message: message.into(),
        }
    }

    fn auth(message: impl Into<String>) -> Self {
        Self {
            failure: CallFailure::Auth,
            message: message.into(),
        }
    }
}

pub async fn snapshot() -> Snapshot {
    match fetch().await {
        Ok(s) => s,
        Err(e) => failed_snapshot(e),
    }
}

pub fn local_credential_hint() -> Option<String> {
    stored_api_key(ID, &["VOLC_ACCESS_KEY"]).map(|_| "Pane Volcengine AK/SK".into())
}

/// Live test of a pasted credential (Customize "Test"); never saved here.
pub async fn snapshot_with_key(key: &str) -> Snapshot {
    match fetch_with_credential(key).await {
        Ok(s) => s,
        Err(e) => failed_snapshot(e),
    }
}

/// A rejection the user can fix becomes the yellow `needs_setup` card with
/// the AK:SK + console hint; everything else keeps the red error card.
fn failed_snapshot(err: CallErr) -> Snapshot {
    if err.failure == CallFailure::Auth {
        Snapshot::needs_setup(ID, NAME, None, vec![], CREDENTIAL_HINT)
    } else {
        Snapshot::error(ID, NAME, err.message)
    }
}

async fn fetch() -> Result<Snapshot, CallErr> {
    let (env_ak, env_sk) = (
        std::env::var("VOLC_ACCESS_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty()),
        std::env::var("VOLC_SECRET_KEY")
            .ok()
            .filter(|s| !s.trim().is_empty()),
    );
    if let (Some(ak), Some(sk)) = (env_ak, env_sk) {
        return fetch_with(&ak, &sk).await;
    }
    let Some(cred) = stored_api_key(ID, &["VOLC_ACCESS_KEY"]) else {
        return Ok(Snapshot::no_credentials(
            ID,
            NAME,
            "Paste your Volcengine AK:SK (ark.volcengine.com → API key account) in Settings (gear icon).",
        ));
    };
    fetch_with_credential(&cred).await
}

/// The stored slot carries `AK:SK` together (one paste, one secret store).
/// A paste without the pair is the classic wrong credential type (an Ark API
/// key alone), so it classifies as auth and lands on the setup hint.
fn split_credential(cred: &str) -> Result<(String, String), CallErr> {
    let (ak, sk) = cred.trim().split_once(':').ok_or_else(|| {
        CallErr::auth(
            "paste the credential as AK:SK — AccessKeyId:SecretAccessKey from ark.volcengine.com",
        )
    })?;
    let (ak, sk) = (ak.trim(), sk.trim());
    if ak.is_empty() || sk.is_empty() {
        return Err(CallErr::auth("AK:SK paste is missing one half"));
    }
    Ok((ak.into(), sk.into()))
}

async fn fetch_with_credential(cred: &str) -> Result<Snapshot, CallErr> {
    let (ak, sk) = split_credential(cred)?;
    fetch_with(&ak, &sk).await
}

async fn call(ak: &str, sk: &str, action: &str) -> Result<Value, CallErr> {
    let query = norm_query(&[
        ("Action", action),
        ("Region", REGION),
        ("Version", "2024-01-01"),
    ]);
    let body = "{}";
    let headers = sign(ak, sk, "POST", "/", &query, body);
    let mut req = http()
        .post(format!("https://{HOST}/?{query}"))
        .body(body.to_string());
    for (k, v) in headers {
        req = req.header(k, v);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| CallErr::other(format!("{action} request: {e}")))?;
    let status = resp.status();
    // Read full bytes before parsing so truncated responses stay transport errors.
    let raw = resp
        .bytes()
        .await
        .map_err(|e| CallErr::other(format!("{action} read: {e}")))?;
    // An error can arrive as HTML (a gateway page), so parse failure is only
    // fatal on a success status — an HTTP error still carries its verdict.
    let doc: Value = match serde_json::from_slice(&raw) {
        Ok(doc) => doc,
        Err(e) if status.is_success() => {
            return Err(CallErr::other(format!("{action} parse: {e}")));
        }
        Err(_) => Value::Null,
    };
    if !status.is_success() {
        // Volcengine errors carry a code and message under ResponseMetadata.
        let error = doc
            .pointer("/ResponseMetadata/Error")
            .or_else(|| doc.get("Error"));
        let code = error
            .and_then(|e| e.get("Code"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let msg = error
            .and_then(|e| e.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let detail: Vec<&str> = [code, msg].into_iter().filter(|s| !s.is_empty()).collect();
        let suffix = if detail.is_empty() {
            String::new()
        } else {
            format!(" {}", detail.join(" "))
        };
        return Err(CallErr {
            failure: classify_failure(status.as_u16(), code),
            message: format!("{action}: HTTP {status}{suffix}"),
        });
    }
    Ok(doc)
}

/// Volcengine rejects a bad key or a bad signature with 401/403, or names it
/// in the body (`InvalidCredential`, `SignatureDoesNotMatch`, …). Throttling
/// and upstream faults are not verdicts on the credential: 429, 5xx and
/// unexplained codes keep the red card.
fn classify_failure(status: u16, code: &str) -> CallFailure {
    if matches!(status, 401 | 403) {
        return CallFailure::Auth;
    }
    if status == 429 || status >= 500 {
        return CallFailure::Other;
    }
    let code = code.to_ascii_lowercase();
    let signed = [
        "credential",
        "signature",
        "accesskey",
        "secretkey",
        "authentication",
        "authorization",
    ]
    .iter()
    .any(|needle| code.contains(needle));
    if signed || code == "accessdenied" {
        CallFailure::Auth
    } else {
        CallFailure::Other
    }
}

/// Which failure explains an empty result. A rejection outranks an upstream
/// fault because it is the actionable one and the same AK:SK is the fix;
/// otherwise the real error (network, 5xx, throttling) surfaces untouched.
fn pick_failure(afp: &Result<Value, CallErr>, coding: &Result<Value, CallErr>) -> CallErr {
    let errors: Vec<&CallErr> = [afp, coding]
        .iter()
        .filter_map(|result| result.as_ref().err())
        .collect();
    if let Some(auth) = errors.iter().find(|e| e.failure == CallFailure::Auth) {
        return (*auth).clone();
    }
    if let Some(other) = errors.first() {
        return (*other).clone();
    }
    CallErr::other("no plan quota found for this AK/SK")
}

async fn fetch_with(ak: &str, sk: &str) -> Result<Snapshot, CallErr> {
    // CC Switch v4.0.60 uses `GetAFPUsage` for Ark Agent Plan; older surfaces
    // expose `GetAgentPlanAFPUsage`. Try both before falling back to Coding Plan.
    let afp = match call(ak, sk, "GetAFPUsage").await {
        Ok(doc) if !afp_metrics(&doc).is_empty() => Ok(doc),
        first => match call(ak, sk, "GetAgentPlanAFPUsage").await {
            Ok(doc) if !afp_metrics(&doc).is_empty() => Ok(doc),
            second => {
                if first.is_ok() {
                    first
                } else {
                    second
                }
            }
        },
    };
    let coding = call(ak, sk, "GetCodingPlanUsage").await;
    assemble(&afp, &coding)
}

/// The pure decision once both plan surfaces have answered: the first
/// non-empty metric set wins; two empty answers are a failure the caller
/// turns into either the yellow setup card or the red error card.
fn assemble(
    afp: &Result<Value, CallErr>,
    coding: &Result<Value, CallErr>,
) -> Result<Snapshot, CallErr> {
    let mut metrics = Vec::new();
    let mut plan: Option<String> = None;
    if let Ok(doc) = afp {
        metrics = afp_metrics(doc);
        if !metrics.is_empty() {
            plan = doc
                .pointer("/Result/PlanType")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("Agent Plan {s}"));
        }
    }
    if metrics.is_empty() {
        if let Ok(doc) = coding {
            metrics = coding_metrics(doc);
            if !metrics.is_empty() {
                plan = Some("Coding Plan".to_string());
            }
        }
    }
    if metrics.is_empty() {
        // Both surfaces came up empty: an auth rejection outranks any other
        // failure, and two clean-but-empty answers mean no plan at all.
        return Err(pick_failure(afp, coding));
    }
    Ok(Snapshot::ok(ID, NAME, plan, metrics))
}

/// Agent Plan: Result.{AFPFiveHour,AFPWeekly,AFPMonthly}{Quota,Used,ResetTime}.
fn afp_metrics(doc: &Value) -> Vec<Metric> {
    let Some(result) = doc.get("Result") else {
        return vec![];
    };
    let mut out = Vec::new();
    for (key, label) in [
        ("AFPFiveHour", "5-hour"),
        ("AFPWeekly", "Weekly"),
        ("AFPMonthly", "Monthly"),
    ] {
        let Some(item) = result.get(key) else {
            continue;
        };
        let (Some(quota), Some(used)) = (
            item.get("Quota")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0),
            item.get("Used")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0),
        ) else {
            continue;
        };
        if quota <= 0.0 && used <= 0.0 {
            continue;
        }
        if quota == 0.0 {
            out.push(Metric::text(
                label,
                format!("{used:.0} credits used · no positive quota returned"),
            ));
            continue;
        }
        let pct = (used / quota * 100.0).clamp(0.0, 100.0);
        let reset = item
            .get("ResetTime")
            .and_then(Value::as_f64)
            .filter(|t| *t > 0.0)
            .map(|t| {
                if t > 1e12 {
                    t as i64
                } else {
                    (t * 1000.0) as i64
                }
            });
        out.push(
            Metric::progress(label, pct, Some(format!("{used:.0} of {quota:.0} credits")))
                .with_reset(reset, None),
        );
    }
    out
}

/// Coding Plan: Result.QuotaUsage[]{Level, Percent, ResetTimestamp(秒)}.
fn coding_metrics(doc: &Value) -> Vec<Metric> {
    let Some(list) = doc.pointer("/Result/QuotaUsage").and_then(Value::as_array) else {
        return vec![];
    };
    let mut out = Vec::new();
    for item in list {
        let level = item
            .get("Level")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let Some(mut pct) = item.get("Percent").and_then(Value::as_f64) else {
            continue;
        };
        if pct <= 1.0 {
            pct *= 100.0; // ratios arrive as 0…1
        }
        let reset = item
            .get("ResetTimestamp")
            .and_then(Value::as_f64)
            .filter(|t| *t > 0.0)
            .map(|t| {
                if t > 1e12 {
                    t as i64
                } else {
                    (t * 1000.0) as i64
                }
            });
        out.push(
            Metric::progress(
                &level,
                pct.clamp(0.0, 100.0),
                Some(format!("{pct:.0}% used")),
            )
            .with_reset(reset, None),
        );
    }
    out
}

// ── V4 signing (volcengine flavour: HMAC-SHA256 chain, scope suffix
//    "request"; canonical query percent-encoded except -_.~) ────────────────

fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn norm_query(params: &[(&str, &str)]) -> String {
    let mut sorted: Vec<(&str, &str)> = params.to_vec();
    sorted.sort();
    sorted
        .iter()
        .map(|(k, v)| format!("{}={}", pct_encode(k), pct_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn hmac_sha256(key: &[u8], data: &str) -> Vec<u8> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;
    let mut mac = HmacSha256::new_from_slice(key).unwrap();
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn sign(
    ak: &str,
    sk: &str,
    method: &str,
    path: &str,
    query: &str,
    body: &str,
) -> Vec<(String, String)> {
    use sha2::{Digest, Sha256};
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let now = chrono::Utc::now();
    let x_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let date = &x_date[..8];
    let body_hash = hex(&Sha256::digest(body.as_bytes()));

    // Signed headers, sorted, lowercased (host included, like Bedrock).
    let signed: [(&str, String); 4] = [
        ("content-type", "application/json".into()),
        ("host", HOST.into()),
        ("x-content-sha256", body_hash.clone()),
        ("x-date", x_date.clone()),
    ];
    let canonical_headers: String = signed.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed_headers = signed.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");

    let canonical_request =
        format!("{method}\n{path}\n{query}\n{canonical_headers}\n{signed_headers}\n{body_hash}");
    let scope = format!("{date}/{REGION}/{SERVICE}/request");
    let string_to_sign = format!(
        "HMAC-SHA256\n{x_date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical_request.as_bytes()))
    );
    let k_date = hmac_sha256(sk.as_bytes(), date);
    let k_region = hmac_sha256(&k_date, REGION);
    let k_service = hmac_sha256(&k_region, SERVICE);
    let k_signing = hmac_sha256(&k_service, "request");
    let signature = hex(&hmac_sha256(&k_signing, &string_to_sign));

    vec![
        ("Content-Type".into(), "application/json".into()),
        ("X-Date".into(), x_date),
        ("X-Content-Sha256".into(), body_hash),
        (
            "Authorization".into(),
            format!("HMAC-SHA256 Credential={ak}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_plan_missing_used_does_not_become_zero_percent() {
        assert!(
            afp_metrics(&serde_json::json!({"Result":{"AFPMonthly":{"Quota":1000000}}})).is_empty()
        );
        let rows = afp_metrics(&serde_json::json!({"Result":{"AFPMonthly":{"Quota":0,"Used":5}}}));
        assert_eq!(rows[0].used_percent, None);
    }

    use serde_json::json;

    #[test]
    fn ak_sk_paste_splits_and_validates() {
        let (ak, sk) = split_credential("AKTP-abc : c2VjcmV0").unwrap();
        assert_eq!(ak, "AKTP-abc");
        assert_eq!(sk, "c2VjcmV0");
        assert!(split_credential("no-separator").is_err());
        assert!(split_credential(":onlysk").is_err());
    }

    #[test]
    fn query_normalization_sorts_and_percent_encodes() {
        let q = norm_query(&[("Version", "2024-01-01"), ("Action", "Get Coding/Plan")]);
        assert_eq!(q, "Action=Get%20Coding%2FPlan&Version=2024-01-01");
    }

    #[test]
    fn signature_carries_the_volcengine_chain() {
        let headers = sign(
            "AKTEST",
            "SKTEST",
            "POST",
            "/",
            "Action=X&Version=2024-01-01",
            "{}",
        );
        let get = |k: &str| {
            headers
                .iter()
                .find(|(h, _)| h == k)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        let auth = get("Authorization");
        assert!(auth.starts_with("HMAC-SHA256 Credential=AKTEST/20"));
        assert!(auth.contains("/cn-beijing/ark/request"));
        assert!(auth.contains("SignedHeaders=content-type;host;x-content-sha256;x-date"));
        assert_eq!(get("X-Date").len(), 16);
        // Signature is a full sha256 hex.
        let sig = auth.rsplit("Signature=").next().unwrap();
        assert_eq!(sig.len(), 64);
        assert!(sig.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn afp_periods_parse_with_resets() {
        let doc = json!({ "Result": {
            "AFPFiveHour": { "Quota": 100, "Used": 40, "ResetTime": 1_768_435_200 },
            "AFPWeekly": { "Quota": 600, "Used": 300, "ResetTime": 1_768_435_200 },
            "AFPMonthly": { "Quota": 0, "Used": 0 }
        }});
        let metrics = afp_metrics(&doc);
        assert_eq!(metrics.len(), 2); // empty monthly dropped
        assert_eq!(metrics[0].label, "5-hour");
        assert_eq!(metrics[0].used_percent, Some(40.0));
        assert_eq!(metrics[0].resets_at, Some(1_768_435_200_000));
    }

    #[test]
    fn coding_plan_windows_scale_ratio_percents() {
        let doc = json!({ "Result": { "QuotaUsage": [
            { "Level": "FREE_5H", "Percent": 0.42, "ResetTimestamp": 1_768_435_200 },
            { "Level": "WEEK", "Percent": 61.0 }
        ]}});
        let metrics = coding_metrics(&doc);
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].label, "free_5h");
        assert_eq!(metrics[0].used_percent, Some(42.0)); // ratio scaled
        assert_eq!(metrics[1].used_percent, Some(61.0)); // raw percent kept
    }

    // ── #48-3: a credential/signature rejection is a setup state, not a
    //    broken card; network, throttling and 5xx keep the red error. ──────

    #[test]
    fn credential_rejection_becomes_needs_setup_with_the_pair_hint() {
        let snap = failed_snapshot(CallErr::auth(
            "GetCodingPlanUsage: HTTP 401 InvalidCredential",
        ));
        assert_eq!(snap.status, "needs_setup");
        assert_eq!(snap.id, ID);
        assert_eq!(snap.error.as_deref(), Some(CREDENTIAL_HINT));
    }

    #[test]
    fn network_and_upstream_failures_stay_red_with_their_own_detail() {
        let snap = failed_snapshot(CallErr::other(
            "GetAgentPlanAFPUsage request: connection reset",
        ));
        assert_eq!(snap.status, "error");
        assert_eq!(
            snap.error.as_deref(),
            Some("GetAgentPlanAFPUsage request: connection reset")
        );
    }

    #[test]
    fn failure_classification_splits_verdicts_from_transport() {
        // Status-level rejections.
        assert_eq!(classify_failure(401, ""), CallFailure::Auth);
        assert_eq!(classify_failure(403, "AccessDenied"), CallFailure::Auth);
        // Named in the body even on another status.
        assert_eq!(classify_failure(400, "SignatureDoesNotMatch"), CallFailure::Auth);
        assert_eq!(classify_failure(400, "InvalidAccessKeyId"), CallFailure::Auth);
        // Transport, throttling and upstream faults are not credential verdicts.
        assert_eq!(classify_failure(429, "Throttling"), CallFailure::Other);
        assert_eq!(classify_failure(500, "InternalError"), CallFailure::Other);
        assert_eq!(classify_failure(503, ""), CallFailure::Other);
        assert_eq!(classify_failure(400, "QuotaExceeded"), CallFailure::Other);
    }

    #[test]
    fn wrong_credential_type_is_an_auth_verdict_before_any_network_call() {
        // An Ark API key pasted alone has no ':' — the classic wrong-type
        // mistake must land on the setup hint, not a red parse error.
        let err = split_credential("ark-key-without-a-colon").unwrap_err();
        assert_eq!(err.failure, CallFailure::Auth);
        assert_eq!(failed_snapshot(err).status, "needs_setup");
    }

    #[test]
    fn auth_rejection_outranks_transport_in_a_split_pair() {
        let auth = Err(CallErr::auth("GetCodingPlanUsage: HTTP 403 SignatureDoesNotMatch"));
        let net = Err(CallErr::other("GetAgentPlanAFPUsage request: timeout"));
        assert_eq!(pick_failure(&net, &auth).failure, CallFailure::Auth);
        // No verdict anywhere: the real error surfaces untouched, AFP first.
        let picked = pick_failure(&net, &Err(CallErr::other("GetCodingPlanUsage: HTTP 500 boom")));
        assert_eq!(picked.failure, CallFailure::Other);
        assert_eq!(picked.message, "GetAgentPlanAFPUsage request: timeout");
        // Two clean-but-empty answers keep the existing no-plan detail.
        let empty = Ok(json!({}));
        let picked = pick_failure(&empty, &empty);
        assert_eq!(picked.failure, CallFailure::Other);
        assert_eq!(picked.message, "no plan quota found for this AK/SK");
    }

    #[test]
    fn valid_pair_produces_the_same_ok_snapshot_as_before() {
        let doc = json!({"Result": {"AFPFiveHour": {"Quota": 100, "Used": 40}}});
        let snap = assemble(&Ok(doc), &Err(CallErr::other("ignored"))).unwrap();
        assert_eq!(snap.status, "ok");
        assert_eq!(snap.error, None);
        assert_eq!(snap.metrics.len(), 1);
        assert_eq!(snap.metrics[0].used_percent, Some(40.0));
        // Coding-plan answer wins when AFP is empty.
        let coding = json!({"Result": {"QuotaUsage": [{"Level": "WEEK", "Percent": 61.0}]}});
        let snap = assemble(&Ok(json!({})), &Ok(coding)).unwrap();
        assert_eq!(snap.status, "ok");
        assert_eq!(snap.metrics[0].label, "week");
    }

    #[test]
    fn existing_detail_strings_stay_byte_identical() {
        let err = split_credential("no-separator").unwrap_err();
        assert_eq!(
            err.message,
            "paste the credential as AK:SK — AccessKeyId:SecretAccessKey from ark.volcengine.com"
        );
        assert_eq!(
            split_credential(":onlysk").unwrap_err().message,
            "AK:SK paste is missing one half"
        );
        let empty = Ok(json!({}));
        assert_eq!(
            pick_failure(&empty, &empty).message,
            "no plan quota found for this AK/SK"
        );
    }
}
