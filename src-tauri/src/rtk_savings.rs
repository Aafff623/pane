//! RTK command-output savings: the third Total Spend metric.
//!
//! The canonical source is `rtk gain --daily --format json` (60 s cache).
//! Pane no longer reads RTK's history DB or keeps a savings history of its own;
//! the CLI owns command attribution and retention.
//!
//! `saved_tokens` is RTK's byte/4 *estimate*, never a vendor bill and never
//! a quota. Nothing here feeds `spend.rs`, the donut, or `usage_history`.

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CACHE_TTL: Duration = Duration::from_secs(60);
const CLI_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(240);
const INTEGRATION_TIMEOUT: Duration = Duration::from_secs(120);
static CACHE: tokio::sync::Mutex<Option<(Instant, RtkSavings)>> =
    tokio::sync::Mutex::const_new(None);

struct IntegrationSpec {
    id: &'static str,
    label: &'static str,
    icon_key: &'static str,
    /// `rtk init --agent <id>` exists. When false the harness can still be
    /// connected by hand (its own hook config), so it is detectable but must
    /// never be installed through the CLI — calling a flag that does not exist
    /// would look like RTK refusing rather than RTK not supporting it.
    cli: bool,
}

const RTK_INTEGRATIONS: &[IntegrationSpec] = &[
    IntegrationSpec {
        id: "codex",
        label: "Codex",
        icon_key: "codex",
        cli: true,
    },
    IntegrationSpec {
        id: "claude",
        label: "Claude Code",
        icon_key: "claude",
        cli: true,
    },
    IntegrationSpec {
        id: "cursor",
        label: "Cursor",
        icon_key: "cursor",
        cli: true,
    },
    IntegrationSpec {
        id: "trae",
        label: "Trae",
        icon_key: "traecn",
        cli: true,
    },
    IntegrationSpec {
        id: "windsurf",
        label: "Windsurf",
        icon_key: "windsurf",
        cli: true,
    },
    IntegrationSpec {
        id: "cline",
        label: "Cline",
        icon_key: "clinepass",
        cli: true,
    },
    IntegrationSpec {
        id: "kilocode",
        label: "Kilo Code",
        icon_key: "kilo",
        cli: true,
    },
    IntegrationSpec {
        id: "antigravity",
        label: "Antigravity",
        icon_key: "antigravity",
        cli: true,
    },
    IntegrationSpec {
        id: "kimi",
        label: "Kimi Code",
        icon_key: "kimi",
        cli: true,
    },
    IntegrationSpec {
        id: "copilot",
        label: "GitHub Copilot",
        icon_key: "copilot",
        cli: true,
    },
    IntegrationSpec {
        id: "gemini",
        label: "Gemini CLI",
        icon_key: "gemini",
        cli: true,
    },
    IntegrationSpec {
        id: "opencode",
        label: "OpenCode",
        icon_key: "opencode",
        cli: true,
    },
    IntegrationSpec {
        id: "droid",
        label: "Factory Droid",
        icon_key: "factory",
        cli: true,
    },
    IntegrationSpec {
        id: "vibe",
        label: "Mistral Vibe",
        icon_key: "mistral",
        cli: true,
    },
    IntegrationSpec {
        id: "hermes",
        label: "Hermes",
        icon_key: "hermes",
        cli: true,
    },
    IntegrationSpec {
        id: "pi",
        label: "Pi",
        icon_key: "pi",
        cli: true,
    },
    IntegrationSpec {
        id: "omp",
        label: "Oh My Pi",
        icon_key: "omp",
        cli: true,
    },
    // RTK has no `--agent qoder`, but Qoder CN reads Claude-compatible hooks,
    // so it can be wired by hand — and on this machine it already is. Without
    // this entry the panel told a correctly-connected user that nothing was
    // detected (#RTK).
    IntegrationSpec {
        id: "qodercn",
        label: "Qoder CN",
        icon_key: "qoder-cn",
        cli: false,
    },
];

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RtkIntegrationTarget {
    pub id: &'static str,
    pub label: &'static str,
    pub icon_key: &'static str,
    /// global | project
    pub scope: &'static str,
    pub detected: bool,
    /// exact | fuzzy | none
    pub match_kind: &'static str,
    /// True when this harness has no `rtk init --agent` flag and must be wired
    /// through its own hook config. The UI offers instructions, not a button
    /// that would fail.
    pub manual: bool,
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RtkSavings {
    /// ok | missing | unreadable
    pub status: String,
    pub error: Option<String>,
    pub captured_at: i64,
    pub summary: RtkSummary,
    pub daily: Vec<RtkDay>,
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RtkSummary {
    pub saved_tokens: f64,
    pub output_tokens: f64,
    pub commands: u64,
    pub compression_pct: f64,
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RtkDay {
    pub date: String,
    pub saved_tokens: f64,
    pub output_tokens: f64,
    pub commands: u64,
    pub compression_pct: f64,
}

#[derive(Clone, Default, Debug)]
struct GainDoc {
    summary: RtkSummary,
    daily: Vec<RtkDay>,
}

/// Read the card with a 60 s memory cache. The lock is intentionally held
/// through collection so two rapid dashboard renders cannot launch two
/// `rtk gain` processes.
pub async fn fetch(force: bool) -> RtkSavings {
    let mut cache = CACHE.lock().await;
    if !force {
        if let Some((at, data)) = cache.as_ref() {
            if at.elapsed() < CACHE_TTL {
                return data.clone();
            }
        }
    }
    let fresh = collect().await;
    *cache = Some((Instant::now(), fresh.clone()));
    fresh
}

#[derive(Default)]
struct IntegrationProbe {
    exact: Vec<(PathBuf, &'static str)>,
    fuzzy_files: Vec<PathBuf>,
    fuzzy_dirs: Vec<PathBuf>,
}

fn integration_probe(id: &str, home: &Path, cwd: Option<&Path>) -> IntegrationProbe {
    let mut probe = IntegrationProbe::default();
    let home_path = |path: &str| home.join(path);
    let project_path = |path: &str| cwd.map(|root| root.join(path));
    let exact = |probe: &mut IntegrationProbe, path: PathBuf, marker: &'static str| {
        probe.exact.push((path, marker));
    };
    let fuzzy_file = |probe: &mut IntegrationProbe, path: Option<PathBuf>| {
        if let Some(path) = path {
            probe.fuzzy_files.push(path);
        }
    };
    match id {
        "codex" => {
            exact(&mut probe, home_path(".codex/hooks.json"), "rtk hook codex");
            fuzzy_file(&mut probe, Some(home_path(".codex/RTK.md")));
            fuzzy_file(&mut probe, Some(home_path(".codex/AGENTS.md")));
        }
        "claude" => {
            exact(
                &mut probe,
                home_path(".claude/settings.json"),
                "rtk hook claude",
            );
            fuzzy_file(&mut probe, Some(home_path(".claude/hooks/rtk-rewrite.sh")));
            fuzzy_file(&mut probe, Some(home_path(".claude/RTK.md")));
        }
        "cursor" => {
            exact(
                &mut probe,
                home_path(".cursor/hooks.json"),
                "rtk hook cursor",
            );
            fuzzy_file(
                &mut probe,
                Some(home_path(".cursor/hooks/rtk-rewrite.json")),
            );
        }
        "trae" => {
            for root in [
                home_path(".trae"),
                home_path(".trae-cn"),
                project_path(".trae").unwrap_or_default(),
                project_path(".trae-cn").unwrap_or_default(),
            ] {
                if !root.as_os_str().is_empty() {
                    exact(&mut probe, root.join("hooks.json"), "rtk hook trae");
                    probe.fuzzy_dirs.push(root);
                }
            }
        }
        "windsurf" => {
            if let Some(path) = project_path(".windsurfrules") {
                exact(&mut probe, path, "rtk");
            }
            fuzzy_file(&mut probe, Some(home_path(".windsurf/rules.md")));
        }
        "cline" => {
            if let Some(path) = project_path(".clinerules") {
                exact(&mut probe, path, "rtk");
            }
            fuzzy_file(&mut probe, Some(home_path(".cline/rules/rtk-rules.md")));
        }
        "kilocode" => {
            if let Some(path) = project_path(".kilocode/rules/rtk-rules.md") {
                exact(&mut probe, path, "rtk");
            }
            fuzzy_file(&mut probe, Some(home_path(".kilocode/rules/rtk-rules.md")));
        }
        "antigravity" => {
            if let Some(root) = project_path(".antigravity") {
                probe.fuzzy_dirs.push(root.clone());
                exact(&mut probe, root.join("rules/rtk-rules.md"), "rtk");
            }
            probe.fuzzy_dirs.push(home_path(".gemini/antigravity"));
            probe.fuzzy_dirs.push(home_path(".gemini/antigravity-cli"));
            probe.fuzzy_dirs.push(home_path(".gemini/antigravity-ide"));
        }
        "kimi" => {
            probe.fuzzy_dirs.push(home_path(".kimi"));
            if let Some(root) = project_path(".kimi") {
                probe.fuzzy_dirs.push(root);
            }
        }
        "copilot" => {
            exact(
                &mut probe,
                home_path(".copilot/hooks.json"),
                "rtk hook copilot",
            );
            exact(
                &mut probe,
                home_path(".github/copilot/hooks.json"),
                "rtk hook copilot",
            );
            fuzzy_file(&mut probe, project_path(".github/hooks/rtk-rewrite.json"));
            probe.fuzzy_dirs.push(home_path(".copilot"));
        }
        "gemini" => {
            exact(
                &mut probe,
                home_path(".gemini/settings.json"),
                "rtk hook gemini",
            );
            fuzzy_file(&mut probe, Some(home_path(".gemini/hooks/rtk-hook.sh")));
        }
        "opencode" => {
            fuzzy_file(
                &mut probe,
                Some(home_path(".config/opencode/plugin/rtk.ts")),
            );
            fuzzy_file(
                &mut probe,
                Some(home_path(".config/opencode/plugins/rtk.ts")),
            );
            fuzzy_file(&mut probe, project_path(".opencode/plugin/rtk.ts"));
        }
        "droid" => {
            exact(
                &mut probe,
                home_path(".factory/hooks.json"),
                "rtk hook droid",
            );
            exact(
                &mut probe,
                home_path(".factory/settings.local.json"),
                "rtk hook droid",
            );
            fuzzy_file(&mut probe, project_path(".factory/settings.local.json"));
        }
        "vibe" => {
            exact(&mut probe, home_path(".vibe/hooks.toml"), "rtk hook vibe");
            fuzzy_file(&mut probe, Some(home_path(".vibe/hooks.toml")));
        }
        "hermes" => {
            probe.fuzzy_dirs.push(home_path(".hermes/plugins"));
            if let Some(root) = project_path(".hermes/plugins") {
                probe.fuzzy_dirs.push(root);
            }
        }
        "pi" => {
            let root = std::env::var_os("PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home_path(".pi/agent"));
            probe.fuzzy_dirs.push(root);
        }
        "qodercn" => {
            // The hook entry is named rtk-rewrite and runs rtk-pretooluse.cjs;
            // matching the hook name keeps a stray mention of "rtk" in some
            // other setting from counting as connected.
            exact(
                &mut probe,
                home_path(".qoder-cn/settings.json"),
                "rtk-rewrite",
            );
            fuzzy_file(&mut probe, Some(home_path(".rtk/hooks/rtk-pretooluse.cjs")));
        }
        "omp" => {
            probe.fuzzy_dirs.push(home_path(".omp"));
            probe.fuzzy_dirs.push(home_path(".oh-my-pi"));
            if let Some(root) = project_path(".omp") {
                probe.fuzzy_dirs.push(root);
            }
        }
        _ => {}
    }
    probe
}

fn probe_text(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn fuzzy_text_is_rtk(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("rtk")
        && ["hook", "plugin", "rewrite", "rules", "instructions"]
            .iter()
            .any(|marker| lower.contains(marker))
}

fn dir_has_rtk_name(path: &Path, depth: u8) -> bool {
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    for entry in entries.flatten().take(80) {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.contains("rtk") {
            return true;
        }
        if depth > 0 && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if dir_has_rtk_name(&entry.path(), depth - 1) {
                return true;
            }
        }
    }
    false
}

fn detect_probe(probe: &IntegrationProbe) -> (&'static str, bool) {
    for (path, marker) in &probe.exact {
        if probe_text(path).is_some_and(|text| text.to_ascii_lowercase().contains(marker)) {
            return ("exact", true);
        }
    }
    for path in &probe.fuzzy_files {
        let named = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().contains("rtk"));
        if let Some(text) = probe_text(path) {
            if named || fuzzy_text_is_rtk(&text) {
                return ("fuzzy", true);
            }
        }
    }
    for path in &probe.fuzzy_dirs {
        if dir_has_rtk_name(path, 1) {
            return ("fuzzy", true);
        }
    }
    ("none", false)
}

pub fn integration_targets() -> Vec<RtkIntegrationTarget> {
    let home = dirs::home_dir().unwrap_or_default();
    let cwd = std::env::current_dir().ok();
    RTK_INTEGRATIONS
        .iter()
        .map(|spec| {
            let probe = integration_probe(spec.id, &home, cwd.as_deref());
            let (match_kind, detected) = detect_probe(&probe);
            RtkIntegrationTarget {
                id: spec.id,
                label: spec.label,
                icon_key: spec.icon_key,
                scope: integration_scope(spec.id).unwrap_or("global"),
                detected,
                match_kind,
                manual: !spec.cli,
            }
        })
        .collect()
}

pub fn integration_scope(id: &str) -> Option<&'static str> {
    match id {
        "cline" | "kilocode" | "antigravity" | "kimi" => Some("project"),
        "codex" | "claude" | "cursor" | "trae" | "windsurf" | "copilot" | "gemini" | "opencode"
        | "droid" | "vibe" | "hermes" | "pi" | "omp" => Some("global"),
        _ => None,
    }
}

fn integration_args(id: &str) -> Option<Vec<&'static str>> {
    match id {
        // `rtk init --codex` rejects --auto-patch (rtk 0.50.0).
        "codex" => Some(vec!["init", "-g", "--codex"]),
        "copilot" => Some(vec!["init", "-g", "--copilot", "--auto-patch"]),
        "gemini" => Some(vec!["init", "-g", "--gemini", "--auto-patch"]),
        "opencode" => Some(vec!["init", "-g", "--opencode", "--auto-patch"]),
        "claude" => Some(vec!["init", "-g", "--agent", "claude", "--auto-patch"]),
        "cursor" => Some(vec!["init", "-g", "--agent", "cursor", "--auto-patch"]),
        "trae" => Some(vec!["init", "-g", "--agent", "trae", "--auto-patch"]),
        "windsurf" => Some(vec!["init", "-g", "--agent", "windsurf", "--auto-patch"]),
        "cline" => Some(vec!["init", "--agent", "cline", "--auto-patch"]),
        "kilocode" => Some(vec!["init", "--agent", "kilocode", "--auto-patch"]),
        "antigravity" => Some(vec!["init", "--agent", "antigravity", "--auto-patch"]),
        "kimi" => Some(vec!["init", "--agent", "kimi", "--auto-patch"]),
        "droid" => Some(vec!["init", "-g", "--agent", "droid", "--auto-patch"]),
        "vibe" => Some(vec!["init", "-g", "--agent", "vibe", "--auto-patch"]),
        "hermes" => Some(vec!["init", "-g", "--agent", "hermes", "--auto-patch"]),
        "pi" => Some(vec!["init", "-g", "--agent", "pi", "--auto-patch"]),
        "omp" => Some(vec!["init", "-g", "--agent", "omp", "--auto-patch"]),
        _ => None,
    }
}

pub async fn invalidate_cache() {
    *CACHE.lock().await = None;
}

pub async fn install_rtk() -> Result<(), String> {
    if rtk_binary().is_some() {
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        return Err("Automatic RTK installation is currently available on Windows only; install it from rtk-ai.app.".into());
    }
    #[cfg(windows)]
    {
        let mut command = crate::platform::hidden_command("winget.exe");
        command.args([
            "install",
            "--id",
            "rtk-ai.rtk",
            "--exact",
            "--source",
            "winget",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--silent",
            "--disable-interactivity",
        ]);
        let output = tokio::time::timeout(INSTALL_TIMEOUT, command.output())
            .await
            .map_err(|_| "RTK installation timed out".to_string())?
            .map_err(|error| format!("could not start winget: {error}"))?;
        if !output.status.success() {
            return Err(command_error(&output, "winget could not install RTK"));
        }
        invalidate_cache().await;
        if rtk_binary().is_some() {
            Ok(())
        } else {
            Err("winget finished, but Pane still cannot find rtk.exe. Restart Pane or check RTK_BIN.".into())
        }
    }
}

pub async fn install_integration(id: &str, project_dir: Option<&Path>) -> Result<(), String> {
    let scope =
        integration_scope(id).ok_or_else(|| "unknown RTK integration target".to_string())?;
    let args = integration_args(id).ok_or_else(|| "unknown RTK integration target".to_string())?;
    let binary = rtk_binary().ok_or_else(|| "RTK is not installed".to_string())?;
    let mut command = crate::platform::hidden_command(&binary.to_string_lossy());
    command
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if scope == "project" {
        let project_dir = project_dir
            .filter(|path| path.is_dir())
            .ok_or_else(|| "Choose an existing project folder first".to_string())?;
        command.current_dir(project_dir);
    }
    let output = tokio::time::timeout(INTEGRATION_TIMEOUT, command.output())
        .await
        .map_err(|_| "RTK integration timed out".to_string())?
        .map_err(|error| format!("could not start RTK: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error(&output, "RTK integration failed"))
    }
}

fn command_error(output: &std::process::Output, fallback: &str) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if stderr.trim().is_empty() {
        stdout.trim()
    } else {
        stderr.trim()
    };
    if text.is_empty() {
        return fallback.to_string();
    }
    let tail: String = text
        .chars()
        .rev()
        .take(600)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{fallback}: {tail}")
}

async fn collect() -> RtkSavings {
    let captured_at = now_ms();
    let Some(bin) = rtk_binary() else {
        return RtkSavings {
            status: "missing".into(),
            error: Some("rtk binary was not found".into()),
            captured_at,
            ..RtkSavings::default()
        };
    };
    let output = tokio::time::timeout(CLI_TIMEOUT, async {
        // Console child: go through the platform seam so release builds
        // never flash a terminal window (platform::hidden_command).
        let mut command = crate::platform::hidden_command(&bin.to_string_lossy());
        command
            .args(["gain", "--daily", "--format", "json"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await
    })
    .await;
    let doc = match output {
        Ok(Ok(out)) if out.status.success() => {
            match parse_gain(&String::from_utf8_lossy(&out.stdout)) {
                Ok(doc) => doc,
                Err(message) => {
                    return RtkSavings {
                        status: "unreadable".into(),
                        error: Some(message),
                        captured_at,
                        ..RtkSavings::default()
                    }
                }
            }
        }
        Ok(Ok(out)) => {
            return RtkSavings {
                status: "unreadable".into(),
                error: Some(command_error(&out, "rtk gain failed")),
                captured_at,
                ..RtkSavings::default()
            }
        }
        Ok(Err(error)) => {
            return RtkSavings {
                status: "unreadable".into(),
                error: Some(format!("rtk gain could not be started: {error}")),
                captured_at,
                ..RtkSavings::default()
            }
        }
        Err(_) => {
            return RtkSavings {
                status: "unreadable".into(),
                error: Some("rtk gain timed out".into()),
                captured_at,
                ..RtkSavings::default()
            }
        }
    };

    RtkSavings {
        status: "ok".into(),
        error: None,
        captured_at,
        summary: doc.summary,
        daily: doc.daily,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub(crate) fn rtk_binary() -> Option<PathBuf> {
    // An explicit override is authoritative: a typo must read as "missing"
    // instead of silently probing PATH and showing some other install.
    if let Ok(path) = std::env::var("RTK_BIN") {
        let path = PathBuf::from(path);
        return path.is_file().then_some(path);
    }
    let names: &[&str] = if cfg!(windows) {
        &["rtk.exe"]
    } else {
        &["rtk"]
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let home = dirs::home_dir()?;
    for name in names {
        let candidate = home.join(".local").join("bin").join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(windows)]
    if let Some(local) = dirs::data_local_dir() {
        let candidate = local
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
            .join("rtk.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn parse_gain(raw: &str) -> Result<GainDoc, String> {
    // RTK writes only JSON to stdout, but tolerate a diagnostic line around
    // the object the way Magpie's reader does.
    let start = raw
        .find('{')
        .ok_or_else(|| "rtk gain returned invalid JSON".to_string())?;
    let end = raw
        .rfind('}')
        .filter(|end| *end >= start)
        .ok_or_else(|| "rtk gain returned invalid JSON".to_string())?;
    let value: Value = serde_json::from_str(&raw[start..=end])
        .map_err(|_| "rtk gain returned invalid JSON".to_string())?;
    let summary = value
        .get("summary")
        .and_then(Value::as_object)
        .ok_or_else(|| "rtk gain JSON has no summary".to_string())?;
    let input_tokens = amount(summary.get("total_input")).unwrap_or(0.0);
    let saved_tokens = amount(summary.get("total_saved")).unwrap_or(0.0);
    let output_tokens = amount(summary.get("total_output"))
        .unwrap_or_else(|| (input_tokens - saved_tokens).max(0.0));
    let commands = count(summary.get("total_commands"));
    let compression_pct = percent(
        summary
            .get("avg_savings_pct")
            .or_else(|| summary.get("savings_pct")),
        saved_tokens,
        input_tokens,
    );
    let mut daily: Vec<RtkDay> = value
        .get("daily")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(parse_cli_day).collect())
        .unwrap_or_default();
    daily.sort_by(|a, b| a.date.cmp(&b.date));
    Ok(GainDoc {
        summary: RtkSummary {
            saved_tokens,
            output_tokens,
            commands,
            compression_pct,
        },
        daily,
    })
}

fn parse_cli_day(row: &Value) -> Option<RtkDay> {
    let date = row.get("date")?.as_str()?.trim();
    if date.is_empty() {
        return None;
    }
    let input_tokens = amount(row.get("input_tokens")).unwrap_or(0.0);
    let saved_tokens = amount(row.get("saved_tokens")).unwrap_or(0.0);
    Some(RtkDay {
        date: date.to_string(),
        saved_tokens,
        output_tokens: amount(row.get("output_tokens"))
            .unwrap_or_else(|| (input_tokens - saved_tokens).max(0.0)),
        commands: count(row.get("commands")),
        compression_pct: percent(row.get("savings_pct"), saved_tokens, input_tokens),
    })
}

fn num(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn amount(value: Option<&Value>) -> Option<f64> {
    num(value)
        .filter(|value| value.is_finite())
        .map(|value| value.max(0.0))
}

fn count(value: Option<&Value>) -> u64 {
    amount(value).unwrap_or(0.0) as u64
}

fn percent(value: Option<&Value>, saved: f64, input: f64) -> f64 {
    num(value)
        .filter(|value| value.is_finite())
        .unwrap_or_else(|| {
            if input > 0.0 {
                saved / input * 100.0
            } else {
                0.0
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "summary":{
        "total_commands":10,
        "total_input":1000,
        "total_output":100,
        "total_saved":900,
        "avg_savings_pct":90
      },
      "daily":[
        {"date":"2026-10-23","commands":3,"input_tokens":300,"output_tokens":30,"saved_tokens":270,"savings_pct":90},
        {"date":"2026-10-24","commands":7,"input_tokens":700,"output_tokens":70,"saved_tokens":630,"savings_pct":90}
      ]
    }"#;

    #[test]
    fn parses_canonical_gain_summary_and_daily() {
        let doc = parse_gain(SAMPLE).expect("parse");
        assert_eq!(doc.summary.saved_tokens, 900.0);
        assert_eq!(doc.summary.output_tokens, 100.0);
        assert_eq!(doc.summary.commands, 10);
        assert_eq!(doc.summary.compression_pct, 90.0);
        assert_eq!(doc.daily.len(), 2);
        assert_eq!(doc.daily[0].date, "2026-10-23");
        assert_eq!(doc.daily[1].date, "2026-10-24");
        assert_eq!(doc.daily[1].saved_tokens, 630.0);
        assert_eq!(doc.daily[1].output_tokens, 70.0);
        assert_eq!(doc.daily[1].commands, 7);
        assert_eq!(doc.daily[1].compression_pct, 90.0);
    }

    #[test]
    fn zero_usage_is_a_successful_empty_summary() {
        let doc = parse_gain(
            r#"{
              "summary":{
                "total_commands":0,
                "total_input":0,
                "total_output":0,
                "total_saved":0,
                "avg_savings_pct":0
              },
              "daily":[]
            }"#,
        )
        .expect("parse");
        assert_eq!(doc.summary.saved_tokens, 0.0);
        assert_eq!(doc.summary.output_tokens, 0.0);
        assert_eq!(doc.summary.commands, 0);
        assert_eq!(doc.summary.compression_pct, 0.0);
        assert!(doc.daily.is_empty());
    }

    #[test]
    fn legacy_missing_output_and_percent_are_derived() {
        let doc = parse_gain(
            r#"{
              "summary":{"total_commands":2,"total_input":100,"total_saved":40},
              "daily":[
                {"date":"2026-10-24","commands":2,"input_tokens":100,"saved_tokens":40}
              ]
            }"#,
        )
        .expect("parse");
        assert_eq!(doc.summary.output_tokens, 60.0);
        assert_eq!(doc.summary.compression_pct, 40.0);
        assert_eq!(doc.daily[0].output_tokens, 60.0);
        assert_eq!(doc.daily[0].compression_pct, 40.0);
    }

    #[test]
    fn rejects_invalid_or_summaryless_json() {
        assert!(parse_gain("not json").is_err());
        assert!(parse_gain(r#"{"daily":[]}"#).is_err());
        assert!(parse_gain("{}").is_err());
    }

    #[test]
    fn tolerates_lines_around_the_json_object() {
        let doc =
            parse_gain(&format!("console warning\n{SAMPLE}\nend")).expect("parse surrounded JSON");
        assert_eq!(doc.summary.saved_tokens, 900.0);
    }

    #[test]
    fn response_serializes_with_camel_case_fields() {
        let doc = parse_gain(SAMPLE).expect("parse");
        let value = serde_json::to_value(RtkSavings {
            status: "ok".into(),
            captured_at: 1,
            summary: doc.summary,
            daily: doc.daily,
            ..RtkSavings::default()
        })
        .expect("serialize");
        assert!(value.get("capturedAt").is_some());
        assert!(value
            .get("summary")
            .and_then(|v| v.get("savedTokens"))
            .is_some());
        assert!(value
            .get("summary")
            .and_then(|v| v.get("outputTokens"))
            .is_some());
        assert!(value
            .get("summary")
            .and_then(|v| v.get("compressionPct"))
            .is_some());
        let day = value
            .get("daily")
            .and_then(Value::as_array)
            .and_then(|days| days.first())
            .expect("daily row");
        assert!(day.get("savedTokens").is_some());
        assert!(day.get("outputTokens").is_some());
        assert!(day.get("compressionPct").is_some());
    }

    #[tokio::test]
    #[ignore = "real-machine RTK probe; reads the local rtk CLI"]
    async fn real_machine_rtk_savings_is_readable() {
        let data = collect().await;
        eprintln!(
            "rtk status={} saved={} output={} commands={} pct={} days={}",
            data.status,
            data.summary.saved_tokens,
            data.summary.output_tokens,
            data.summary.commands,
            data.summary.compression_pct,
            data.daily.len(),
        );
        assert!(data.status == "ok" || data.status == "missing");
    }

    #[test]
    fn integration_targets_are_known_and_map_to_fixed_commands() {
        let targets = integration_targets();
        assert_eq!(targets.len(), 18);
        for target in &targets {
            if target.manual {
                assert!(
                    integration_args(target.id).is_none(),
                    "{} is hook-only, so it must not advertise a CLI install",
                    target.id
                );
                continue;
            }
            let args = integration_args(target.id).expect("known target");
            if target.scope == "project" {
                assert_eq!(args[0], "init");
                assert!(!args.contains(&"-g"));
                assert!(args.contains(&"--auto-patch"));
            } else {
                assert_eq!(&args[..2], ["init", "-g"]);
                assert_eq!(args.contains(&"--auto-patch"), target.id != "codex");
            }
        }
        assert_eq!(
            integration_args("codex"),
            Some(vec!["init", "-g", "--codex"]),
        );
        assert_eq!(
            integration_args("cursor"),
            Some(vec!["init", "-g", "--agent", "cursor", "--auto-patch"]),
        );
        assert_eq!(
            integration_args("kilocode"),
            Some(vec!["init", "--agent", "kilocode", "--auto-patch"]),
        );
        assert_eq!(integration_scope("kilocode"), Some("project"));
        assert_eq!(integration_scope("cursor"), Some("global"));
        assert!(integration_args("arbitrary-command").is_none());
    }

    #[test]
    fn detector_prefers_exact_markers_and_falls_back_to_fuzzy_files() {
        let root = std::env::temp_dir().join(format!("pane-rtk-detect-{}", std::process::id()));
        let codex = root.join(".codex");
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::write(
            codex.join("hooks.json"),
            r#"{"hooks":{"PreToolUse":[{"command":"rtk hook codex"}]}}"#,
        )
        .unwrap();
        let codex_probe = integration_probe("codex", &root, None);
        assert_eq!(detect_probe(&codex_probe), ("exact", true));

        let kilocode = root.join("project/.kilocode/rules");
        std::fs::create_dir_all(&kilocode).unwrap();
        std::fs::write(kilocode.join("rtk-rules.md"), "Use RTK for commands.").unwrap();
        let kilo_probe = integration_probe("kilocode", &root, Some(&root.join("project")));
        assert_eq!(detect_probe(&kilo_probe), ("exact", true));

        let plugin = root.join(".config/opencode/plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("rtk.ts"), "export const plugin = true;").unwrap();
        let opencode_probe = integration_probe("opencode", &root, None);
        assert_eq!(detect_probe(&opencode_probe), ("fuzzy", true));

        let empty = integration_probe("claude", &root.join("empty"), None);
        assert_eq!(detect_probe(&empty), ("none", false));
        let _ = std::fs::remove_dir_all(&root);
    }
}
