//! WSL/native union collection (#69, #132).
//!
//! WSL scanning is opt-in. A missing, legacy or invalid setting is `Off`:
//! no `wsl.exe`, no UNC access, no cached home lookup. When explicitly
//! enabled, only distros reported by `wsl --list --running` are considered;
//! a stopped distro is never enumerated or started on purpose. Each scan
//! carries a generation token so a settings switch stops later WSL I/O from
//! an in-flight scan.

use serde_json::Value;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WslMode {
    Off,
    Running,
}

/// The running list is re-read every 15 seconds. The same refresh touches
/// Claude, Codex and Copilot; a short cache keeps that one round to a single
/// `wsl.exe` call without trusting an hour-old list.
const RUNNING_TTL: Duration = Duration::from_secs(15);
const NO_SCAN: u64 = u64::MAX;

static GENERATION: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static SCAN_TOKEN: Cell<u64> = const { Cell::new(NO_SCAN) };
}

pub fn mode_from_config(cfg: &Value) -> WslMode {
    let raw = cfg
        .get("wslMode")
        .and_then(Value::as_str)
        .or_else(|| cfg.pointer("/spend/wsl_mode").and_then(Value::as_str));
    match raw {
        Some("running") => WslMode::Running,
        _ => WslMode::Off,
    }
}

pub fn mode() -> WslMode {
    mode_from_config(&crate::config::load_primary_config_from(&crate::providers::config_dir()))
}

pub fn enabled() -> bool {
    mode() == WslMode::Running
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

pub fn bump_generation() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Marks the current blocking scan with the generation it started from.
/// `roots_for` refuses WSL roots once the generation moves, so a settings
/// switch stops further WSL I/O even while that scan is still running.
pub fn begin_scan(generation: u64) -> u64 {
    SCAN_TOKEN.with(|token| token.set(generation));
    generation
}

pub fn end_scan(scan: u64) {
    let _ = scan;
    SCAN_TOKEN.with(|token| token.set(NO_SCAN));
}

fn scan_is_current() -> bool {
    SCAN_TOKEN.with(|token| {
        let current = token.get();
        current == NO_SCAN || current == generation()
    })
}

/// True outside a scan and while the current scan still matches the live
/// setting. Scanners use it between files to stop WSL I/O after a switch.
pub fn scan_current() -> bool {
    scan_is_current()
}

pub fn is_wsl_path(path: &Path) -> bool {
    let raw = path.to_string_lossy().to_ascii_lowercase();
    raw.starts_with(r"\\wsl.localhost\") || raw.starts_with(r"\\wsl$\")
}

fn decode_utf16(bytes: &[u8]) -> String {
    let start = if bytes.starts_with(&[0xFF, 0xFE]) { 2 } else { 0 };
    let units: Vec<u16> = bytes[start..]
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn is_internal_distro(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("docker-desktop")
        || name.starts_with("rancher-desktop")
        || name.starts_with("podman-machine")
}

fn parse_running_names(raw: &[u8]) -> Vec<String> {
    decode_utf16(&raw)
        .lines()
        .map(|line| line.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
        .filter(|line| !line.is_empty() && !is_internal_distro(line))
        .collect()
}

fn running_distros() -> Vec<String> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let Some(raw) = crate::platform::run_hidden_bytes("wsl.exe", &["--list", "--running", "--quiet"])
    else {
        return Vec::new();
    };
    parse_running_names(&raw)
}

fn running_homes() -> Vec<(String, String)> {
    static CACHE: Mutex<Option<(Instant, Vec<(String, String)>)>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((at, homes)) = guard.as_ref() {
        if at.elapsed() < RUNNING_TTL {
            return homes.clone();
        }
    }
    let mut homes = Vec::new();
    for name in running_distros() {
        // Only running distros reach this point. A distro stopping between
        // the list call and here can still be woken by the WSL service; that
        // race is documented in the setting instead of starting every
        // stopped distro to find out.
        let Some(home) = crate::platform::run_hidden("wsl.exe", &["-d", &name, "--", "printenv", "HOME"])
        else {
            continue;
        };
        let home = home.trim().to_string();
        if home.starts_with('/') {
            homes.push((name, home));
        }
    }
    *guard = Some((Instant::now(), homes.clone()));
    homes
}

fn unc_root(distro: &str, home: &str, relative: &str) -> PathBuf {
    let sub = home.trim_start_matches('/').replace('/', "\\");
    PathBuf::from(format!(r"\\wsl.localhost\{distro}\{sub}")).join(relative)
}

fn roots_from_homes(
    native: PathBuf,
    homes: Vec<(String, String)>,
    relative: &str,
    exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut roots = vec![native];
    for (distro, home) in homes {
        let candidate = unc_root(&distro, &home, relative);
        if exists(&candidate) {
            roots.push(candidate);
        }
    }
    roots
}

/// Native home root plus one UNC root per explicitly enabled, running distro.
/// Off returns the native root without calling `wsl.exe` or touching a UNC
/// path. Non-existent UNC roots are dropped so a broken distro never slows
/// a scan.
pub fn roots_for(relative: &str) -> Vec<PathBuf> {
    roots_for_mode(
        relative,
        mode(),
        scan_is_current(),
        running_homes,
        |path| path.exists(),
    )
}

fn roots_for_mode(
    relative: &str,
    mode: WslMode,
    allow: bool,
    discover: impl FnOnce() -> Vec<(String, String)>,
    exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let native = dirs::home_dir().unwrap_or_default().join(relative);
    if mode != WslMode::Running || !allow {
        return vec![native];
    }
    roots_from_homes(native, discover(), relative, exists)
}

/// An explicit env root wins when it is native. A WSL UNC root is ignored
/// while WSL collection is off, so `CLAUDE_CONFIG_DIR`/`CODEX_HOME` cannot
/// bypass the setting and wake a distro.
pub fn explicit_or_roots(env: Option<PathBuf>, relative: &str) -> Vec<PathBuf> {
    explicit_or_roots_mode(env, mode(), scan_is_current(), relative)
}

fn explicit_or_roots_mode(
    env: Option<PathBuf>,
    mode: WslMode,
    current: bool,
    relative: &str,
) -> Vec<PathBuf> {
    match env {
        Some(dir) if !(is_wsl_path(&dir) && (mode != WslMode::Running || !current)) => {
            vec![dir]
        }
        _ => roots_for_mode(relative, mode, current, running_homes, |path| path.exists()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        decode_utf16, explicit_or_roots_mode, is_wsl_path, mode_from_config,
        parse_running_names, roots_for_mode, roots_from_homes, unc_root, WslMode,
    };
    use serde_json::json;
    use std::cell::Cell;
    use std::path::{Path, PathBuf};

    #[test]
    fn wsl_list_output_is_utf16le_with_optional_bom() {
        let text = "Ubuntu\r\ndebian\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_utf16(&bytes).trim(), "Ubuntu\r\ndebian");
    }

    #[test]
    fn running_list_keeps_user_distros_and_drops_system_ones() {
        let text = "Ubuntu\r\ndocker-desktop\r\nrancher-desktop\r\n\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(parse_running_names(&bytes), vec!["Ubuntu"]);
    }

    #[test]
    fn a_scan_from_an_old_generation_stops_being_current() {
        let token = super::begin_scan(super::generation());
        assert!(super::scan_current());
        super::bump_generation();
        assert!(!super::scan_current());
        super::end_scan(token);
        assert!(super::scan_current());
    }

    #[test]
    fn missing_legacy_and_invalid_settings_are_off() {
        assert_eq!(mode_from_config(&json!({})), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "wslMode": "off" })), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "wslMode": "both" })), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "wslMode": "wsl-first" })), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "wslMode": "native-only" })), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "wslMode": "bogus" })), WslMode::Off);
        assert_eq!(mode_from_config(&json!({ "spend": { "wsl_mode": "both" } })), WslMode::Off);
    }

    #[test]
    fn only_an_explicit_running_value_enables_wsl() {
        assert_eq!(mode_from_config(&json!({ "wslMode": "running" })), WslMode::Running);
        assert_eq!(
            mode_from_config(&json!({ "spend": { "wsl_mode": "running" } })),
            WslMode::Running
        );
        // A top-level value wins over a stale nested one, either direction.
        assert_eq!(
            mode_from_config(&json!({ "wslMode": "off", "spend": { "wsl_mode": "running" } })),
            WslMode::Off
        );
    }

    #[test]
    fn off_never_discovers_or_builds_unc_roots() {
        let calls = Cell::new(0);
        let roots = roots_for_mode(
            "projects",
            WslMode::Off,
            true,
            || {
                calls.set(calls.get() + 1);
                vec![("Ubuntu".to_string(), "/home/me".to_string())]
            },
            |_| true,
        );
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0], dirs::home_dir().unwrap_or_default().join("projects"));
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn running_homes_produce_only_on_disk_roots() {
        let roots = roots_from_homes(
            PathBuf::from(r"C:\Users\me\.codex"),
            vec![
                ("Ubuntu".to_string(), "/home/me".to_string()),
                ("Debian".to_string(), "/home/deb".to_string()),
            ],
            ".codex",
            |path| path.to_string_lossy().contains("Ubuntu"),
        );
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0], PathBuf::from(r"C:\Users\me\.codex"));
        assert!(roots[1].to_string_lossy().contains("Ubuntu"));
    }

    #[test]
    fn unc_roots_and_wsl_paths_are_recognized() {
        let root = unc_root("Ubuntu", "/home/me", ".claude/projects");
        assert_eq!(root, PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.claude\projects"));
        assert!(is_wsl_path(&root));
        assert!(is_wsl_path(Path::new(r"\\wsl$\Ubuntu\home\me")));
        assert!(!is_wsl_path(Path::new(r"C:\Users\me")));
    }

    #[test]
    fn a_wsl_env_root_is_ignored_while_off_but_native_env_still_wins() {
        let native_env = PathBuf::from(r"C:\Users\me\custom");
        assert_eq!(
            explicit_or_roots_mode(Some(native_env.clone()), WslMode::Off, true, "projects"),
            vec![native_env]
        );
        let wsl_env = PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\.claude\projects");
        assert_eq!(
            explicit_or_roots_mode(Some(wsl_env), WslMode::Off, true, "projects")[0],
            dirs::home_dir().unwrap_or_default().join("projects")
        );
    }
}
