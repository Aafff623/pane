use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;

const OVERVIEW: &str = "https://modeldial.com/data/overview.json";
const CHANGES: &str = "https://modeldial.com/api/v1/radar/changes.json";
const AXES: [(&str, &str); 6] = [
    ("backend", "backend_score"),
    ("frontend", "frontend_score"),
    ("knowledge", "knowledge_score"),
    ("mainline_closure", "mainline_closure_score"),
    ("aesthetic", "aesthetic_score"),
    ("maintainability", "maintainability_score"),
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Radar {
    overview: Option<Overview>,
    changes: Option<Changes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    published: String,
    policy: String,
    axes: Vec<(&'static str, u64)>,
    entries: Vec<Entry>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    model: String,
    name: String,
    effort: String,
    route: String,
    scores: Vec<Option<f64>>,
    overall: Option<f64>,
    backend_ms: Option<u64>,
    backend_ms_estimated: bool,
    backend_usd: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Changes {
    current: String,
    baseline: Option<String>,
    comparable: bool,
    cost_comparable: bool,
    entries: Vec<Change>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Change {
    model: String,
    effort: String,
    route: String,
    status: &'static str,
    score: Option<f64>,
    rank: Option<f64>,
    elapsed_ms: Option<f64>,
    usd: Option<f64>,
}

fn text(value: &Value) -> Option<&str> {
    let label = value.as_str()?;
    (!label.is_empty() && label.len() <= 300 && !label.chars().any(char::is_control)).then_some(label)
}

fn timestamp(value: &Value) -> Option<String> {
    let source = text(value)?;
    chrono::DateTime::parse_from_rfc3339(source).ok()?;
    Some(source.to_owned())
}

fn score(value: &Value) -> Option<f64> {
    value.as_f64().filter(|score| (0.0..=100.0).contains(score))
}

fn overview(doc: &Value) -> Option<Overview> {
    let publication = &doc["qualityPublication"];
    let policy = text(&publication["policy_id"])?;
    let mainline_policy = policy.starts_with("five-axis-b25-f20-mc25-a15-m15-");
    let quality = &doc["qualityScores"];
    let (axes, current_ids): (Vec<_>, BTreeSet<_>) = if mainline_policy {
        let axes = vec![
            ("backend", "backend_score", 25),
            ("frontend", "frontend_score", 20),
            ("mainline_closure", "mainline_closure_score", 25),
            ("aesthetic", "aesthetic_score", 15),
            ("maintainability", "maintainability_score", 15),
        ];
        let sources = publication["configuration_sources"].as_object()?.iter()
            .filter(|(_, source)| text(source).is_some_and(|hash| hash.starts_with("sha256:")))
            .map(|(key, _)| key.as_str()).collect();
        (axes, sources)
    } else {
        if text(&quality["policy_id"])? != policy
            || text(&quality["base_publication_key"])? != text(&doc["publicationKey"])?
        {
            return None;
        }
        let weights = quality["weights"].as_object()?;
        let axes: Vec<_> = AXES.iter().filter_map(|(axis, field)| {
            Some((*axis, *field, weights.get(*axis)?.as_u64()?))
        }).collect();
        if axes.len() != 5 || weights.len() != 5
            || axes.iter().any(|(_, _, weight)| *weight > 100)
            || axes.iter().map(|(_, _, weight)| *weight).sum::<u64>() != 100
            || !["backend", "frontend", "aesthetic", "maintainability"].iter().all(|key| weights.contains_key(*key))
        {
            return None;
        }
        let sources = quality["entries"].as_array()?.iter()
            .filter(|entry| text(&entry["score_policy_id"]) == Some(policy))
            .filter_map(|entry| text(&entry["candidate_id"])).collect();
        (axes, sources)
    };
    let hidden: BTreeSet<_> = doc["hiddenModelIds"].as_array()?.iter().filter_map(text).collect();
    let mut seen = BTreeSet::new();
    let entries = doc["snapshot"]["entries"].as_array()?.iter().take(1000).filter_map(|row| {
        let model = text(&row["model_id"])?;
        let candidate = text(&row["candidate_id"])?;
        let effort = text(&row["reasoning_effort"])?;
        let route = text(&row["connection_id"])?;
        if hidden.contains(model) || !current_ids.contains(candidate)
            || row["score_policy"].as_str() != Some("five-axis")
            || (mainline_policy && row["five_axis_variant"].as_str() != Some("mainline"))
            || !seen.insert((model, effort, route))
        {
            return None;
        }
        let backend = &doc["metrics"][candidate]["backend"];
        Some(Entry {
            model: model.to_owned(),
            name: text(&doc["displayNames"][model]).unwrap_or(model).to_owned(),
            effort: effort.to_owned(),
            route: route.to_owned(),
            scores: axes.iter().map(|(_, field, _)| score(&row[*field])).collect(),
            overall: score(&row["overall_score"]),
            backend_ms: backend["elapsed_ms"].as_u64().filter(|duration| *duration > 0),
            backend_ms_estimated: backend["time_estimated"].as_bool() == Some(true),
            backend_usd: backend["estimated_api_cost_usd"].as_f64().filter(|cost| *cost >= 0.0),
        })
    }).collect::<Vec<_>>();
    if entries.is_empty() {
        return None;
    }
    Some(Overview {
        published: timestamp(&doc["snapshot"]["published_at"])?,
        policy: policy.to_owned(),
        axes: axes.into_iter().map(|(axis, _, weight)| (axis, weight)).collect(),
        entries,
    })
}

fn changes(doc: &Value) -> Option<Changes> {
    if doc["rankingBasis"].as_str() != Some("backend") {
        return None;
    }
    let baseline_batch = &doc["previousComparableBatch"];
    let comparable = doc["comparison"]["comparable"].as_bool() == Some(true)
        && text(&baseline_batch["id"]).is_some_and(|id| text(&doc["comparison"]["baseBatchId"]) == Some(id));
    let cost_comparable = comparable && doc["comparison"]["costComparable"].as_bool() == Some(true);
    let entries = if comparable {
        doc["changes"].as_array()?.iter().take(1000).filter_map(|row| {
            let status = match row["status"].as_str()? {
                "continued" => "continued",
                "entered" => "entered",
                "exited" => "exited",
                _ => return None,
            };
            let delta = |field: &str| row["delta"][field].as_f64().filter(|number| *number != 0.0);
            let (score, rank, elapsed_ms, usd) = (
                delta("score"), delta("rank"), delta("elapsedMs"),
                cost_comparable.then(|| delta("estimatedReferenceCostUsd")).flatten(),
            );
            if status == "continued" && score.is_none() && rank.is_none() && elapsed_ms.is_none() && usd.is_none() {
                return None;
            }
            Some(Change {
                model: text(&row["model"])?.to_owned(),
                effort: text(&row["reasoningEffort"])?.to_owned(),
                route: text(&row["provider"])?.to_owned(),
                status,
                score, rank, elapsed_ms, usd,
            })
        }).collect()
    } else {
        Vec::new()
    };
    Some(Changes {
        current: timestamp(&doc["currentBatch"]["publishedAt"])?,
        baseline: comparable.then(|| timestamp(&baseline_batch["publishedAt"])).flatten(),
        comparable,
        cost_comparable,
        entries,
    })
}

async fn document(url: &str) -> Option<Value> {
    let body = crate::modeldial_quota::get_public_text(url).await
        .map_err(|error| eprintln!("[modeldial] {url}: {error}")).ok()?;
    serde_json::from_str(&body).map_err(|error| eprintln!("[modeldial] {url}: {error}")).ok()
}

pub(crate) async fn fetch() -> Radar {
    let (scores, deltas) = tokio::join!(document(OVERVIEW), document(CHANGES));
    Radar { overview: scores.as_ref().and_then(overview), changes: deltas.as_ref().and_then(changes) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uses_published_axis_schema_and_exact_configurations() {
        let mut doc = json!({
            "publicationKey": "batch",
            "qualityPublication": {"policy_id": "current"},
            "qualityScores": {"policy_id": "current", "base_publication_key": "batch",
                "weights": {"backend": 25, "frontend": 20, "mainline_closure": 25, "aesthetic": 15, "maintainability": 15},
                "entries": [
                    {"candidate_id": "routeA:model:high", "score_policy_id": "current"},
                    {"candidate_id": "routeB:model:high", "score_policy_id": "current"},
                    {"candidate_id": "routeC:model:high", "score_policy_id": "old"}
                ]},
            "snapshot": {"published_at": "2026-12-04T08:30:00Z", "entries": [
                {"candidate_id":"routeA:model:high", "model_id":"model", "connection_id":"routeA",
                 "reasoning_effort":"high", "mainline_closure_score":72, "overall_score":66, "score_policy":"five-axis"},
                {"candidate_id":"routeB:model:high", "model_id":"model", "connection_id":"routeB",
                 "reasoning_effort":"high", "mainline_closure_score":83, "overall_score":76, "score_policy":"five-axis"},
                {"candidate_id":"routeC:model:high", "model_id":"model", "connection_id":"routeC",
                 "reasoning_effort":"high", "overall_score":95, "score_policy":"five-axis"}
            ]},
            "metrics": {"routeA:model:high":{"backend":{"elapsed_ms":1000,"estimated_api_cost_usd":0.03}}},
            "hiddenModelIds": []
        });
        let current = overview(&doc).unwrap();
        assert_eq!(current.axes[2], ("mainline_closure", 25));
        assert_eq!(current.entries.len(), 2);
        assert_eq!(current.entries[0].backend_ms, Some(1000));
        assert_eq!(current.entries[1].scores[2], Some(83.0));
        doc["hiddenModelIds"] = json!(["model"]);
        assert!(overview(&doc).is_none());
        doc["hiddenModelIds"] = json!([]);
        doc["qualityScores"]["base_publication_key"] = json!("old");
        assert!(overview(&doc).is_none());
    }

    #[test]
    fn suppresses_cost_only_or_incompatible_changes() {
        let mut doc = json!({
            "rankingBasis": "backend", "comparison": {"comparable":true,"baseBatchId":"previous","costComparable":false},
            "currentBatch":{"publishedAt":"2026-12-04T08:30:00Z"},
            "previousComparableBatch":{"id":"previous","publishedAt":"2026-12-03T08:30:00Z"},
            "changes":[
                {"model":"subject","provider":"route","reasoningEffort":"high","status":"continued","delta":{"score":-2,"estimatedReferenceCostUsd":1}},
                {"model":"other","provider":"route","reasoningEffort":"high","status":"continued","delta":{"score":0,"estimatedReferenceCostUsd":1}}
            ]
        });
        let delta = changes(&doc).unwrap();
        assert_eq!(delta.entries.len(), 1);
        assert_eq!(delta.entries[0].score, Some(-2.0));
        assert_eq!(delta.entries[0].usd, None);
        doc["comparison"]["baseBatchId"] = json!("other");
        let delta = changes(&doc).unwrap();
        assert!(!delta.comparable);
        assert!(delta.entries.is_empty());
    }

    #[test]
    fn coding_leaderboard_keeps_mainline_separate_from_legacy_weights() {
        let doc = json!({
            "qualityPublication": {
                "policy_id":"five-axis-b25-f20-mc25-a15-m15-current",
                "configuration_sources":{"route:model:high":"sha256:current"}
            },
            "qualityScores":{"policy_id":"legacy","weights":{"knowledge":25}},
            "snapshot":{"published_at":"2026-12-04T08:30:00Z","entries":[
                {"candidate_id":"route:model:high","model_id":"model","connection_id":"route",
                 "reasoning_effort":"high","score_policy":"five-axis","five_axis_variant":"mainline",
                 "knowledge_score":90,"mainline_closure_score":70,"overall_score":65}
            ]},
            "hiddenModelIds":[]
        });
        let current = overview(&doc).unwrap();
        assert_eq!(current.axes[2], ("mainline_closure", 25));
        assert_eq!(current.entries[0].scores[2], Some(70.0));
        assert_eq!(current.entries[0].overall, Some(65.0));
    }

    #[tokio::test]
    #[ignore = "live public ModelDial smoke test"]
    async fn reads_current_publications() {
        let radar = fetch().await;
        let overview = radar.overview.expect("current five-axis publication");
        let changes = radar.changes.expect("current backend change document");
        assert!(overview.entries.len() > 10);
        println!("{} · {} configurations · {} backend changes", overview.policy, overview.entries.len(), changes.entries.len());
    }
}
