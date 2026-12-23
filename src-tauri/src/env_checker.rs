//! Read-only environment variable conflict detector.
//!
//! Reference: CC Switch v4.0.60 `src-tauri/src/services/env_checker.rs`.
//! Strict read-only boundary: inspects environment variables matching known
//! provider/CLI prefixes alongside locally saved Pane credentials, and reports
//! masked previews only. NEVER modifies system or process environment variables
//! and NEVER returns raw secret values.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::provider_catalog;
use crate::providers;
use crate::secret_identity;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvConflict {
    pub family: String,
    pub var_name: String,
    pub masked_preview: String,
    pub source_type: String, // "process_env"
    pub conflicts_with_local: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnvKeyword {
    Exact(&'static str),
    Prefix(&'static str),
}

fn family_keywords(family: &str) -> &'static [EnvKeyword] {
    match family {
        "claude" => &[EnvKeyword::Prefix("ANTHROPIC_")],
        "codex" => &[EnvKeyword::Prefix("OPENAI_")],
        "antigravity" => &[EnvKeyword::Prefix("GEMINI_"), EnvKeyword::Prefix("GOOGLE_GEMINI_")],
        "grok" => &[EnvKeyword::Exact("XAI_API_KEY"), EnvKeyword::Exact("GROK_DEFAULT_MODEL")],
        _ => &[],
    }
}

fn matches_keyword(name: &str, keyword: EnvKeyword) -> bool {
    let upper = name.to_ascii_uppercase();
    match keyword {
        EnvKeyword::Exact(exact) => upper == exact,
        EnvKeyword::Prefix(prefix) => upper.starts_with(prefix),
    }
}

/// Pure, side-effect-free conflict check suitable for unit tests and `/v1/doctor`.
pub fn detect_conflicts_from(
    env_vars: &[(String, String)],
    has_local_credential: impl Fn(&str) -> bool,
) -> Vec<EnvConflict> {
    let mut conflicts = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();

    for def in provider_catalog::provider_definitions() {
        let family = def.family_id;
        let explicit_vars = provider_catalog::provider_env_vars(family);
        let keywords = family_keywords(family);
        let local_present = has_local_credential(family);

        for (name, value) in env_vars {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            let matched = explicit_vars
                .iter()
                .any(|v| v.eq_ignore_ascii_case(name))
                || keywords.iter().any(|kw| matches_keyword(name, *kw));
            if !matched {
                continue;
            }
            let key = (family.to_string(), name.to_ascii_uppercase());
            if !seen.insert(key) {
                continue;
            }
            let masked = secret_identity::mask_api_key(trimmed);
            let reason = if local_present {
                "Environment variable is set alongside a local Pane credential; CLI tools may prefer one over the other.".to_string()
            } else {
                "Environment variable is active for this provider (read-only notice).".to_string()
            };
            conflicts.push(EnvConflict {
                family: family.to_string(),
                var_name: name.clone(),
                masked_preview: masked,
                source_type: "process_env".to_string(),
                conflicts_with_local: local_present,
                reason,
            });
        }
    }

    conflicts
}

/// Checks the current process environment (read-only) against saved Pane
/// credentials. Never mutates environment state.
pub fn check_env_conflicts() -> Vec<EnvConflict> {
    let vars: Vec<(String, String)> = std::env::vars().collect();
    detect_conflicts_from(&vars, providers::stored_key_file_exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_overlap_with_local_credential_and_masks_value() {
        let env = vec![
            ("DEEPSEEK_API_KEY".into(), "sk-test-secret-value-123456".into()),
            ("ANTHROPIC_BASE_URL".into(), "https://relay.example.com".into()),
            ("UNRELATED_VAR".into(), "hello".into()),
            ("OPENAI_API_KEY".into(), "   ".into()),
        ];
        let conflicts = detect_conflicts_from(&env, |family| family == "deepseek" || family == "claude");
        let ds = conflicts.iter().find(|c| c.family == "deepseek").expect("deepseek");
        assert!(ds.conflicts_with_local);
        assert!(!ds.masked_preview.contains("secret-value-123456"));
        let claude = conflicts.iter().find(|c| c.var_name == "ANTHROPIC_BASE_URL").expect("claude base url");
        assert!(claude.conflicts_with_local);
        assert!(!conflicts.iter().any(|c| c.var_name == "UNRELATED_VAR"));
        assert!(!conflicts.iter().any(|c| c.var_name == "OPENAI_API_KEY"));
    }

    #[test]
    fn grok_only_matches_exact_variables() {
        let env = vec![
            ("XAI_API_KEY".into(), "xai-1234567890".into()),
            ("GROK_BIN_DIR".into(), "/usr/local/bin".into()),
            ("MY_XAI_API_KEY".into(), "ignored".into()),
        ];
        let conflicts = detect_conflicts_from(&env, |_| false);
        assert!(conflicts.iter().any(|c| c.family == "grok" && c.var_name == "XAI_API_KEY"));
        assert!(!conflicts.iter().any(|c| c.var_name == "GROK_BIN_DIR"));
        assert!(!conflicts.iter().any(|c| c.var_name == "MY_XAI_API_KEY"));
    }
}
