//! Local spend-source registry.
//!
//! One row per source: where its ledger lives, who reads it, and which
//! provider cards it feeds. `source_statuses()` is generated from this list
//! so a new source is a module + fixture + one registration row instead of
//! another hand-written status line.

use std::path::PathBuf;

use super::{source_status, SpendSourceStatus};

pub mod copilot;

pub struct SourceSpec {
    pub id: &'static str,
    pub tool: &'static str,
    pub form: &'static str,
    pub collector: &'static str,
    pub roots: fn() -> Vec<PathBuf>,
    pub feeds: &'static [&'static str],
    /// Needs credentials/network, so local presence cannot prove access.
    pub runtime: bool,
    /// Parser not verified against a real local sample yet.
    pub needs_probe: bool,
    /// Optional cheap schema/readability probe; `Some(reason)` means the
    /// source exists but cannot be parsed (corrupt DB, missing table, …).
    pub parse_probe: Option<fn() -> Option<String>>,
    /// The family name this source's files are parsed under, when it reads
    /// plain log files through the shared `file_days` reader. `Some` enables
    /// the "opened files but parsed nothing" sentinel; `None` (SQL, network
    /// and credit sources) has no per-file coverage to speak of, and must not
    /// borrow another family's counters.
    pub scan_family: Option<&'static str>,
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_default()
}

fn env_home(var: &str, fallback: &str) -> PathBuf {
    // Share the scanner's quote/whitespace handling so /v1/sources reports
    // the same root the collector actually reads. A WSL UNC env root is
    // ignored while WSL collection is off: probing it would wake a distro
    // before the user ever scans a log.
    match super::env_path(var) {
        Some(dir) if !(crate::wsl::mode() != crate::wsl::WslMode::Running
            && crate::wsl::is_wsl_path(&dir)) => dir,
        _ => home().join(fallback),
    }
}

pub fn claude_projects_root() -> PathBuf {
    env_home("CLAUDE_CONFIG_DIR", ".claude").join("projects")
}

pub fn codex_home() -> PathBuf {
    env_home("CODEX_HOME", ".codex")
}

pub fn copilot_db() -> PathBuf {
    home().join(".copilot").join("session-store.db")
}

pub fn copilot_session_state() -> PathBuf {
    home().join(".copilot").join("session-state")
}

fn p(parts: &[&str]) -> PathBuf {
    let mut out = home();
    for part in parts {
        out.push(part);
    }
    out
}

pub fn registry() -> Vec<SourceSpec> {
    vec![
        SourceSpec {
            id: "claude-jsonl",
            tool: "Claude Code",
            form: "JSONL session logs",
            collector: "claude_line",
            roots: || vec![claude_projects_root()],
            feeds: &["claude", "minimax", "aihubmix", "kimi"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("claude"),
            parse_probe: None,
        },
        SourceSpec {
            id: "codex-jsonl",
            tool: "Codex",
            form: "JSONL / JSONL.ZST rollout logs",
            collector: "codex_line",
            roots: || vec![codex_home().join("sessions"), codex_home().join("archived_sessions")],
            feeds: &["codex", "kimi"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("codex"),
            parse_probe: None,
        },
        SourceSpec {
            id: "zcode-sqlite",
            tool: "ZCode",
            form: "SQLite + JSONL fallback",
            collector: "zcode_db_data + zcode_line",
            roots: || vec![p(&[".zcode", "cli", "db", "db.sqlite"]), p(&[".zcode", "cli", "rollout"])],
            feeds: &["zcode"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("zcode"),
            parse_probe: None,
        },
        SourceSpec {
            id: "ccswitch-sqlite",
            tool: "cc-switch",
            form: "SQLite proxy + session-import ledger",
            collector: "ccswitch_db_data",
            roots: || vec![p(&[".cc-switch", "cc-switch.db"])],
            feeds: &[
                "claude", "codex", "opencode", "grok", "mcode", "gemini", "claude-desktop",
                // cc-switch began importing these in 2026-11 (v4.0.21–v4.0.35).
                "kimi", "dsh", "workbuddy", "agy",
            ],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "pi-jsonl",
            tool: "Pi coding agent",
            form: "JSONL session logs",
            collector: "pi_line",
            roots: || vec![super::pi_sessions_dir()],
            feeds: &["claude", "codex"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("pi"),
            parse_probe: None,
        },
        SourceSpec {
            id: "grok-jsonl",
            tool: "Grok CLI",
            form: "JSONL unified log",
            collector: "grok",
            roots: || vec![env_home("GROK_HOME", ".grok").join("logs").join("unified.jsonl")],
            feeds: &["grok"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("grok"),
            parse_probe: None,
        },
        SourceSpec {
            id: "opencode-sqlite",
            tool: "OpenCode Desktop / CLI",
            form: "SQLite message ledger",
            collector: "providers::opencode::collect_cost_events",
            roots: || vec![crate::providers::opencode::data_dir().join("opencode.db")],
            feeds: &["opencode", "aihubmix"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "qodercn-credits",
            tool: "Qoder CN",
            form: "credits ledger (credits cannot be converted to tokens — shown as a separate credits list)",
            collector: "usage_history::credit_extras",
            roots: || vec![crate::providers::config_dir().join("credit_history.json")],
            feeds: &["qodercn", "traecn"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "devin-sqlite",
            tool: "Devin",
            form: "SQLite sessions ledger",
            collector: "providers::devin::collect_usage_events",
            roots: || {
                vec![crate::platform::config_home()
                    .map(|d| d.join("devin").join("cli").join("sessions.db"))
                    .unwrap_or_default()]
            },
            feeds: &["devin"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("devin"),
            parse_probe: None,
        },
        SourceSpec {
            id: "minimax-sqlite",
            tool: "MiniMax Agent",
            form: "SQLite token_usage ledger",
            collector: "providers::minimax::collect_usage_events",
            roots: || {
                vec![
                    p(&[".minimax", "sqlite.db"]),
                    p(&[".minimax", "v2", "sqlite", "runtime-state.sqlite"]),
                ]
            },
            feeds: &["minimax", "mcode"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("minimax"),
            parse_probe: None,
        },
        SourceSpec {
            id: "dsh-jsonl-zstd",
            tool: "DeepSeek Harness",
            form: "multi-frame zstd session logs",
            collector: "spend::dsh",
            roots: || vec![env_home("DSH_HOME", ".dsh").join("sessions")],
            feeds: &["dsh"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "omp-jsonl",
            tool: "Oh My Pi",
            form: "JSONL session logs (title-slot scoped)",
            collector: "spend::omp_files_data",
            roots: || vec![env_home("OMP_AGENT_DIR", ".omp").join("sessions")],
            feeds: &["omp"],
            runtime: false,
            // No verified local real-machine omp sample yet (truth gate).
            needs_probe: true,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "hermes-sqlite",
            tool: "Hermes Desktop",
            form: "SQLite session_model_usage ledger",
            collector: "providers::hermes::collect_usage_events",
            roots: || vec![dirs::data_local_dir().unwrap_or_default().join("hermes").join("state.db")],
            feeds: &["hermes", "minimax", "openrouter"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "qwen-jsonl",
            tool: "Qwen Code",
            form: "JSONL token ledger",
            collector: "qwen_line",
            roots: || vec![p(&[".qwen", "usage"])],
            feeds: &["qwen"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("qwen"),
            parse_probe: None,
        },
        SourceSpec {
            id: "kimi-jsonl",
            tool: "Kimi Code",
            form: "JSONL wire ledger",
            collector: "kimi_line",
            roots: || vec![crate::providers::kimi::code_home().join("sessions")],
            feeds: &["kimi"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("kimi"),
            parse_probe: None,
        },
        SourceSpec {
            id: "antigravity-sqlite",
            tool: "Antigravity IDE / CLI",
            form: "SQLite protobuf conversation ledger",
            collector: "decode_antigravity_call",
            roots: || {
                vec![
                    p(&[".gemini", "antigravity", "conversations"]),
                    p(&[".gemini", "antigravity-cli", "conversations"]),
                ]
            },
            feeds: &["antigravity"],
            runtime: false,
            needs_probe: false,
            scan_family: Some("antigravity"),
            parse_probe: None,
        },
        SourceSpec {
            id: "workbuddy-jsonl",
            tool: "WorkBuddy (CN)",
            form: "JSONL session logs",
            collector: "workbuddy_line",
            roots: || vec![p(&[".workbuddy", "projects"])],
            feeds: &["workbuddy"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "workbuddy-ai-jsonl",
            tool: "WorkBuddy AI",
            form: "JSONL session logs",
            collector: "workbuddy_line",
            roots: || vec![p(&[".workbuddy-ai", "projects"]), p(&[".workbuddy-ai", "sessions"])],
            feeds: &["workbuddyai"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "codebuddy-cli-jsonl",
            tool: "CodeBuddy CLI",
            form: "JSONL session logs",
            collector: "workbuddy_line",
            roots: || vec![p(&[".codebuddy", "projects"])],
            feeds: &["codebuddy"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "codebuddy-ide-index",
            tool: "CodeBuddy IDE",
            form: "extension history index",
            collector: "codebuddy_ide_data",
            roots: || vec![super::codebuddy_ide_root()],
            feeds: &["codebuddy"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "gemini-jsonl",
            tool: "Gemini CLI",
            form: "JSON/JSONL chat logs",
            collector: "gemini",
            roots: || vec![p(&[".gemini", "tmp"])],
            feeds: &["gemini"],
            runtime: false,
            // The flag existed because the parser was written from the upstream
            // session schema alone. It now has a fixture under
            // parse-tests/fixtures/gemini plus parse tests, so it resolves
            // against the filesystem like every other source (#42-2).
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
        SourceSpec {
            id: "copilot-local",
            tool: "GitHub Copilot CLI",
            form: "session-store.db assistant_usage_events (+ events.jsonl fallback)",
            collector: "spend::sources::copilot",
            roots: || vec![copilot_db(), copilot_session_state()],
            feeds: &["copilot"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: Some(copilot::probe_error),
        },
        SourceSpec {
            id: "cursor-csv",
            tool: "Cursor IDE",
            form: "authenticated usage CSV",
            collector: "providers::cursor::fetch_usage_csv",
            roots: Vec::new,
            feeds: &["cursor"],
            runtime: true,
            needs_probe: false,
            scan_family: None,
            parse_probe: None,
        },
    ]
}

/// Times the status probe so a slow source is visible in the inventory instead
/// of only in the total refresh time (#42-3). The parse itself still runs in
/// each provider's collector, so this number is a lower bound on cost.
fn status_of(spec: &SourceSpec) -> SpendSourceStatus {
    let started = std::time::Instant::now();
    let mut status = status_of_probe(spec);
    status.scan_us = started.elapsed().as_micros() as u64;
    status
}

/// Build a status row and attach what the last scan observed for this
/// family. Every branch needs the diagnostics, so they are attached here
/// rather than repeated in the four early returns below.
fn status_with_diagnostics(
    spec: &SourceSpec,
    state: String,
    root: String,
    reason: Option<String>,
    feeds: Vec<String>,
) -> SpendSourceStatus {
    // Only file-backed sources have per-file coverage. A SQL or network
    // source shares no counters with the log scanners, and reading another
    // family's numbers would invent a coverage gap.
    let (pins, coverage) = match spec.scan_family {
        Some(family) => super::scan_diagnostics(family),
        None => (Vec::new(), None),
    };
    SpendSourceStatus {
        id: spec.id.into(),
        tool: spec.tool.into(),
        form: spec.form.into(),
        collector: spec.collector.into(),
        state,
        root,
        reason,
        feeds,
        scan_us: 0,
        files_seen: coverage.map(|(files, _, _)| files),
        files_with_usage: coverage.map(|(_, parsed, _)| parsed),
        yielded_usage: coverage.map(|(_, _, yielded)| yielded),
        pins,
    }
}

fn status_of_probe(spec: &SourceSpec) -> SpendSourceStatus {
    let feeds = || spec.feeds.iter().map(|s| (*s).into()).collect();
    if spec.runtime {
        return status_with_diagnostics(
            spec,
            "runtime".into(),
            String::new(),
            None,
            feeds(),
        );
    }
    let existing_root = || {
        (spec.roots)()
            .into_iter()
            .find(|p| p.exists())
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    };
    if spec.needs_probe {
        return status_with_diagnostics(
            spec,
            "needs_probe".into(),
            existing_root(),
            Some(
                "parser built from the upstream session schema; waiting for a verified local sample"
                    .into(),
            ),
            feeds(),
        );
    }
    if let Some(reason) = spec.parse_probe.and_then(|probe| probe()) {
        return status_with_diagnostics(
            spec,
            "parse_error".into(),
            existing_root(),
            Some(reason),
            feeds(),
        );
    }
    source_status(
        spec.id,
        spec.tool,
        spec.form,
        spec.collector,
        &(spec.roots)(),
        spec.feeds,
    )
}

pub fn statuses() -> Vec<SpendSourceStatus> {
    registry().iter().map(status_of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrupt_probe() -> Option<String> {
        Some("assistant_usage_events: no such table".into())
    }

    #[test]
    fn parse_probe_marks_a_present_but_unparseable_source() {
        let spec = SourceSpec {
            id: "probe",
            tool: "Probe",
            form: "db",
            collector: "probe",
            roots: || Vec::new(),
            feeds: &["probe"],
            runtime: false,
            needs_probe: false,
            scan_family: None,
            parse_probe: Some(corrupt_probe),
        };
        let status = status_of(&spec);
        assert_eq!(status.state, "parse_error");
        assert!(status.reason.as_deref().unwrap_or("").contains("no such table"));
        assert_eq!(status.feeds, vec!["probe".to_string()]);
    }

    /// #42-3 — a slow source has to be visible in the inventory, not only as an
    /// unexplained total refresh time. Microseconds, because a stat probe is
    /// well under a millisecond.
    #[test]
    fn every_source_reports_what_its_probe_cost() {
        let statuses = statuses();
        assert_eq!(statuses.len(), registry().len());
        assert!(
            statuses.iter().all(|s| s.scan_us < 60_000_000),
            "a probe cost this large means the timing wrapped"
        );
        // Runtime ledgers never touch the disk, so their probe must stay in the
        // noise floor instead of reporting a real scan.
        assert!(
            statuses.iter().any(|s| s.state == "runtime"),
            "the inventory should still list runtime ledgers"
        );
        assert!(
            statuses.iter().filter(|s| s.state == "runtime").all(|s| s.scan_us < 1_000),
            "a runtime ledger that costs a millisecond is no longer just a label"
        );
    }
}
