//! One-time "we found a service you can already read" prompts.
//!
//! Only mainstream families listed in [`WHITELIST`] are ever offered. A
//! family qualifies only when it is currently off (user-closed or already
//! enabled/configured cards are never prompted), Pane detects a local
//! credential clue for it, and a read-only quota fetch actually returns data.
//! State lives in config.json under `discoveryPrompts`; this module is pure
//! state/gating logic so the harness can test it without networking.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// First batch of mainstream sources. Niche third-party relays/platforms are
/// deliberately absent: detection alone must never advertise them.
pub const WHITELIST: &[&str] = &[
    // AI coding / subscriptions
    "claude", "codex", "antigravity", "cursor", "copilot", "windsurf", "trae", "traecn",
    "qoder", "kiro", "opencode", "clinepass", "warp", "factory", "amp",
    // API / model vendors
    "openrouter", "openai-api", "deepseek", "moonshot", "kimi", "zai", "minimax", "qwen",
    "stepfun", "siliconflow", "volcengine", "groq", "mistral", "perplexity", "huggingface",
    "elevenlabs",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct DiscoveryState {
    /// Families surfaced at least once (notification dedupe + one prompt).
    #[serde(default)]
    pub prompted: Vec<String>,
    /// Families the user waved off with "先不用".
    #[serde(default)]
    pub dismissed: Vec<String>,
    /// Families the user explicitly switched off.
    #[serde(default)]
    pub closed: Vec<String>,
    /// Candidates currently shown in the panel banner.
    #[serde(default)]
    pub active: Vec<DiscoveryCandidate>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DiscoveryCandidate {
    pub family: String,
    pub name: String,
    #[serde(default)]
    pub plan: Option<String>,
    /// Short clue: `env:NAME`, a local login hint, or a credential source.
    pub source: String,
}

pub fn is_whitelisted(family: &str) -> bool {
    WHITELIST.contains(&family)
}

pub fn state_from_config(cfg: &Value) -> DiscoveryState {
    cfg.get("discoveryPrompts")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default()
}

pub fn state_to_value(state: &DiscoveryState) -> Value {
    serde_json::to_value(state).unwrap_or_else(|_| json!({}))
}

fn string_array(cfg: &Value, key: &str) -> Vec<String> {
    cfg.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn family_of(id: &str) -> &str {
    id.split_once('@').map_or(id, |(family, _)| family)
}

fn layout_references_family(cfg: &Value, family: &str) -> bool {
    cfg.get("layout")
        .and_then(|layout| layout.get("providers"))
        .and_then(Value::as_object)
        .is_some_and(|providers| providers.keys().any(|id| family_of(id) == family))
}

fn pinned_references_family(cfg: &Value, family: &str) -> bool {
    cfg.get("pinned")
        .and_then(|pinned| pinned.get("provider"))
        .and_then(Value::as_str)
        .is_some_and(|id| family_of(id) == family)
}

/// Off, unconfigured, and not explicitly closed by the user. Shared by the
/// candidate gate and prompted-list pruning so an enabled/configured family
/// clears its prompt state while a transient read failure keeps it prompted.
fn off_and_unconfigured(
    family: &str,
    cfg: &Value,
    stored: &HashSet<String>,
    archived: &HashSet<String>,
) -> bool {
    if stored.contains(family) || archived.contains(family) {
        return false;
    }
    let disabled = string_array(cfg, "disabled");
    if !disabled.iter().any(|id| id == family) {
        return false; // enabled card already exists
    }
    let removed = string_array(cfg, "removedProviders");
    if removed.iter().any(|id| id == family) {
        return false;
    }
    if layout_references_family(cfg, family) || pinned_references_family(cfg, family) {
        return false;
    }
    // Fresh installs auto-disable non-mainstream families; anything else in
    // `disabled` was a deliberate user choice (legacy configs without a
    // `closed` record still count as closed via this rule).
    let defaults = crate::provider_catalog::default_disabled_families();
    defaults.iter().any(|id| *id == family)
}

fn family_blocked(
    family: &str,
    cfg: &Value,
    state: &DiscoveryState,
    stored: &HashSet<String>,
    archived: &HashSet<String>,
) -> bool {
    state.dismissed.iter().any(|id| id == family)
        || state.closed.iter().any(|id| id == family)
        || !off_and_unconfigured(family, cfg, stored, archived)
}

/// Turn a source probe into the short clue shown in the banner, or `None`
/// when there is no usable clue. Pane-owned stored credentials are already
/// excluded by the caller; an empty env var never reaches `present` because
/// `source_probe` trims values before reporting.
pub fn clue_from_probe(probe: &crate::source_probe::SourceProbe) -> Option<String> {
    if probe.credential_state != "present" {
        return None;
    }
    if matches!(probe.credential_source.as_str(), "keyvault" | "legacy-dir") {
        return None;
    }
    if let Some(name) = probe.env_vars.first() {
        return Some(format!("env:{name}"));
    }
    if let Some(hint) = probe
        .local_hint
        .as_deref()
        .map(str::trim)
        .filter(|hint| !hint.is_empty())
    {
        return Some(hint.to_string());
    }
    let source = probe.credential_source.trim();
    (source != "none" && !source.is_empty()).then(|| source.to_string())
}

/// Candidate families before the read-only quota check. Order follows the
/// whitelist so the banner is stable across scans.
pub fn pre_candidates(
    cfg: &Value,
    state: &DiscoveryState,
    probes: &HashMap<String, crate::source_probe::SourceProbe>,
    stored: &HashSet<String>,
    archived: &HashSet<String>,
) -> Vec<DiscoveryCandidate> {
    let mut out = Vec::new();
    for family in WHITELIST {
        if family_blocked(family, cfg, state, stored, archived) {
            continue;
        }
        let Some(probe) = probes.get(*family) else {
            continue;
        };
        let Some(source) = clue_from_probe(probe) else {
            continue;
        };
        out.push(DiscoveryCandidate {
            family: (*family).to_string(),
            name: if probe.display_name.trim().is_empty() {
                (*family).to_string()
            } else {
                probe.display_name.clone()
            },
            plan: None,
            source,
        });
    }
    out
}

/// A prompt is offered only for a real, successful reading with data.
pub fn reading_is_valid(snapshot: &crate::providers::Snapshot) -> bool {
    snapshot.status == "ok"
        && !snapshot.stale
        && (snapshot
            .plan
            .as_deref()
            .is_some_and(|plan| !plan.trim().is_empty())
            || !snapshot.metrics.is_empty())
}

/// Drop prompted families that are no longer off/unconfigured (enabled,
/// configured, archived, removed, or closed) so a later disable does not
/// inherit stale prompt state.
pub fn prune_prompted(
    state: &mut DiscoveryState,
    cfg: &Value,
    stored: &HashSet<String>,
    archived: &HashSet<String>,
) {
    state.prompted.retain(|family| {
        !state.dismissed.iter().any(|id| id == family)
            && !state.closed.iter().any(|id| id == family)
            && off_and_unconfigured(family, cfg, stored, archived)
    });
}

/// Apply one scan: `candidates` are the families whose clue and quota read
/// both succeeded. Returns the next state and the candidates that have never
/// been surfaced before (the ones allowed to trigger one aggregate toast).
pub fn apply_scan(
    mut state: DiscoveryState,
    candidates: Vec<DiscoveryCandidate>,
) -> (DiscoveryState, Vec<DiscoveryCandidate>) {
    let newly: Vec<DiscoveryCandidate> = candidates
        .iter()
        .filter(|candidate| !state.prompted.iter().any(|id| id == &candidate.family))
        .cloned()
        .collect();
    for candidate in &newly {
        state.prompted.push(candidate.family.clone());
    }
    state.active = candidates;
    (state, newly)
}

pub fn accept_families(state: &mut DiscoveryState, families: &[String]) {
    let set: HashSet<&str> = families.iter().map(String::as_str).collect();
    state.active.retain(|c| !set.contains(c.family.as_str()));
    state.prompted.retain(|id| !set.contains(id.as_str()));
    state.dismissed.retain(|id| !set.contains(id.as_str()));
    state.closed.retain(|id| !set.contains(id.as_str()));
}

pub fn dismiss_families(state: &mut DiscoveryState, families: &[String]) {
    let set: HashSet<&str> = families.iter().map(String::as_str).collect();
    state.active.retain(|c| !set.contains(c.family.as_str()));
    state.prompted.retain(|id| !set.contains(id.as_str()));
    for family in families {
        if !state.dismissed.iter().any(|id| id == family) {
            state.dismissed.push(family.clone());
        }
    }
}

pub fn close_families(state: &mut DiscoveryState, families: &[String]) {
    let set: HashSet<&str> = families.iter().map(String::as_str).collect();
    state.active.retain(|c| !set.contains(c.family.as_str()));
    state.prompted.retain(|id| !set.contains(id.as_str()));
    state.dismissed.retain(|id| !set.contains(id.as_str()));
    for family in families {
        if !state.closed.iter().any(|id| id == family) {
            state.closed.push(family.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source_probe::SourceProbe;

    fn probe(family: &str, name: &str, state: &'static str, source: &str, env_vars: &[&str], hint: Option<&str>) -> SourceProbe {
        SourceProbe {
            family: family.to_string(),
            display_name: name.to_string(),
            install_state: "installed",
            install_evidence: vec![],
            credential_state: state,
            credential_source: source.to_string(),
            env_vars: env_vars.iter().map(|name| (*name).to_string()).collect(),
            local_hint: hint.map(str::to_string),
        }
    }

    fn base_cfg() -> Value {
        json!({
            "disabled": crate::provider_catalog::default_disabled_families(),
            "removedProviders": [],
            "layout": null,
            "pinned": null,
        })
    }

    #[test]
    fn whitelist_covers_only_mainstream_families_and_all_exist_in_catalog() {
        for family in WHITELIST {
            assert!(
                crate::provider_catalog::provider_definition(family).is_some(),
                "whitelist family missing from catalog: {family}"
            );
        }
        for niche in ["openkodo", "api88", "zenmux", "aihubmix", "onenewapi", "apigoto", "clawsgo", "tokenrhythm", "sub2api", "relaybalance"] {
            assert!(!is_whitelisted(niche), "niche family must never prompt: {niche}");
        }
        assert!(is_whitelisted("openrouter"));
        assert!(is_whitelisted("claude"));
    }

    #[test]
    fn clue_requires_present_nonempty_detection() {
        let env = probe("openrouter", "OpenRouter", "present", "env:OPENROUTER_API_KEY", &["OPENROUTER_API_KEY"], None);
        assert_eq!(clue_from_probe(&env).as_deref(), Some("env:OPENROUTER_API_KEY"));
        let local = probe("claude", "Claude", "present", "local", &[], Some("Claude Code sign-in (default profile)"));
        assert_eq!(clue_from_probe(&local).as_deref(), Some("Claude Code sign-in (default profile)"));
        let absent = probe("deepseek", "DeepSeek", "absent", "none", &[], None);
        assert_eq!(clue_from_probe(&absent), None);
        let stored = probe("deepseek", "DeepSeek", "present", "keyvault", &[], None);
        assert_eq!(clue_from_probe(&stored), None, "Pane-stored key is configured, not a discovery clue");
        let empty_env = probe("deepseek", "DeepSeek", "present", "env:DEEPSEEK_API_KEY", &["DEEPSEEK_API_KEY"], None);
        assert_eq!(clue_from_probe(&empty_env).as_deref(), Some("env:DEEPSEEK_API_KEY"));
    }

    #[test]
    fn pre_candidates_prompt_only_disabled_whitelisted_clue_families() {
        let cfg = base_cfg();
        let state = DiscoveryState::default();
        let stored = HashSet::new();
        let archived = HashSet::new();
        let mut probes = HashMap::new();
        probes.insert("openrouter".into(), probe("openrouter", "OpenRouter", "present", "env:OPENROUTER_API_KEY", &["OPENROUTER_API_KEY"], None));
        probes.insert("deepseek".into(), probe("deepseek", "DeepSeek", "present", "local", &[], Some("DeepSeek CLI key")));
        probes.insert("openkodo".into(), probe("openkodo", "OpenKodo", "present", "env:OPENKODO_API_KEY", &["OPENKODO_API_KEY"], None));
        probes.insert("claude".into(), probe("claude", "Claude", "present", "local", &[], Some("Claude Code sign-in")));
        probes.insert("groq".into(), probe("groq", "Groq", "absent", "none", &[], None));
        let out = pre_candidates(&cfg, &state, &probes, &stored, &archived);
        let families: Vec<&str> = out.iter().map(|c| c.family.as_str()).collect();
        assert_eq!(families, vec!["openrouter", "deepseek"]);
        assert_eq!(out[0].source, "env:OPENROUTER_API_KEY");
    }

    #[test]
    fn configured_enabled_closed_archived_and_removed_families_never_prompt() {
        let mut cfg = base_cfg();
        let mut state = DiscoveryState::default();
        let mut probes = HashMap::new();
        for family in ["openrouter", "deepseek", "groq", "mistral", "qwen", "zai", "kimi"] {
            probes.insert(family.into(), probe(family, family, "present", "env:KEY", &["KEY"], None));
        }
        // enabled family is not in disabled
        cfg["disabled"] = json!(cfg["disabled"].as_array().unwrap().iter().filter(|v| v.as_str() != Some("openrouter")).cloned().collect::<Vec<_>>());
        let mut stored = HashSet::new();
        stored.insert("deepseek".to_string());
        let mut archived = HashSet::new();
        archived.insert("groq".to_string());
        let mut layout = json!({"providers": {"mistral": {"note": "mine"}}});
        cfg["layout"] = layout.take();
        state.closed.push("qwen".into());
        state.dismissed.push("zai".into());
        cfg["removedProviders"] = json!(["kimi"]);
        let out = pre_candidates(&cfg, &state, &probes, &stored, &archived);
        assert!(out.is_empty(), "no blocked family may prompt: {out:?}");
    }

    #[test]
    fn non_default_disabled_family_counts_as_user_closed() {
        let mut cfg = base_cfg();
        // claude is default-enabled; disabling it is a deliberate user choice.
        cfg["disabled"].as_array_mut().unwrap().push(json!("claude"));
        let mut probes = HashMap::new();
        probes.insert("claude".into(), probe("claude", "Claude", "present", "local", &[], Some("Claude Code sign-in")));
        let out = pre_candidates(&cfg, &DiscoveryState::default(), &probes, &HashSet::new(), &HashSet::new());
        assert!(out.is_empty());
    }

    #[test]
    fn valid_reading_requires_ok_status_and_data() {
        let with_plan = crate::providers::Snapshot::ok("openrouter", "OpenRouter", Some("Pro".into()), vec![]);
        assert!(reading_is_valid(&with_plan));
        let with_metric = crate::providers::Snapshot::ok(
            "deepseek",
            "DeepSeek",
            None,
            vec![crate::providers::Metric::progress("Balance", 40.0, Some("$4".into()))],
        );
        assert!(reading_is_valid(&with_metric));
        let empty = crate::providers::Snapshot::ok("groq", "Groq", None, vec![]);
        assert!(!reading_is_valid(&empty));
        let mut error = crate::providers::Snapshot::error("mistral", "Mistral", "HTTP 401".into());
        error.metrics.push(crate::providers::Metric::progress("Balance", 40.0, Some("$4".into())));
        assert!(!reading_is_valid(&error));
        let mut stale = with_plan.clone();
        stale.stale = true;
        assert!(!reading_is_valid(&stale));
    }

    #[test]
    fn scan_prompts_once_and_persists_state_transitions() {
        let candidate = |family: &str| DiscoveryCandidate {
            family: family.into(),
            name: family.to_string(),
            plan: Some("Pro".into()),
            source: "env:KEY".into(),
        };
        let state = DiscoveryState::default();
        let (once, newly) = apply_scan(state.clone(), vec![candidate("openrouter")]);
        assert_eq!(newly.len(), 1);
        assert_eq!(once.prompted, vec!["openrouter".to_string()]);
        assert_eq!(once.active.len(), 1);
        let (twice, newly_again) = apply_scan(once.clone(), vec![candidate("openrouter")]);
        assert!(newly_again.is_empty(), "same family must notify/shape only once");
        assert_eq!(twice.prompted, once.prompted);

        let mut dismissed = twice.clone();
        dismiss_families(&mut dismissed, &["openrouter".to_string()]);
        assert!(dismissed.active.is_empty());
        assert_eq!(dismissed.dismissed, vec!["openrouter".to_string()]);

        let mut accepted = twice.clone();
        accept_families(&mut accepted, &["openrouter".to_string()]);
        assert!(accepted.active.is_empty());
        assert!(accepted.prompted.is_empty(), "enabled family clears its prompt state");

        let mut closed = twice.clone();
        close_families(&mut closed, &["openrouter".to_string()]);
        assert!(closed.active.is_empty());
        assert_eq!(closed.closed, vec!["openrouter".to_string()]);
    }

    #[test]
    fn prune_prompted_clears_enabled_family_but_keeps_transient_read_failures() {
        let mut cfg = base_cfg();
        let mut state = DiscoveryState {
            prompted: vec!["openrouter".into(), "deepseek".into()],
            ..Default::default()
        };
        // openrouter stays off/unconfigured (read failure keeps it prompted);
        // deepseek becomes enabled (removed from disabled).
        cfg["disabled"] = json!(cfg["disabled"].as_array().unwrap().iter().filter(|v| v.as_str() != Some("deepseek")).cloned().collect::<Vec<_>>());
        prune_prompted(&mut state, &cfg, &HashSet::new(), &HashSet::new());
        assert_eq!(state.prompted, vec!["openrouter".to_string()]);
    }

    #[test]
    fn state_roundtrips_through_config_value() {
        let state = DiscoveryState {
            prompted: vec!["openrouter".into()],
            dismissed: vec!["groq".into()],
            closed: vec!["claude".into()],
            active: vec![DiscoveryCandidate {
                family: "openrouter".into(),
                name: "OpenRouter".into(),
                plan: Some("Pro".into()),
                source: "env:OPENROUTER_API_KEY".into(),
            }],
        };
        let cfg = json!({ "discoveryPrompts": state_to_value(&state) });
        assert_eq!(state_from_config(&cfg), state);
        assert_eq!(state_from_config(&json!({})), DiscoveryState::default());
    }
}
