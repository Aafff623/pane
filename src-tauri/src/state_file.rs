//! Atomic state writes.
//!
//! Temp file + atomic replace, so a crash mid-write can never truncate a
//! store that holds plaintext credentials, account settings or usage history.
//! The temp name carries the process id and a per-process sequence: a fixed
//! `foo.json.tmp` lets two writers (a background refresh and a command)
//! collide on the same staging file.
//!
//! This is a leaf module on purpose: `accounts` and `secretstore` both need
//! the writer, and the old placement in `accounts` made them depend on each
//! other.
//!
//! Callers use one of three entry points:
//! - `write_bytes_atomic` — arbitrary payloads (backups, pre-encoded JSON).
//! - `write_json_atomic` — a JSON string.
//! - `write_private_json_atomic` — creates the staging file owner-only before
//!   writing, for stores whose confidentiality is a hard contract
//!   (`onenewapi.json`); the destination is re-hardened after the replace.

use std::path::{Path, PathBuf};

fn unique_temp(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ))
}

#[cfg(feature = "harness")]
fn injected_failure(path: &Path) -> bool {
    FAIL_WRITE_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&path.to_path_buf())
}

/// Writes `contents` through a unique sibling temp file and an atomic
/// replace. Windows' rename replaces an existing destination, so there is no
/// delete-then-rename window.
pub(crate) fn write_json_atomic(path: &Path, contents: String) -> Result<(), String> {
    write_bytes_atomic(path, contents.as_bytes())
}

pub(crate) fn write_bytes_atomic(path: &Path, contents: &[u8]) -> Result<(), String> {
    #[cfg(feature = "harness")]
    if injected_failure(path) {
        return Err(format!(
            "replace {}: injected write failure (test)",
            path.display()
        ));
    }
    let tmp = unique_temp(path);
    let result = write_then_replace(&tmp, path, contents);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("replace {}: {e}", path.display()))
}

fn write_then_replace(tmp: &Path, path: &Path, contents: &[u8]) -> std::io::Result<()> {
    std::fs::write(tmp, contents)?;
    // Windows can refuse the replace while a reader still holds the target
    // open (a dev restart can briefly overlap the old instance). Retry
    // briefly instead of surfacing a transient sharing violation; the temp
    // file is complete either way, so a retry can never publish a hybrid.
    #[cfg(windows)]
    {
        let mut last: Option<std::io::Error> = None;
        for attempt in 0..8 {
            match std::fs::rename(tmp, path) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    last = Some(error);
                    std::thread::sleep(std::time::Duration::from_millis(10 * (attempt + 1)));
                }
            }
        }
        Err(last.unwrap_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::Other, "rename failed")
        }))
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(tmp, path)
    }
}

/// Owner-only staging file then replace. The temporary file never exists
/// with the default ACL, so a crash cannot leave a readable plaintext copy
/// beside the real store.
pub(crate) fn write_private_json_atomic(path: &Path, contents: &str) -> Result<(), String> {
    #[cfg(feature = "harness")]
    if injected_failure(path) {
        return Err(format!(
            "replace {}: injected write failure (test)",
            path.display()
        ));
    }
    let tmp = unique_temp(path);
    let result = write_private_then_replace(&tmp, path, contents);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("replace {}: {e}", path.display()))
}

fn write_private_then_replace(tmp: &Path, path: &Path, contents: &str) -> Result<(), String> {
    crate::platform::create_private_file(tmp)?;
    crate::platform::restrict_owner_only(tmp)?;
    std::fs::write(tmp, contents).map_err(|e| e.to_string())?;
    if path.exists() {
        crate::platform::replace_file(tmp, path).map_err(|e| e.to_string())?;
    } else {
        std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    }
    crate::platform::restrict_owner_only(path)
}

/// Test-only failure injection (harness build): atomic writes to this exact
/// path fail so the "file write failed mid-save" data-safety paths are
/// exercisable without touching the real filesystem state of a live store.
/// The target is an exact, test-unique path rather than a key prefix: this
/// injects a different fault (file-write failure rather than vault-write
/// failure), and an exact path keeps parallel tests from colliding.
#[cfg(feature = "harness")]
static FAIL_WRITE_PATH: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Fails every write call targeting exactly `path` until
/// [`clear_json_write_failure_for`]. Other paths (and every other test) are
/// unaffected.
#[cfg(feature = "harness")]
pub(crate) fn fail_json_writes_for(path: &std::path::Path) {
    FAIL_WRITE_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(path.to_path_buf());
}

/// Undoes [`fail_json_writes_for`].
#[cfg(feature = "harness")]
pub(crate) fn clear_json_write_failure_for(path: &std::path::Path) {
    FAIL_WRITE_PATH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|p| p != path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_failure_keeps_destination_and_removes_the_temp_file() {
        let base = std::env::temp_dir().join(format!("pane-atomic-failure-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let destination = base.join("occupied");
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join("marker"), "previous").unwrap();
        assert!(write_json_atomic(&destination, "synthetic-private-session".into()).is_err());
        assert_eq!(
            std::fs::read_to_string(destination.join("marker")).unwrap(),
            "previous"
        );
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn atomic_write_replaces_an_existing_file() {
        let base = std::env::temp_dir().join(format!("pane-atomic-replace-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let destination = base.join("state.json");
        std::fs::write(&destination, "old").unwrap();
        write_json_atomic(&destination, "new".into()).unwrap();
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "new");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&base);
    }
}
