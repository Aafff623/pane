use super::{read_workspace, workspace_id, workspace_user, API_BASE, ID, MAX_BODY_BYTES};
use crate::login_accounts;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const AVAILABLE_CARDS: &str = "/reset-cards?tab=available&limit=100";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetCard {
    id: String,
    expires_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetUsage {
    remaining_successful_uses: Option<u64>,
}

#[derive(Deserialize)]
struct ResetCards {
    items: Vec<ResetCard>,
    usage: Option<ResetUsage>,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 160
        && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'@'))
}

pub(super) fn workspace_owner(workspace: &Value) -> bool {
    workspace["role"].as_str() == Some("owner")
        && workspace["memberStatus"].as_str().is_none_or(|state| state == "active")
        && workspace["lifecycleState"].as_str().is_none_or(|state| state == "active")
}

impl ResetCard {
    fn future_expiry(&self, now: i64) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(&self.expires_at).ok().map(|time| time.timestamp_millis())
            .filter(|expiry| valid_id(&self.id) && *expiry > now)
    }
}

impl ResetCards {
    fn limit_reached(&self) -> bool {
        self.usage.as_ref().and_then(|usage| usage.remaining_successful_uses) == Some(0)
    }
}

async fn read_reset(
    client: &reqwest::Client, base: &str, path: &str, key: &str,
) -> Result<(u16, Value), String> {
    let response = client.get(format!("{base}{path}")).bearer_auth(key)
        .header("accept", "application/json").send().await
        .map_err(|_| "无法连接 OpenDesign 重置卡服务".to_string())?;
    let status = response.status().as_u16();
    let doc = if status == 200 {
        super::json_body(response, MAX_BODY_BYTES, "OpenDesign reset").await?
    } else {
        Value::Null
    };
    Ok((status, doc))
}

async fn available_cards(client: &reqwest::Client, key: &str) -> Result<ResetCards, String> {
    let (status, doc) = read_reset(client, API_BASE, AVAILABLE_CARDS, key).await?;
    match status {
        200 => serde_json::from_value(doc).map_err(|_| "OpenDesign 重置卡列表格式无法识别".into()),
        401 | 403 => Err("当前 OpenDesign 凭据无权读取重置卡，请到官方活动页处理。".into()),
        _ => Err(format!("OpenDesign 重置卡列表：HTTP {status}")),
    }
}

pub(super) async fn metrics(key: &str, account: &str, workspace: &str, name: &str) -> Vec<super::Metric> {
    let cards = match available_cards(&super::super::http_no_redirect(), key).await {
        Ok(cards) => cards,
        Err(_) => return vec![super::Metric::text("OpenDesign reset cards", "OpenDesign reset unavailable".into())],
    };
    if cards.limit_reached() {
        return vec![super::Metric::text("OpenDesign reset cards", "OpenDesign reset limit reached".into())];
    }
    if cards.items.is_empty() {
        return vec![super::Metric::text("OpenDesign reset cards", "No OpenDesign reset cards available".into())];
    }
    card_metrics(cards, account, workspace, name, chrono::Utc::now().timestamp_millis())
}

fn card_metrics(
    cards: ResetCards, account: &str, workspace: &str, name: &str, now: i64,
) -> Vec<super::Metric> {
    let mut rows = cards.items.iter().filter_map(|card| {
        let expiry = card.future_expiry(now)?;
        let mut metric = super::Metric::text("OpenDesign reset card", name.into())
            .with_reset(Some(expiry), None);
        metric.kind = "action".into();
        metric.detail = Some(format!("{account}/{workspace}/{}", card.id));
        Some(metric)
    }).collect::<Vec<_>>();
    rows.sort_by_key(|metric| metric.resets_at);
    rows
}

// Keep an identical operation ID after an ambiguous response or restart.
fn operation_id(target: &str) -> String {
    let digest = Sha256::digest(format!("pane.opendesign.reset.v1/{target}"));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

fn confirmed(doc: &Value, card: &str, workspace: &str, operation: &str) -> bool {
    doc["state"].as_str() == Some("used")
        && doc["cardId"].as_str() == Some(card)
        && doc["workspaceId"].as_str() == Some(workspace)
        && doc["operationId"].as_str() == Some(operation)
        && doc["windows"].as_array().is_some_and(|windows| !windows.is_empty())
}

pub async fn redeem_card(target: &str) -> Result<(), String> {
    static REDEEM: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = REDEEM.try_lock().map_err(|_| "正在核销 OpenDesign 重置卡，请稍候")?;
    let [account, workspace, card] = target.split('/').collect::<Vec<_>>()
        .try_into().map_err(|_| "OpenDesign 重置卡身份无效")?;
    if !account.starts_with("opendesign@") || ![account, workspace, card].into_iter().all(valid_id) {
        return Err("OpenDesign 重置卡身份无效".into());
    }
    let login = login_accounts::load(ID).into_iter()
        .find(|login| login_accounts::card_id_for_account(ID, login) == account)
        .ok_or("OpenDesign 账号已移除或需要重新登录")?;
    let key = &login.access_token;
    let current = read_workspace(key).await?.ok_or(super::SIGN_IN_HINT)?;
    if workspace_user(&current) != Some(login.account_id.as_str()) || workspace_id(&current)? != workspace {
        return Err("OpenDesign 账号或工作区已变更，请刷新额度卡后重试。".into());
    }
    if !workspace_owner(&current) {
        return Err("只有 OpenDesign 工作区所有者可以核销重置卡。".into());
    }
    if current.get("billingState").and_then(Value::as_str).is_some_and(|state| state != "active") {
        return Err("当前 OpenDesign 工作区的订阅未生效。".into());
    }
    let operation = operation_id(target);
    let client = super::super::http_no_redirect();
    let cards = available_cards(&client, key).await?;
    let now = chrono::Utc::now().timestamp_millis();
    if cards.limit_reached() || !cards.items.iter().any(|item| item.id == card && item.future_expiry(now).is_some()) {
        if has_receipt(&client, API_BASE, key, card, workspace, &operation).await {
            return Ok(());
        }
        return Err("这张 OpenDesign 重置卡已不可用，请刷新后核对。".into());
    }
    submit_reset(&client, API_BASE, key, card, workspace, &operation).await
}

async fn has_receipt(
    client: &reqwest::Client, base: &str, key: &str, card: &str, workspace: &str, operation: &str,
) -> bool {
    let path = format!("/reset-operations/{operation}");
    matches!(read_reset(client, base, &path, key).await,
        Ok((200, doc)) if confirmed(&doc, card, workspace, operation))
}

async fn submit_reset(
    client: &reqwest::Client, base: &str, key: &str, card: &str, workspace: &str, operation: &str,
) -> Result<(), String> {
    let response = client
        .post(format!("{base}/reset-cards/{card}/use"))
        .bearer_auth(key)
        .header("accept", "application/json")
        .json(&json!({ "operationId": operation, "workspaceId": workspace }))
        .send().await;
    if let Ok(response) = response {
        let status = response.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err("OpenDesign 拒绝使用当前凭据核销，请到官方活动页处理。".into());
        }
        if let Ok(doc) = super::json_body(response, MAX_BODY_BYTES, "OpenDesign reset").await {
            if (200..300).contains(&status) && confirmed(&doc, card, workspace, &operation) {
                return Ok(());
            }
            if matches!(status, 400 | 404 | 409) {
                match doc["error"].as_str() {
                    Some("subscription_inactive") => return Err("当前 OpenDesign 工作区的订阅未生效。".into()),
                    Some("reset_busy") => return Err("另一次 OpenDesign 重置正在进行，请稍后刷新确认。".into()),
                    Some("reset_card_use_limit_reached") => return Err("已达到 OpenDesign 重置卡使用上限。".into()),
                    _ => {}
                }
            }
        }
    }
    if has_receipt(client, base, key, card, workspace, operation).await {
        return Ok(());
    }
    Err("重置结果未确认。请刷新或到官方活动页查看核销记录。".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_is_stable_and_scoped_to_account_workspace_and_card() {
        let target = "opendesign@one/ws/card";
        let operation = operation_id(target);
        assert_eq!(operation, operation_id(target));
        for other in ["opendesign@two/ws/card", "opendesign@one/ws2/card", "opendesign@one/ws/other"] {
            assert_ne!(operation, operation_id(other));
        }
        assert_eq!(operation.len(), 36);
        assert!(!valid_id("../other"));
    }

    #[test]
    fn only_the_matching_used_operation_confirms_success() {
        let receipt = json!({"state":"used","cardId":"c","workspaceId":"w","operationId":"o","windows":[{}]});
        assert!(confirmed(&receipt, "c", "w", "o"));
        assert!(!confirmed(&receipt, "c", "other", "o"));
        assert!(!confirmed(&receipt, "other", "w", "o"));
        assert!(!confirmed(&receipt, "c", "w", "other"));
    }

    #[test]
    fn card_list_uses_the_official_shapes_and_drops_expired_cards() {
        let cards: ResetCards = serde_json::from_value(json!({
            "items": [
                {"id":"card-live","expiresAt":"2099-01-01T00:00:00Z","source":"inviter"},
                {"id":"card-old","expiresAt":"2000-01-01T00:00:00Z","source":"inviter"}
            ],
            "usage": {"remainingSuccessfulUses": 1}
        })).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        assert!(cards.items[0].future_expiry(now).is_some());
        assert!(cards.items[1].future_expiry(now).is_none());
        assert!(!cards.limit_reached());
        let exhausted: ResetCards = serde_json::from_value(json!({
            "items": [], "usage": {"remainingSuccessfulUses": 0}
        })).unwrap();
        assert!(exhausted.limit_reached());

        let rows = card_metrics(cards, "opendesign@one", "space", "Studio", now);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, "action");
        assert_eq!(rows[0].value.as_deref(), Some("Studio"));
        assert_eq!(rows[0].detail.as_deref(), Some("opendesign@one/space/card-live"));
    }

}
