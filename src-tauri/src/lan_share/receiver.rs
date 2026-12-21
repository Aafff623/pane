use std::{
    collections::HashMap,
    io::Read,
    net::{SocketAddr, SocketAddrV4},
    path::PathBuf,
    sync::OnceLock,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use super::{
    protocol::{
        self, Invite, Pairing, HOST, INVITE_PATH, LIMITS_PATH, MAX_BYTES, MAX_GRANTS, SCHEMA,
    },
    transport,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    id: String,
    label: String,
    address: SocketAddrV4,
    certificate: String,
    grant_id: String,
    expires_at: i64,
    synced_at: Option<i64>,
    snapshot: Option<Value>,
    #[serde(default)]
    terminal: Option<Terminal>,
    #[serde(skip)]
    status: &'static str,
    #[serde(skip)]
    due: i64,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Terminal {
    Revoked,
    Expired,
}

impl Terminal {
    fn status(self) -> &'static str {
        match self {
            Self::Revoked => "revoked",
            Self::Expired => "expired",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    id: String,
    label: String,
    expires_at: i64,
    last_successful_sync: Option<i64>,
    snapshot: Option<Value>,
    status: &'static str,
}

fn path() -> PathBuf {
    crate::providers::config_dir().join("lan-share-sources-v1.json")
}

fn key(id: &str) -> String {
    crate::secretstore::token_key(&format!("lan-share/receiver/{id}"))
}

#[derive(Clone, Copy)]
enum CredentialState {
    Found,
    Missing,
    Unavailable,
}

#[derive(Default)]
struct Sources {
    entries: HashMap<String, Source>,
    corrupt: bool,
}

static SOURCES: OnceLock<Mutex<Sources>> = OnceLock::new();
static WORKER: OnceLock<()> = OnceLock::new();

fn sources() -> &'static Mutex<Sources> {
    SOURCES.get_or_init(|| Mutex::new(load()))
}

fn credential_state(id: &str) -> CredentialState {
    match crate::secretstore::get(&key(id)) {
        crate::secretstore::Secret::Found(value) if protocol::valid_secret(&value) => {
            CredentialState::Found
        }
        crate::secretstore::Secret::Missing => CredentialState::Missing,
        _ => CredentialState::Unavailable,
    }
}

fn load() -> Sources {
    load_with(credential_state)
}

fn load_with(credential: impl Fn(&str) -> CredentialState) -> Sources {
    let file = match std::fs::File::open(path()) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Sources::default(),
        Err(_) => {
            return Sources {
                corrupt: true,
                ..Sources::default()
            }
        }
    };
    let max = (MAX_BYTES + 16_384) * MAX_GRANTS;
    let mut body = Vec::new();
    if file
        .take((max + 1) as u64)
        .read_to_end(&mut body)
        .ok()
        .is_none_or(|size| size > max)
    {
        return Sources {
            corrupt: true,
            ..Sources::default()
        };
    }
    parse_sources(&body, credential)
}

fn parse_sources(body: &[u8], credential: impl Fn(&str) -> CredentialState) -> Sources {
    let entries = serde_json::from_slice::<HashMap<String, Source>>(body)
        .ok()
        .filter(|entries| {
            entries.len() <= MAX_GRANTS
                && entries.iter().all(|(id, source)| {
                    id == &source.id
                        && protocol::valid_identifier(id)
                        && protocol::valid_identifier(&source.grant_id)
                        && protocol::private_address(SocketAddr::V4(source.address))
                        && source.certificate.len() <= 8192
                        && protocol::label(&source.label).is_ok()
                        && (1..=8_640_000_000_000_000).contains(&source.expires_at)
                        && source
                            .synced_at
                            .is_none_or(|time| time > 0 && time <= source.expires_at)
                        && source
                            .snapshot
                            .as_ref()
                            .is_none_or(protocol::valid_snapshot)
                })
        });
    match entries {
        Some(mut entries) => {
            for source in entries.values_mut() {
                let state = credential(&source.id);
                source.status = if let Some(terminal) = source.terminal {
                    source.snapshot = None;
                    source.synced_at = None;
                    source.due = i64::MAX;
                    terminal.status()
                } else if matches!(state, CredentialState::Missing) {
                    // A missing credential means this source can never be
                    // refreshed again. Treat it as revoked on load so an old
                    // disk snapshot cannot reappear after a failed terminal
                    // persist.
                    source.terminal = Some(Terminal::Revoked);
                    source.snapshot = None;
                    source.synced_at = None;
                    source.due = i64::MAX;
                    "revoked"
                } else if matches!(state, CredentialState::Unavailable) {
                    // The vault is locked or unavailable, not the grant.
                    // Keep the last validated snapshot, but never call it live.
                    "credential_error"
                } else if source.snapshot.is_some() {
                    "cached"
                } else {
                    "pending"
                };
            }
            Sources {
                entries,
                corrupt: false,
            }
        }
        None => Sources {
            corrupt: true,
            ..Sources::default()
        },
    }
}

fn persist(entries: &HashMap<String, Source>) -> Result<(), String> {
    let path = path();
    std::fs::create_dir_all(crate::providers::config_dir())
        .map_err(|_| "share_source_write_failed")?;
    let body = serde_json::to_string(entries).map_err(|_| "share_source_write_failed")?;
    crate::state_file::write_private_json_atomic(&path, &body)
        .map_err(|_| "share_source_write_failed".into())
}

async fn poll(source: &Source) -> Result<Value, &'static str> {
    let credential = match crate::secretstore::get(&key(&source.id)) {
        crate::secretstore::Secret::Found(value) if protocol::valid_secret(&value) => value,
        crate::secretstore::Secret::Missing => return Err("revoked"),
        _ => return Err("credential_error"),
    };
    let client =
        transport::client(source.address, &source.certificate).map_err(|_| "certificate_error")?;
    let response = client
        .get(format!(
            "https://{HOST}:{}{LIMITS_PATH}",
            source.address.port()
        ))
        .bearer_auth(credential)
        .send()
        .await
        .map_err(|error| {
            if error_chain_mentions_certificate(&error) {
                "certificate_error"
            } else {
                "offline"
            }
        })?;
    match response.status().as_u16() {
        200 => {}
        401 | 403 => return Err("revoked"),
        410 => return Err("expired"),
        429 | 503 => return Err("retry"),
        _ => return Err("incompatible"),
    }
    let body = transport::read_body(response)
        .await
        .map_err(|_| "incompatible")?;
    let snapshot: Value = serde_json::from_slice(&body).map_err(|_| "incompatible")?;
    if !protocol::valid_snapshot(&snapshot) {
        return Err("incompatible");
    }
    Ok(snapshot)
}

fn error_chain_mentions_certificate(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(cause) = current {
        if cause
            .downcast_ref::<tokio_rustls::rustls::Error>()
            .is_some()
        {
            return true;
        }
        current = cause.source();
    }
    false
}

async fn update(entry: Source) {
    let status = if entry.expires_at <= protocol::now() {
        Err("expired")
    } else {
        poll(&entry).await
    };
    let mut state = sources().lock().await;
    let mut next = state.entries.clone();
    let Some(source) = next.get_mut(&entry.id) else {
        return;
    };
    let now = protocol::now();
    let terminal = entry.expires_at <= now || matches!(&status, Err("expired" | "revoked"));
    let mut terminal_reason = None;
    if !terminal {
        if let Err(status) = &status {
            if let Some(current) = state.entries.get_mut(&entry.id) {
                current.status = status;
                current.due = now + 90_000;
            }
            return;
        }
    }
    match status {
        Ok(snapshot) if source.expires_at > now => {
            source.status = if snapshot["providers"].as_array().is_some_and(Vec::is_empty) {
                "empty"
            } else {
                "live"
            };
            source.snapshot = Some(snapshot);
            source.synced_at = Some(now);
            source.due = now + 45_000;
        }
        _ => {
            let reason = if source.expires_at <= now || matches!(status, Err("expired")) {
                Terminal::Expired
            } else {
                Terminal::Revoked
            };
            source.status = reason.status();
            source.terminal = Some(reason);
            source.snapshot = None;
            source.synced_at = None;
            source.due = i64::MAX;
            terminal_reason = Some(reason);
        }
    }
    if persist(&next).is_ok() {
        state.entries = next;
        if terminal_reason.is_some() {
            let _ = crate::secretstore::remove_checked(&key(&entry.id));
        }
    } else if let Some(current) = state.entries.get_mut(&entry.id) {
        current.status = "cache_error";
        current.due = now + 90_000;
        if terminal {
            current.snapshot = None;
            current.synced_at = None;
            current.terminal = terminal_reason;
            // The grant is already known terminal. Remove the credential so
            // a restart cannot re-enable the old disk snapshot even though
            // this persist failed.
            let _ = crate::secretstore::remove_checked(&key(&entry.id));
        }
    }
}

pub fn start() {
    WORKER.get_or_init(|| {
        tauri::async_runtime::spawn(async {
            loop {
                let now = protocol::now();
                let entries: Vec<_> = sources()
                    .lock()
                    .await
                    .entries
                    .values()
                    .filter(|source| {
                        source.due <= now && !matches!(source.status, "revoked" | "expired")
                    })
                    .cloned()
                    .collect();
                for group in entries.chunks(4) {
                    let mut jobs = tokio::task::JoinSet::new();
                    for entry in group {
                        jobs.spawn(update(entry.clone()));
                    }
                    while jobs.join_next().await.is_some() {}
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    });
}

#[tauri::command]
pub async fn share_sources() -> Result<Vec<SourceView>, String> {
    let sources = sources().lock().await;
    if sources.corrupt {
        return Err("share_source_cache_corrupt".into());
    }
    let mut views: Vec<_> = sources
        .entries
        .values()
        .map(|source| {
            let expired = source.expires_at <= protocol::now();
            SourceView {
                id: source.id.clone(),
                label: source.label.clone(),
                expires_at: source.expires_at,
                last_successful_sync: if expired { None } else { source.synced_at },
                snapshot: if expired {
                    None
                } else {
                    source.snapshot.clone()
                },
                status: if expired { "expired" } else { source.status },
            }
        })
        .collect();
    views.sort_by(|first, second| {
        first
            .label
            .cmp(&second.label)
            .then(first.id.cmp(&second.id))
    });
    Ok(views)
}

#[tauri::command]
pub async fn share_add_source(
    label: String,
    invitation: String,
    fingerprint: String,
) -> Result<(), String> {
    let label = protocol::label(&label)?;
    if invitation.len() > 12_000 {
        return Err("share_invite_invalid".into());
    }
    let invite: Invite = serde_json::from_str(&invitation).map_err(|_| "share_invite_invalid")?;
    if invite.schema != SCHEMA
        || invite.expires_at <= protocol::now()
        || !protocol::valid_secret(&invite.code)
        || !protocol::private_address(SocketAddr::V4(invite.address))
        || !protocol::certificate_matches(&invite.certificate, &fingerprint)
    {
        return Err("share_invite_invalid".into());
    }
    let mut state = sources().lock().await;
    if state.corrupt || state.entries.len() >= MAX_GRANTS {
        return Err("share_sources_unavailable".into());
    }
    let client = transport::client(invite.address, &invite.certificate)?;
    let response = client
        .post(format!(
            "https://{HOST}:{}{INVITE_PATH}",
            invite.address.port()
        ))
        .bearer_auth(invite.code)
        .send()
        .await
        .map_err(|_| "share_pair_connection_failed")?;
    if !response.status().is_success() {
        return Err("share_invite_rejected".into());
    }
    let paired: Pairing = serde_json::from_slice(&transport::read_body(response).await?)
        .map_err(|_| "share_pair_response_invalid")?;
    if paired.schema != SCHEMA
        || paired.expires_at <= protocol::now()
        || paired.expires_at > protocol::now() + 31 * 86_400_000
        || !protocol::valid_secret(&paired.credential)
        || !protocol::valid_identifier(&paired.grant_id)
    {
        return Err("share_pair_response_invalid".into());
    }
    let id = protocol::identifier()?;
    crate::secretstore::put(&key(&id), &paired.credential)
        .map_err(|_| "share_vault_unavailable")?;
    let source = Source {
        id: id.clone(),
        label,
        address: invite.address,
        certificate: invite.certificate,
        grant_id: paired.grant_id,
        expires_at: paired.expires_at,
        synced_at: None,
        snapshot: None,
        terminal: None,
        status: "pending",
        due: 0,
    };
    let mut next = state.entries.clone();
    next.insert(id.clone(), source);
    if let Err(error) = persist(&next) {
        crate::secretstore::remove(&key(&id));
        return Err(error);
    }
    state.entries = next;
    Ok(())
}

#[tauri::command]
pub async fn share_remove_source(id: String) -> Result<(), String> {
    let mut state = sources().lock().await;
    let mut next = state.entries.clone();
    if next.remove(&id).is_some() {
        let previous = crate::secretstore::get(&key(&id));
        crate::secretstore::remove_checked(&key(&id)).map_err(|_| "share_vault_unavailable")?;
        if let Err(error) = persist(&next) {
            if let crate::secretstore::Secret::Found(value) = previous {
                let _ = crate::secretstore::put(&key(&id), &value);
            }
            return Err(error);
        }
        state.entries = next;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cached_source(snapshot: Value) -> Source {
        let now = protocol::now();
        Source {
            id: protocol::identifier().unwrap(),
            label: "Source".into(),
            address: "192.168.1.2:6740".parse().unwrap(),
            certificate: String::new(),
            grant_id: protocol::identifier().unwrap(),
            expires_at: now + 60_000,
            synced_at: Some(now),
            snapshot: Some(snapshot),
            terminal: None,
            status: "",
            due: 0,
        }
    }

    fn body(source: Source) -> Vec<u8> {
        serde_json::to_vec(&HashMap::from([(source.id.clone(), source)])).unwrap()
    }

    #[test]
    fn a_missing_credential_never_resurrects_an_untrusted_cached_snapshot() {
        let snapshot = json!({
            "schema": "openusage.limits.v2",
            "generatedAt": "2026-12-05T08:00:00Z",
            "providers": [],
            "errors": [],
        });
        let body = body(cached_source(snapshot.clone()));

        let missing = parse_sources(&body, |_| CredentialState::Missing);
        let row = missing.entries.values().next().unwrap();
        assert!(row.snapshot.is_none(), "missing credential must hide the cache");
        assert!(row.synced_at.is_none());
        assert!(matches!(row.terminal, Some(Terminal::Revoked)));
        assert_eq!(row.status, "revoked");

        let unavailable = parse_sources(&body, |_| CredentialState::Unavailable);
        let row = unavailable.entries.values().next().unwrap();
        assert!(row.snapshot.is_some(), "vault lock is not a revocation");
        assert_eq!(row.status, "credential_error");

        let terminal = parse_sources(&body, |_| CredentialState::Found);
        assert_eq!(terminal.entries.values().next().unwrap().status, "cached");
    }

    #[test]
    fn a_terminal_marker_hides_even_a_stale_disk_snapshot() {
        let mut source = cached_source(json!({
            "schema": "openusage.limits.v2",
            "generatedAt": "2026-12-05T08:00:00Z",
            "providers": [],
            "errors": [],
        }));
        source.terminal = Some(Terminal::Revoked);
        let parsed = parse_sources(&body(source), |_| CredentialState::Found);
        let row = parsed.entries.values().next().unwrap();
        assert!(row.snapshot.is_none());
        assert!(row.synced_at.is_none());
        assert_eq!(row.status, "revoked");
    }
}
