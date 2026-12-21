use rand_core::{OsRng, RngCore};
use reqwest::{redirect::Policy, Client, StatusCode};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::LazyLock, time::Duration};

#[path = "magpie_routing_metadata.rs"]
mod metadata;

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

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Cursor {
    pid: u32,
    seq: u64,
    metadata_rev: String,
    catalog_at: i64,
    active: bool,
    activity_pending: bool,
}

#[derive(Clone)]
struct Location {
    port: u16,
    pid: u32,
    executable: Option<PathBuf>,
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
        configuration: Option<metadata::Configuration>,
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
    model: Option<String>,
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
    #[serde(default)]
    canceled: bool,
    status: Option<u16>,
    #[serde(default, deserialize_with = "error_kind")]
    error: ErrorKind,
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
    kind: Option<String>,
    who: Option<String>,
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
    rest: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    id: String,
    model: Option<String>,
    served: Option<String>,
    effort: Option<String>,
    #[serde(default)]
    done: bool,
    status: Option<u16>,
    ttft: Option<u64>,
    first_text: Option<u64>,
    first_reasoning: Option<u64>,
    #[serde(default, deserialize_with = "error_kind")]
    error: ErrorKind,
}

#[derive(Default, PartialEq, Eq)]
enum ErrorKind {
    #[default]
    None,
    Canceled,
    Other,
}

fn error_kind<'de, D: serde::Deserializer<'de>>(input: D) -> Result<ErrorKind, D::Error> {
    Ok(match Option::<String>::deserialize(input)?.as_deref() {
        None | Some("") => ErrorKind::None,
        Some("the agent canceled the request") => ErrorKind::Canceled,
        Some(_) => ErrorKind::Other,
    })
}

#[derive(Deserialize)]
struct ActivitySnapshot {
    cursor: String,
    routes: Vec<Activity>,
}

#[derive(Deserialize)]
struct Activity {
    id: String,
    agent: String,
    attempt: usize,
    phase: String,
}

impl ActivitySnapshot {
    fn responding(&self, route: &TraceRoute) -> bool {
        self.cursor
            .split_once(':')
            .is_some_and(|(epoch, seq)| !epoch.is_empty() && seq.parse::<u64>().is_ok())
            && self.routes.iter().any(|row| {
                u64::from_str_radix(&row.id, 36).ok() == Some(route.id)
                    && row.agent == route.agent
                    && row.attempt == route.tries.len()
                    && row.phase == "responding"
            })
    }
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
    session_title: Option<String>,
    group: Option<Group>,
    accounts: Vec<Account>,
}

#[derive(Serialize)]
struct Account {
    id: String,
    /// Stable across Magpie restarts; `id` is a per-process display alias.
    key: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bindable: bool,
    /// Magpie's own masked label (`who`) for this seat, when it has one.
    label: Option<String>,
    provider: String,
    plan: Option<String>,
    model: String,
    served_model: Option<String>,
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
    value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(140)
        .collect()
}

fn alias(value: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(*ALIAS_SALT);
    digest.update(value.as_bytes());
    format!("{:x}", digest.finalize())[..16].to_string()
}

/// The alias above changes with each Magpie process. Notes need a key that
/// survives a restart without exposing the seat's raw identity.
fn stable_key(value: &str) -> String {
    crate::identity::magpie_seat_key(value)
}

/// Magpie already masks API keys as `sk-a…0-CF`; email seats arrive in full.
/// Keep only a short, non-reversible-enough prefix for the default title.
fn masked_label(who: Option<&str>) -> Option<String> {
    let raw = who?.trim();
    if raw.is_empty() {
        return None;
    }
    let (identity, tag) = raw.rsplit_once(" · ").map_or((raw, None), |(left, right)| {
        (left, Some(right))
    });
    let masked = match identity.split_once('@') {
        Some((local, domain)) => {
            let head: String = local.chars().take(3).collect();
            let (name, suffix) = domain
                .split_once('.')
                .map_or((domain, ""), |(name, suffix)| (name, suffix));
            let domain_head = name.chars().next().unwrap_or('*');
            if suffix.is_empty() {
                format!("{head}***@{domain_head}***")
            } else {
                format!("{head}***@{domain_head}***.{suffix}")
            }
        }
        None => identity.to_string(),
    };
    let mut label = masked;
    if let Some(tag) = tag {
        label.push_str(" · ");
        label.push_str(tag);
    }
    Some(label.chars().take(40).collect())
}

#[cfg(test)]
mod note_key_tests {
    use super::stable_key;

    #[test]
    fn note_key_is_stable_and_distinct_per_seat() {
        assert_eq!(stable_key("provider/account-a"), stable_key("provider/account-a"));
        assert_ne!(stable_key("provider/account-a"), stable_key("provider/account-b"));
        assert!(stable_key("provider/account-a").starts_with("magpie@"));
    }

    #[test]
    fn masked_label_keeps_a_short_email_prefix_and_masked_key() {
        assert_eq!(
            super::masked_label(Some("laiyif68@gmail.com · Team")).as_deref(),
            Some("lai***@g***.com · Team")
        );
        assert_eq!(
            super::masked_label(Some("sk-a…0-CF")).as_deref(),
            Some("sk-a…0-CF")
        );
        assert_eq!(super::masked_label(Some("")), None);
    }
}

fn project(
    route: TraceRoute,
    activity: Option<&ActivitySnapshot>,
    titles: &metadata::Titles,
) -> Route {
    let responding = !route.done && activity.is_some_and(|feed| feed.responding(&route));
    let candidates: Vec<_> = route.order.iter().chain(&route.left).collect();
    let matched: Vec<_> = route
        .tries
        .iter()
        .map(|attempt| {
            let mut found = candidates.iter().copied().filter(|seat| {
                seat.id == attempt.id
                    && attempt
                        .model
                        .as_deref()
                        .filter(|model| !model.is_empty())
                        .is_none_or(|model| model == seat.model)
            });
            let first = found.next()?;
            found.next().is_none().then_some(first)
        })
        .collect();
    let mut accounts: Vec<_> = candidates
        .iter()
        .map(|seat| {
            let selected = matched.iter().rposition(|candidate| {
                candidate.is_some_and(|candidate| {
                    candidate.id == seat.id
                        && candidate.model == seat.model
                        && candidate.provider == seat.provider
                })
            });
            let attempt = selected.map(|index| &route.tries[index]);
            let state = selected
                .map(|index| attempt_state(&route, index, responding))
                .unwrap_or_else(|| {
                    if seat.rest.is_some() {
                        "cooldown"
                    } else {
                        "idle"
                    }
                });
            Account {
                id: alias(&seat.id),
                key: stable_key(&seat.id),
                bindable: seat.provider == "opendesign" && seat.kind.as_deref() == Some("key")
                    && seat.id.strip_prefix("opendesign#").is_some_and(|id| {
                        id.len() == 10 && id.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                    }),
                label: masked_label(seat.who.as_deref()),
                provider: display(&seat.provider),
                plan: seat.plan.as_deref().map(display),
                model: display(&seat.model),
                served_model: attempt
                    .and_then(|attempt| attempt.served.as_deref())
                    .filter(|model| !model.is_empty() && *model != seat.model)
                    .map(display),
                effort: attempt
                    .and_then(|attempt| attempt.effort.as_deref())
                    .or(seat.fixed.as_deref())
                    .map(display),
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
                    reset: seat.used_renews.clone(),
                }),
            }
        })
        .collect();
    for (index, attempt) in route.tries.iter().enumerate() {
        if matched[index].is_some() {
            continue;
        }
        accounts.push(Account {
            id: alias(&attempt.id),
            key: stable_key(&attempt.id),
            bindable: false,
            label: None,
            provider: String::new(),
            plan: None,
            model: attempt.model.as_deref().map(display).unwrap_or_default(),
            served_model: attempt
                .served
                .as_deref()
                .filter(|model| !model.is_empty())
                .map(display),
            effort: attempt.effort.as_deref().map(display),
            state: attempt_state(&route, index, responding),
            exhausted: false,
            quota: None,
        });
    }
    if route.tries.is_empty() {
        let state = if route.canceled
            || route.status == Some(499) && route.error == ErrorKind::Canceled
        {
            "canceled"
        } else if !route.done {
            "waiting"
        } else if route.error != ErrorKind::None || route.status.is_some_and(|code| code >= 400) {
            "failed"
        } else {
            "unknownState"
        };
        accounts.push(Account {
            id: alias(&format!("unassigned:{}", route.id)),
            key: stable_key(&format!("unassigned:{}", route.id)),
            bindable: false,
            label: None,
            provider: String::new(),
            plan: None,
            model: route.model.as_deref().map(display).unwrap_or_default(),
            served_model: None,
            effort: None,
            state,
            exhausted: false,
            quota: None,
        });
    }
    let session_title = (route.agent == "codex")
        .then(|| {
            route
                .session
                .as_deref()
                .and_then(|session| titles.get(session))
                .map(|title| display(title))
        })
        .flatten();
    Route {
        id: route.id,
        seq: route.seq,
        observed: route.time,
        agent: display(&route.agent),
        session: route
            .session
            .filter(|id| !id.is_empty())
            .as_deref()
            .map(alias),
        session_title,
        group: route.group.map(|group| Group {
            id: group
                .scoped
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| format!("group/{}", group.id)),
            name: display(&group.name),
        }),
        accounts,
    }
}

fn attempt_state(route: &TraceRoute, index: usize, responding: bool) -> &'static str {
    let attempt = &route.tries[index];
    let last = index + 1 == route.tries.len();
    let terminal = last && route.done;
    if terminal
        && (route.canceled || route.status == Some(499) && route.error == ErrorKind::Canceled)
        || attempt.status == Some(499) && attempt.error == ErrorKind::Canceled
    {
        return "canceled";
    }
    if attempt.done || terminal {
        let failure = attempt.error != ErrorKind::None
            || attempt.status.is_some_and(|code| code >= 400)
            || terminal
                && (route.error != ErrorKind::None || route.status.is_some_and(|code| code >= 400));
        if failure || !last {
            return if terminal { "failed" } else { "fallback" };
        }
        return if terminal
            && route
                .status
                .or(attempt.status)
                .is_some_and(|code| (200..300).contains(&code))
        {
            "responded"
        } else {
            "unknownState"
        };
    }
    if route.done {
        return "unknownState";
    }
    if last
        && (responding
            || [attempt.ttft, attempt.first_text, attempt.first_reasoning]
                .into_iter()
                .flatten()
                .any(|time| time > 0))
    {
        return "responding";
    }
    "waiting"
}

/// Activity evidence is retried even when the Trace has no new changes:
/// a first-content update can be the last Trace delta before a silent
/// stream. A recovered snapshot triggers one full Trace resync so retained
/// routes can be repainted from the same process.
fn activity_transition(
    previous_active: bool,
    previous_pending: bool,
    trace_active: bool,
    snapshot_active: Option<bool>,
) -> (bool, bool, bool) {
    if let Some(snapshot_active) = snapshot_active {
        let active = trace_active || snapshot_active;
        let resync = previous_active || previous_pending;
        (active, false, resync)
    } else {
        let active = trace_active || previous_active || previous_pending;
        (active, true, previous_active || previous_pending)
    }
}
async fn get<T: DeserializeOwned>(port: u16, path: &str) -> Result<T, Read> {
    let mut response = CLIENT
        .get(format!("http://127.0.0.1:{port}{path}"))
        .send()
        .await
        .map_err(|_| Read::Unreachable)?;
    if matches!(
        response.status(),
        StatusCode::NOT_FOUND | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ) {
        return Err(Read::Unsupported);
    }
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|len| len > MAX_BODY as u64)
    {
        return Err(Read::Unreachable);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Read::Unreachable)? {
        if data.len() + chunk.len() > MAX_BODY {
            return Err(Read::Unreachable);
        }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).map_err(|_| Read::Unsupported)
}

fn installed() -> bool {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")));
    config.is_some_and(|path| path.join("magpie").join("settings.json").is_file())
        || std::env::var_os("PATH").is_some_and(|path| {
            std::env::split_paths(&path).any(|path| {
                ["magpie", "magpie.exe", "magpie-windows-amd64.exe"]
                    .iter()
                    .any(|exe| path.join(exe).is_file())
            })
        })
}

async fn discover() -> Result<Location, Read> {
    let (pids, listeners) = tokio::task::spawn_blocking(|| {
        let pids = crate::platform::list_processes(&["magpie", "Magpie"]);
        let listeners = (!pids.is_empty()).then(crate::platform::listening_loopback_ports);
        (pids, listeners.unwrap_or_default())
    })
    .await
    .map_err(|_| Read::Unreachable)?;
    if pids.is_empty() {
        return Err(if installed() {
            Read::Stopped
        } else {
            Read::Missing
        });
    }
    for process in pids {
        for &port in listeners.get(&process.pid).into_iter().flatten() {
            if get::<Gateway>(port, "/")
                .await
                .is_ok_and(|gateway| gateway.name == "magpie" && gateway.pid == process.pid)
            {
                return Ok(Location {
                    port,
                    pid: process.pid,
                    executable: process.executable.clone(),
                });
            }
        }
    }
    Err(Read::Unreachable)
}

async fn poll(prior: Option<Cursor>) -> Result<Read, Read> {
    let mut cached = LOCATION.lock().await;
    let location = match (&*cached, prior.as_ref()) {
        (Some(location), Some(cursor)) if location.pid == cursor.pid => location.clone(),
        _ => discover().await?,
    };
    *cached = Some(location.clone());
    drop(cached);
    let executable = location.executable;
    let port = location.port;
    let local = tokio::task::spawn_blocking(move || metadata::read(executable.as_deref(), port))
        .await
        .map_err(|_| Read::Unreachable)?;
    let after = prior
        .as_ref()
        .filter(|cursor| cursor.pid == location.pid && cursor.metadata_rev == local.revision)
        .map_or(0, |cursor| cursor.seq);
    let trace = get::<Trace>(location.port, &format!("{TRACE}?after={after}")).await?;
    if trace.object != "trace" || trace.pid == 0 {
        return Err(Read::Unsupported);
    }
    if trace.pid != location.pid {
        return Err(Read::Unreachable);
    }
    let reset = after == 0 || trace.seq < after || (trace.ids.is_none() && trace.seq != after);
    let trace = if reset && after > 0 {
        get::<Trace>(location.port, TRACE).await?
    } else {
        trace
    };
    if trace.object != "trace" || trace.pid != location.pid {
        return Err(Read::Unreachable);
    }
    let previous_active = prior
        .as_ref()
        .filter(|cursor| cursor.pid == location.pid)
        .is_some_and(|cursor| cursor.active);
    let previous_pending = prior
        .as_ref()
        .filter(|cursor| cursor.pid == location.pid)
        .is_some_and(|cursor| cursor.activity_pending);
    let trace_active = trace
        .routes
        .iter()
        .any(|route| !route.done && !route.tries.is_empty());
    let need_activity = trace_active || previous_active || previous_pending;
    let mut activity = None;
    let mut activity_pending = false;
    let mut full_resync = false;
    let mut active_hint = false;
    if need_activity {
        let snapshot = get::<ActivitySnapshot>(location.port, "/v1/magpie/route-events/snapshot")
            .await
            .ok();
        if !get::<Gateway>(location.port, "/")
            .await
            .is_ok_and(|gateway| gateway.name == "magpie" && gateway.pid == location.pid)
        {
            return Err(Read::Unreachable);
        }
        let snapshot_active = snapshot.as_ref().map(|value| !value.routes.is_empty());
        let (next_active, next_pending, next_resync) = activity_transition(
            previous_active,
            previous_pending,
            trace_active,
            snapshot_active,
        );
        active_hint = next_active;
        activity_pending = next_pending;
        full_resync = next_resync;
        activity = snapshot;
    }
    let trace = if full_resync {
        get::<Trace>(location.port, TRACE).await?
    } else {
        trace
    };
    if trace.object != "trace" || trace.pid != location.pid {
        return Err(Read::Unreachable);
    }
    let traced_active = trace
        .routes
        .iter()
        .any(|route| !route.done && !route.tries.is_empty());
    let active = traced_active
        || active_hint
        || activity
            .as_ref()
            .is_some_and(|snapshot| !snapshot.routes.is_empty())
        || activity_pending && (previous_active || previous_pending || trace_active);
    let now = chrono::Utc::now().timestamp();
    let catalog_at = prior.as_ref().map_or(0, |cursor| cursor.catalog_at);
    let refresh_catalog = reset || !(0..30).contains(&(now.saturating_sub(catalog_at)));
    let groups = if refresh_catalog {
        catalog_from_models(get::<Models>(location.port, "/v1/models").await)
    } else {
        None
    };
    Ok(Read::Ready {
        cursor: Cursor {
            seq: trace.seq,
            pid: location.pid,
            metadata_rev: local.revision,
            catalog_at: if groups.is_some() { now } else { catalog_at },
            active,
            activity_pending,
        },
        reset,
        ids: trace.ids,
        routes: trace
            .routes
            .into_iter()
            .map(|route| project(route, activity.as_ref(), &local.titles))
            .collect(),
        groups,
        configuration: local.configuration,
    })
}

pub(crate) async fn read(prior: Option<Cursor>) -> Read {
    poll(prior).await.unwrap_or_else(|error| error)
}

/// A failed /v1/models read is not an empty catalog: the frontend clears its
/// existing list on `Some([])`, so only a parsed response yields `Some`.
fn catalog_from_models(models: Result<Models, Read>) -> Option<Vec<Group>> {
    let models = models.ok()?;
    Some(
        models
            .data
            .into_iter()
            .filter_map(|model| {
                model.id.strip_prefix("group/")?;
                Some(Group {
                    id: display(&model.id),
                    name: display(model.display_name.as_deref().unwrap_or(&model.id)),
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_catalog_read_is_not_an_empty_catalog() {
        assert!(catalog_from_models(Err(Read::Unreachable)).is_none());
        let empty = catalog_from_models(Ok(Models { data: vec![] })).expect("parsed catalog");
        assert!(empty.is_empty());
        let groups = catalog_from_models(Ok(Models {
            data: vec![
                Model { id: "group/office".into(), display_name: Some("Office".into()) },
                Model { id: "plain-model".into(), display_name: None },
            ],
        }))
        .expect("parsed catalog");
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, "group/office");
        assert_eq!(groups[0].name, "Office");
    }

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
        let output = serde_json::to_value(project(route, None, &Default::default())).unwrap();
        let text = output.to_string();
        assert!(
            !text.contains("synthetic-sensitive")
                && !text.contains("example.invalid")
                && !text.contains("prompt")
        );
        assert_eq!(output["group"]["id"], "office/group/test");
        assert_eq!(output["accounts"][0]["state"], "fallback");
        assert_eq!(
            output["accounts"][0]["quota"]["limit"].as_f64(),
            Some(500.0)
        );
        assert_eq!(output["accounts"][1]["state"], "responded");
        assert!(output["accounts"][1]["quota"].is_null());
    }

    #[test]
    fn same_seat_fallback_preserves_each_models_quota_and_served_alias() {
        let fixture = serde_json::json!({
            "id": 37, "seq": 4, "time": "2026-12-05T04:00:00Z", "agent": "codex", "session":"local",
            "done":true, "status":200, "order":[
                {"id":"same","provider":"test","model":"first","known":true,"used":90},
                {"id":"same","provider":"test","model":"second","known":true,"used":10}
            ], "tries":[{"id":"same","model":"first","done":true,"status":429},
                       {"id":"same","model":"second","served":"actual","done":true,"status":200}]
        });
        let titles = metadata::Titles::from([("local".into(), "Synthetic title".into())]);
        let row = project(
            serde_json::from_value(fixture.clone()).unwrap(),
            None,
            &titles,
        );
        assert_eq!(row.session_title.as_deref(), Some("Synthetic title"));
        assert_eq!(row.accounts[0].state, "fallback");
        assert_eq!(row.accounts[0].quota.as_ref().unwrap().used, Some(90.0));
        assert_eq!(row.accounts[1].state, "responded");
        assert_eq!(row.accounts[1].served_model.as_deref(), Some("actual"));
        assert_eq!(row.accounts[1].quota.as_ref().unwrap().used, Some(10.0));

        let mut ambiguous = fixture;
        ambiguous["tries"][1]
            .as_object_mut()
            .unwrap()
            .remove("model");
        let row = project(serde_json::from_value(ambiguous).unwrap(), None, &titles);
        assert_eq!(row.accounts[1].state, "idle");
        assert!(row.accounts[2].provider.is_empty());
        assert!(row.accounts[2].quota.is_none());
    }

    #[test]
    fn first_content_only_affects_exact_active_attempt_and_terminal_states_win() {
        let mut fixture = serde_json::json!({
            "id":37, "seq":4, "time":"2026-12-05T04:00:00Z", "agent":"codex", "contentAt":99,
            "order":[{"id":"a","provider":"test","model":"m","restarts":"2026-12-06T00:00:00Z"},
                     {"id":"b","provider":"test","model":"m","rest":{}}],
            "tries":[{"id":"a","model":"m","status":200}]
        });
        let activity: ActivitySnapshot = serde_json::from_value(serde_json::json!({
            "cursor":"fixture:2","routes":[{"id":"11","agent":"codex","attempt":1,"phase":"responding"}]
        })).unwrap();
        let titles = Default::default();
        let state = |fixture, activity| {
            project(serde_json::from_value(fixture).unwrap(), activity, &titles)
        };
        assert_eq!(state(fixture.clone(), None).accounts[0].state, "waiting");
        let row = state(fixture.clone(), Some(&activity));
        assert_eq!(row.accounts[0].state, "responding");
        assert_eq!(row.accounts[1].state, "cooldown");
        fixture["id"] = 38.into();
        assert_eq!(
            state(fixture.clone(), Some(&activity)).accounts[0].state,
            "waiting"
        );
        fixture["done"] = true.into();
        fixture["tries"][0]["done"] = true.into();
        fixture["status"] = 200.into();
        assert_eq!(state(fixture.clone(), None).accounts[0].state, "responded");
        fixture["tries"][0]["error"] = "private upstream error".into();
        let failed = state(fixture.clone(), None);
        assert_eq!(failed.accounts[0].state, "failed");
        assert!(!serde_json::to_string(&failed)
            .unwrap()
            .contains("private upstream error"));
        fixture["canceled"] = true.into();
        assert_eq!(state(fixture.clone(), None).accounts[0].state, "canceled");
        fixture["tries"] = serde_json::json!([]);
        let before_assignment = state(fixture, None);
        assert_eq!(before_assignment.accounts[0].state, "idle");
        assert_eq!(before_assignment.accounts[2].state, "canceled");
    }

    #[test]
    fn activity_failure_retries_retained_streams_and_resyncs_on_recovery() {
        let (active, pending, resync) = activity_transition(false, false, true, None);
        assert!(active && pending && !resync);
        let cursor = Cursor {
            pid: 9,
            seq: 20,
            metadata_rev: "fixture".into(),
            catalog_at: 0,
            active,
            activity_pending: pending,
        };
        assert!(cursor.active && cursor.activity_pending);
        assert_eq!(
            activity_transition(cursor.active, cursor.activity_pending, false, Some(false)),
            (false, false, true)
        );
        assert_eq!(
            activity_transition(cursor.active, cursor.activity_pending, false, Some(true)),
            (true, false, true)
        );
    }

    #[tokio::test]
    #[ignore = "requires a running local Magpie"]
    async fn reads_installed_magpie() {
        let Read::Ready {
            cursor,
            routes,
            configuration,
            ..
        } = read(None).await
        else {
            panic!("Magpie trace unavailable")
        };
        let agents = routes
            .iter()
            .map(|route| route.agent.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let titled = routes
            .iter()
            .filter(|route| route.session_title.is_some())
            .count();
        println!("Observed {} requests across {} harnesses, {} title matches, {} configured groups, {} local bindings",
            routes.len(), agents.len(), titled, configuration.as_ref().map_or(0, |value| value.groups.len()),
            configuration.as_ref().map_or(0, |value| value.bindings.len()));
        assert!(matches!(read(Some(cursor)).await, Read::Ready { .. }));
    }
}
