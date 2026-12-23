//! Cross-tool credential re-sync.
//!
//! Several tools on one machine (Codex CLI, Magpie, CC Switch, …) may hold
//! the same OAuth account. Refresh tokens rotate: when another tool refreshes
//! first, Pane's stored copy stops working. Before refreshing (and once more
//! after an auth rejection) Pane reads the known local sources read-only,
//! matches by immutable account id first and email second, and adopts a
//! strictly newer credential into Pane's own store. Nothing is ever written
//! back to the other tools' files, and token values never enter logs,
//! `Debug`, or error messages.

use serde_json::Value;
use std::path::{Path, PathBuf};

const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
const ACCESS_SKEW_SECS: i64 = 60;

/// One credential found in another tool's local store. Parsed only — the
/// source files are never modified.
#[derive(Clone)]
pub struct ExternalCredential {
    pub source: &'static str,
    pub account_id: Option<String>,
    pub email: Option<String>,
    pub access_token: String,
    pub refresh_token: String,
    pub id_token: String,
    /// Access-token expiry, epoch seconds.
    pub expires_at: Option<i64>,
    /// When the source last refreshed the pair, epoch seconds.
    pub refreshed_at: Option<i64>,
}

impl std::fmt::Debug for ExternalCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalCredential")
            .field("source", &self.source)
            .field("has_account_id", &self.account_id.as_deref().is_some_and(|s| !s.trim().is_empty()))
            .field("has_email", &self.email.as_deref().is_some_and(|s| !s.trim().is_empty()))
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("id_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("refreshed_at", &self.refreshed_at)
            .finish()
    }
}

impl ExternalCredential {
    pub fn access_usable(&self, now: i64) -> bool {
        if self.access_token.trim().is_empty() {
            return false;
        }
        self.expires_at
            .map(|exp| exp > now + ACCESS_SKEW_SECS)
            .unwrap_or(true)
    }

    pub fn same_tokens(&self, access: &str, refresh: &str) -> bool {
        self.access_token == access && self.refresh_token == refresh
    }
}

/// The local locations scanned for external credentials. Tests point these
/// at temp fixtures; production uses the current user's home.
#[derive(Clone, Debug)]
pub struct SourcePaths {
    pub codex_home: PathBuf,
    pub magpie_logins: PathBuf,
    pub cc_switch_config: PathBuf,
    /// Per-account homes Orca creates for managed Codex accounts:
    /// `<userData>/codex-accounts/<accountId>/home/auth.json`.
    pub orca_codex_accounts: PathBuf,
}

impl SourcePaths {
    pub fn system() -> Self {
        let home = dirs::home_dir().unwrap_or_default();
        let codex_home = std::env::var("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join(".codex"));
        // Electron's userData dir: %APPDATA% on Windows, Application Support
        // on macOS, ~/.config on Linux.
        let orca_data = if cfg!(windows) {
            dirs::data_dir()
        } else {
            dirs::config_dir()
        };
        let orca_codex_accounts = orca_data
            .map(|dir| dir.join("orca").join("codex-accounts"))
            .unwrap_or_default();
        Self {
            codex_home,
            magpie_logins: home.join(".config").join("magpie").join("logins.json"),
            cc_switch_config: home.join(".cc-switch").join("config.json"),
            orca_codex_accounts,
        }
    }
}

pub struct StoredIdentity<'a> {
    pub account_id: &'a str,
    pub email: &'a str,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct StoredFreshness {
    pub expires_at: Option<i64>,
    pub issued_at: Option<i64>,
}

/// Per-family hooks: how to enumerate sources and how to match the stored
/// account against a parsed external credential. Add a family by adding a
/// row here plus its reader/matcher in the provider module.
pub struct FamilyResync {
    pub family: &'static str,
    pub read: fn(&SourcePaths) -> Vec<ExternalCredential>,
    pub matches: fn(&StoredIdentity<'_>, &ExternalCredential) -> bool,
}

pub fn families() -> &'static [FamilyResync] {
    static FAMILIES: &[FamilyResync] = &[FamilyResync {
        family: "codex",
        read: crate::providers::codex::external_credentials,
        matches: crate::providers::codex::external_matches,
    }];
    FAMILIES
}

/// Pick the newest external credential for `identity`, ignoring whatever
/// Pane already has and anything not provably newer.
pub fn find_newer(
    family: &str,
    paths: &SourcePaths,
    identity: &StoredIdentity<'_>,
    freshness: &StoredFreshness,
    stored_access: &str,
    stored_refresh: &str,
    now: i64,
) -> Option<ExternalCredential> {
    let descriptor = families().iter().find(|entry| entry.family == family)?;
    let stored_usable = stored_usable(freshness, stored_access, now);
    let mut best: Option<ExternalCredential> = None;
    for credential in (descriptor.read)(paths) {
        if !(descriptor.matches)(identity, &credential) {
            continue;
        }
        if credential.same_tokens(stored_access, stored_refresh) {
            continue;
        }
        if !is_newer(&credential, freshness, stored_usable, now) {
            continue;
        }
        if best
            .as_ref()
            .map_or(true, |current| rank(&credential, now) > rank(current, now))
        {
            best = Some(credential);
        }
    }
    best
}

/// Strictly newer only: comparing access expiry first, then the refresh/issue
/// timestamp. Equal or missing timestamps only adopt when the external access
/// token is usable and Pane's is not.
pub fn is_newer(
    ext: &ExternalCredential,
    stored: &StoredFreshness,
    stored_usable: bool,
    now: i64,
) -> bool {
    let ext_exp = ext
        .expires_at
        .or_else(|| ext.refreshed_at.map(|time| time + 3600));
    let ext_issued = ext
        .refreshed_at
        .or_else(|| ext.expires_at.map(|time| time - 3600));
    if let (Some(ext_exp), Some(stored_exp)) = (ext_exp, stored.expires_at) {
        if ext_exp != stored_exp {
            return ext_exp > stored_exp;
        }
    }
    if let (Some(ext_issued), Some(stored_issued)) = (ext_issued, stored.issued_at) {
        if ext_issued != stored_issued {
            return ext_issued > stored_issued;
        }
    }
    ext.access_usable(now) && !stored_usable
}

fn stored_usable(freshness: &StoredFreshness, stored_access: &str, now: i64) -> bool {
    if stored_access.trim().is_empty() {
        return false;
    }
    freshness
        .expires_at
        .map(|exp| exp > now + ACCESS_SKEW_SECS)
        .unwrap_or(false)
}

fn rank(ext: &ExternalCredential, now: i64) -> (i64, i64, bool) {
    let exp = ext
        .expires_at
        .or_else(|| ext.refreshed_at.map(|time| time + 3600))
        .unwrap_or(0);
    let issued = ext
        .refreshed_at
        .or_else(|| ext.expires_at.map(|time| time - 3600))
        .unwrap_or(0);
    (exp, issued, ext.access_usable(now))
}

/// Read a JSON source with a size cap; missing files are silent, unreadable
/// or malformed ones log only the source name (never file contents).
pub fn read_json_source(path: &Path, source: &'static str) -> Option<Value> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => return None,
    };
    if meta.len() > MAX_SOURCE_BYTES {
        eprintln!("[pane] credential resync: skipped oversized {source} source");
        return None;
    }
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => {
            eprintln!("[pane] credential resync: skipped unreadable {source} source");
            return None;
        }
    };
    match serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) {
        Ok(value) => Some(value),
        Err(_) => {
            eprintln!("[pane] credential resync: skipped malformed {source} source");
            None
        }
    }
}

pub fn parse_rfc3339_secs(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp())
}

pub fn parse_timestamp(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::String(text) => parse_rfc3339_secs(text),
        Value::Number(number) => {
            let number = number.as_i64()?;
            Some(if number > 1_000_000_000_000 {
                number / 1000
            } else {
                number
            })
        }
        _ => None,
    }
}

/// Magpie stores labels like `mail@example.com · Team · 90ce5aee`; the
/// email is the `@`-bearing segment.
pub fn email_from_user_field(user: &str) -> Option<String> {
    let candidate = user
        .split('·')
        .map(str::trim)
        .find(|part| part.contains('@') && !part.contains(char::is_whitespace))?;
    Some(candidate.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn external(exp: i64, issued: i64) -> ExternalCredential {
        ExternalCredential {
            source: "test",
            account_id: Some("acct-1".into()),
            email: Some("user@example.com".into()),
            access_token: "secret-access-token".into(),
            refresh_token: "secret-refresh-token".into(),
            id_token: "secret-id-token".into(),
            expires_at: Some(exp),
            refreshed_at: Some(issued),
        }
    }

    #[test]
    fn freshness_comparison_adopts_only_strictly_newer() {
        let now = 1_000_000;
        let stored = StoredFreshness {
            expires_at: Some(now + 100),
            issued_at: Some(now - 3500),
        };
        assert!(is_newer(&external(now + 3600, now), &stored, true, now));
        assert!(!is_newer(&external(now + 50, now - 3550), &stored, true, now));
        // Equal timestamps with both usable → not provably newer.
        let equal = external(now + 100, now - 3500);
        assert!(!is_newer(&equal, &stored, true, now));
        // Missing expiry on both sides falls back to issue time.
        let bare_stored = StoredFreshness { expires_at: None, issued_at: Some(now - 10) };
        let newer_issue = external(0, 0);
        let mut newer = newer_issue.clone();
        newer.expires_at = None;
        newer.refreshed_at = Some(now);
        assert!(is_newer(&newer, &bare_stored, false, now));
        assert!(!is_newer(&newer_issue, &bare_stored, false, now));
    }

    #[test]
    fn debug_never_contains_token_values() {
        let rendered = format!("{:?}", external(1_000_000, 1_000_000));
        assert!(!rendered.contains("secret-access-token"));
        assert!(!rendered.contains("secret-refresh-token"));
        assert!(!rendered.contains("secret-id-token"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn user_field_email_extraction_handles_magpie_labels() {
        assert_eq!(
            email_from_user_field("User@Example.com · Team · 90ce5aee"),
            Some("user@example.com".into())
        );
        assert_eq!(
            email_from_user_field("plain@example.com"),
            Some("plain@example.com".into())
        );
        assert_eq!(email_from_user_field("not an email"), None);
    }

    #[test]
    fn rfc3339_fractional_seconds_parse() {
        assert!(parse_rfc3339_secs("2026-12-23T00:57:17.4352616Z").is_some());
        assert!(parse_rfc3339_secs("2026-12-23T00:57:17Z").is_some());
        assert!(parse_rfc3339_secs("").is_none());
    }
}
