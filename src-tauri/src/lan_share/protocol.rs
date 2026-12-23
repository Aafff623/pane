use std::net::{SocketAddr, SocketAddrV4};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const HOST: &str = "pane-share.invalid";
pub const INVITE_PATH: &str = "/share/v1/pair";
pub const LIMITS_PATH: &str = "/share/v1/limits";
pub const MOBILE_PATH: &str = "/share/v1/mobile";
pub const SCHEMA: &str = "pane.share.v1";
pub const MAX_BYTES: usize = 512 * 1024;
pub const MAX_GRANTS: usize = 32;
pub const MAX_POOLS: usize = 32;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invite {
    pub schema: String,
    pub address: SocketAddrV4,
    pub certificate: String,
    pub code: String,
    pub expires_at: i64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pool {
    pub account_key: String,
    pub resource_id: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Grant {
    pub id: String,
    pub label: String,
    pub alias: String,
    pub expires_at: i64,
    pub pools: Vec<Pool>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pairing {
    pub schema: String,
    pub grant_id: String,
    pub expires_at: i64,
    pub credential: String,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn secret() -> Result<String, String> {
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| "randomness_unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn valid_secret(value: &str) -> bool {
    value.len() == 43
        && URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 32)
}

pub fn identifier() -> Result<String, String> {
    let mut bytes = [0; 16];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| "randomness_unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

pub fn valid_identifier(value: &str) -> bool {
    value.len() == 22
        && URL_SAFE_NO_PAD
            .decode(value)
            .is_ok_and(|bytes| bytes.len() == 16)
}

pub fn fingerprint(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

pub fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn certificate_matches(certificate: &str, expected: &str) -> bool {
    certificate.len() <= 8192
        && URL_SAFE_NO_PAD
            .decode(certificate)
            .is_ok_and(|der| fingerprint(&der) == expected.trim().to_ascii_lowercase())
}

fn opaque_id(value: &serde_json::Value, prefix: &str) -> bool {
    value
        .as_str()
        .and_then(|value| value.strip_prefix(prefix))
        .is_some_and(|suffix| {
            suffix.len() == 16
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn timestamp(value: &serde_json::Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| chrono::DateTime::parse_from_rfc3339(text).is_ok())
}

pub fn valid_snapshot(snapshot: &serde_json::Value) -> bool {
    use serde_json::Value;
    let exact = |row: &Value, fields: &[&str]| {
        row.as_object()
            .is_some_and(|object| object.keys().all(|key| fields.contains(&key.as_str())))
    };
    let mut accounts = std::collections::HashSet::new();
    let mut providers_seen = std::collections::HashSet::new();
    let mut count = 0;
    snapshot["schema"] == "openusage.limits.v2"
        && exact(snapshot, &["schema", "generatedAt", "providers", "errors"])
        && timestamp(&snapshot["generatedAt"])
        && snapshot["errors"].as_array().is_some_and(Vec::is_empty)
        && snapshot["providers"].as_array().is_some_and(|providers| {
            providers.len() <= MAX_POOLS
                && providers.iter().all(|provider| {
                    let mut resources_seen = std::collections::HashSet::new();
                    exact(
                        provider,
                        &[
                            "providerId",
                            "accountKey",
                            "accountLabel",
                            "providerFamily",
                            "productName",
                            "observedAt",
                            "cacheState",
                            "stale",
                            "plan",
                            "resources",
                        ],
                    ) && opaque_id(&provider["providerId"], "provider_")
                        && opaque_id(&provider["accountKey"], "account_")
                        && accounts.insert(provider["accountKey"].as_str())
                        && providers_seen.insert(provider["providerId"].as_str())
                        && provider["accountLabel"]
                            .as_str()
                            .is_some_and(|value| label(value).is_ok())
                        && provider["providerFamily"]
                            .as_str()
                            .is_some_and(|value| label(value).is_ok())
                        && provider["productName"]
                            .as_str()
                            .is_some_and(|value| !value.is_empty() && value.len() <= 100)
                        && (provider["plan"].is_null()
                            || provider["plan"]
                                .as_str()
                                .is_some_and(|plan| label(plan).is_ok()))
                        && (provider.get("observedAt").is_none()
                            || timestamp(&provider["observedAt"]))
                        && matches!(
                            provider["cacheState"].as_str(),
                            Some("live" | "stale" | "unknown")
                        )
                        && provider["stale"].is_boolean()
                        && provider["resources"].as_array().is_some_and(|resources| {
                            count += resources.len();
                            !resources.is_empty()
                                && count <= MAX_POOLS
                                && resources.iter().all(|resource| {
                                    exact(
                                        resource,
                                        &[
                                            "resourceId",
                                            "label",
                                            "kind",
                                            "unit",
                                            "used",
                                            "limit",
                                            "remaining",
                                            "utilization",
                                            "resetsAt",
                                            "windowSeconds",
                                            "observedAt",
                                            "available",
                                            "estimated",
                                            "unlimited",
                                            "shareable",
                                        ],
                                    ) && opaque_id(&resource["resourceId"], "res_")
                                        && resources_seen.insert(resource["resourceId"].as_str())
                                        && resource["label"]
                                            .as_str()
                                            .is_some_and(|value| label(value).is_ok())
                                        && matches!(
                                            resource["kind"].as_str(),
                                            Some("consumption" | "balance")
                                        )
                                        && resource["unit"]
                                            .as_str()
                                            .is_some_and(|value| label(value).is_ok())
                                        && ["used", "limit", "remaining"].iter().all(|field| {
                                            resource.get(field).is_none_or(Value::is_number)
                                        })
                                        && resource.get("utilization").is_none_or(|value| {
                                            value
                                                .as_f64()
                                                .is_some_and(|ratio| (0.0..=1.0).contains(&ratio))
                                        })
                                        && resource
                                            .get("windowSeconds")
                                            .is_none_or(|value| value.as_u64().is_some())
                                        && resource.get("observedAt").is_none_or(timestamp)
                                        && resource.get("resetsAt").is_none_or(timestamp)
                                        && resource.get("available").is_none_or(Value::is_boolean)
                                        && resource["estimated"].is_boolean()
                                        && resource.get("unlimited").is_none_or(Value::is_boolean)
                                        && resource.get("shareable").is_none_or(Value::is_boolean)
                                })
                        })
                })
        })
}

pub fn private_address(address: SocketAddr) -> bool {
    matches!(address, SocketAddr::V4(value) if value.ip().is_private() && !matches!(value.port(), 0 | 6736))
}

pub fn label(value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > 40
        || !value
            .chars()
            .all(|character| character.is_alphanumeric() || " -_.".contains(character))
    {
        return Err("invalid_share_label".into());
    }
    Ok(value.to_owned())
}

pub fn valid_pool(pool: &Pool) -> bool {
    let opaque = |value: &str, prefix: &str| {
        value.strip_prefix(prefix).is_some_and(|suffix| {
            suffix.len() == 16
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
    };
    opaque(&pool.account_key, "account_") && opaque(&pool.resource_id, "res_")
}
