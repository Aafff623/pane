use reqwest::{redirect::Policy, Client, StatusCode};
use rand_core::{OsRng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::LazyLock, time::Duration};

const TRACE: &str = "/v1/magpie/trace";
const MAX_BODY: usize = 8 * 1024 * 1024;
static CLIENT: LazyLock<Client> = LazyLock::new(|| {
    Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_millis(450))
        .timeout(Duration::from_secs(2))
        .build()
        .expect("Magpie loopback HTTP client")
});
static LOCATION: tokio::sync::Mutex<Option<Location>> = tokio::sync::Mutex::const_new(None);
static ALIAS_SALT: LazyLock<[u8; 32]> = LazyLock::new(|| {
    let mut salt = [0; 32];
    OsRng.fill_bytes(&mut salt);
    salt
});

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct Cursor {
    pid: u32,
    seq: u64,
}

#[derive(Clone, Copy)]
struct Location {
    port: u16,
    pid: u32,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Read {
    Ready {
        cursor: Cursor,
        reset: bool,
        ids: Option<Vec<u64>>,
        routes: Vec<Route>,
        groups: Option<Vec<Group>>,
    },
    Missing,
    Stopped,
    Unreachable,
    Unsupported,
    Hidden,
}

#[derive(Deserialize)]
struct Gateway {
    name: String,
    pid: u32,
}

#[derive(Deserialize)]
struct Trace {
    object: String,
    pid: u32,
    seq: u64,
    ids: Option<Vec<u64>>,
    routes: Vec<TraceRoute>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TraceRoute {
    id: u64,
    seq: u64,
    time: String,
    agent: String,
    session: Option<String>,
    group: Option<TraceGroup>,
    #[serde(default)]
    order: Vec<Seat>,
    #[serde(default)]
    left: Vec<Seat>,
    #[serde(default)]
    tries: Vec<Attempt>,
    #[serde(default)]
    done: bool,
}

#[derive(Deserialize)]
struct TraceGroup {
    id: String,
    #[serde(rename = "ref")]
    scoped: Option<String>,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seat {
    id: String,
    provider: String,
    model: String,
    fixed: Option<String>,
    plan: Option<String>,
    #[serde(default)]
    known: bool,
    used: Option<f64>,
    amount: Option<f64>,
    limit: Option<f64>,
    balance: Option<f64>,
    unit: Option<String>,
    used_window: Option<String>,
    used_renews: Option<String>,
    restarts: Option<String>,
    rest: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    id: String,
    model: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    done: bool,
    status: Option<u16>,
    ttft: Option<u64>,
    first_text: Option<u64>,
    first_reasoning: Option<u64>,
}

#[derive(Deserialize)]
struct Models {
    #[serde(default)]
    data: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    display_name: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Group {
    id: String,
    name: String,
}

#[derive(Serialize)]
pub(crate) struct Route {
    id: u64,
    seq: u64,
    observed: String,
    agent: String,
    session: Option<String>,
    group: Option<Group>,
    accounts: Vec<Account>,
}

#[derive(Serialize)]
struct Account {
    id: String,
    provider: String,
    plan: Option<String>,
    model: String,
    effort: Option<String>,
    state: &'static str,
    exhausted: bool,
    quota: Option<Quota>,
}

#[derive(Serialize)]
struct Quota {
    used: Option<f64>,
    amount: Option<f64>,
    limit: Option<f64>,
    balance: Option<f64>,
    unit: Option<String>,
    window: Option<String>,
    reset: Option<String>,
}

fn display(value: &str) -> String {
    value.chars().filter(|ch| !ch.is_control()).take(140).collect()
}

fn alias(value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(*ALIAS_SALT);
    digest.update(value.as_bytes());
    format!("{:x}", digest.finalize())[..16].to_string()
}

fn project(route: TraceRoute) -> Route {
    let accounts = route.order.into_iter().chain(route.left).map(|seat| {
        let attempt = route.tries.iter().rev().find(|attempt| attempt.id == seat.id);
        let state = match attempt {
            Some(attempt) if attempt.done => {
                if attempt.status.is_some_and(|code| (200..300).contains(&code)) {
                    "responded"
                } else if !route.done || route.tries.last().is_some_and(|last| last.id != seat.id) {
                    "fallback"
                } else {
                    "failed"
                }
            }
            Some(_) if route.done => "idle",
            Some(attempt) if [attempt.ttft, attempt.first_text, attempt.first_reasoning].into_iter().flatten().any(|time| time > 0) => "responding",
            Some(_) => "waiting",
            None if seat.rest.is_some() || seat.restarts.is_some() => "cooldown",
            None => "idle",
        };
        Account {
            id: alias(&seat.id),
            provider: display(&seat.provider),
            plan: seat.plan.as_deref().map(display),
            model: display(attempt.and_then(|attempt| attempt.model.as_deref()).unwrap_or(&seat.model)),
            effort: attempt.and_then(|attempt| attempt.effort.as_deref()).or(seat.fixed.as_deref()).map(display),
            state,
            exhausted: seat.known && seat.used.is_some_and(|value| value >= 100.0)
                || seat.balance.is_some_and(|value| value <= 0.0),
            quota: (seat.known || seat.balance.is_some()).then(|| Quota {
                used: seat.used,
                amount: seat.amount,
                limit: seat.limit,
                balance: seat.balance,
                unit: seat.unit.as_deref().map(display),
                window: seat.used_window.as_deref().map(display),
                reset: seat.used_renews,
            }),
        }
    }).collect();
    Route {
        id: route.id,
        seq: route.seq,
        observed: route.time,
        agent: display(&route.agent),
        session: route.session.filter(|id| !id.is_empty()).as_deref().map(alias),
        group: route.group.map(|group| Group {
            id: group.scoped.filter(|id| !id.is_empty()).unwrap_or_else(|| format!("group/{}", group.id)),
            name: display(&group.name),
        }),
        accounts,
    }
}

async fn get<T: DeserializeOwned>(port: u16, path: &str) -> Result<T, Read> {
    let mut response = CLIENT.get(format!("http://127.0.0.1:{port}{path}"))
        .send().await.map_err(|_| Read::Unreachable)?;
    if matches!(response.status(), StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(Read::Unsupported);
    }
    if !response.status().is_success() || response.content_length().is_some_and(|len| len > MAX_BODY as u64) {
        return Err(Read::Unreachable);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Read::Unreachable)? {
        if data.len() + chunk.len() > MAX_BODY { return Err(Read::Unreachable); }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| Read::Unsupported)
}

fn installed() -> bool {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")));
    config.is_some_and(|path| path.join("magpie").join("settings.json").is_file())
        || std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|path| {
                ["magpie", "magpie.exe", "magpie-windows-amd64.exe"].iter().any(|exe| path.join(exe).is_file())
            })
        })
}

async fn discover() -> Result<Location, Read> {
    let (pids, listeners) = tokio::task::spawn_blocking(|| {
        let pids = crate::platform::list_processes(&["magpie", "Magpie"]);
        let listeners = (!pids.is_empty()).then(crate::platform::listening_loopback_ports);
        (pids, listeners.unwrap_or_default())
    }).await.map_err(|_| Read::Unreachable)?;
    if pids.is_empty() {
        return Err(if installed() { Read::Stopped } else { Read::Missing });
    }
    for process in pids {
        for &port in listeners.get(&process.pid).into_iter().flatten() {
            if get::<Gateway>(port, "/").await.is_ok_and(|gateway| gateway.name == "magpie" && gateway.pid == process.pid) {
                return Ok(Location { port, pid: process.pid });
            }
        }
    }
    Err(Read::Unreachable)
}

async fn poll(prior: Option<Cursor>) -> Result<Read, Read> {
    let mut cached = LOCATION.lock().await;
    let location = match (*cached, prior) {
        (Some(location), Some(cursor)) if location.pid == cursor.pid => location,
        _ => discover().await?,
    };
    *cached = Some(location);
    drop(cached);
    let after = prior.filter(|cursor| cursor.pid == location.pid).map_or(0, |cursor| cursor.seq);
    let trace = get::<Trace>(location.port, &format!("{TRACE}?after={after}")).await?;
    if trace.object != "trace" || trace.pid == 0 { return Err(Read::Unsupported); }
    if trace.pid != location.pid { return Err(Read::Unreachable); }
    let reset = after == 0 || trace.seq < after || (trace.ids.is_none() && trace.seq != after);
    let trace = if reset && after > 0 { get::<Trace>(location.port, TRACE).await? } else { trace };
    if trace.object != "trace" || trace.pid != location.pid { return Err(Read::Unreachable); }
    let groups = if reset {
        get::<Models>(location.port, "/v1/models").await.ok().map(|models| {
            models.data.into_iter().filter_map(|model| {
                model.id.strip_prefix("group/")?;
                Some(Group { id: display(&model.id), name: display(model.display_name.as_deref().unwrap_or(&model.id)) })
            }).collect()
        })
    } else { None };
    Ok(Read::Ready {
        cursor: Cursor { seq: trace.seq, pid: location.pid },
        reset,
        ids: trace.ids,
        routes: trace.routes.into_iter().map(project).collect(),
        groups,
    })
}

pub(crate) async fn read(prior: Option<Cursor>) -> Read {
    poll(prior).await.unwrap_or_else(|error| error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_exact_candidate_quota_and_discards_private_fields() {
        let route: TraceRoute = serde_json::from_value(serde_json::json!({
            "id": 7, "seq": 32, "time": "2026-12-05T04:00:00Z", "agent": "codex",
            "session": "synthetic-sensitive-session", "prompt": {"parts": []},
            "group": {"id":"local-id", "ref":"office/group/test", "name":"Fixture group"},
            "done": true,
            "order": [
                {"id":"synthetic-sensitive-seat", "who":"fixture@example.invalid","provider":"codex",
                 "model":"first", "known":true, "amount":25, "limit":500, "unit":"USD"},
                {"id":"second", "provider":"other", "model":"second"}
            ],
            "tries": [
                {"id":"synthetic-sensitive-seat","done":true,"status":429},
                {"id":"second","done":true,"status":200,"effort":"high"}
            ]
        })).unwrap();
        let output = serde_json::to_value(project(route)).unwrap();
        let text = output.to_string();
        assert!(!text.contains("synthetic-sensitive") && !text.contains("example.invalid") && !text.contains("prompt"));
        assert_eq!(output["group"]["id"], "office/group/test");
        assert_eq!(output["accounts"][0]["state"], "fallback");
        assert_eq!(output["accounts"][0]["quota"]["limit"].as_f64(), Some(500.0));
        assert_eq!(output["accounts"][1]["state"], "responded");
        assert!(output["accounts"][1]["quota"].is_null());
    }

    #[tokio::test]
    #[ignore = "requires a running local Magpie"]
    async fn reads_installed_magpie() {
        let Read::Ready { cursor, routes, .. } = read(None).await else { panic!("Magpie trace unavailable") };
        let agents = routes.iter().map(|route| route.agent.as_str()).collect::<std::collections::BTreeSet<_>>();
        println!("Observed {} requests across {} harnesses", routes.len(), agents.len());
        assert!(matches!(read(Some(cursor)).await, Read::Ready { .. }));
    }
}
