//! Auth center (panel window, M3): grouped account rows for the
//! authorization page. Read-only assembly over the existing credential
//! stores — antigravity slots, cursor accounts, and the Pane-managed login
//! stores of codex/copilot/grok (every completed sign-in is one account
//! row; the legacy single OAuth slots import lazily). Storage logic stays
//! in the owning modules; this file only shapes what they already load.
//!
//! Kept free of Tauri types so the parse-tests harness compiles it via
//! #[path], same convention as accounts.rs.

use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;

use crate::{antigravity_accounts, cursor_accounts};

/// The families the auth center groups, in display order. "grok" is the
/// xAI family id (its device-code flow lives in oauth.rs under that name).
pub const AUTH_FAMILIES: [&str; 18] = [
    "antigravity", "codebuddy", "codebuddycn", "codex", "copilot", "cursor", "grok", "kiro", "qoder",
    "trae", "windsurf", "workbuddy", "workbuddyai", "zed", "tokenrhythm", "xfyun", "xfyun-speech", "opendesign",
];

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AuthAccountRow {
    /// The card id this account publishes under (family@<fingerprint> for
    /// parallel accounts, the bare family id for an OAuth login) — the id
    /// its usage snapshot is cached against.
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Provider-issued identifier for joining the two sources. Never sent to the UI.
    #[serde(skip)]
    account_id: Option<String>,
    /// Quota card used when this managed account is also signed into the official client.
    #[serde(rename = "localCardId", skip_serializing_if = "Option::is_none")]
    pub local_card_id: Option<String>,
    #[serde(rename = "maskedKey")]
    pub masked_key: String,
    /// Unix seconds when the credential was captured/imported. Device-code
    /// OAuth logins record no date, so the row omits the segment.
    #[serde(rename = "capturedAt", skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<i64>,
    /// Unix milliseconds of the last successful snapshot for this card id.
    /// Filled by the command layer from last_snapshots.json; None means the
    /// card was never queried (not "queried and empty").
    #[serde(rename = "lastOkAt", skip_serializing_if = "Option::is_none")]
    pub last_ok_at: Option<i64>,
    /// Unix ms of the latest local day with recorded usage. Derived from the
    /// meter history; None means no positive reading was ever recorded (not
    /// "used today").
    #[serde(rename = "lastUsedAt", skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    /// True only when this family exposes exactly one official-client local
    /// sign-in, so the row is the client's current account. Multiple local
    /// rows stay unclaimed instead of guessing which one is current.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub current: bool,
    /// True when credentials are missing or rejected, false when a web
    /// session was verified. No flag means no recorded login verdict.
    #[serde(rename = "needsRelogin", skip_serializing_if = "Option::is_none")]
    pub needs_relogin: Option<bool>,
    /// Coarse, non-secret class paired with needsRelogin
    /// (credential_missing / session_expired / refresh_rejected / network / vendor).
    #[serde(rename = "lastErrorKind", skip_serializing_if = "Option::is_none")]
    pub last_error_kind: Option<String>,
    /// Public avatar URL when the vendor exposes one. Never carries a token
    /// or a private URL.
    #[serde(rename = "avatarUrl", skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// "slot" (antigravity capture) | "account" (cursor import) |
    /// "oauth" (Pane device-code login).
    pub kind: &'static str,
    /// How this credential entered Pane: "qr" (scan sign-in) or "desktop"
    /// (imported from the official client's read-only auth store). Only the
    /// login stores carry it; other families omit the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The vendor's enterprise tenant name, when the credential carries one.
    #[serde(rename = "enterpriseName", skip_serializing_if = "Option::is_none")]
    pub enterprise_name: Option<String>,
    /// Which local store an already-signed-in official client was found in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// A local row whose store exposed no reliable identity (email/uid).
    /// It is shown with a "verify this is the same account" marker instead
    /// of being silently folded into an unrelated managed account.
    #[serde(
        rename = "identityUnknown",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub identity_unknown: bool,
}

impl AuthAccountRow {
    fn quota_card_id(&self) -> &str {
        self.local_card_id.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct AuthFamilyGroup {
    pub family: String,
    pub accounts: Vec<AuthAccountRow>,
}

/// One non-secret string from a login account's `extra` blob, or None.
fn extra_text(extra: &serde_json::Value, key: &str) -> Option<String> {
    extra
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Copilot logs in with GitHub, whose numeric user id has a public avatar endpoint.
fn copilot_avatar(family: &str, account_id: &str) -> Option<String> {
    (family == "copilot"
        && !account_id.is_empty()
        && account_id.chars().all(|c| c.is_ascii_digit()))
        .then(|| format!("https://avatars.githubusercontent.com/u/{account_id}?s=64"))
}

fn public_avatar_url(raw: &str) -> Option<String> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" || url.port().is_some() || !url.username().is_empty()
        || url.password().is_some() || url.fragment().is_some()
        || url.query_pairs().any(|(key, value)| {
            !matches!(key.as_ref(), "s" | "size" | "sz" | "v")
                || !(1..=4).contains(&value.len()) || !value.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return None;
    }
    // Keep this list aligned with the desktop img-src policy. In particular,
    // never send a profile's embedded credentials or signed query strings.
    let supported = match url.host_str()? {
        "avatars.githubusercontent.com" | "lh3.googleusercontent.com" | "lh4.googleusercontent.com"
        | "lh5.googleusercontent.com" | "lh6.googleusercontent.com" => true,
        "github.com" => url.path().strip_prefix('/').and_then(|path| path.strip_suffix(".png"))
            .is_some_and(|login| !login.is_empty() && login.len() <= 39
                && login.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "cdn.auth0.com" => url.path().starts_with("/avatars/"),
        _ => false,
    };
    supported.then(|| url.to_string())
}

fn token_avatar(id_token: &str) -> Option<String> {
    crate::providers::codex::profile_picture(id_token).as_deref().and_then(public_avatar_url)
}

fn rows_for_family_from(base: &Path, family: &str) -> Vec<AuthAccountRow> {    match family {
        "antigravity" => antigravity_accounts::load_slots_from(base)
            .iter()
            .map(|slot| AuthAccountRow {
                id: antigravity_accounts::card_id_for_slot(slot),
                label: slot.label.clone(),
                email: None,
                account_id: None,
                local_card_id: None,
                masked_key: crate::secret_identity::mask_login_token(&slot.refresh_token),
                captured_at: Some(slot.captured_at).filter(|ts| *ts > 0),
                last_ok_at: None,
                last_used_at: None,
                current: false,
                needs_relogin: None,
                last_error_kind: None,
                kind: "slot",
                source: None,
                enterprise_name: None,
                hint: None,
                identity_unknown: false,
                avatar_url: None,
            })
            .collect(),
        "cursor" => cursor_accounts::load_accounts_from(base)
            .iter()
            .map(|acct| AuthAccountRow {
                id: cursor_accounts::card_id_for_account(acct),
                label: acct.label.clone(),
                email: (!acct.email.trim().is_empty()).then(|| acct.email.clone()),
                account_id: None,
                local_card_id: None,
                masked_key: crate::secret_identity::mask_login_token(&acct.access_token),
                captured_at: Some(acct.captured_at).filter(|ts| *ts > 0),
                last_ok_at: None,
                last_used_at: None,
                current: false,
                needs_relogin: None,
                last_error_kind: None,
                kind: "account",
                source: None,
                enterprise_name: None,
                hint: None,
                identity_unknown: false,
                avatar_url: None,
            })
            .collect(),
        "codex" => crate::codex_accounts::load_with_imported_single_login_from(base)
            .iter()
            .map(|login| AuthAccountRow {
                id: crate::codex_accounts::card_id_for_account(login),
                label: login.label.clone(),
                email: (!login.email.trim().is_empty()).then(|| login.email.clone()),
                account_id: Some(login.account_id.clone()),
                local_card_id: None,
                masked_key: crate::secret_identity::mask_login_token(&login.access_token),
                captured_at: Some(login.added_at).filter(|ts| *ts > 0),
                last_ok_at: None,
                last_used_at: None,
                current: false,
                needs_relogin: None,
                last_error_kind: None,
                kind: "account",
                source: None,
                enterprise_name: None,
                hint: None,
                identity_unknown: false,
                avatar_url: token_avatar(&login.id_token),
            })
            .collect(),
        _ if crate::login_accounts::takes_login_accounts(family) => {
            crate::login_accounts::load_for_auth_from(base, family)
                .iter()
                .map(|login| {
                    let (needs_relogin, last_error_kind) = if !login.has_credential() {
                        (Some(true), Some("credential_missing".into()))
                    } else {
                        let status = login.extra.get("needsRelogin").and_then(serde_json::Value::as_bool)
                            .filter(|flag| *flag || crate::login_accounts::tracks_web_session(family));
                        let reason = status.filter(|flag| *flag)
                            .and_then(|_| extra_text(&login.extra, "lastErrorKind"));
                        (status, reason)
                    };
                    AuthAccountRow {
                        id: crate::login_accounts::card_id_for_account(family, login),
                        label: login.label.clone(),
                        email: (!login.email.trim().is_empty()).then(|| login.email.clone()),
                        account_id: None,
                        local_card_id: None,
                        masked_key: crate::secret_identity::mask_login_token(&login.access_token),
                        captured_at: Some(login.added_at).filter(|ts| *ts > 0),
                        last_ok_at: None,
                        last_used_at: None,
                        current: false,
                        needs_relogin,
                        last_error_kind,
                        kind: "account",
                        source: extra_text(&login.extra, "sourceKind"),
                        enterprise_name: extra_text(&login.extra, "enterpriseName"),
                        hint: None,
                        identity_unknown: false,
                        avatar_url: copilot_avatar(family, &login.account_id)
                            .or_else(|| token_avatar(&login.id_token))
                            .or_else(|| ["avatarUrl", "avatar_url", "picture"].iter().find_map(|key| {
                                login.extra.get(key).and_then(serde_json::Value::as_str).and_then(public_avatar_url)
                            })),
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// A local store's email is only an identity when it actually looks like
/// one. "unknown", a blank string, or a nickname that merely contains '@'
/// must never be used to merge two accounts.
fn reliable_local_email(email: Option<&str>) -> Option<&str> {
    let email = email?.trim();
    let (user, domain) = email.split_once('@')?;
    (!user.is_empty() && !domain.is_empty() && !domain.contains('@')
        && !email.chars().any(char::is_whitespace)).then_some(email)
}

fn append_local_rows(family: &str, rows: &mut Vec<AuthAccountRow>, candidates: Vec<crate::local_logins::LocalLogin>) {
    let requires_workspace_id = family == "codex"; // provider-specific: one email can belong to multiple ChatGPT workspaces
    let mut local_ids = HashSet::new();
    let mut current = None;
    for candidate in candidates {
        if !local_ids.insert(candidate.id) {
            continue;
        }
        let email = reliable_local_email(candidate.email.as_deref());
        let avatar_url = candidate.avatar_url.as_deref().and_then(public_avatar_url);
        let account_id = candidate.account_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
        let mut matches = rows.iter().enumerate().filter(|(_, row)| {
            if candidate.always_listed || row.kind == "local" || row.local_card_id.is_some() {
                return false;
            }
            match (account_id, row.account_id.as_deref()) {
                (Some(local), Some(managed)) => local == managed.trim(),
                (None, None) if !requires_workspace_id => email.zip(reliable_local_email(row.email.as_deref()))
                    .is_some_and(|(local, managed)| local.eq_ignore_ascii_case(managed)),
                _ => false,
            }
        });
        if let (Some((index, _)), None) = (matches.next(), matches.next()) {
            let row = &mut rows[index];
            row.local_card_id = Some(candidate.id.into());
            row.hint = Some(candidate.hint);
            if let Some(email) = email {
                row.email = Some(email.into());
            }
            if avatar_url.is_some() {
                row.avatar_url = avatar_url;
            }
            current = Some(index);
            continue;
        }
        current = Some(rows.len());
        let identity_unknown = !candidate.always_listed
            && account_id.is_none() && (requires_workspace_id || email.is_none());
        rows.push(AuthAccountRow {
            id: candidate.id.to_string(),
            label: candidate.label,
            email: email.map(str::to_string),
            account_id: candidate.account_id,
            local_card_id: None,
            masked_key: "—".into(),
            captured_at: None,
            last_ok_at: None,
            last_used_at: None,
            current: false,
            needs_relogin: None,
            last_error_kind: None,
            kind: "local",
            source: None,
            enterprise_name: None,
            hint: Some(candidate.hint),
            identity_unknown,
            avatar_url,
        });
    }
    if local_ids.len() == 1 {
        if let Some(index) = current {
            rows[index].current = true;
        }
    }
}

/// Fill each row's last successful snapshot time by card id. The snapshot
/// cache lives in lib.rs, so the command passes a lookup instead of this
/// module reaching into Tauri state.
pub fn attach_last_ok_at(
    groups: &mut [AuthFamilyGroup],
    at: impl Fn(&str) -> Option<i64>,
) {
    for group in groups {
        for row in &mut group.accounts {
            row.last_ok_at = at(row.quota_card_id());
        }
    }
}

/// Fill each row's last recorded usage time by card id. Kept separate from
/// last_ok_at: a successful refresh is "checked", not "used".
pub fn attach_last_used_at(
    groups: &mut [AuthFamilyGroup],
    at: impl Fn(&str) -> Option<i64>,
) {
    for group in groups {
        for row in &mut group.accounts {
            row.last_used_at = at(row.quota_card_id());
        }
    }
}

/// Every auth family with its rows, reading the stores under `base`
/// (the `_from` convention keeps tests on a temp dir).
#[cfg(test)]
pub fn collect_from(base: &Path) -> Vec<AuthFamilyGroup> {
    collect_with(base, |_| Vec::new())
}

/// Like [`collect_from`] but also lists sign-ins found in official clients'
/// local stores, discovered through `local` (injected so tests stay off the
/// real filesystem).
pub fn collect_with<F>(base: &Path, local: F) -> Vec<AuthFamilyGroup>
where
    F: Fn(&str) -> Vec<crate::local_logins::LocalLogin>,
{
    AUTH_FAMILIES
        .iter()
        .map(|family| {
            let mut accounts = rows_for_family_from(base, family);
            let mut managed_ids = HashSet::new();
            accounts.retain(|row| managed_ids.insert(row.id.clone()));
            append_local_rows(family, &mut accounts, local(family));
            AuthFamilyGroup {
                family: family.to_string(),
                accounts,
            }
        })
        .collect()
}

pub fn collect() -> Vec<AuthFamilyGroup> {
    collect_with(&crate::providers::config_dir(), crate::local_logins::candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::oauth;
    use crate::cursor_oauth::CursorAccount;

    const CODEX_FAMILY: &str = "codex";

    fn temp_base(tag: &str) -> std::path::PathBuf {
        let base = std::env::temp_dir().join(format!("pane-auth-center-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        base
    }

    #[test]
    fn empty_store_yields_all_families_with_no_rows() {
        let base = temp_base("empty");
        let groups = collect_from(&base);
        assert_eq!(groups.len(), AUTH_FAMILIES.len());
        assert_eq!(groups[0].family, "antigravity");
        assert!(groups.iter().any(|g| g.family == "grok"));
        assert!(groups.iter().all(|g| g.accounts.is_empty()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tokenrhythm_group_reads_multiple_managed_web_sessions() {
        let base = temp_base("tokenrhythm");
        let rows: Vec<crate::login_accounts::LoginAccount> = ["web-a", "web-b"].iter().map(|id|
            serde_json::from_value(serde_json::json!({
                "account_id": id, "label": id, "access_token": format!("synthetic-{id}-cookie")
            })).unwrap()).collect();
        crate::login_accounts::save_to(&base, "tokenrhythm", &rows).unwrap();
        let group = collect_from(&base).into_iter().find(|g| g.family == "tokenrhythm").unwrap();
        assert_eq!(group.accounts.len(), 2);
        assert_ne!(group.accounts[0].id, group.accounts[1].id);
        let public = serde_json::to_string(&group).unwrap();
        assert!(!public.contains("synthetic-web-a-cookie"));
    }

    #[test]
    fn workbuddy_and_codebuddycn_rows_come_from_the_login_store() {
        // Regression: the login-backed match arm once listed every family
        // EXCEPT workbuddy/codebuddycn, so a scanned WorkBuddy account was
        // stored, rendered on its card, and yet invisible in the auth
        // center (2026-10-12 user report).
        let base = temp_base("workbuddy");
        for family in ["workbuddy", "codebuddycn"] {
            crate::login_accounts::save_to(
                &base,
                family,
                &[crate::login_accounts::LoginAccount {
                    account_id: "uid-1".into(),
                    email: String::new(),
                    label: "1aaac1cc".into(),
                    access_token: "tok".into(),
                    refresh_token: String::new(),
                    id_token: String::new(),
                    expires_at: String::new(),
                    added_at: 1_700_000_000,
                    extra: serde_json::json!({
                        "uid": "uid-1",
                        "sourceKind": "qr",
                        "enterpriseName": "Tencent"
                    }),
                }],
            )
            .expect("seed login");
        }
        let groups = collect_from(&base);
        for family in ["workbuddy", "codebuddycn"] {
            let group = groups.iter().find(|g| g.family == family).expect("group");
            assert_eq!(group.accounts.len(), 1, "{family} must list its login");
            assert_eq!(group.accounts[0].label, "1aaac1cc");
            assert_eq!(group.accounts[0].kind, "account");
            assert_eq!(group.accounts[0].source.as_deref(), Some("qr"));
            assert_eq!(group.accounts[0].enterprise_name.as_deref(), Some("Tencent"));
        }
        // The key-API families carry no channel metadata.
        let antigravity = groups.iter().find(|g| g.family == "antigravity").unwrap();
        assert!(antigravity.accounts.iter().all(|row| row.source.is_none()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rows_cover_slots_cursor_accounts_and_oauth_logins() {
        let base = temp_base("full");
        // Reading temp oauth files migrates them into the process-global
        // vault slot, so clear it before and after to keep other tests and
        // later runs isolated from these synthetic tokens.
        let vault_keys = ["oauth/codex", "oauth/grok"]
            .map(|family| crate::secretstore::token_key(family));
        for key in &vault_keys {
            crate::secretstore::remove(key);
        }
        antigravity_accounts::save_slots_to(
            &base,
            &[antigravity_accounts::AgSlot {
                label: "pro-a".into(),
                refresh_token: "1//refresh-token-a".into(),
                access_token: "ya29.aaa".into(),
                expires_at: None,
                captured_at: 1_700_000_000,
            }],
        )
        .expect("slots");
        cursor_accounts::save_accounts_to(
            &base,
            &[CursorAccount {
                label: "work".into(),
                email: "w@example.com".into(),
                auth_id: None,
                access_token: "cursor-access-token".into(),
                refresh_token: None,
                membership: None,
                captured_at: 1_700_000_100,
            }],
        )
        .expect("cursor");
        let oauth_dir = base.join("oauth");
        std::fs::create_dir_all(&oauth_dir).expect("oauth dir");
        std::fs::write(
            oauth_dir.join("codex.json"),
            serde_json::to_string_pretty(&oauth::StoredTokens {
                access_token: "codex-access-token".into(),
                refresh_token: String::new(),
                expires_at: "2030-01-01T00:00:00Z".into(),
                label: Some("me@example.com".into()),
                account_id: Some("acct-1234".into()),
                id_token: None,
            })
            .unwrap(),
        )
        .expect("codex tokens");

        let groups = collect_from(&base);
        let by_family = |f: &str| groups.iter().find(|g| g.family == f).unwrap();

        let ag = &by_family("antigravity").accounts;
        assert_eq!(ag.len(), 1);
        assert_eq!(ag[0].kind, "slot");
        assert_eq!(ag[0].label, "pro-a");
        assert_eq!(ag[0].captured_at, Some(1_700_000_000));
        assert!(ag[0].id.starts_with("antigravity@"));

        let cursor = &by_family("cursor").accounts;
        assert_eq!(cursor.len(), 1);
        assert_eq!(cursor[0].email.as_deref(), Some("w@example.com"));
        assert!(cursor[0].id.starts_with("cursor@"));

        let codex = &by_family("codex").accounts;
        assert_eq!(codex.len(), 1);
        // A codex login is an ACCOUNT row now (multi-account family): its
        // card id follows the codex@<hash8> scheme the fetch path mints.
        assert_eq!(codex[0].kind, "account");
        assert_eq!(codex[0].id, "codex@acct1234");
        assert_eq!(codex[0].label, "me@example.com");
        assert_eq!(codex[0].captured_at.is_some(), true);

        // copilot/grok: the legacy single OAuth slot imports lazily as an
        // ACCOUNT row with a fingerprint card id (multi-account families).
        std::fs::write(
            oauth_dir.join("grok.json"),
            serde_json::to_string_pretty(&oauth::StoredTokens {
                access_token: "grok-access-token".into(),
                refresh_token: "grok-refresh".into(),
                expires_at: "2030-01-01T00:00:00Z".into(),
                label: Some("grok@x.ai".into()),
                account_id: Some("xai-sub-77".into()),
                id_token: None,
            })
            .unwrap(),
        )
        .expect("grok tokens");
        let groups = collect_from(&base);
        let grok = &groups.iter().find(|g| g.family == "grok").unwrap().accounts;
        assert_eq!(grok.len(), 1);
        assert_eq!(grok[0].kind, "account");
        assert!(grok[0].id.starts_with("grok@"));
        assert_ne!(grok[0].id, "grok");

        // Families without a stored login stay empty.
        assert!(by_family("copilot").accounts.is_empty());
        let _ = std::fs::remove_dir_all(&base);
        for key in &vault_keys {
            crate::secretstore::remove(key);
        }
    }

    #[test]
    fn zero_capture_dates_are_omitted() {
        let base = temp_base("zero-date");
        antigravity_accounts::save_slots_to(
            &base,
            &[antigravity_accounts::AgSlot {
                label: String::new(),
                refresh_token: "1//refresh-token-b".into(),
                access_token: String::new(),
                expires_at: None,
                captured_at: 0,
            }],
        )
        .expect("slots");
        let groups = collect_from(&base);
        let ag = &groups.iter().find(|g| g.family == "antigravity").unwrap().accounts;
        assert_eq!(ag[0].captured_at, None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn avatar_urls_accept_only_public_provider_images_without_credentials() {
        for url in [
            "https://avatars.githubusercontent.com/u/123?s=64",
            "https://github.com/octocat.png?size=64",
            "https://lh3.googleusercontent.com/a/synthetic=s96-c",
            "https://cdn.auth0.com/avatars/ex.png",
        ] {
            assert_eq!(public_avatar_url(url).as_deref(), Some(url));
        }
        for url in [
            "http://avatars.githubusercontent.com/u/1",
            "https://avatars.githubusercontent.com.invalid/u/1",
            "https://avatars.githubusercontent.com:8443/u/1",
            "https://user:pass@avatars.githubusercontent.com/u/1",
            "https://avatars.githubusercontent.com/u/1?token=secret",
            "https://avatars.githubusercontent.com/u/1#secret",
            "https://github.com/octocat/private.png",
            "https://cdn.auth0.com/other/nonphoto",
            "https://127.0.0.1/photo.jpg",
            "data:image/svg+xml,synthetic",
        ] {
            assert_eq!(public_avatar_url(url), None, "{url}");
        }
    }

    #[test]
    fn every_login_family_is_an_auth_center_family() {
        // Drift guard (2026-10-12 bug class): a family added to the login
        // store but missing from AUTH_FAMILIES would store accounts the
        // auth center never lists.
        for family in crate::login_accounts::LOGIN_FAMILIES {
            assert!(
                AUTH_FAMILIES.contains(&family),
                "{family} is a login family but not an auth-center family"
            );
        }
    }

    fn local(
        id: &'static str,
        email: Option<&str>,
        always: bool,
    ) -> crate::local_logins::LocalLogin {
        crate::local_logins::LocalLogin {
            id,
            label: id.to_string(),
            email: email.map(str::to_string),
            account_id: None,
            avatar_url: None,
            hint: format!("{id} local sign-in"),
            always_listed: always,
        }
    }

    fn codex_login(account_id: &str) -> crate::codex_accounts::CodexLogin {
        crate::codex_accounts::CodexLogin {
            account_id: account_id.into(), email: "same@example.com".into(), label: "Subscription".into(),
            access_token: "synthetic-access".into(), refresh_token: "synthetic-refresh".into(),
            id_token: String::new(), expires_at: String::new(), added_at: 0, imported_from_backup: false,
            generation: 0,
        }
    }

    fn codex_with_official_login(base: &Path, account_id: Option<&str>, email: Option<&str>) -> Vec<AuthFamilyGroup> {
        collect_with(base, |family| {
            if family != "codex" { return Vec::new(); }
            let mut candidate = local("codex", email, false);
            candidate.account_id = account_id.map(str::to_string);
            vec![candidate]
        })
    }

    #[test]
    fn codex_same_workspace_has_one_current_row_with_local_quota_and_managed_id() {
        let base = temp_base("codex-source-merge");
        let saved = codex_login("workspace-current");
        let managed_id = crate::codex_accounts::card_id_for_account(&saved);
        // A legacy duplicate on disk must not leak into the assembled rows, either.
        crate::codex_accounts::save_accounts_to(&base, &[saved.clone(), saved]).unwrap();
        let collect = || codex_with_official_login(&base, Some("workspace-current"), Some("changed@example.com"));
        let mut groups = collect();
        assert_eq!(groups, collect());
        attach_last_ok_at(&mut groups, |id| Some(if id == CODEX_FAMILY { 123 } else { 1 }));
        attach_last_used_at(&mut groups, |id| Some(if id == CODEX_FAMILY { 234 } else { 2 }));
        let rows = &groups.iter().find(|g| g.family == CODEX_FAMILY).unwrap().accounts;
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.id, managed_id);
        assert_eq!(row.kind, "account");
        assert_eq!(row.local_card_id.as_deref(), Some("codex"));
        assert_eq!(row.email.as_deref(), Some("changed@example.com"));
        assert_eq!(row.label, "Subscription");
        assert!(row.current);
        assert_eq!(row.last_ok_at, Some(123));
        assert_eq!(row.last_used_at, Some(234));
        let wire = serde_json::to_value(row).unwrap();
        assert_eq!(wire["localCardId"], "codex");
        assert!(wire.get("account_id").is_none());

        let no_email = codex_with_official_login(&base, Some("workspace-current"), None);
        let rows = &no_email.iter().find(|g| g.family == CODEX_FAMILY).unwrap().accounts;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].current && !rows[0].identity_unknown);
        let switched = codex_with_official_login(&base, Some("workspace-switched"), Some("same@example.com"));
        let rows = &switched.iter().find(|g| g.family == CODEX_FAMILY).unwrap().accounts;
        assert_eq!(rows.len(), 2);
        assert!(!rows[0].current && rows[0].local_card_id.is_none());
        assert!(rows[1].current && rows[1].kind == "local");
        assert_eq!(crate::codex_accounts::load_accounts_from(&base).len(), 2, "assembling rows must keep the stored logins");
        crate::codex_accounts::save_accounts_to(&base, &[]).unwrap();
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn codex_same_email_never_merges_distinct_or_unverified_workspaces() {
        let base = temp_base("codex-source-coexist");
        crate::codex_accounts::save_accounts_to(&base, &[codex_login("other-workspace")]).unwrap();
        for account_id in [Some("local-workspace"), None] {
            let groups = codex_with_official_login(&base, account_id, Some("same@example.com"));
            let rows = &groups.iter().find(|g| g.family == CODEX_FAMILY).unwrap().accounts;
            assert_eq!(rows.len(), 2);
            assert!(!rows[0].current && rows[0].local_card_id.is_none());
            assert!(rows[1].current && rows[1].kind == "local");
            assert_eq!(rows[1].identity_unknown, account_id.is_none());
        }
        crate::codex_accounts::save_accounts_to(&base, &[]).unwrap();
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn local_sign_ins_fold_into_their_group_as_read_only_rows() {
        let base = temp_base("local-rows");
        let groups = collect_with(&base, |family| match family {
            "qoder" => vec![local("qoder", None, false), local("qodercn", None, true)],
            CODEX_FAMILY => {
                let mut row = local("codex", Some("me@example.com"), false);
                row.account_id = Some("local-only".into());
                vec![row]
            }
            _ => Vec::new(),
        });
        let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
        assert_eq!(qoder.accounts.len(), 2);
        assert_eq!(qoder.accounts[0].id, "qoder");
        assert_eq!(qoder.accounts[1].id, "qodercn");
        assert_eq!(qoder.accounts[0].kind, "local");
        assert_eq!(qoder.accounts[0].source, None);
        assert!(qoder.accounts[0].identity_unknown, "no email to match on");
        assert!(!qoder.accounts[1].identity_unknown, "CN is always listed");
        assert_eq!(
            qoder.accounts[1].hint.as_deref(),
            Some("qodercn local sign-in")
        );
        let codex = groups.iter().find(|g| g.family == "codex").unwrap();
        assert_eq!(codex.accounts[0].label, "codex");
        assert_eq!(codex.accounts[0].email.as_deref(), Some("me@example.com"));
        assert!(codex.accounts[0].current, "the only local sign-in is the current one");

        // Qoder exposed two local rows (global + CN), so neither is claimed
        // as "current" — a guess would hide which client edition is live.
        assert!(!qoder.accounts[0].current);
        assert!(!qoder.accounts[1].current);

        // Families with managed rows only keep hint=None.
        let groups = collect_from(&base);
        assert!(groups.iter().flat_map(|g| &g.accounts).all(|row| row.hint.is_none()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn managed_and_local_sign_ins_are_not_double_listed() {
        let base = temp_base("local-dedupe");
        crate::login_accounts::save_to(
            &base,
            "qoder",
            &[crate::login_accounts::LoginAccount {
                account_id: "uid-1".into(),
                email: "q@example.com".into(),
                label: String::new(),
                access_token: "tok".into(),
                refresh_token: String::new(),
                id_token: String::new(),
                expires_at: String::new(),
                added_at: 1_700_000_000,
                extra: serde_json::json!({}),
            }],
        )
        .expect("seed login");

        // A unique email match links the local source to the managed row.
        let groups = collect_with(&base, |family| {
            (family == "qoder").then(|| local("qoder", Some("q@example.com"), false)).into_iter().collect()
        });
        let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
        assert_eq!(qoder.accounts.len(), 1);
        assert_eq!(qoder.accounts[0].kind, "account");
        assert!(qoder.accounts[0].current);
        assert_eq!(qoder.accounts[0].local_card_id.as_deref(), Some("qoder"));

        // No reliable local email: this is not evidence of the same identity.
        // Keep both rows and mark the local one unverified instead of hiding
        // a second account behind the managed one.
        let groups = collect_with(&base, |family| {
            (family == "qoder").then(|| local("qoder", None, false)).into_iter().collect()
        });
        let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
        assert_eq!(qoder.accounts.len(), 2);
        assert_eq!(qoder.accounts[0].kind, "account");
        assert_eq!(qoder.accounts[1].kind, "local");
        assert!(qoder.accounts[1].identity_unknown);
        assert_eq!(qoder.accounts[1].email, None);

        // A malformed or placeholder email is not an identity either.
        for bad in ["unknown", "not-an-email", "  ", "@example.com", "q@", "q@@example.com", "q @example.com"] {
            let groups = collect_with(&base, |family| {
                (family == "qoder").then(|| local("qoder", Some(bad), false)).into_iter().collect()
            });
            let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
            assert_eq!(qoder.accounts.len(), 2, "{bad:?} must not merge");
            assert!(qoder.accounts[1].identity_unknown, "{bad:?}");
        }

        // Email identity is case-insensitive.
        let groups = collect_with(&base, |family| {
            (family == "qoder").then(|| local("qoder", Some("Q@EXAMPLE.COM"), false)).into_iter().collect()
        });
        let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
        assert_eq!(qoder.accounts.len(), 1);
        assert!(!qoder.accounts[0].identity_unknown);

        // The CN edition is a different product: it keeps its row.
        let groups = collect_with(&base, |family| {
            (family == "qoder").then(|| local("qodercn", None, true)).into_iter().collect()
        });
        let qoder = groups.iter().find(|g| g.family == "qoder").unwrap();
        assert_eq!(qoder.accounts.len(), 2);
        assert_eq!(qoder.accounts[1].id, "qodercn");
        assert!(!qoder.accounts[1].identity_unknown);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_managed_credential_keeps_the_account_and_requires_relogin() {
        let base = temp_base("missing-managed-credential");
        for family in ["tokenrhythm", "xfyun", "xfyun-speech", "copilot"] {
            let login: crate::login_accounts::LoginAccount = serde_json::from_value(serde_json::json!({
                "account_id": format!("missing-credential-{family}"),
                "label": "Saved account",
                "access_token": "",
            })).unwrap();
            crate::login_accounts::save_to(&base, family, &[login.clone()]).unwrap();
            let rows = rows_for_family_from(&base, family);
            assert_eq!(rows.len(), 1, "{family}");
            assert_eq!(rows[0].id, crate::login_accounts::card_id_for_account(family, &login));
            assert_eq!(rows[0].label, "Saved account");
            assert_eq!(rows[0].needs_relogin, Some(true));
            assert_eq!(rows[0].last_error_kind.as_deref(), Some("credential_missing"));
            assert!(crate::login_accounts::load_from(&base, family).is_empty());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn login_health_flags_surface_on_the_row() {
        let base = temp_base("login-health");
        let account = |extra: serde_json::Value| crate::login_accounts::LoginAccount {
            account_id: "uid-health".into(),
            email: "h@example.com".into(),
            label: "Health".into(),
            access_token: "tok".into(),
            refresh_token: "ref".into(),
            id_token: String::new(),
            expires_at: String::new(),
            added_at: 1_700_000_000,
            extra,
        };
        crate::login_accounts::save_to(
            &base,
            "workbuddy",
            &[account(serde_json::json!({
                "needsRelogin": true,
                "lastErrorKind": "refresh_rejected"
            }))],
        )
        .expect("seed relogin");
        let groups = collect_from(&base);
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.needs_relogin, Some(true));
        assert_eq!(row.last_error_kind.as_deref(), Some("refresh_rejected"));
        assert_eq!(row.last_ok_at, None);

        crate::login_accounts::save_to(&base, "workbuddy", &[account(serde_json::json!({}))])
            .expect("seed healthy");
        let groups = collect_from(&base);
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.needs_relogin, None);
        assert_eq!(row.last_error_kind, None);

        // A stale lastErrorKind without the flag is not a relogin state.
        crate::login_accounts::save_to(
            &base,
            "workbuddy",
            &[account(serde_json::json!({ "lastErrorKind": "network" }))],
        )
        .expect("seed stale kind");
        let groups = collect_from(&base);
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.needs_relogin, None);
        assert_eq!(row.last_error_kind, None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn last_used_at_attaches_without_reusing_last_ok_at() {
        let base = temp_base("last-used");
        crate::login_accounts::save_to(
            &base,
            "workbuddy",
            &[crate::login_accounts::LoginAccount {
                account_id: "uid-used".into(),
                email: String::new(),
                label: "Used".into(),
                access_token: "tok".into(),
                refresh_token: String::new(),
                id_token: String::new(),
                expires_at: String::new(),
                added_at: 1_700_000_000,
                extra: serde_json::json!({}),
            }],
        )
        .expect("seed");
        let mut groups = collect_from(&base);
        let id = groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0]
            .id
            .clone();
        attach_last_ok_at(&mut groups, |card| (card == id).then_some(1_700_000_123_000));
        attach_last_used_at(&mut groups, |card| (card == id).then_some(1_699_000_123_000));
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.last_ok_at, Some(1_700_000_123_000));
        assert_eq!(row.last_used_at, Some(1_699_000_123_000));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn last_ok_at_attaches_by_card_id() {
        let base = temp_base("last-ok");
        crate::login_accounts::save_to(
            &base,
            "workbuddy",
            &[crate::login_accounts::LoginAccount {
                account_id: "uid-ok".into(),
                email: String::new(),
                label: "OK".into(),
                access_token: "tok".into(),
                refresh_token: String::new(),
                id_token: String::new(),
                expires_at: String::new(),
                added_at: 1_700_000_000,
                extra: serde_json::json!({}),
            }],
        )
        .expect("seed");
        let mut groups = collect_from(&base);
        let id = groups
            .iter()
            .find(|g| g.family == "workbuddy")
            .unwrap()
            .accounts[0]
            .id
            .clone();
        attach_last_ok_at(&mut groups, |card| (card == id).then_some(1_700_000_123_000));
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.last_ok_at, Some(1_700_000_123_000));

        attach_last_ok_at(&mut groups, |_| None);
        let row = &groups.iter().find(|g| g.family == "workbuddy").unwrap().accounts[0];
        assert_eq!(row.last_ok_at, None);
        let _ = std::fs::remove_dir_all(&base);
    }
}
