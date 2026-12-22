use super::{send_with_direct_fallback, stored_api_key, ErrorKind, Metric, ProviderError, Snapshot};
use serde_json::Value;

const ID: &str = "deepseek";
const NAME: &str = "DeepSeek";

/// No local credential source — a Settings key or DEEPSEEK_API_KEY only
/// (both reported separately by get_credential_status).
pub fn local_credential_hint() -> Option<String> {
    None
}

pub async fn snapshot() -> Snapshot {
    match fetch().await {
        Ok(s) => s,
        Err(e) => Snapshot::error_from(ID, NAME, e),
    }
}

/// Live test of a user-pasted key, without saving it (Customize "Test").
pub async fn snapshot_with_key(key: &str) -> Snapshot {
    snapshot_with_key_as(key, ID, NAME).await
}

/// Fetches a key while preserving the identity of the account card that owns
/// it. The family wrapper above keeps the original public behavior.
pub async fn snapshot_with_key_as(key: &str, card_id: &str, card_name: &str) -> Snapshot {
    match fetch_with_key(key, card_id, card_name).await {
        Ok(s) => s,
        Err(e) => Snapshot::error_from(card_id, card_name, e),
    }
}

async fn fetch() -> Result<Snapshot, ProviderError> {
    let Some(key) = stored_api_key("deepseek", &["DEEPSEEK_API_KEY"]) else {
        return Ok(Snapshot::no_credentials(
            ID,
            NAME,
            "Paste a DeepSeek API key in Settings (gear icon).",
        ));
    };
    fetch_with_key(&key, ID, NAME).await
}

fn status_failure(status: u16, retry_after: Option<u64>) -> Option<ProviderError> {
    match status {
        401 => Some(ProviderError::http(
            401,
            "key was rejected — paste a fresh key in Settings (gear icon)",
            retry_after,
        )),
        s if !(200..300).contains(&s) => {
            let message = match retry_after {
                Some(seconds) => format!("balance endpoint: HTTP {s} retry_after_s={seconds}"),
                None => format!("balance endpoint: HTTP {s}"),
            };
            Some(ProviderError::http(s, message, retry_after))
        }
        _ => None,
    }
}

fn parse_balance(doc: &Value) -> Result<(Option<String>, Vec<Metric>), ProviderError> {
    // balance_infos rows carry stringified decimals per currency (CNY/USD).
    let mut metrics = Vec::new();
    for row in doc
        .get("balance_infos")
        .and_then(Value::as_array)
        .unwrap_or(&vec![])
        .iter()
    {
        let currency = row.get("currency").and_then(Value::as_str).unwrap_or("?");
        let Some(total) = row
            .get("total_balance")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
        else {
            continue;
        };
        let sign = if currency == "CNY" { "¥" } else { "$" };
        metrics.push(Metric::text(
            &format!("Balance ({currency})"),
            format!("{sign}{total:.2}"),
        ));
    }
    if metrics.is_empty() {
        return Err(ProviderError::new(
            ErrorKind::Empty,
            "no balance info in response",
        ));
    }

    let available = doc
        .get("is_available")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let plan = Some(
        if available {
            "Pay as you go"
        } else {
            "Out of credit"
        }
        .to_string(),
    );
    Ok((plan, metrics))
}

async fn fetch_with_key(
    key: &str,
    card_id: &str,
    card_name: &str,
) -> Result<Snapshot, ProviderError> {
    let resp = send_with_direct_fallback(|client| {
        client.get("https://api.deepseek.com/user/balance").bearer_auth(key)
    })
    .await
    .map_err(|e| ProviderError::network_message("balance request", e))?;
    let status = resp.status().as_u16();
    let retry_after = super::retry_after_secs(
        resp.headers(),
        chrono::Utc::now().timestamp_millis(),
    );
    if let Some(error) = status_failure(status, retry_after) {
        return Err(error);
    }
    let doc: Value = resp
        .json()
        .await
        .map_err(|e| ProviderError::parse("balance", e))?;
    let (plan, metrics) = parse_balance(&doc)?;
    Ok(Snapshot::ok(card_id, card_name, plan, metrics))
}

#[cfg(test)]
fn snapshot_error_for_card(message: &str, card_id: &str, card_name: &str) -> Snapshot {
    Snapshot::error(card_id, card_name, message.into())
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_error_keeps_account_identity() {
        let snap = snapshot_error_for_card("network", "deepseek@2", "DeepSeek — Work");
        assert_eq!(snap.id, "deepseek@2");
        assert_eq!(snap.name, "DeepSeek — Work");
    }

    #[test]
    fn status_failures_map_401_403_429_and_5xx_to_structured_kinds() {
        let rejected = status_failure(401, None).unwrap();
        assert_eq!(rejected.info.kind, ErrorKind::AuthRejected);
        assert_eq!(rejected.info.http_status, Some(401));
        let forbidden = status_failure(403, None).unwrap();
        assert_eq!(forbidden.info.kind, ErrorKind::PermissionDenied);
        assert_eq!(forbidden.info.http_status, Some(403));
        let limited = status_failure(429, Some(60)).unwrap();
        assert_eq!(limited.info.kind, ErrorKind::RateLimited);
        assert_eq!(limited.info.retry_after_secs, Some(60));
        assert_eq!(
            limited.info.detail.as_deref(),
            Some("balance endpoint: HTTP 429")
        );
        let server = status_failure(500, None).unwrap();
        assert_eq!(server.info.kind, ErrorKind::ServerError);
        assert_eq!(server.info.http_status, Some(500));
        assert!(status_failure(200, None).is_none());
    }

    #[test]
    fn bad_json_and_empty_balance_are_parse_and_empty() {
        let parse_error = serde_json::from_str::<Value>("<html>not json</html>").unwrap_err();
        let err = ProviderError::parse("balance", parse_error);
        assert_eq!(err.info.kind, ErrorKind::Parse);
        let empty = parse_balance(&json!({"balance_infos": []}))
            .err()
            .expect("empty balance_infos must fail");
        assert_eq!(empty.info.kind, ErrorKind::Empty);
    }
}
