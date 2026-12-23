//! Durable startup / update diagnostics.
//!
//! Release builds have no attached console, so startup failures (WebView page
//! load, frontend ready timeout, auto-reload, update restart handoff) need a
//! file the user can attach to a bug report. Installed builds already keep
//! `startup.log` next to `pane.exe` under `%LOCALAPPDATA%\Pane-Aafff623`;
//! elsewhere the same file lives in Pane's roaming config directory.
//!
//! Lines are timestamped, single-line, and pass through the same display
//! redactor as provider errors — startup diagnostics must never carry a
//! credential or private URL.

use std::path::{Path, PathBuf};

/// Where the durable startup log lives.
pub(crate) fn log_path() -> PathBuf {
    choose_path(
        crate::platform::data_local_home().as_deref(),
        &crate::providers::config_dir(),
    )
}

pub(crate) fn choose_path(local_home: Option<&Path>, config_dir: &Path) -> PathBuf {
    if let Some(local) = local_home {
        let install = local.join("Pane-Aafff623");
        if install.is_dir() {
            return install.join("startup.log");
        }
    }
    config_dir.join("startup.log")
}

/// One log line, without the trailing newline. `detail` is redacted and
/// truncated; control characters never reach the file.
pub(crate) fn format_line(
    now: chrono::DateTime<chrono::Local>,
    event: &str,
    detail: Option<&str>,
) -> String {
    let event = clean(event, 64);
    let event = if event.is_empty() { "event".to_string() } else { event };
    let detail = detail
        .map(|detail| clean(detail, 200))
        .filter(|detail| !detail.is_empty());
    match detail {
        Some(detail) => format!("{} {event}: {detail}", now.format("%Y-%m-%d %H:%M:%S")),
        None => format!("{} {event}", now.format("%Y-%m-%d %H:%M:%S")),
    }
}

fn clean(text: &str, max_chars: usize) -> String {
    let single = text.replace(['\r', '\n', '\t'], " ");
    let redacted = crate::text_scrub::redact_for_display(&single, max_chars);
    redacted.trim().to_string()
}

/// Append a startup event to the durable log and mirror it to stderr so
/// launchers that redirect stderr keep seeing the same facts.
pub(crate) fn record(event: &str, detail: Option<&str>) {
    let line = format_line(chrono::Local::now(), event, detail);
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(file, "{line}");
    }
    eprintln!("[pane] startup: {line}");
}

#[cfg(test)]
pub(crate) fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_timestamped_single_line_and_redacted() {
        let now = chrono::Local::now();
        let line = format_line(
            now,
            "boot_timeout_reload",
            Some("Bearer sk-abcdefgh12345678\nurl https://relay.example.com/x?api_key=secret"),
        );
        assert!(line.contains("boot_timeout_reload"), "{line}");
        assert!(!line.contains('\n'), "{line}");
        assert!(!line.contains("sk-abcdefgh12345678"), "{line}");
        assert!(!line.contains("secret"), "{line}");
        assert!(line.contains("https://relay.example.com/x"), "{line}");
        let plain = format_line(now, "ui_ready", Some("123ms"));
        assert!(plain.ends_with(" ui_ready: 123ms"), "{plain}");
        assert_eq!(format_line(now, "event", None).split_whitespace().count(), 3);
    }

    #[test]
    fn long_details_are_truncated_and_control_chars_folded() {
        let now = chrono::Local::now();
        let line = format_line(now, "boot_error", Some(&format!("a\u{0007}b{}", "x".repeat(400))));
        assert!(!line.chars().any(|c| c.is_control()), "{line}");
        assert!(line.chars().count() < 280, "{line}");
    }

    #[test]
    fn path_prefers_existing_install_directory() {
        let root = std::env::temp_dir().join(format!("pane-startup-log-{}", std::process::id()));
        let local = root.join("local");
        let config = root.join("config");
        std::fs::create_dir_all(&local).unwrap();
        assert_eq!(
            choose_path(Some(&local), &config),
            config.join("startup.log"),
            "no install directory yet → config dir"
        );
        std::fs::create_dir_all(local.join("Pane-Aafff623")).unwrap();
        assert_eq!(
            choose_path(Some(&local), &config),
            local.join("Pane-Aafff623").join("startup.log")
        );
        let file = root.join("append.log");
        append_line(&file, "first").unwrap();
        append_line(&file, "second").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\nsecond\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
