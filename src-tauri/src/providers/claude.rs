use super::{http_no_redirect, Metric, Snapshot};
use aes_gcm::{aead::Aead, Aes256Gcm, Key, KeyInit, Nonce};
use base64::Engine;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

// Claude Code's public OAuth client id — the same one the CLI itself uses.
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const ID: &str = "claude";
const NAME: &str = "Claude";
const OAUTH_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const TOKEN_EXPIRY_MARGIN_MS: i64 = 60_000;

// Claude Desktop (Electron): the OAuth token cache lives in config.json under
// these keys, encrypted with Electron safeStorage (Windows: Chromium v10
// os_crypt AES-GCM, key in Local State wrapped by DPAPI).
const DESKTOP_CONFIG_FILE: &str = "config.json";
const DESKTOP_CACHE_V2: &str = "oauth:tokenCacheV2";
const DESKTOP_CACHE_LEGACY: &str = "oauth:tokenCache";
const DESKTOP_VENDOR_HOST: &str = "https://api.anthropic.com";
const MAX_DESKTOP_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

fn default_dir() -> PathBuf {
    std::env::var("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".claude"))
}

fn desktop_dir() -> PathBuf {
    dirs::data_dir()
        .map(|dir| dir.join("Claude"))
        .unwrap_or_else(|| PathBuf::from("Claude"))
}

/// One discovered Claude login. The account at the default config dir keeps
/// the bare "claude" id forever (upstream OpenUsage's migration-killing
/// decision: existing layouts, pins, and API consumers never move); every
/// extra account mints "claude@<hash8>" from its accountUuid.
pub struct ClaudeAccount {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub uuid: String,
}

/// A Claude Desktop sign-in whose Anthropic account is not already a Claude
/// Code config dir. Shares the `claude@<hash8>` card namespace so one real
/// account never becomes two cards.
pub struct ClaudeDesktopAccount {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
    pub account_uuid: String,
}

/// The account identity living in a config dir: (accountUuid, label).
/// Claude Code keeps `.claude.json` inside a custom CLAUDE_CONFIG_DIR but
/// as a home-level sibling (`~/.claude.json`) for the default `~/.claude`.
fn dir_identity(dir: &std::path::Path) -> Option<(String, Option<String>)> {
    let mut candidates = vec![dir.join(".claude.json")];
    if let Some(home) = dirs::home_dir() {
        if dir == home.join(".claude") {
            candidates.push(home.join(".claude.json"));
        }
    }
    candidates.into_iter().find_map(|p| cached_identity_of(&p))
}

/// Identity parses memoized by (mtime, size): ~/.claude.json carries far
/// more than the oauthAccount and grows to multiple MB on active installs,
/// and identity is consulted several times per refresh cycle (discovery in
/// the fetch, the cache stamp, and the spend scan).
fn cached_identity_of(path: &std::path::Path) -> Option<(String, Option<String>)> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    type Entry = (SystemTime, u64, Option<(String, Option<String>)>);
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();

    let meta = std::fs::metadata(path).ok()?;
    let (mtime, size) = (meta.modified().ok()?, meta.len());
    let cache = CACHE.get_or_init(Default::default);
    if let Some((m, s, v)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        if *m == mtime && *s == size {
            return v.clone();
        }
    }
    let parsed = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|doc| identity_from(&doc));
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), (mtime, size, parsed.clone()));
    parsed
}

/// (accountUuid, label) from a parsed .claude.json — org name first, email
/// as the fallback label; no uuid, no identity.
fn identity_from(doc: &Value) -> Option<(String, Option<String>)> {
    let acct = doc.get("oauthAccount")?;
    let uuid = acct.get("accountUuid").and_then(Value::as_str)?;
    let label = acct
        .get("organizationName")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| acct.get("emailAddress").and_then(Value::as_str))
        .map(str::to_string);
    Some((uuid.to_string(), label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn claude_identity_extraction_is_validation() {
        // Org name wins the label; email is the fallback.
        let org = json!({"oauthAccount": {"accountUuid": "u-1",
            "organizationName": "Acme", "emailAddress": "a@b.c"}});
        assert_eq!(identity_from(&org), Some(("u-1".into(), Some("Acme".into()))));
        let email_only = json!({"oauthAccount": {"accountUuid": "u-2",
            "organizationName": "  ", "emailAddress": "a@b.c"}});
        assert_eq!(identity_from(&email_only), Some(("u-2".into(), Some("a@b.c".into()))));
        // No uuid → no identity → no card (a dir that can't name its
        // account never becomes one).
        assert_eq!(identity_from(&json!({"oauthAccount": {}})), None);
        assert_eq!(identity_from(&json!({})), None);
    }

    fn extra_fixture(id: &str) -> ClaudeAccount {
        ClaudeAccount {
            id: id.into(),
            name: "Claude — aaw09671@example.test".into(),
            dir: PathBuf::from("C:/synthetic/claude-a"),
            uuid: "11111111-aaaa".into(),
        }
    }

    fn desktop_fixture(id: &str) -> ClaudeDesktopAccount {
        ClaudeDesktopAccount {
            id: id.into(),
            name: "Claude Desktop @22222222".into(),
            dir: PathBuf::from("C:/synthetic/claude-desktop"),
            account_uuid: "22222222-bbbb".into(),
        }
    }

    #[test]
    fn archive_payload_matches_the_discovered_account_kind() {
        let extra = [extra_fixture("claude@11111111")];
        let desktop = [desktop_fixture("claude@22222222")];

        let (label, payload) =
            archive_payload_from(ID, true, "Claude — default@example.test".into(), &extra, &desktop)
                .expect("default");
        assert_eq!(label, "Claude — default@example.test");
        assert_eq!(payload["kind"], "default");
        assert_eq!(payload["id"], ID);

        let (label, payload) =
            archive_payload_from("claude@11111111", true, "Claude".into(), &extra, &desktop)
                .expect("config dir");
        assert_eq!(label, "Claude — aaw09671@example.test");
        assert_eq!(payload["kind"], "config_dir");
        assert_eq!(payload["uuid"], "11111111-aaaa");

        let (_, payload) =
            archive_payload_from("claude@22222222", true, "Claude".into(), &extra, &desktop)
                .expect("desktop");
        assert_eq!(payload["kind"], "desktop");
        assert_eq!(payload["uuid"], "22222222-bbbb");

        // No credential behind the id → refuse, never tombstone a phantom card.
        assert!(archive_payload_from(ID, false, "Claude".into(), &extra, &desktop).is_none());
        assert!(archive_payload_from("claude@missing", true, "Claude".into(), &extra, &desktop).is_none());
    }

    #[test]
    fn listed_accounts_hide_only_archived_claude_cards() {
        let extra = [extra_fixture("claude@11111111")];
        let desktop = [desktop_fixture("claude@22222222")];
        let archived: HashSet<String> = ["claude@11111111".to_string()].into_iter().collect();
        let rows = listed_accounts_from(true, "Claude", &extra, &desktop, &archived);
        assert_eq!(
            rows,
            vec![
                (ID.to_string(), "Claude".to_string()),
                ("claude@22222222".to_string(), "Claude Desktop @22222222".to_string()),
            ]
        );
        let all_archived: HashSet<String> = [
            ID.to_string(),
            "claude@11111111".to_string(),
            "claude@22222222".to_string(),
        ]
        .into_iter()
        .collect();
        assert!(listed_accounts_from(true, "Claude", &extra, &desktop, &all_archived).is_empty());
    }

    #[test]
    fn claude_archive_tombstone_roundtrips_without_touching_credentials() {
        let base = std::env::temp_dir().join(format!(
            "pane-claude-archive-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let id = "claude@11111111";
        let (label, payload) =
            archive_payload_from(id, false, "Claude".into(), &[extra_fixture(id)], &[]).unwrap();
        crate::accounts::archive_external_to(
            &base,
            crate::accounts::ArchivedExternalAccount {
                provider: ID.into(),
                card_id: id.into(),
                label,
                archived_at: 1,
                payload,
            },
        )
        .unwrap();
        assert!(archived_ids_from(&base).contains(id));
        restore_account_from(&base, id).unwrap();
        assert!(!archived_ids_from(&base).contains(id));
        assert!(restore_account_from(&base, id).is_err(), "restoring twice must fail honestly");
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Extra Claude logins beyond the default config dir: dot-dirs in the home
/// folder plus dirs under ~/.config that hold a `.credentials.json` with a
/// claudeAiOauth entry (how a second account is kept via CLAUDE_CONFIG_DIR).
/// Identity extraction is validation (upstream's rule): a dir that can't
/// name its account never becomes a card, and a dir naming an already-seen
/// account is just another source of it — skipped, so duplicate cards are
/// structurally impossible.
pub fn discover_extra_accounts() -> Vec<ClaudeAccount> {
    discover_extra_accounts_at(default_dir(), super::account_scan_roots())
}

pub(crate) fn discover_extra_accounts_at(default: PathBuf, roots: Vec<PathBuf>) -> Vec<ClaudeAccount> {
    let default_identity = dir_identity(&default);
    // If the default dir HAS a login but can't name its account, the
    // duplicate-card guarantee is gone (a candidate holding that same
    // account would card twice) — discover nothing rather than risk it.
    if default.join(".credentials.json").exists() && default_identity.is_none() {
        return Vec::new();
    }
    let mut seen: Vec<String> = default_identity.map(|(u, _)| u).into_iter().collect();

    let mut out = Vec::new();
    for dir in roots {
        if dir == default {
            continue;
        }
        let has_oauth = std::fs::read_to_string(dir.join(".credentials.json"))
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .is_some_and(|doc| doc.get("claudeAiOauth").is_some());
        if !has_oauth {
            continue;
        }
        let Some((uuid, label)) = dir_identity(&dir) else { continue };
        if seen.iter().any(|u| u == &uuid) {
            continue;
        }
        seen.push(uuid.clone());
        let hash8: String = uuid.chars().filter(|c| *c != '-').take(8).collect();
        let name = match label {
            Some(l) => format!("Claude — {l}"),
            None => format!("Claude @{hash8}"),
        };
        out.push(ClaudeAccount { id: format!("claude@{hash8}"), name, dir, uuid });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[derive(Clone)]
struct DesktopKeyParts {
    account_uuid: String,
    client_id: String,
    api_host: String,
    scope: String,
}

/// Cache keys are `acct:<accountUuid>|<clientId>:<orgId>:<apiHost>:<scope>`
/// (Claude Desktop's `ghn` helper). The apiHost contains its own colon, so
/// split the scope off after the host instead of splitting on every colon.
fn parse_desktop_key(key: &str) -> Option<DesktopKeyParts> {
    let rest = key.strip_prefix("acct:")?;
    let (account_uuid, rest) = rest.split_once('|')?;
    if account_uuid.is_empty() || rest.is_empty() {
        return None;
    }
    let (client_id, rest) = rest.split_once(':')?;
    let (org_id, rest) = rest.split_once(':')?;
    let scheme = rest.find("://")?;
    let host_end = rest[scheme + 3..].find(':').map(|i| scheme + 3 + i)?;
    let api_host = &rest[..host_end];
    let scope = &rest[host_end + 1..];
    if client_id.is_empty() || org_id.is_empty() || api_host.is_empty() || scope.is_empty() {
        return None;
    }
    Some(DesktopKeyParts {
        account_uuid: account_uuid.to_ascii_lowercase(),
        client_id: client_id.to_string(),
        api_host: api_host.to_string(),
        scope: scope.to_string(),
    })
}

fn desktop_entry_targets_vendor(parts: &DesktopKeyParts) -> bool {
    parts.api_host.eq_ignore_ascii_case(DESKTOP_VENDOR_HOST)
        && parts.scope.split_whitespace().any(|s| s == "user:inference")
        && parts.scope.split_whitespace().any(|s| s == "user:profile")
}

#[derive(Clone)]
struct DesktopEntry {
    entry_key: String,
    parts: DesktopKeyParts,
    token: String,
    refresh_token: String,
    expires_at: i64,
    subscription_type: Option<String>,
}

fn parse_desktop_entries(doc: &Value) -> Vec<DesktopEntry> {
    let Some(map) = doc.as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(key, value)| {
            let parts = parse_desktop_key(key)?;
            let obj = value.as_object()?;
            Some(DesktopEntry {
                entry_key: key.clone(),
                parts,
                token: obj
                    .get("token")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                refresh_token: obj
                    .get("refreshToken")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                expires_at: obj.get("expiresAt").and_then(Value::as_i64).unwrap_or(0),
                subscription_type: obj
                    .get("subscriptionType")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

fn decrypt_desktop_cache(encoded: &str, key: &[u8; 32]) -> Result<Value, String> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("Claude Desktop token cache: base64 decode: {e}"))?;
    let plain =
        super::chromium::decode_os_crypt(&raw, key).map_err(|e| format!("Claude Desktop token cache: {e}"))?;
    serde_json::from_slice(&plain).map_err(|e| format!("Claude Desktop token cache: parse: {e}"))
}

fn encrypt_desktop_cache_with_nonce(
    doc: &Value,
    key: &[u8; 32],
    nonce: &[u8; 12],
) -> Result<String, String> {
    let plain = serde_json::to_vec(doc).map_err(|e| format!("serialize Claude Desktop token cache: {e}"))?;
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key));
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(nonce), plain.as_slice())
        .map_err(|_| "encrypt Claude Desktop token cache failed".to_string())?;
    let mut raw = Vec::with_capacity(3 + nonce.len() + ciphertext.len());
    raw.extend_from_slice(b"v10");
    raw.extend_from_slice(nonce);
    raw.extend_from_slice(&ciphertext);
    Ok(base64::engine::general_purpose::STANDARD.encode(raw))
}

fn encrypt_desktop_cache(doc: &Value, key: &[u8; 32]) -> Result<String, String> {
    use rand_core::{OsRng, RngCore};
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    encrypt_desktop_cache_with_nonce(doc, key, &nonce)
}

struct DesktopStore {
    dir: PathBuf,
    entries: Vec<DesktopEntry>,
}

fn load_desktop_store(dir: &Path) -> Result<Option<DesktopStore>, String> {
    let config_path = dir.join(DESKTOP_CONFIG_FILE);
    if !config_path.exists() {
        return Ok(None);
    }
    let raw = super::read_small_text(&config_path, MAX_DESKTOP_CONFIG_BYTES, "Claude Desktop config")?;
    let config: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("parse Claude Desktop config: {e}"))?;
    let encoded_caches: Vec<&str> = [DESKTOP_CACHE_V2, DESKTOP_CACHE_LEGACY]
        .into_iter()
        .filter_map(|cache_key| config.get(cache_key).and_then(Value::as_str))
        .collect();
    if encoded_caches.is_empty() {
        return Ok(None);
    }
    let key = super::chromium::os_crypt_key(dir)
        .map_err(|e| format!("Claude Desktop credential key: {e}"))?;
    let mut entries = Vec::new();
    let mut first_error = None;
    let mut decoded = 0usize;
    for encoded in encoded_caches {
        match decrypt_desktop_cache(encoded, &key) {
            Ok(doc) => {
                decoded += 1;
                entries.extend(parse_desktop_entries(&doc));
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(e);
                }
            }
        }
    }
    if decoded == 0 {
        return Err(first_error.unwrap_or_else(|| "Claude Desktop token cache unreadable".into()));
    }
    Ok(Some(DesktopStore {
        dir: dir.to_path_buf(),
        entries,
    }))
}

/// Higher wins: a usable access token beats refresh-only, and Claude
/// Desktop's own usage read prefers the Claude Code OAuth client entry.
fn desktop_entry_rank(entry: &DesktopEntry, now_ms: i64) -> (u8, u8, i64) {
    let token_usable = !entry.token.is_empty() && entry.expires_at > now_ms + TOKEN_EXPIRY_MARGIN_MS;
    let refreshable = !entry.refresh_token.is_empty();
    let availability = if token_usable {
        3
    } else if refreshable {
        2
    } else if !entry.token.is_empty() {
        1
    } else {
        0
    };
    let claude_code_client = u8::from(entry.parts.client_id == CLIENT_ID);
    (availability, claude_code_client, entry.expires_at)
}

fn select_desktop_entry<'a>(
    entries: &'a [DesktopEntry],
    account_uuid: Option<&str>,
    now_ms: i64,
) -> Option<&'a DesktopEntry> {
    entries
        .iter()
        .filter(|entry| desktop_entry_targets_vendor(&entry.parts))
        .filter(|entry| {
            account_uuid.map_or(true, |uuid| entry.parts.account_uuid.eq_ignore_ascii_case(uuid))
        })
        .max_by_key(|entry| desktop_entry_rank(entry, now_ms))
}

struct DesktopCredential {
    dir: PathBuf,
    entry_key: String,
    client_id: String,
    access: String,
    refresh: String,
    expires_at: i64,
    plan: Option<String>,
}

fn desktop_credential_at(
    dir: &Path,
    account_uuid: Option<&str>,
    now_ms: i64,
) -> Result<Option<DesktopCredential>, String> {
    let Some(store) = load_desktop_store(dir)? else {
        return Ok(None);
    };
    let Some(entry) = select_desktop_entry(&store.entries, account_uuid, now_ms) else {
        return Ok(None);
    };
    Ok(Some(DesktopCredential {
        dir: store.dir,
        entry_key: entry.entry_key.clone(),
        client_id: entry.parts.client_id.clone(),
        access: entry.token.clone(),
        refresh: entry.refresh_token.clone(),
        expires_at: entry.expires_at,
        plan: entry.subscription_type.clone(),
    }))
}

fn update_refreshed_cache_doc(
    doc: &mut Value,
    entry_key: &str,
    access: &str,
    refresh: &str,
    expires_at: i64,
) -> bool {
    let Some(entry) = doc
        .as_object_mut()
        .and_then(|map| map.get_mut(entry_key))
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    entry.insert("token".into(), Value::from(access));
    entry.insert("refreshToken".into(), Value::from(refresh));
    entry.insert("expiresAt".into(), Value::from(expires_at));
    true
}

fn persist_desktop_refresh(
    cred: &DesktopCredential,
    access: &str,
    refresh: &str,
    expires_at: i64,
) -> Result<(), String> {
    let path = cred.dir.join(DESKTOP_CONFIG_FILE);
    let raw = super::read_small_text(&path, MAX_DESKTOP_CONFIG_BYTES, "Claude Desktop config")?;
    let mut config: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("parse Claude Desktop config: {e}"))?;
    let key = super::chromium::os_crypt_key(&cred.dir)
        .map_err(|e| format!("Claude Desktop credential key: {e}"))?;
    let mut changed = false;
    // Both caches can hold the same entry; update whichever ones have it so
    // neither reader keeps a rotated (now dead) refresh token.
    for cache_key in [DESKTOP_CACHE_V2, DESKTOP_CACHE_LEGACY] {
        let Some(encoded) = config
            .get(cache_key)
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(mut doc) = decrypt_desktop_cache(&encoded, &key) else {
            continue;
        };
        if !update_refreshed_cache_doc(&mut doc, &cred.entry_key, access, refresh, expires_at) {
            continue;
        }
        let encoded = encrypt_desktop_cache(&doc, &key)?;
        if let Some(map) = config.as_object_mut() {
            map.insert(cache_key.to_string(), Value::from(encoded));
            changed = true;
        }
    }
    if !changed {
        return Err("Claude Desktop token cache entry disappeared while saving refreshed token".into());
    }
    let _ = std::fs::copy(&path, path.with_extension("json.pane-bak"));
    crate::state_file::write_json_atomic(
        &path,
        serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?,
    )
}

fn desktop_accounts_from_entries(
    dir: &Path,
    entries: &[DesktopEntry],
    known_cli: &[(String, Option<String>)],
    now_ms: i64,
) -> Vec<ClaudeDesktopAccount> {
    let mut uuids: Vec<String> = entries
        .iter()
        .filter(|entry| desktop_entry_targets_vendor(&entry.parts))
        .filter(|entry| {
            !known_cli
                .iter()
                .any(|(uuid, _)| uuid.eq_ignore_ascii_case(&entry.parts.account_uuid))
        })
        .map(|entry| entry.parts.account_uuid.clone())
        .collect();
    uuids.sort();
    uuids.dedup();
    let mut out = Vec::new();
    for uuid in uuids {
        if select_desktop_entry(entries, Some(&uuid), now_ms).is_none() {
            continue;
        }
        let hash8: String = uuid.chars().filter(|c| *c != '-').take(8).collect();
        out.push(ClaudeDesktopAccount {
            id: format!("claude@{hash8}"),
            name: format!("Claude Desktop @{hash8}"),
            dir: dir.to_path_buf(),
            account_uuid: uuid,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn known_cli_identities() -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    if let Some(identity) = dir_identity(&default_dir()) {
        out.push(identity);
    }
    for account in discover_extra_accounts() {
        if !out
            .iter()
            .any(|(uuid, _)| uuid.eq_ignore_ascii_case(&account.uuid))
        {
            out.push((account.uuid, None));
        }
    }
    out
}

/// Claude Desktop sign-ins whose account is not already covered by a Claude
/// Code config dir. The same Anthropic account in both apps stays one card
/// (the Claude Code card falls back to the Desktop token when needed).
pub fn discover_desktop_accounts() -> Vec<ClaudeDesktopAccount> {
    discover_desktop_accounts_at(
        &desktop_dir(),
        &known_cli_identities(),
        Utc::now().timestamp_millis(),
    )
}

pub(crate) fn discover_desktop_accounts_at(
    dir: &Path,
    known_cli: &[(String, Option<String>)],
    now_ms: i64,
) -> Vec<ClaudeDesktopAccount> {
    let Ok(Some(store)) = load_desktop_store(dir) else {
        return Vec::new();
    };
    desktop_accounts_from_entries(&store.dir, &store.entries, known_cli, now_ms)
}

fn desktop_has_sign_in() -> bool {
    load_desktop_store(&desktop_dir()).is_ok_and(|store| {
        store.is_some_and(|store| {
            store
                .entries
                .iter()
                .any(|entry| desktop_entry_targets_vendor(&entry.parts))
        })
    })
}

/// The default login's account identity, for the snapshot-cache stamp: a
/// different account signing into the default dir between launches must
/// not be served the previous account's cached card.
pub fn default_identity() -> Option<String> {
    dir_identity(&default_dir()).map(|(uuid, _)| uuid)
}

fn default_account_label_at(dir: &Path) -> String {
    dir_identity(dir)
        .and_then(|(_, label)| label)
        .map(|label| format!("Claude — {label}"))
        .unwrap_or_else(|| NAME.to_string())
}

fn default_account_present_at(dir: &Path) -> bool {
    dir.join(".credentials.json").exists()
}

/// Claude cards are backed by external Claude Code config dirs and Claude
/// Desktop's token cache — Pane never owns those credentials. Archiving hides
/// the card (stopping polling) through a tombstone in the shared external
/// archive store; the credential files stay untouched, so restore only has to
/// drop the tombstone.
pub fn is_family(id: &str) -> bool {
    id == ID
}

/// Claude's default login keeps the bare `claude` card id forever.
pub fn is_default_card(card_id: &str) -> bool {
    card_id == ID
}

/// Claude cards discovered from local credential files share the family id
/// or the `claude@<hash8>` lane.
pub fn is_card_id(card_id: &str) -> bool {
    card_id == ID || card_id.starts_with("claude@")
}

pub fn archived_ids_from(base: &Path) -> std::collections::HashSet<String> {
    crate::accounts::load_archived_external_from(base)
        .into_iter()
        .filter(|row| row.provider == ID)
        .map(|row| row.card_id)
        .collect()
}

pub fn archived_ids() -> std::collections::HashSet<String> {
    archived_ids_from(&super::config_dir())
}

pub fn is_archived(id: &str) -> bool {
    archived_ids().contains(id)
}

fn archive_payload_from(
    id: &str,
    default_present: bool,
    default_label: String,
    extra: &[ClaudeAccount],
    desktop: &[ClaudeDesktopAccount],
) -> Option<(String, Value)> {
    if id == ID {
        return default_present.then(|| {
            (
                default_label.clone(),
                json!({ "kind": "default", "id": ID, "label": default_label }),
            )
        });
    }
    if let Some(acct) = extra.iter().find(|acct| acct.id == id) {
        return Some((
            acct.name.clone(),
            json!({
                "kind": "config_dir",
                "id": id,
                "label": acct.name,
                "dir": acct.dir.to_string_lossy(),
                "uuid": acct.uuid,
            }),
        ));
    }
    if let Some(acct) = desktop.iter().find(|acct| acct.id == id) {
        return Some((
            acct.name.clone(),
            json!({
                "kind": "desktop",
                "id": id,
                "label": acct.name,
                "dir": acct.dir.to_string_lossy(),
                "uuid": acct.account_uuid,
            }),
        ));
    }
    None
}

pub fn archive_account_from(base: &Path, id: &str) -> Result<(), String> {
    let dir = default_dir();
    let extra = discover_extra_accounts();
    let desktop = discover_desktop_accounts();
    let (label, payload) = archive_payload_from(
        id,
        default_account_present_at(&dir),
        default_account_label_at(&dir),
        &extra,
        &desktop,
    )
    .ok_or_else(|| format!("no claude account {id}"))?;
    crate::accounts::archive_external_with(
        base,
        crate::accounts::ArchivedExternalAccount {
            provider: ID.into(),
            card_id: id.into(),
            label,
            archived_at: chrono::Utc::now().timestamp_millis(),
            payload,
        },
        || Ok(()),
    )
}

pub fn restore_account_from(base: &Path, id: &str) -> Result<(), String> {
    let exists = crate::accounts::load_archived_external_from(base)
        .iter()
        .any(|row| row.provider == ID && row.card_id == id);
    if !exists {
        return Err(format!("no archived claude account {id}"));
    }
    crate::accounts::remove_archived_external_from(base, id)
}

fn listed_accounts_from(
    default_present: bool,
    default_label: &str,
    extra: &[ClaudeAccount],
    desktop: &[ClaudeDesktopAccount],
    archived: &std::collections::HashSet<String>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if default_present && !archived.contains(ID) {
        out.push((ID.to_string(), default_label.to_string()));
    }
    for acct in extra {
        if !archived.contains(&acct.id) {
            out.push((acct.id.clone(), acct.name.clone()));
        }
    }
    for acct in desktop {
        if !archived.contains(&acct.id) {
            out.push((acct.id.clone(), acct.name.clone()));
        }
    }
    out
}

/// Active (non-archived) Claude cards as `(card_id, label)` for Settings →
/// Keys & quota. Never returns token material.
pub fn active_cards() -> Vec<(String, String)> {
    let dir = default_dir();
    listed_accounts_from(
        default_account_present_at(&dir),
        &default_account_label_at(&dir),
        &discover_extra_accounts(),
        &discover_desktop_accounts(),
        &archived_ids(),
    )
}

/// Pure local probe for the Customize gear panel (existence only, no
/// network): which Claude Code / Claude Desktop sign-in this machine has.
pub fn local_credential_hint() -> Option<String> {
    if default_dir().join(".credentials.json").exists() {
        return Some("Claude Code sign-in (default profile)".into());
    }
    if !discover_extra_accounts().is_empty() {
        return Some("Claude Code sign-in (extra config dir)".into());
    }
    if desktop_has_sign_in() {
        return Some("Claude Desktop sign-in".into());
    }
    None
}

pub async fn snapshot() -> Snapshot {
    snapshot_at(default_dir(), ID.to_string(), NAME.to_string()).await
}

/// Snapshot for one account's config dir — the default card and every
/// discovered extra account run the exact same flow, only the paths and
/// the card identity differ.
pub async fn snapshot_at(dir: PathBuf, id: String, name: String) -> Snapshot {
    match fetch(&dir, &id, &name).await {
        Ok(s) => s,
        Err(e) => Snapshot::error(&id, &name, e),
    }
}

/// Snapshot for a Claude Desktop login that has no Claude Code config dir.
pub async fn snapshot_desktop_at(
    dir: PathBuf,
    id: String,
    name: String,
    account_uuid: String,
) -> Snapshot {
    match fetch_desktop(&dir, &account_uuid, &id, &name).await {
        Ok(s) => s,
        Err(e) => Snapshot::error(&id, &name, e),
    }
}

struct CliCredential {
    path: PathBuf,
    raw: String,
    doc: Value,
    access: String,
    refresh: String,
    expires_at: i64,
    plan: Option<String>,
}

fn read_cli_credential(dir: &Path) -> Result<Option<CliCredential>, String> {
    let path = dir.join(".credentials.json");
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("read credentials: {e}"))?;
    let doc: Value = serde_json::from_str(&raw).map_err(|e| format!("parse credentials: {e}"))?;
    let oauth = doc
        .get("claudeAiOauth")
        .cloned()
        .ok_or("credentials file has no claudeAiOauth entry")?;
    Ok(Some(CliCredential {
        path,
        raw,
        access: oauth
            .get("accessToken")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        refresh: oauth
            .get("refreshToken")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        expires_at: oauth.get("expiresAt").and_then(Value::as_i64).unwrap_or(0),
        plan: oauth
            .get("subscriptionType")
            .and_then(Value::as_str)
            .map(str::to_string),
        doc,
    }))
}

fn cli_usable(cred: &CliCredential, now_ms: i64) -> bool {
    (!cred.access.is_empty() && cred.expires_at > now_ms + TOKEN_EXPIRY_MARGIN_MS)
        || !cred.refresh.is_empty()
}

async fn refresh_cli_credential(cred: &mut CliCredential, now_ms: i64) -> Result<(), String> {
    if !cred.access.is_empty() && cred.expires_at > now_ms + TOKEN_EXPIRY_MARGIN_MS {
        return Ok(());
    }
    if cred.refresh.is_empty() {
        return Err("token expired and no refresh token present — run `claude` and log in again".into());
    }
    let resp = http_no_redirect()
        .post(OAUTH_TOKEN_URL)
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": cred.refresh,
            "client_id": CLIENT_ID,
        }))
        .send()
        .await
        .map_err(|e| format!("token refresh: {}", super::error_chain(&e)))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        // A rejected refresh token isn't transient: another app (Claude
        // Code itself, or a second machine) rotated it and this copy is
        // dead. Only a fresh CLI sign-in mints a working pair — say so
        // instead of leaving a bare HTTP code on the card.
        if body.contains("invalid_grant") {
            return Err(
                "Claude sign-in was rotated by another app — run `claude` in a terminal once and Pane recovers automatically"
                    .into(),
            );
        }
        return Err(format!("token refresh failed: HTTP {status}"));
    }
    let tok: Value = resp.json().await.map_err(|e| format!("token refresh parse: {e}"))?;
    let new_access = tok
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or("refresh response missing access_token")?
        .to_string();
    let new_refresh = tok
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or(&cred.refresh)
        .to_string();
    let expires_in = tok.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
    let new_expires_at = now_ms + expires_in * 1000;

    cred.access = new_access.clone();
    cred.refresh = new_refresh.clone();
    cred.expires_at = new_expires_at;

    // Refresh tokens rotate on use — write the new pair back so Claude Code
    // itself stays logged in.
    if let Some(entry) = cred.doc.get_mut("claudeAiOauth").filter(|v| v.is_object()) {
        entry["accessToken"] = Value::from(new_access);
        entry["refreshToken"] = Value::from(new_refresh);
        entry["expiresAt"] = Value::from(new_expires_at);
        // Keep a copy of the CLI's own file before touching it, so a bad
        // write can never cost the user their login.
        let _ = std::fs::copy(&cred.path, cred.path.with_extension("json.pane-bak"));
        crate::state_file::write_json_atomic(
            &cred.path,
            serde_json::to_string_pretty(&cred.doc).unwrap_or_else(|_| cred.raw.clone()),
        )
        .map_err(|e| format!("write refreshed credentials: {e}"))?;
    }
    Ok(())
}

async fn refresh_desktop_credential(cred: &mut DesktopCredential, now_ms: i64) -> Result<(), String> {
    if !cred.access.is_empty() && cred.expires_at > now_ms + TOKEN_EXPIRY_MARGIN_MS {
        return Ok(());
    }
    if cred.refresh.is_empty() {
        return Err(
            "Claude Desktop token expired and no refresh token present — open Claude and sign in again"
                .into(),
        );
    }
    let resp = http_no_redirect()
        .post(OAUTH_TOKEN_URL)
        .json(&json!({
            "grant_type": "refresh_token",
            "refresh_token": cred.refresh,
            "client_id": cred.client_id,
        }))
        .send()
        .await
        .map_err(|e| format!("Claude Desktop token refresh: {}", super::error_chain(&e)))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if body.contains("invalid_grant") {
            return Err(
                "Claude Desktop sign-in was rotated or revoked — open Claude and sign in again".into(),
            );
        }
        return Err(format!("Claude Desktop token refresh failed: HTTP {status}"));
    }
    let tok: Value = resp
        .json()
        .await
        .map_err(|e| format!("Claude Desktop token refresh parse: {e}"))?;
    let new_access = tok
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or("Claude Desktop refresh response missing access_token")?
        .to_string();
    let new_refresh = tok
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| cred.refresh.clone());
    let expires_in = tok.get("expires_in").and_then(Value::as_i64).unwrap_or(3600);
    let new_expires_at = now_ms + expires_in * 1000;
    persist_desktop_refresh(cred, &new_access, &new_refresh, new_expires_at)?;
    cred.access = new_access;
    cred.refresh = new_refresh;
    cred.expires_at = new_expires_at;
    Ok(())
}

async fn fetch_desktop_usage(
    mut cred: DesktopCredential,
    id: &str,
    name: &str,
    now_ms: i64,
) -> Result<Snapshot, String> {
    refresh_desktop_credential(&mut cred, now_ms).await?;
    fetch_usage(&cred.access, id, name, cred.plan).await
}

async fn fetch_desktop(
    dir: &Path,
    account_uuid: &str,
    id: &str,
    name: &str,
) -> Result<Snapshot, String> {
    let now_ms = Utc::now().timestamp_millis();
    let Some(cred) = desktop_credential_at(dir, Some(account_uuid), now_ms)? else {
        return Ok(Snapshot::no_credentials(
            id,
            name,
            "Claude Desktop sign-in not found or no usable token — sign in to Claude Desktop and retry.",
        ));
    };
    fetch_desktop_usage(cred, id, name, now_ms).await
}

async fn fetch(dir: &std::path::Path, id: &str, name: &str) -> Result<Snapshot, String> {
    let now_ms = Utc::now().timestamp_millis();
    let mut cli = read_cli_credential(dir)?;
    // Prefer a usable Claude Code login. When it is missing or empty (a
    // common state after Claude Desktop rotates the shared sign-in), fall
    // back to the Claude Desktop token cache for the SAME account.
    if cli.as_ref().is_some_and(|cred| cli_usable(cred, now_ms)) {
        let mut cred = cli.take().expect("checked above");
        refresh_cli_credential(&mut cred, now_ms).await?;
        return fetch_usage(&cred.access, id, name, cred.plan).await;
    }
    let identity = dir_identity(dir).map(|(uuid, _)| uuid);
    match desktop_credential_at(&desktop_dir(), identity.as_deref(), now_ms) {
        Ok(Some(cred)) => return fetch_desktop_usage(cred, id, name, now_ms).await,
        Ok(None) => {}
        Err(e) => return Err(e),
    }
    let Some(mut cred) = cli else {
        return Ok(Snapshot::no_credentials(
            id,
            name,
            "Claude Code sign-in not found. Run `claude` in a terminal and log in.",
        ));
    };
    refresh_cli_credential(&mut cred, now_ms).await?;
    fetch_usage(&cred.access, id, name, cred.plan).await
}

async fn fetch_usage(
    access: &str,
    id: &str,
    name: &str,
    plan: Option<String>,
) -> Result<Snapshot, String> {
    let resp = http_no_redirect()
        .get(USAGE_URL)
        .bearer_auth(access)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
        .map_err(|e| format!("usage request: {}", super::error_chain(&e)))?;
    if !resp.status().is_success() {
        // Anthropic's 429s state how long the cooldown runs (a plan change
        // can trigger a ~25-minute one); carry it so the fetch guard can
        // bench for exactly that long instead of knocking every 5 minutes.
        if resp.status().as_u16() == 429 {
            if let Some(secs) = crate::providers::retry_after_secs(
                resp.headers(),
                chrono::Utc::now().timestamp_millis(),
            ) {
                return Err(format!(
                    "usage endpoint: HTTP 429 (retry_after_s={secs})"
                ));
            }
        }
        return Err(format!(
            "usage endpoint: HTTP {}{}",
            resp.status(),
            super::retry_hint(&resp)
        ));
    }
    let usage: Value = resp.json().await.map_err(|e| format!("usage parse: {e}"))?;
    let metrics = metrics_from_usage(&usage, Utc::now().timestamp_millis());
    if metrics.is_empty() {
        return Err("usage response had no recognizable limit windows".into());
    }
    Ok(Snapshot::ok(id, name, plan, metrics))
}

fn metrics_from_usage(usage: &Value, now_ms: i64) -> Vec<Metric> {
    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 86_400_000;
    let mut metrics = Vec::new();
    push_window(&mut metrics, usage.get("five_hour"), "Session", 5 * HOUR, now_ms);
    push_window(&mut metrics, usage.get("seven_day"), "Weekly", 7 * DAY, now_ms);
    push_window(&mut metrics, usage.get("seven_day_sonnet"), "Sonnet weekly", 7 * DAY, now_ms);
    push_window(&mut metrics, usage.get("seven_day_opus"), "Opus weekly", 7 * DAY, now_ms);

    // Newer per-model weeklies (Fable era) live in a `limits` array instead of
    // legacy `seven_day_<model>` keys. Add any we don't already show.
    for entry in usage.get("limits").and_then(Value::as_array).unwrap_or(&vec![]) {
        if entry.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        let Some(name) = entry.pointer("/scope/model/display_name").and_then(Value::as_str) else {
            continue;
        };
        let label = format!("{name} weekly");
        if metrics.iter().any(|m| m.label == label) {
            continue;
        }
        let percent = entry
            .get("percent")
            .and_then(Value::as_f64)
            .and_then(normalize_utilization);
        let resets_at = parse_reset(entry.get("resets_at"));
        metrics.push(window_metric(&label, percent, resets_at, 7 * DAY, now_ms));
    }

    // Extra Usage: pay-as-you-go overage spend, in cents. Bounded meter when
    // a monthly cap is set, plain dollars when uncapped, absent when unused.
    if let Some(extra) = usage.get("extra_usage") {
        let enabled = extra.get("is_enabled").and_then(Value::as_bool).unwrap_or(false);
        let used_cents = extra.get("used_credits").and_then(Value::as_f64);
        if enabled {
            if let Some(used_cents) = used_cents {
                let used = (used_cents.round()) / 100.0;
                let cap = extra
                    .get("monthly_limit")
                    .and_then(Value::as_f64)
                    .map(|c| c.round() / 100.0)
                    .filter(|c| *c > 0.0);
                if let Some(cap) = cap {
                    metrics.push(Metric::progress(
                        "Extra usage",
                        (used / cap * 100.0).clamp(0.0, 100.0),
                        Some(format!("${used:.2} of ${cap:.2} limit")),
                    ).with_reset(parse_reset(extra.get("resets_at")), Some(30 * DAY)));
                } else if used > 0.0 {
                    metrics.push(Metric::text("Extra usage", format!("${used:.2} spent")));
                }
            }
        }
    }
    metrics
}

/// `resets_at` arrives as ISO-8601 or epoch (seconds when < 1e10, else ms).
fn parse_reset(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::String(s) => DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp_millis()),
        Value::Number(n) => {
            let n = n.as_f64()?;
            Some(if n.abs() < 1e10 { (n * 1000.0) as i64 } else { n as i64 })
        }
        _ => None,
    }
}

/// Claude's utilization is a 0–100 percent. The (0,1) open interval is the
/// only legacy fraction shape still accepted (1.0 stays 1%, not 100%);
/// negative, non-finite and >101 values are leaks, not "100% used".
pub(crate) fn normalize_utilization(raw: f64) -> Option<f64> {
    if !raw.is_finite() || raw < 0.0 || raw > 101.0 {
        return None;
    }
    if raw > 0.0 && raw < 1.0 {
        return Some(raw * 100.0);
    }
    Some(raw)
}

fn window_metric(
    label: &str,
    usage: Option<f64>,
    resets_at: Option<i64>,
    period_ms: i64,
    now_ms: i64,
) -> Metric {
    match usage {
        None => Metric::text(label, "Usage unavailable".into()),
        Some(_) if resets_at.is_some_and(|at| at <= now_ms) => {
            Metric::text(label, "Window expired — awaiting refresh".into())
        }
        Some(used) => Metric::progress(label, used, None).with_reset(resets_at, Some(period_ms)),
    }
}

fn push_window(
    metrics: &mut Vec<Metric>,
    node: Option<&Value>,
    label: &str,
    period_ms: i64,
    now_ms: i64,
) {
    let Some(node) = node else { return };
    let used = node
        .get("utilization")
        .and_then(Value::as_f64)
        .and_then(normalize_utilization);
    let resets_at = parse_reset(node.get("resets_at"));
    metrics.push(window_metric(label, used, resets_at, period_ms, now_ms));
}

#[cfg(test)]
mod window_tests {
    use super::{normalize_utilization, parse_reset, window_metric};
    use crate::providers::Metric;
    use serde_json::json;

    #[test]
    fn utilization_normalization_rejects_leaks_and_accepts_both_contracts() {
        assert_eq!(normalize_utilization(0.0), Some(0.0));
        assert_eq!(normalize_utilization(0.5), Some(50.0));
        assert_eq!(normalize_utilization(1.0), Some(1.0));
        assert_eq!(normalize_utilization(42.5), Some(42.5));
        assert_eq!(normalize_utilization(101.0), Some(101.0));
        assert_eq!(normalize_utilization(101.5), None);
        assert_eq!(normalize_utilization(-1.0), None);
        assert_eq!(normalize_utilization(f64::NAN), None);
        assert_eq!(normalize_utilization(f64::INFINITY), None);
    }

    #[test]
    fn expired_and_invalid_windows_become_text_not_fake_percentages() {
        let expired = window_metric("Weekly", Some(42.0), Some(1_000), 7, 2_000);
        assert_eq!(expired.kind, "text");
        assert_eq!(expired.value.as_deref(), Some("Window expired — awaiting refresh"));
        let invalid = window_metric("Weekly", None, None, 7, 2_000);
        assert_eq!(invalid.kind, "text");
        assert_eq!(invalid.value.as_deref(), Some("Usage unavailable"));
        let live = window_metric("Weekly", Some(42.0), Some(9_000), 7, 2_000);
        assert_eq!(live.kind, "progress");
        assert_eq!(live.used_percent, Some(42.0));
    }

    #[test]
    fn parse_reset_accepts_iso_seconds_and_milliseconds() {
        assert_eq!(parse_reset(Some(&json!("1970-01-01T00:00:02Z"))), Some(2_000));
        assert_eq!(parse_reset(Some(&json!(2))), Some(2_000));
        // Values below 1e10 are epoch seconds; a real millisecond timestamp
        // (>= 1e10) is passed through unchanged.
        assert_eq!(parse_reset(Some(&json!(42_000_000_000i64))), Some(42_000_000_000));
        assert_eq!(parse_reset(None), None);
    }
}

#[cfg(test)]
mod desktop_tests {
    use super::*;
    use serde_json::json;

    const UUID_A: &str = "fb243c48-a8aa-493d-b042-a3d88971e43a";
    const UUID_B: &str = "11112222-3333-4444-5555-666677778888";
    const DESKTOP_CLIENT: &str = "a473d7bb-17ac-43a7-abc0-a1343d7c2805";
    const PROFILE_SCOPE: &str = "user:inference user:file_upload user:profile";

    fn cache_key(uuid: &str, client: &str, scope: &str) -> String {
        format!("acct:{uuid}|{client}:org-uuid:https://api.anthropic.com:{scope}")
    }

    fn entry_doc(entries: &[(&str, &str, i64, &str)]) -> Value {
        let mut map = serde_json::Map::new();
        for (key, token, expires_at, refresh) in entries {
            map.insert(
                (*key).to_string(),
                json!({
                    "token": token,
                    "refreshToken": refresh,
                    "expiresAt": expires_at,
                    "subscriptionType": "max",
                    "rateLimitTier": "default_claude_max_20x",
                }),
            );
        }
        Value::Object(map)
    }

    #[test]
    fn desktop_key_parsing_splits_host_with_scheme() {
        let key = cache_key(
            UUID_A,
            CLIENT_ID,
            "user:inference user:file_upload user:profile user:sessions:claude_code",
        );
        let parts = parse_desktop_key(&key).expect("valid key");
        assert_eq!(parts.account_uuid, UUID_A);
        assert_eq!(parts.client_id, CLIENT_ID);
        assert_eq!(parts.api_host, "https://api.anthropic.com");
        assert_eq!(
            parts.scope,
            "user:inference user:file_upload user:profile user:sessions:claude_code"
        );
        assert!(desktop_entry_targets_vendor(&parts));

        assert!(parse_desktop_key("not-an-account-key").is_none());
        assert!(parse_desktop_key("acct:|client:org:https://api.anthropic.com:user:profile").is_none());
        assert!(parse_desktop_key("acct:u|client:org:https://api.anthropic.com").is_none());
    }

    #[test]
    fn desktop_entry_filter_rejects_foreign_host_and_missing_profile_scope() {
        let doc = entry_doc(&[
            (&cache_key(UUID_A, CLIENT_ID, PROFILE_SCOPE), "valid", 9_000_000, "r1"),
            (
                &format!("acct:{UUID_A}|c:org:https://evil.example:{PROFILE_SCOPE}"),
                "foreign",
                9_000_000,
                "r2",
            ),
            (
                &format!("acct:{UUID_A}|c:org:http://api.anthropic.com:{PROFILE_SCOPE}"),
                "plain-http",
                9_000_000,
                "r3",
            ),
            (
                &cache_key(UUID_A, CLIENT_ID, "user:inference user:office"),
                "office-only",
                9_000_000,
                "r4",
            ),
        ]);
        let entries = parse_desktop_entries(&doc);
        let picked = select_desktop_entry(&entries, Some(UUID_A), 1_000).expect("vendor entry");
        assert_eq!(picked.token, "valid");

        let only_foreign = entry_doc(&[(
            &format!("acct:{UUID_B}|c:org:https://evil.example:{PROFILE_SCOPE}"),
            "foreign",
            9_000_000,
            "r",
        )]);
        let entries = parse_desktop_entries(&only_foreign);
        assert!(select_desktop_entry(&entries, Some(UUID_B), 1_000).is_none());
    }

    #[test]
    fn desktop_selection_prefers_a_usable_claude_code_token() {
        let now = 1_000_000;
        let valid = now + 3_600_000;
        let doc = entry_doc(&[
            (&cache_key(UUID_A, DESKTOP_CLIENT, PROFILE_SCOPE), "desktop-valid", valid, "r-d"),
            (&cache_key(UUID_A, CLIENT_ID, PROFILE_SCOPE), "expired-with-refresh", 1, "r-a"),
            (&cache_key(UUID_A, CLIENT_ID, PROFILE_SCOPE), "claude-code-valid", valid - 1, "r-b"),
        ]);
        let entries = parse_desktop_entries(&doc);
        let picked = select_desktop_entry(&entries, Some(UUID_A), now).expect("selected");
        assert_eq!(picked.token, "claude-code-valid");

        // Without a valid token, a refreshable expired entry is still usable.
        let refresh_only = entry_doc(&[
            (&cache_key(UUID_A, DESKTOP_CLIENT, PROFILE_SCOPE), "desktop-expired", 1, "r-d"),
            (&cache_key(UUID_A, CLIENT_ID, PROFILE_SCOPE), "code-expired", 2, "r-c"),
        ]);
        let entries = parse_desktop_entries(&refresh_only);
        let picked = select_desktop_entry(&entries, Some(UUID_A), now).expect("selected");
        assert_eq!(picked.refresh_token, "r-c");

        // Account filter is strict — another account's entry is never borrowed.
        assert!(select_desktop_entry(&entries, Some(UUID_B), now).is_none());
    }

    #[test]
    fn desktop_cache_encrypt_decrypt_roundtrip_and_refresh_writeback() {
        let key = [7u8; 32];
        let key_name = cache_key(
            UUID_A,
            CLIENT_ID,
            "user:inference user:file_upload user:profile user:sessions:claude_code",
        );
        let doc = entry_doc(&[(&key_name, "old-access", 10, "old-refresh")]);
        let encoded = encrypt_desktop_cache_with_nonce(&doc, &key, &[9u8; 12]).expect("encrypt");
        let decoded = decrypt_desktop_cache(&encoded, &key).expect("decrypt");
        assert_eq!(decoded, doc);

        // Wrong key or tampered blob fails closed instead of returning junk.
        assert!(decrypt_desktop_cache(&encoded, &[8u8; 32]).is_err());
        let mut raw = base64::engine::general_purpose::STANDARD.decode(&encoded).unwrap();
        let last = raw.last_mut().unwrap();
        *last ^= 1;
        let tampered = base64::engine::general_purpose::STANDARD.encode(raw);
        assert!(decrypt_desktop_cache(&tampered, &key).is_err());

        let mut updated = decoded;
        assert!(update_refreshed_cache_doc(
            &mut updated,
            &key_name,
            "new-access",
            "new-refresh",
            99
        ));
        assert!(!update_refreshed_cache_doc(&mut updated, "missing", "a", "r", 1));
        let reencoded = encrypt_desktop_cache_with_nonce(&updated, &key, &[10u8; 12]).unwrap();
        let roundtrip = decrypt_desktop_cache(&reencoded, &key).unwrap();
        assert_eq!(roundtrip[&key_name]["token"], "new-access");
        assert_eq!(roundtrip[&key_name]["refreshToken"], "new-refresh");
        assert_eq!(roundtrip[&key_name]["expiresAt"], 99);
    }

    #[test]
    fn desktop_account_discovery_dedups_known_cli_and_isolates_other_accounts() {
        let now = 1_000_000;
        let doc = entry_doc(&[
            (&cache_key(UUID_A, CLIENT_ID, PROFILE_SCOPE), "a", now + 60_000, "ra"),
            (&cache_key(UUID_B, DESKTOP_CLIENT, PROFILE_SCOPE), "b", now + 60_000, "rb"),
        ]);
        let entries = parse_desktop_entries(&doc);
        let dir = Path::new("synthetic-desktop");
        let known = vec![(UUID_A.to_string(), Some("CLI label".to_string()))];
        let accounts = desktop_accounts_from_entries(dir, &entries, &known, now);
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].account_uuid, UUID_B);
        assert_eq!(accounts[0].id, "claude@11112222");
        assert_eq!(accounts[0].name, "Claude Desktop @11112222");
        assert_eq!(accounts[0].dir, dir);

        let both = desktop_accounts_from_entries(dir, &entries, &[], now);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].id, "claude@11112222");
        assert_eq!(both[1].id, "claude@fb243c48");
    }

    #[test]
    fn metrics_from_usage_parses_windows_limits_and_extra_usage() {
        let now = 1_800_000_000_000;
        let usage = json!({
            "five_hour": {"utilization": 42.0, "resets_at": "2027-01-15T12:00:00Z"},
            "seven_day": {"utilization": 12.0, "resets_at": "2027-01-20T12:00:00Z"},
            "limits": [{
                "kind": "weekly_scoped",
                "percent": 30.0,
                "resets_at": "2027-01-20T12:00:00Z",
                "scope": {"model": {"display_name": "Fable"}}
            }],
            "extra_usage": {
                "is_enabled": true,
                "used_credits": 500,
                "monthly_limit": 2000,
                "resets_at": "2027-02-01T00:00:00Z"
            }
        });
        let metrics = metrics_from_usage(&usage, now);
        let labels: Vec<&str> = metrics.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels, vec!["Session", "Weekly", "Fable weekly", "Extra usage"]);
        assert_eq!(metrics[0].used_percent, Some(42.0));
        assert_eq!(metrics[2].used_percent, Some(30.0));
        assert_eq!(metrics[3].detail.as_deref(), Some("$5.00 of $20.00 limit"));
        assert_eq!(metrics[0].period_ms, Some(5 * 3_600_000));
    }
}
