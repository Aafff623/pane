mod projection;
mod protocol;
pub(crate) mod receiver;
#[cfg(test)]
mod tests;
mod transport;

use std::{
    collections::{HashMap, HashSet},
    net::{SocketAddr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use hyper::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use crate::{secretstore, state_file};
use protocol::{Grant, Invite, Pairing, Pool, MAX_GRANTS, MAX_POOLS, SCHEMA};
use transport::{Identity, Route};

pub use projection::{publish, relay_identity};
pub use receiver::start as start_receiver;

const INVITE_MS: i64 = 5 * 60_000;
const HOUR_MS: i64 = 3_600_000;
const MAX_HOURS: u32 = 30 * 24;

#[derive(Clone, Deserialize, Serialize)]
struct Access {
    grant: Grant,
    digest: String,
}

struct Pending {
    grant: Grant,
    expires_at: i64,
}

struct State {
    address: SocketAddrV4,
    certificate: String,
    store: PathBuf,
    active: HashMap<String, Access>,
    pending: HashMap<String, Pending>,
    last_access: HashMap<String, i64>,
}

struct Running {
    state: Arc<Mutex<State>>,
    task: tauri::async_runtime::JoinHandle<()>,
}

static SERVER: tokio::sync::Mutex<Option<Running>> = tokio::sync::Mutex::const_new(None);

fn identity(address: SocketAddrV4) -> Result<Identity, String> {
    let key = secretstore::token_key("lan-share/identity-v1");
    match secretstore::get(&key) {
        secretstore::Secret::Found(value) => {
            serde_json::from_str(&value).map_err(|_| "share_certificate_invalid".into())
        }
        secretstore::Secret::Missing => {
            let identity = Identity::generate_for(address)?;
            let data = serde_json::to_string(&identity).map_err(|_| "share_certificate_failed")?;
            secretstore::put(&key, &data).map_err(|_| "share_vault_unavailable")?;
            Ok(identity)
        }
        secretstore::Secret::Unavailable => Err("share_vault_unavailable".into()),
    }
}

fn read_grants(path: &Path) -> Result<HashMap<String, Access>, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(_) => return Err("share_grants_unavailable".into()),
    };
    let mut bytes = Vec::new();
    file.take((protocol::MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "share_grants_unavailable")?;
    if bytes.len() > protocol::MAX_BYTES {
        return Err("share_grants_invalid".into());
    }
    let mut grants: HashMap<String, Access> =
        serde_json::from_slice(&bytes).map_err(|_| "share_grants_invalid")?;
    grants.retain(|_, access| access.grant.expires_at > protocol::now());
    if grants.len() > MAX_GRANTS
        || grants.iter().any(|(id, access)| {
            id != &access.grant.id
                || !protocol::valid_identifier(&access.grant.id)
                || access.grant.pools.is_empty()
                || access.grant.pools.len() > MAX_POOLS
                || !protocol::valid_digest(&access.digest)
                || protocol::label(&access.grant.label).is_err()
                || protocol::label(&access.grant.alias).is_err()
                || !access.grant.pools.iter().all(protocol::valid_pool)
                || access.grant.pools.iter().collect::<HashSet<_>>().len()
                    != access.grant.pools.len()
        })
    {
        return Err("share_grants_invalid".into());
    }
    Ok(grants)
}

fn write_grants(path: &Path, grants: &HashMap<String, Access>) -> Result<(), String> {
    let data = serde_json::to_string(grants).map_err(|_| "share_grants_invalid")?;
    state_file::write_private_json_atomic(path, &data)
        .map_err(|_| "share_grants_write_failed".into())
}

fn reject(status: StatusCode, code: &str) -> (StatusCode, Value) {
    (status, json!({"code":code}))
}

impl State {
    fn record(&mut self, route: Route, secret: &str) -> (StatusCode, Value) {
        let now = protocol::now();
        let digest = protocol::fingerprint(secret.as_bytes());
        match route {
            Route::Pair => {
                let Some(invite) = self.pending.get(&digest) else {
                    return reject(StatusCode::FORBIDDEN, "share_invite_invalid");
                };
                if invite.expires_at <= now || invite.grant.expires_at <= now {
                    self.pending.remove(&digest);
                    return reject(StatusCode::GONE, "share_invite_expired");
                }
                let Ok(credential) = protocol::secret() else {
                    return reject(StatusCode::SERVICE_UNAVAILABLE, "share_pair_unavailable");
                };
                let grant = invite.grant.clone();
                let mut next = self.active.clone();
                next.retain(|_, access| access.grant.expires_at > now);
                next.insert(
                    grant.id.clone(),
                    Access {
                        grant: grant.clone(),
                        digest: protocol::fingerprint(credential.as_bytes()),
                    },
                );
                if write_grants(&self.store, &next).is_err() {
                    return reject(StatusCode::SERVICE_UNAVAILABLE, "share_pair_unavailable");
                }
                self.active = next;
                self.pending.remove(&digest);
                (
                    StatusCode::OK,
                    json!(Pairing {
                        schema: SCHEMA.into(),
                        grant_id: grant.id,
                        expires_at: grant.expires_at,
                        credential
                    }),
                )
            }
            Route::Limits => {
                let Some(access) = self.active.values().find(|access| access.digest == digest)
                else {
                    return reject(StatusCode::FORBIDDEN, "share_access_revoked");
                };
                if access.grant.expires_at <= now {
                    return reject(StatusCode::GONE, "share_access_expired");
                }
                if self
                    .last_access
                    .get(&access.grant.id)
                    .is_some_and(|last| now.saturating_sub(*last) < 2_000)
                {
                    return reject(StatusCode::TOO_MANY_REQUESTS, "share_rate_limited");
                }
                self.last_access.insert(access.grant.id.clone(), now);
                match projection::inventory() {
                    Ok(inventory) => (
                        StatusCode::OK,
                        projection::project(&inventory, &access.grant),
                    ),
                    Err(_) => reject(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "share_snapshot_unavailable",
                    ),
                }
            }
        }
    }
}

fn grants_path() -> PathBuf {
    crate::providers::config_dir().join("lan-share-grants-v1.json")
}

#[tauri::command]
pub async fn share_state() -> Result<Value, String> {
    let server = SERVER.lock().await;
    let Some(running) = server.as_ref() else {
        let active = read_grants(&grants_path())?;
        let mut grants: Vec<_> = active.values().map(|access| &access.grant).collect();
        grants.sort_by_key(|grant| (&grant.label, &grant.id));
        return Ok(json!({"running":false,"grants":grants,"pending":[]}));
    };
    let state = running.state.lock().map_err(|_| "share_unavailable")?;
    let now = protocol::now();
    let mut grants: Vec<_> = state.active.values().map(|access| &access.grant).collect();
    grants.sort_by_key(|grant| (&grant.label, &grant.id));
    let pending: Vec<_> = state
        .pending
        .values()
        .filter(|invite| invite.expires_at > now)
        .map(|invite| &invite.grant)
        .collect();
    let fingerprint = base64::Engine::decode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        &state.certificate,
    )
    .map(|der| protocol::fingerprint(&der))
    .map_err(|_| "share_certificate_invalid")?;
    Ok(
        json!({"running":true,"address":state.address,"fingerprint":fingerprint,"grants":grants,"pending":pending}),
    )
}

#[tauri::command]
pub async fn share_start(address: String) -> Result<(), String> {
    let address: SocketAddrV4 = address.parse().map_err(|_| "share_private_ipv4_required")?;
    if !protocol::private_address(SocketAddr::V4(address)) || address.port() == 6736 {
        return Err("share_private_ipv4_required".into());
    }
    let mut server = SERVER.lock().await;
    if server.is_some() {
        return Err("share_already_started".into());
    }
    let identity = identity(address)?;
    let acceptor = identity.acceptor()?;
    let directory = crate::providers::config_dir();
    std::fs::create_dir_all(&directory).map_err(|_| "share_grants_unavailable")?;
    let store = grants_path();
    let active = read_grants(&store)?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|_| "share_bind_failed")?;
    let state = Arc::new(Mutex::new(State {
        address,
        certificate: identity.certificate,
        store,
        active,
        pending: HashMap::new(),
        last_access: HashMap::new(),
    }));
    let shared = state.clone();
    let handler: transport::Handle = Arc::new(move |route, secret| {
        shared.lock().map_or_else(
            |_| reject(StatusCode::SERVICE_UNAVAILABLE, "share_unavailable"),
            |mut state| state.record(route, &secret),
        )
    });
    let task = tauri::async_runtime::spawn(transport::serve(
        listener,
        address.port(),
        acceptor,
        handler,
        protocol::private_address,
    ));
    *server = Some(Running { state, task });
    Ok(())
}

#[tauri::command]
pub async fn share_stop() -> Result<(), String> {
    let mut server = SERVER.lock().await;
    if let Some(running) = server.take() {
        running.task.abort();
        let _ = running.task.await;
    }
    Ok(())
}

fn make_grant(
    id: String,
    label: String,
    alias: String,
    hours: u32,
    pools: Vec<Pool>,
    inventory: &Value,
) -> Result<Grant, String> {
    let unique = pools.iter().collect::<HashSet<_>>().len();
    if hours == 0
        || hours > MAX_HOURS
        || pools.is_empty()
        || pools.len() > MAX_POOLS
        || unique != pools.len()
    {
        return Err("share_invalid_scope".into());
    }
    let grant = Grant {
        id,
        label: protocol::label(&label)?,
        alias: protocol::label(&alias)?,
        expires_at: protocol::now() + i64::from(hours) * HOUR_MS,
        pools,
    };
    let preview = projection::project(inventory, &grant);
    let count: usize = preview["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|provider| provider["resources"].as_array().map_or(0, Vec::len))
        .sum();
    if count != unique {
        return Err("share_pool_unavailable".into());
    }
    Ok(grant)
}

#[tauri::command]
pub async fn share_preview(
    label: String,
    alias: String,
    hours: u32,
    pools: Vec<Pool>,
) -> Result<Value, String> {
    let inventory = projection::inventory()?;
    if pools.is_empty() {
        return Ok(inventory);
    }
    let grant = make_grant("preview".into(), label, alias, hours, pools, &inventory)?;
    Ok(projection::preview(&inventory, &grant))
}

#[tauri::command]
pub async fn share_invite(
    label: String,
    alias: String,
    hours: u32,
    pools: Vec<Pool>,
) -> Result<Invite, String> {
    let server = SERVER.lock().await;
    let running = server.as_ref().ok_or("share_not_running")?;
    let mut state = running.state.lock().map_err(|_| "share_unavailable")?;
    let now = protocol::now();
    state.pending.retain(|_, pending| pending.expires_at > now);
    state
        .active
        .retain(|_, access| access.grant.expires_at > now);
    let State {
        last_access,
        active,
        ..
    } = &mut *state;
    last_access.retain(|id, _| active.contains_key(id));
    if state.pending.len() + state.active.len() >= MAX_GRANTS {
        return Err("share_grant_limit".into());
    }
    let grant = make_grant(
        protocol::identifier()?,
        label,
        alias,
        hours,
        pools,
        &projection::inventory()?,
    )?;
    let code = protocol::secret()?;
    let expires_at = (now + INVITE_MS).min(grant.expires_at);
    state.pending.insert(
        protocol::fingerprint(code.as_bytes()),
        Pending { grant, expires_at },
    );
    Ok(Invite {
        schema: SCHEMA.into(),
        address: state.address,
        certificate: state.certificate.clone(),
        code,
        expires_at,
    })
}

#[tauri::command]
pub async fn share_revoke(id: String) -> Result<(), String> {
    let server = SERVER.lock().await;
    let Some(running) = server.as_ref() else {
        let path = grants_path();
        let mut next = read_grants(&path)?;
        if next.remove(&id).is_some() {
            write_grants(&path, &next)?;
        }
        return Ok(());
    };
    let mut state = running.state.lock().map_err(|_| "share_unavailable")?;
    let mut next = state.active.clone();
    if next.remove(&id).is_some() {
        write_grants(&state.store, &next)?;
        state.active = next;
        state.last_access.remove(&id);
        return Ok(());
    }
    state.pending.retain(|_, pending| pending.grant.id != id);
    Ok(())
}
