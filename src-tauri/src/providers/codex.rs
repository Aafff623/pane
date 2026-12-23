use super::{http, Metric, Snapshot};
use base64::Engine;
use chrono::Utc;
use serde_json::{json, Value};
use std::path::PathBuf;

// Codex CLI's public OAuth client id.
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const ID: &str = "codex";
const NAME: &str = "Codex";

fn default_home() -> PathBuf {
    std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".codex"))
}

/// One discovered Codex login. Mirrors the Claude account model (and
/// upstream OpenUsage's Phase 5a design): the default CODEX_HOME keeps the
/// bare "codex" id; extras mint "codex@<hash8>" from the account id.
pub struct CodexAccount {
    pub id: String,
    pub name: String,
    pub dir: PathBuf,
}

/// The account identity in a Codex home, under upstream's strict rule: a
/// credential file that can't name its account (tokens.account_id, else
/// the id_token's ChatGPT account claim) never becomes a card. The email
/// claim doubles as the card label.
fn dir_identity(dir: &std::path::Path) -> Option<(String, Option<String>)> {
    identity_from(&read_auth(dir)?)
}

fn read_auth(dir: &std::path::Path) -> Option<Value> {
    let raw = std::fs::read_to_string(dir.join("auth.json")).ok()?;
    serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
}

/// Proof a discovered auth.json actually belongs to OpenAI: its id_token
/// carries OpenAI's own claim namespace. `auth.json` + `tokens.account_id`
/// is not an OpenAI-specific shape — broad scanning could otherwise
/// misclassify another tool's credential file as a Codex login and send
/// its tokens to OpenAI endpoints (refresh could even write back into it).
pub(crate) fn openai_provenance(doc: &Value) -> bool {
    doc.pointer("/tokens/id_token")
        .and_then(Value::as_str)
        .and_then(jwt_claims)
        .is_some_and(|c| c.get("https://api.openai.com/auth").is_some())
}

/// (account id, email label) from a parsed auth.json: tokens.account_id
/// first, the id_token's ChatGPT account claim as the fallback; a file
/// that names neither has no identity and never becomes a card.
pub(crate) fn identity_from(doc: &Value) -> Option<(String, Option<String>)> {
    let tokens = doc.get("tokens")?;
    let claims = tokens
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(jwt_claims);
    let account_id = tokens
        .get("account_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            claims
                .as_ref()?
                .pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })?;
    let email = claims
        .as_ref()
        .and_then(|c| c.get("email"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    Some((account_id, email))
}

/// Extra Codex logins beyond the default home — same scan roots, identity
/// rules, and dedup-by-account as the Claude discovery.
pub fn discover_extra_accounts() -> Vec<CodexAccount> {
    discover_extra_accounts_at(default_home(), super::account_scan_roots())
}

pub(crate) fn discover_extra_accounts_at(default: PathBuf, roots: Vec<PathBuf>) -> Vec<CodexAccount> {
    let default_identity = dir_identity(&default);
    // Same conservative rule as Claude: a default login that can't name
    // its account voids the dedup guarantee — discover nothing.
    if default.join("auth.json").exists() && default_identity.is_none() {
        return Vec::new();
    }
    let mut seen: Vec<String> = default_identity.map(|(a, _)| a).into_iter().collect();

    let mut out = Vec::new();
    for dir in roots {
        if dir == default {
            continue;
        }
        // The default home is user-designated; broadly scanned dirs must
        // additionally PROVE they're OpenAI's before their tokens can enter
        // the Codex request path.
        let Some(doc) = read_auth(&dir) else { continue };
        if !openai_provenance(&doc) {
            continue;
        }
        let Some((account_id, email)) = identity_from(&doc) else { continue };
        if seen.iter().any(|a| a == &account_id) {
            continue;
        }
        seen.push(account_id.clone());
        let hash8 = crate::codex_accounts::hash8(&account_id);
        let name = match email {
            Some(e) => format!("Codex — {e}"),
            None => format!("Codex @{hash8}"),
        };
        out.push(CodexAccount { id: format!("codex@{hash8}"), name, dir });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Pane's own `auth.json.pane-bak` backups in the default and extra Codex
/// homes. These are local configuration sources like `auth.json`; callers
/// use them to surface accounts that are otherwise invisible (for example a
/// desktop login whose live `auth.json` was renamed during a rotation).
/// Only OpenAI-provenance files become logins; identities are deduped later
/// against the current default and the Pane-managed account store.
pub(crate) fn backup_auth_logins() -> Vec<crate::codex_accounts::CodexLogin> {
    let mut roots = super::account_scan_roots();
    let default = default_home();
    if !roots.iter().any(|dir| dir == &default) {
        roots.push(default);
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in roots {
        let path = dir.join("auth.json.pane-bak");
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        let Ok(doc) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
            continue;
        };
        if !openai_provenance(&doc) {
            continue;
        }
        let Some((account_id, email)) = identity_from(&doc) else { continue };
        if !seen.insert(account_id.clone()) {
            continue;
        }
        let Some(tokens) = doc.get("tokens") else { continue };
        let get = |key: &str| tokens.get(key).and_then(Value::as_str).unwrap_or_default();
        let access_token = get("access_token");
        if access_token.trim().is_empty() {
            continue;
        }
        let label = email
            .as_ref()
            .map(|value| format!("{value} · 本机"))
            .unwrap_or_else(|| format!("Codex @{}", crate::codex_accounts::hash8(&account_id)));
        out.push(crate::codex_accounts::CodexLogin {
            account_id,
            email: email.unwrap_or_default(),
            label,
            access_token: access_token.to_string(),
            refresh_token: get("refresh_token").to_string(),
            id_token: get("id_token").to_string(),
            expires_at: String::new(),
            added_at: Utc::now().timestamp_millis(),
            imported_from_backup: true,
            generation: 0,
        });
    }
    out
}

/// The default login's account identity, for the snapshot-cache stamp.
pub fn default_identity() -> Option<String> {
    dir_identity(&default_home()).map(|(a, _)| a)
}

/// The default login's identity and email if present.
pub fn default_account_info() -> Option<(String, Option<String>)> {
    dir_identity(&default_home())
}

/// Auth-center profile from the same official credential file as the identity.
pub(crate) fn default_account_profile() -> Option<(String, Option<String>, Option<String>)> {
    let doc = read_auth(&default_home())?;
    let (id, email) = identity_from(&doc)?;
    let avatar = doc.pointer("/tokens/id_token").and_then(Value::as_str)
        .and_then(profile_picture);
    Some((id, email, avatar))
}

pub(crate) fn profile_picture(id_token: &str) -> Option<String> {
    let claims = jwt_claims(id_token)?;
    claims.get("picture")
        .or_else(|| claims.pointer("/https:~1~1api.openai.com~1profile/picture"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Pure local probe for the Customize gear panel (existence only, no
/// network): which Codex CLI sign-in this machine already has.
pub fn local_credential_hint() -> Option<String> {
    if default_home().join("auth.json").exists() {
        return Some("Codex CLI sign-in".into());
    }
    if !discover_extra_accounts().is_empty() {
        return Some("Codex CLI sign-in (extra CODEX_HOME)".into());
    }
    None
}

/// Access tokens are JWTs: three base64 chunks separated by dots. The middle
/// chunk is a JSON object with the expiry time and plan info. Shared with
/// the codex account store's identity extraction.
pub(crate) fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub async fn snapshot() -> Snapshot {
    snapshot_at(default_home(), ID.to_string(), NAME.to_string()).await
}

/// Snapshot for one account's Codex home — the default card and every
/// discovered extra account run the same flow scoped to their dir.
pub async fn snapshot_at(dir: PathBuf, id: String, name: String) -> Snapshot {
    match fetch(&dir, &id, &name).await {
        Ok(s) => s,
        Err(e) => Snapshot::error(&id, &name, e),
    }
}

/// Snapshot for one Pane-managed login (codex_accounts): the stored token
/// pair is refreshed when it is (nearly) expired — rotated tokens are
/// written back into the account store — then the shared usage flow runs
/// under the account's own card id and label.
pub async fn snapshot_with_login(login: crate::codex_accounts::CodexLogin) -> Snapshot {
    let id = crate::codex_accounts::card_id_for_account(&login);
    let name = login_card_name(&login);
    match login_access(&login).await {
        Ok(auth) => match fetch_with_access(auth, &id, &name).await {
            Ok(s) => s,
            Err(e) => Snapshot::error(&id, &name, e),
        },
        Err(e) => Snapshot::error(&id, &name, e),
    }
}

/// Account cards always carry the provider name: the label or email is a
/// suffix, never the whole title. The bare family card keeps "Codex"; an
/// account's identity belongs to its tab, rows and hover tip.
pub(crate) fn login_card_name(login: &crate::codex_accounts::CodexLogin) -> String {
    let label = if !login.label.trim().is_empty() {
        login.label.trim()
    } else {
        login.email.trim()
    };
    if label.is_empty() {
        format!("Codex @{}", crate::codex_accounts::hash8(&login.account_id))
    } else {
        format!("Codex — {label}")
    }
}

/// Resolve (and if needed refresh) a stored login under the shared
/// per-account refresh lock (#63-05). The generation observed BEFORE waiting
/// decides, after the reload, whether another task already rotated the pair
/// (reuse) or the token still has to be exchanged once. The refreshed pair is
/// written back into the account store so the next fetch starts fresh; the
/// store is re-loaded right before the write so a concurrent rename or
/// remove from the UI is not clobbered. The resolved credential then passes
/// the identity guard (#63-02) before any quota is fetched with it.
async fn login_access(login: &crate::codex_accounts::CodexLogin) -> Result<Access, String> {
    let base = crate::providers::config_dir();
    let observed_generation = login.generation;
    let refresh_base = base.clone();
    let refresh = move |current: crate::codex_accounts::CodexLogin| -> BoxRefresh<'static> {
        Box::pin(async move { refresh_login_token(&refresh_base, current).await })
    };
    let ready =
        resolve_login_under_lock(&base, &login.account_id, observed_generation, refresh).await?;
    verify_login_identity(&ready)?;
    let plan = jwt_claims(&ready.id_token).and_then(|c| c.pointer("/https:~1~1api.openai.com~1auth/chatgpt_plan_type")
        .and_then(Value::as_str).map(str::to_string));
    Ok(Access { token: ready.access_token, account_id: ready.account_id, plan })
}

/// One boxed refresh attempt; injectable so the lock semantics are testable
/// without touching the network.
type BoxRefresh<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<crate::codex_accounts::CodexLogin, String>> + Send + 'a>,
>;

/// The per-account critical section: wait on the shared `account_token_lock`
/// registry, reload the row, then apply the `decide_after_lock` generation
/// double-check — an advanced generation plus a valid token means the winner
/// of the race already rotated the pair, so the waiter reuses it instead of
/// consuming the rotated refresh_token a second time.
async fn resolve_login_under_lock<F>(
    base: &std::path::Path,
    account_id: &str,
    observed_generation: u64,
    refresh: F,
) -> Result<crate::codex_accounts::CodexLogin, String>
where
    F: FnOnce(crate::codex_accounts::CodexLogin) -> BoxRefresh<'static>,
{
    let lock = crate::account_token_lock::account_lock("codex", account_id);
    let _guard = lock.lock().await;
    let current = crate::codex_accounts::preview_single_login_from(base)
        .into_iter()
        .find(|row| row.account_id == account_id)
        .ok_or("Codex account no longer exists")?;
    let token_valid = login_token_valid(&current);
    use crate::account_token_lock::{decide_after_lock, RefreshDecision};
    match decide_after_lock(observed_generation, current.generation, token_valid) {
        // Another task refreshed while this one waited: reuse its result.
        RefreshDecision::Reuse => Ok(current),
        // Nobody raced, but the reloaded token does not need a refresh.
        RefreshDecision::Refresh if token_valid => Ok(current),
        RefreshDecision::Refresh => refresh(current).await,
    }
}

/// The stored pair is usable when an access token exists and its expiry
/// (JWT `exp` claim, else the RFC3339 `expires_at` the store keeps) is more
/// than a minute away — the same rule the refresh trigger always used.
fn login_token_valid(login: &crate::codex_accounts::CodexLogin) -> bool {
    if login.access_token.trim().is_empty() {
        return false;
    }
    let exp = jwt_claims(&login.access_token)
        .and_then(|c| c.get("exp").and_then(Value::as_i64))
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(&login.expires_at)
                .ok()
                .map(|time| time.timestamp())
        })
        .unwrap_or(0);
    exp > Utc::now().timestamp() + 60
}

/// The real token exchange for one stored login. Failures log the credential
/// fingerprint (#63-02) — never the secret itself. The rotated triple is
/// written back through the CAS-guarded store helper, which advances the
/// row's generation for the next lock waiter.
async fn refresh_login_token(
    base: &std::path::Path,
    current: crate::codex_accounts::CodexLogin,
) -> Result<crate::codex_accounts::CodexLogin, String> {
    if current.refresh_token.trim().is_empty() {
        return Err("Codex login expired and has no refresh token — sign in again from the auth center".into());
    }
    let resp = crate::providers::send_with_direct_fallback(|client| client
        .post("https://auth.openai.com/oauth/token").json(&json!({
            "client_id": CLIENT_ID, "grant_type": "refresh_token",
            "refresh_token": current.refresh_token, "scope": "openid profile email",
        }))).await.map_err(|e| format!("token refresh: {e}"))?;
    if !resp.status().is_success() {
        eprintln!(
            "[pane] codex token refresh failed for {}: HTTP {}, credential {}",
            crate::codex_accounts::card_id_for_account(&current),
            resp.status(),
            crate::identity_guard::credential_fingerprint(
                &current.access_token,
                Some(&current.expires_at)
            ),
        );
        return Err(format!(
            "token refresh failed: HTTP {}{}",
            resp.status(),
            super::retry_hint(&resp)
        ));
    }
    let tok: Value = resp.json().await.map_err(|e| format!("token refresh parse: {e}"))?;
    let mut ready = current.clone();
    ready.access_token = tok.get("access_token").and_then(Value::as_str).filter(|s| !s.is_empty())
        .ok_or("refresh response missing access_token")?.to_string();
    if let Some(value) = tok.get("refresh_token").and_then(Value::as_str).filter(|s| !s.is_empty()) { ready.refresh_token = value.into(); }
    if let Some(value) = tok.get("id_token").and_then(Value::as_str).filter(|s| !s.is_empty()) { ready.id_token = value.into(); }
    ready.expires_at = (Utc::now() + chrono::Duration::seconds(tok.get("expires_in").and_then(Value::as_i64).unwrap_or(3600).max(1))).to_rfc3339();
    crate::codex_accounts::save_refreshed_from(base, &current, &ready)
}

/// Codex identity guard (#63-02): the credential's own claims must name the
/// SAME ChatGPT account as the stored row before its quota may publish under
/// this card. Both sides need a value — an older token without the claim is
/// never treated as a mismatch. The account id is authoritative; the email
/// claim only decides when the account claim is absent (a same-account email
/// change must not alert). Failure logs the credential fingerprint, never
/// the secret.
pub(crate) fn verify_login_identity(
    login: &crate::codex_accounts::CodexLogin,
) -> Result<(), String> {
    use crate::identity_guard::{check_identity, IdentityVerdict};
    let claims = jwt_claims(&login.id_token).or_else(|| jwt_claims(&login.access_token));
    let token_account = claims
        .as_ref()
        .and_then(|c| c.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id"))
        .and_then(Value::as_str);
    let token_email = claims
        .as_ref()
        .and_then(|c| c.get("email"))
        .and_then(Value::as_str);
    let stored_email = Some(login.email.as_str()).filter(|s| !s.trim().is_empty());
    let account = check_identity(Some(login.account_id.as_str()), token_account);
    let mismatch = account == IdentityVerdict::Mismatch
        || (account == IdentityVerdict::Missing
            && check_identity(stored_email, token_email) == IdentityVerdict::Mismatch);
    if mismatch {
        eprintln!(
            "[pane] codex identity mismatch on {}: credential {}",
            crate::codex_accounts::card_id_for_account(login),
            crate::identity_guard::credential_fingerprint(
                &login.access_token,
                Some(&login.expires_at)
            ),
        );
        return Err(
            "Codex identity mismatch: this credential belongs to a different ChatGPT account, so its quota was blocked instead of publishing under this card — remove the account and sign in again from the auth center"
                .into(),
        );
    }
    Ok(())
}

struct Access {
    token: String,
    account_id: String,
    plan: Option<String>,
}

/// Credential resolution for the default Codex card: the CLI's own
/// sign-in first, then Pane's own OAuth login from the gear panel
/// (%APPDATA%\Pane\oauth\codex.json — refreshed and written back there,
/// the CLI's files untouched). Extra accounts are always CLI homes.
async fn default_card_access(dir: &std::path::Path) -> Result<Option<Access>, String> {
    if dir.join("auth.json").exists() {
        return load_access(dir).await.map(Some);
    }
    // Pane OAuth subscriptions are queried only through codex_accounts.
    // The bare card belongs exclusively to the user-designated local CLI.
    Ok(None)
}

/// Loads (and if needed refreshes + writes back) the Codex OAuth access
/// token. Shared by the usage fetch and the reset-credit redeem command.
async fn load_access(dir: &std::path::Path) -> Result<Access, String> {
    let path = dir.join("auth.json");
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("read auth.json: {e}"))?;
    let mut doc: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| format!("parse auth.json: {e}"))?;
    let tokens = doc
        .get("tokens")
        .cloned()
        .ok_or("auth.json has no OAuth tokens (signed in with an API key instead?)")?;

    let mut access = tokens
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let refresh = tokens
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let id_token = tokens
        .get("id_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let mut account_id = tokens
        .get("account_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let mut plan: Option<String> = None;
    if let Some(claims) = jwt_claims(&id_token) {
        if let Some(auth) = claims.get("https://api.openai.com/auth") {
            plan = auth
                .get("chatgpt_plan_type")
                .and_then(Value::as_str)
                .map(str::to_string);
            if account_id.is_empty() {
                if let Some(id) = auth.get("chatgpt_account_id").and_then(Value::as_str) {
                    account_id = id.to_string();
                }
            }
        }
    }

    let exp = jwt_claims(&access)
        .and_then(|c| c.get("exp").and_then(Value::as_i64))
        .unwrap_or(0);
    if access.is_empty() || exp <= Utc::now().timestamp() + 60 {
        if refresh.is_empty() {
            return Err("access token expired and no refresh token — run `codex login` again".into());
        }
        let resp = crate::providers::send_with_direct_fallback(|client| {
            client
                .post("https://auth.openai.com/oauth/token")
                .json(&json!({
                    "client_id": CLIENT_ID,
                    "grant_type": "refresh_token",
                    "refresh_token": refresh,
                    "scope": "openid profile email",
                }))
        })
        .await
        .map_err(|e| format!("token refresh: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!(
            "token refresh failed: HTTP {}{}",
            resp.status(),
            super::retry_hint(&resp)
        ));
        }
        let tok: Value = resp.json().await.map_err(|e| format!("token refresh parse: {e}"))?;
        let new_access = tok
            .get("access_token")
            .and_then(Value::as_str)
            .ok_or("refresh response missing access_token")?
            .to_string();

        access = new_access.clone();

        if let Some(t) = doc.get_mut("tokens").filter(|v| v.is_object()) {
            t["access_token"] = Value::from(new_access);
            if let Some(r) = tok.get("refresh_token").and_then(Value::as_str) {
                t["refresh_token"] = Value::from(r);
            }
            if let Some(i) = tok.get("id_token").and_then(Value::as_str) {
                t["id_token"] = Value::from(i);
            }
            doc["last_refresh"] = Value::from(Utc::now().to_rfc3339());
            // Keep a copy of the CLI's own file before touching it, so a bad
            // write can never cost the user their login.
            let _ = std::fs::copy(&path, path.with_extension("json.pane-bak"));
            crate::state_file::write_json_atomic(
                &path,
                serde_json::to_string_pretty(&doc).unwrap_or(raw),
            )
            .map_err(|e| format!("write refreshed auth.json: {e}"))?;
        }
    }

    Ok(Access { token: access, account_id, plan })
}

async fn fetch(dir: &std::path::Path, id: &str, name: &str) -> Result<Snapshot, String> {
    // The Pane OAuth fallback is the DEFAULT card's only — an extra
    // account whose auth.json vanished must not silently show the OAuth
    // account's numbers.
    let auth = if id == ID {
        match default_card_access(dir).await? {
            Some(a) => a,
            None => {
                return Ok(Snapshot::no_credentials(
                    id,
                    name,
                    "Codex sign-in not found. Run `codex login` in a terminal, or sign in from the gear panel.",
                ));
            }
        }
    } else {
        if !dir.join("auth.json").exists() {
            return Ok(Snapshot::no_credentials(
                id,
                name,
                "Codex sign-in not found. Run `codex login` in a terminal, or sign in from the gear panel.",
            ));
        }
        load_access(dir).await?
    };
    fetch_with_access(auth, id, name).await
}

/// The shared usage flow once an account's credentials are resolved — CLI
/// homes, discovered CODEX_HOMEs and Pane-managed logins all land here.
async fn fetch_with_access(auth: Access, id: &str, name: &str) -> Result<Snapshot, String> {
    let (access, account_id) = (auth.token, auth.account_id);
    let mut plan = auth.plan;

    let resp = crate::providers::send_with_direct_fallback(|client| {
        let mut req = client
            .get("https://chatgpt.com/backend-api/wham/usage")
            .bearer_auth(&access);
        if !account_id.is_empty() {
            req = req.header("chatgpt-account-id", &account_id);
        }
        req
    })
    .await
    // The credentials ARE read by now (this runs only with a resolved login);
    // a failure here is the network path, so say so instead of leaking the
    // bare reqwest URL and looking like a missing sign-in.
    .map_err(|e| format!("网络连接失败：无法访问 chatgpt.com（已自动重试代理与直连）— {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "usage endpoint: HTTP {}{}",
            resp.status(),
            super::retry_hint(&resp)
        ));
    }
    let usage: Value = resp.json().await.map_err(|e| format!("usage parse: {e}"))?;

    let mut metrics = usage_windows(&usage);

    // Extra credits are a reported balance, not an inferred quota ceiling.
    // The same serializer that quotes the balance may quote this flag.
    let unlimited = usage
        .pointer("/credits/unlimited")
        .is_some_and(|v| v.as_bool() == Some(true) || v.as_str().map(str::trim) == Some("true"));
    if unlimited {
        metrics.push(Metric::text("Extra credits", "Unlimited".into())
            .with_unlimited_quota(crate::usage_units::UsageUnit::Credits));
    } else if let Some(credits) = credits_balance(&usage) {
        if credits > 0.0 {
            let dollars = credits * 0.04;
            let suffix = format!(" · {credits:.0} credits");
            match super::balance_metric("$", dollars, "Extra credits", &suffix) {
                Some(m) => metrics.push(m),
                None => metrics.push(Metric::text(
                    "Extra credits",
                    format!("${dollars:.2}{suffix}"),
                )),
            }
        } else {
            metrics.push(Metric::text("Extra usage", "$0.00 · 0 credits".into()));
        }
    }

    // Per-credit rows with exact expiry (and a Use button in the UI) from
    // the dedicated endpoint; fall back to the usage body's bare count.
    match fetch_reset_credits(&access, &account_id).await {
        Some(credits) if !credits.is_empty() => {
            let many = credits.len() > 1;
            for (i, (credit_id, expires_at)) in credits.iter().enumerate() {
                let label = if many {
                    format!("Reset credit {}", i + 1)
                } else {
                    "Reset credit".to_string()
                };
                metrics.push(Metric {
                    label,
                    kind: "action".into(),
                    used_percent: None,
                    detail: Some(credit_id.clone()),
                    value: Some("Available".into()),
                    resets_at: *expires_at,
                    period_ms: None,
                    available: None,
                    usage: None,
                    daily_usage: None,
                    quota: None,
                    unlimited_quota_unit: None,
                    pace: None,
                });
            }
        }
        _ => {
            if let Some(count) = usage
                .pointer("/rate_limit_reset_credits/available_count")
                .and_then(Value::as_i64)
            {
                if count > 0 {
                    metrics.push(Metric::text("Reset credits", count.to_string()));
                }
            }
        }
    }
    let reported_plan = usage.get("plan_type").and_then(Value::as_str);
    if reported_plan.is_some_and(|plan| {
        matches!(plan, "ent26" | "enterprise") || plan.starts_with("enterprise_cbp_")
    }) {
        plan = Some("Enterprise".into());
    } else if plan.is_none() {
        plan = reported_plan.map(str::to_string);
    }
    if metrics.is_empty() {
        return Err("usage response returned no quota data".into());
    }
    Ok(Snapshot::ok(id, name, plan, metrics))
}

fn usage_windows(usage: &Value) -> Vec<Metric> {
    let mut metrics = Vec::new();
    let rate_limits = usage
        .get("rate_limit")
        .or_else(|| usage.get("rate_limits"))
        .unwrap_or(usage);
    push_window(
        &mut metrics,
        rate_limits.get("primary_window").or_else(|| rate_limits.get("primary")),
        "Session",
    );
    push_window(
        &mut metrics,
        rate_limits.get("secondary_window").or_else(|| rate_limits.get("secondary")),
        "Weekly",
    );
    if metrics.is_empty() {
        metrics.extend(workspace_spending_limit(usage, Utc::now().timestamp_millis()));
    }
    // Spark (a separate metered model family) lives in additional_rate_limits;
    // only the spark entry is shown, matching the Mac app.
    if let Some(extra_limits) = usage.get("additional_rate_limits").and_then(Value::as_array) {
        let spark = extra_limits.iter().find(|e| {
            ["limit_name", "metered_feature"].iter().any(|k| {
                e.get(*k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.to_lowercase().contains("spark"))
            })
        });
        if let Some(entry) = spark {
            let rl = entry.get("rate_limit").unwrap_or(entry);
            push_window_labeled(&mut metrics, rl.get("primary_window"), "Spark");
            push_window_labeled(&mut metrics, rl.get("secondary_window"), "Spark Weekly");
        }
    }

    metrics
}

fn workspace_spending_limit(usage: &Value, now_ms: i64) -> Option<Metric> {
    let allowance = usage.pointer("/spend_control/individual_limit")?;
    let number = |key: &str| {
        let value = allowance.get(key)?;
        value.as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())
            .filter(|value| value.is_finite())
    };
    let used = number("used").filter(|value| *value >= 0.0)?;
    let limit = number("limit").filter(|value| *value > 0.0)?;
    let unit = allowance.get("unit")?.as_str()?.trim();
    let (unit, detail) = match unit.to_ascii_lowercase().as_str() {
        "usd" => ("USD".into(), format!("${used:.2} / ${limit:.2}")),
        "credit" | "credits" => ("credits".into(), format!("{used:.2} / {limit:.2} credits")),
        currency if currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_lowercase()) => {
            let currency = currency.to_ascii_uppercase();
            let detail = format!("{used:.2} / {limit:.2} {currency}");
            (currency, detail)
        }
        _ => return None,
    };
    let millis = |key| number(key)
        .filter(|seconds| *seconds > 0.0 && *seconds < (i64::MAX / 1000) as f64)
        .map(|seconds| (seconds * 1000.0) as i64);
    let resets_at = millis("reset_at")
        .or_else(|| now_ms.checked_add(millis("reset_after_seconds")?));
    let percent = (used.min(limit) / limit) * 100.0;
    let mut metric = Metric::progress("Workspace spending limit", percent, Some(detail))
        .with_reset(resets_at, None);
    metric.quota = Some(crate::usage_units::QuotaReading { unit, used, limit: Some(limit) });
    Some(metric)
}

/// The credit balance from the usage body. The API serializes it
/// inconsistently — a JSON number in some responses, a quoted string in
/// others (rollout logs show `"balance":"0"`) — so both spellings parse.
/// A missing balance with `has_credits: false` reads as an explicit zero.
fn credits_balance(usage: &Value) -> Option<f64> {
    usage
        .pointer("/credits/balance")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
        .map(|b| b.floor().max(0.0))
        .or_else(|| {
            (usage.pointer("/credits/has_credits").and_then(Value::as_bool) == Some(false))
                .then_some(0.0)
        })
}

#[cfg(test)]
mod tests {
    use super::{credits_balance, identity_from, login_card_name, openai_provenance, usage_windows, workspace_spending_limit};
    use base64::Engine;
    use serde_json::json;

    #[test]
    fn enterprise_seat_uses_the_workspace_spending_limit() {
        let usage = json!({
            "plan_type": "ent26",
            "rate_limit": null,
            "spend_control": {"individual_limit": {
                "unit": "usd", "limit": "500", "used": "117.53",
                "used_percent": 23, "reset_at": "1798761600"
            }}
        });
        let rows = usage_windows(&usage);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.label, "Workspace spending limit");
        assert_eq!(row.detail.as_deref(), Some("$117.53 / $500.00"));
        assert!((row.used_percent.unwrap() - 23.506).abs() < 1e-9);
        assert_eq!(row.resets_at, Some(1_798_761_600_000));
        assert_eq!(row.period_ms, None);
        let quota = row.quota.as_ref().unwrap();
        assert_eq!(quota.unit, "USD");
        assert_eq!(quota.limit, Some(500.0));
        assert_eq!(quota.used, 117.53);
    }

    #[test]
    fn recurring_windows_win_over_a_workspace_spending_limit() {
        let usage = json!({
            "plan_type": "plus",
            "rate_limit": {
                "primary_window": {"limit_window_seconds": 18000, "used_percent": 30},
                "secondary_window": {"limit_window_seconds": 604800, "used_percent": 12}
            },
            "spend_control": {"individual_limit": {"unit": "usd", "limit": 500, "used": 20}}
        });
        let rows = usage_windows(&usage);
        assert_eq!(rows.iter().map(|row| row.label.as_str()).collect::<Vec<_>>(), ["Session", "Weekly"]);
    }

    #[test]
    fn workspace_limit_preserves_credits_and_requires_real_figures() {
        let usage = |limit, used| json!({"spend_control": {"individual_limit": {
            "unit": "credit", "limit": limit, "used": used, "reset_after_seconds": "30"
        }}});
        let row = workspace_spending_limit(&usage(json!(100), json!(101.25)), 10_000).unwrap();
        assert_eq!(row.quota.unwrap().unit, "credits");
        assert_eq!(row.used_percent, Some(100.0));
        assert_eq!(row.resets_at, Some(40_000));
        for (limit, used) in [(json!(0), json!(0)), (json!(100), json!(null)), (json!(100), json!("NaN")), (json!(100), json!(-1))] {
            assert!(workspace_spending_limit(&usage(limit, used), 10_000).is_none());
        }
    }

    #[test]
    fn account_cards_keep_the_provider_name_before_the_account_identity() {
        let login = |label: &str, email: &str| crate::codex_accounts::CodexLogin {
            account_id: "acct-12345678".into(),
            email: email.into(),
            label: label.into(),
            access_token: String::new(),
            refresh_token: String::new(),
            id_token: String::new(),
            expires_at: String::new(),
            added_at: 0,
            imported_from_backup: false,
            generation: 0,
        };
        // The overview card's internal name must stay the provider name; the
        // account email/label is a suffix, never the whole title.
        assert_eq!(login_card_name(&login("user@example.com", "user@example.com")), "Codex — user@example.com");
        assert_eq!(login_card_name(&login("Work", "user@example.com")), "Codex — Work");
        assert_eq!(login_card_name(&login("", "user@example.com")), "Codex — user@example.com");
        assert!(login_card_name(&login("", "")).starts_with("Codex @"));
    }

    fn fake_id_token(claims: serde_json::Value) -> String {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&claims).unwrap());
        format!("x.{payload}.y")
    }

    #[test]
    fn multi_source_local_discovery_dedupes_default_and_extra_homes() {
        for family in ["codex", "claude"] {
            let base = std::env::temp_dir().join(format!("pane-local-sources-{family}-{}", std::process::id()));
            let roots: Vec<_> = ["default", "same-default", "extra", "same-extra"].iter().map(|name| base.join(name)).collect();
            for (index, dir) in roots.iter().enumerate() {
                std::fs::create_dir_all(dir).unwrap();
                let id = if index < 2 { "default-id" } else { "extra-id" };
                if family == "codex" {
                    let token = fake_id_token(json!({"email":"synthetic@example.com", "https://api.openai.com/auth":{"chatgpt_account_id":id}}));
                    std::fs::write(dir.join("auth.json"), json!({"tokens":{"account_id":id,"id_token":token,"access_token":"synthetic"}}).to_string()).unwrap();
                } else {
                    std::fs::write(dir.join(".credentials.json"), r#"{"claudeAiOauth":{}}"#).unwrap();
                    std::fs::write(dir.join(".claude.json"), json!({"oauthAccount":{"accountUuid":id,"emailAddress":"synthetic@example.com"}}).to_string()).unwrap();
                }
            }
            let ids: Vec<String> = if family == "codex" {
                super::discover_extra_accounts_at(roots[0].clone(), roots.clone()).into_iter().map(|a|a.id).collect()
            } else {
                crate::providers::claude::discover_extra_accounts_at(roots[0].clone(), roots.clone()).into_iter().map(|a|a.id).collect()
            };
            assert_eq!(ids, vec![format!("{family}@extraid")], "{family}: one account across repeated sources");
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn provenance_requires_openais_claim_namespace() {
        // A foreign auth.json with the right field SHAPE but no OpenAI
        // claim — the misclassification case — must not pass.
        let foreign = json!({"tokens": {"account_id": "some-other-account",
            "access_token": "foreign-access", "refresh_token": "foreign-refresh"}});
        assert!(!openai_provenance(&foreign));
        // Even with a JWT id_token, foreign claims don't count.
        let foreign_jwt = json!({"tokens": {"account_id": "acct",
            "id_token": fake_id_token(json!({"iss": "https://example.com"}))}});
        assert!(!openai_provenance(&foreign_jwt));
        // A real Codex login carries OpenAI's claim namespace.
        let real = json!({"tokens": {"account_id": "acct",
            "id_token": fake_id_token(json!({
                "https://api.openai.com/auth": {"chatgpt_account_id": "acct"}}))}});
        assert!(openai_provenance(&real));
        assert!(!openai_provenance(&json!({})));
    }

    #[test]
    fn codex_identity_extraction_is_validation() {
        // account_id field wins; email claim labels the card.
        let direct = json!({"tokens": {"account_id": "acct-1",
            "id_token": fake_id_token(json!({"email": "e@corp.com"}))}});
        assert_eq!(identity_from(&direct), Some(("acct-1".into(), Some("e@corp.com".into()))));
        // Empty account_id falls through to the id_token's ChatGPT claim.
        let via_claim = json!({"tokens": {"account_id": "",
            "id_token": fake_id_token(json!({
                "https://api.openai.com/auth": {"chatgpt_account_id": "acct-2"}}))}});
        assert_eq!(identity_from(&via_claim), Some(("acct-2".into(), None)));
        // Neither → no identity → no card.
        let anonymous = json!({"tokens": {"access_token": "k"}});
        assert_eq!(identity_from(&anonymous), None);
        assert_eq!(identity_from(&json!({})), None);
    }

    #[test]
    fn credit_balance_parses_number_and_string_spellings() {
        // String balance (the shape rollout logs show) — the bug that made
        // a freshly bought balance vanish from the card entirely.
        let s = json!({"credits": {"has_credits": true, "balance": "2500"}});
        assert_eq!(credits_balance(&s), Some(2500.0));
        // Number balance.
        let n = json!({"credits": {"has_credits": true, "balance": 125.0}});
        assert_eq!(credits_balance(&n), Some(125.0));
        // No balance field, explicitly no credits → explicit zero row.
        let none = json!({"credits": {"has_credits": false}});
        assert_eq!(credits_balance(&none), Some(0.0));
        // No credits object at all → no row.
        assert_eq!(credits_balance(&json!({})), None);
    }

    fn login_with(
        account_id: &str,
        email: &str,
        claims: Option<serde_json::Value>,
    ) -> crate::codex_accounts::CodexLogin {
        crate::codex_accounts::CodexLogin {
            account_id: account_id.into(),
            email: email.into(),
            label: String::new(),
            access_token: "synthetic-access".into(),
            refresh_token: "rt".into(),
            id_token: claims.map(fake_id_token).unwrap_or_default(),
            expires_at: String::new(),
            added_at: 0,
            imported_from_backup: false,
            generation: 0,
        }
    }

    #[test]
    fn identity_guard_hit_miss_and_missing_field() {
        // HIT: the credential's chatgpt_account_id equals the stored card id.
        let matched = login_with(
            "acct-1",
            "me@corp.com",
            Some(json!({"email": "me@corp.com",
                "https://api.openai.com/auth": {"chatgpt_account_id": "acct-1"}})),
        );
        assert!(super::verify_login_identity(&matched).is_ok());
        // MISS: a rebound credential names a different account → alert, and
        // the secret never appears in the message.
        let rebound = login_with(
            "acct-1",
            "me@corp.com",
            Some(json!({"email": "me@corp.com",
                "https://api.openai.com/auth": {"chatgpt_account_id": "acct-2"}})),
        );
        let err = super::verify_login_identity(&rebound).unwrap_err();
        assert!(err.contains("identity mismatch"));
        assert!(!err.contains("synthetic-access"), "secret leaked into the alert");
        // MISSING field: an older token without the account claim is never a
        // mismatch when the email still agrees.
        let no_claim = login_with(
            "acct-1",
            "me@corp.com",
            Some(json!({"email": "me@corp.com"})),
        );
        assert!(super::verify_login_identity(&no_claim).is_ok());
        // No account claim AND a different email → the email decides: alert.
        let email_only = login_with(
            "acct-1",
            "me@corp.com",
            Some(json!({"email": "someone@else.com"})),
        );
        assert!(super::verify_login_identity(&email_only).is_err());
        // No identity claims at all → both sides missing → not a mismatch.
        let no_token = login_with("acct-1", "me@corp.com", None);
        assert!(super::verify_login_identity(&no_token).is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_racing_login_refreshes_do_exactly_one_refresh() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let base = std::env::temp_dir()
            .join(format!("pane-codex-lock-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let account_id = "lock-race-unique";
        let seed = crate::codex_accounts::CodexLogin {
            account_id: account_id.into(),
            email: "race@example.com".into(),
            label: "Race".into(),
            // Non-empty but expired (the store filters empty tokens out):
            // both racers see a row that needs a refresh.
            access_token: "expired-token".into(),
            refresh_token: "rt-race".into(),
            id_token: String::new(),
            expires_at: (chrono::Utc::now() - chrono::Duration::seconds(120)).to_rfc3339(),
            added_at: 0,
            imported_from_backup: false,
            generation: 0,
        };
        crate::codex_accounts::save_accounts_to(&base, &[seed]).unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let base = base.clone();
            let counter = counter.clone();
            handles.push(tokio::spawn(async move {
                let refresh_base = base.clone();
                let refresh_counter = counter.clone();
                let refresh = move |current: crate::codex_accounts::CodexLogin| {
                    Box::pin(async move {
                        refresh_counter.fetch_add(1, Ordering::SeqCst);
                        // A little latency so the loser genuinely queues behind
                        // the per-account lock instead of trailing by luck.
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                        let mut refreshed = current.clone();
                        refreshed.access_token = "refreshed-token".into();
                        refreshed.refresh_token = "rt-rotated".into();
                        refreshed.expires_at =
                            (chrono::Utc::now() + chrono::Duration::seconds(3600)).to_rfc3339();
                        crate::codex_accounts::save_refreshed_from(
                            &refresh_base,
                            &current,
                            &refreshed,
                        )
                    }) as super::BoxRefresh<'static>
                };
                // Both racers observed generation 0 before waiting.
                super::resolve_login_under_lock(&base, account_id, 0, refresh).await
            }));
        }
        for handle in handles {
            handle.await.unwrap().unwrap();
        }
        assert_eq!(counter.load(Ordering::SeqCst), 1, "exactly one real refresh");
        let stored = crate::codex_accounts::load_accounts_from(&base);
        let row = stored.iter().find(|r| r.account_id == account_id).unwrap();
        assert_eq!(row.generation, 1, "generation advanced once");
        assert_eq!(row.access_token, "refreshed-token");
        crate::codex_accounts::save_accounts_to(&base, &[]).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }
}

const CREDITS_URL: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";

/// Epoch seconds, epoch ms, or RFC3339 → epoch ms.
fn parse_expiry_ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => {
            let n = n.as_i64()?;
            Some(if n < 1_000_000_000_000 { n * 1000 } else { n })
        }
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp_millis()),
        _ => None,
    }
}

/// Best-effort: still-available credits as (id, expires_at ms), soonest
/// expiry first. The extra headers mirror the Codex desktop client.
async fn fetch_reset_credits(access: &str, account_id: &str) -> Option<Vec<(String, Option<i64>)>> {
    let resp = crate::providers::send_with_direct_fallback(|client| {
        let mut req = client
            .get(CREDITS_URL)
            .bearer_auth(access)
            .header("Accept", "application/json")
            .header("OpenAI-Beta", "codex-1")
            .header("originator", "Codex Desktop");
        if !account_id.is_empty() {
            req = req.header("chatgpt-account-id", account_id);
        }
        req
    })
    .await
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let doc: Value = resp.json().await.ok()?;
    let credits = doc.get("credits").and_then(Value::as_array)?;
    let mut out: Vec<(String, Option<i64>)> = credits
        .iter()
        .filter(|c| match c.get("status").and_then(Value::as_str) {
            // Some tenants omit status even when available_count says credits exist.
            Some(s) => s.eq_ignore_ascii_case("available"),
            None => true,
        })
        .filter_map(|c| {
            let id = c
                .get("id")
                .or_else(|| c.get("credit_id"))
                .and_then(Value::as_str)?
                .to_string();
            Some((id, parse_expiry_ms(c.get("expires_at"))))
        })
        .collect();
    out.sort_by_key(|(_, e)| e.unwrap_or(i64::MAX));
    Some(out)
}

/// Consumes one banked reset credit — irreversible; the UI confirms first.
/// POST /consume with a fresh idempotency key; the windows reset server-side.
pub async fn redeem_credit(provider_id: &str, credit_id: &str) -> Result<String, String> {
    // Route the redeem to the account whose card offered the credit — an
    // extra account's Use button must spend ITS credit, not the default
    // login's (upstream's CodexResetClaimRouter, in one lookup).
    let auth = if provider_id == ID {
        default_card_access(&default_home()).await?.ok_or("Codex sign-in not found")?
    } else if let Some(login) = crate::codex_accounts::load_with_imported_single_login().into_iter()
        .find(|login| crate::codex_accounts::card_id_for_account(login) == provider_id) {
        login_access(&login).await?
    } else {
        let dir = discover_extra_accounts().into_iter().find(|a| a.id == provider_id)
            .map(|a| a.dir).ok_or_else(|| format!("unknown Codex account: {provider_id}"))?;
        load_access(&dir).await?
    };
    let redeem_request_id = format!(
        "openusage-{}-{}",
        Utc::now().timestamp_millis(),
        std::process::id()
    );
    let mut req = http()
        .post(format!("{CREDITS_URL}/consume"))
        .bearer_auth(&auth.token)
        .header("Accept", "application/json")
        .header("OpenAI-Beta", "codex-1")
        .header("originator", "Codex Desktop")
        .json(&json!({ "credit_id": credit_id, "redeem_request_id": redeem_request_id }));
    if !auth.account_id.is_empty() {
        req = req.header("chatgpt-account-id", &auth.account_id);
    }
    let resp = req.send().await.map_err(|e| format!("consume request: {}", super::error_chain(&e)))?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        let msg = body
            .get("detail")
            .and_then(Value::as_str)
            .or_else(|| body.get("error").and_then(Value::as_str))
            .unwrap_or("request failed");
        return Err(format!("HTTP {status}: {msg}"));
    }
    let windows = body.get("windows_reset").and_then(Value::as_i64).unwrap_or(0);
    Ok(if windows > 0 {
        format!("Codex limits reset ({windows} window{})", if windows == 1 { "" } else { "s" })
    } else {
        "Reset credit redeemed".to_string()
    })
}

fn push_window(metrics: &mut Vec<Metric>, node: Option<&Value>, fallback_label: &str) {
    push_window_inner(metrics, node, fallback_label, false);
}

/// Like push_window but keeps the given label (Spark rows must not be
/// auto-renamed to Session/Weekly by window length).
fn push_window_labeled(metrics: &mut Vec<Metric>, node: Option<&Value>, label: &str) {
    push_window_inner(metrics, node, label, true);
}

fn push_window_inner(metrics: &mut Vec<Metric>, node: Option<&Value>, label_in: &str, forced: bool) {
    let Some(node) = node else { return };
    let Some(used) = node.get("used_percent").and_then(Value::as_f64) else { return };
    let window_seconds = node
        .get("limit_window_seconds")
        .and_then(Value::as_i64)
        .or_else(|| node.get("window_minutes").and_then(Value::as_i64).map(|m| m * 60));
    let label = if forced {
        label_in
    } else {
        match window_seconds {
            Some(s) if s > 21_600 => "Weekly", // longer than 6 hours
            Some(_) => "Session",
            None => label_in,
        }
    };
    let period_ms = window_seconds
        .map(|s| s * 1000)
        .unwrap_or(if label.contains("Weekly") { 7 * 86_400_000 } else { 5 * 3_600_000 });
    let now_ms = Utc::now().timestamp_millis();
    let resets_at = node
        .get("reset_at")
        .and_then(Value::as_i64)
        .map(|s| if s < 1_000_000_000_000 { s * 1000 } else { s })
        .or_else(|| {
            node.get("reset_after_seconds")
                .or_else(|| node.get("resets_in_seconds"))
                .and_then(Value::as_i64)
                .map(|s| now_ms + s * 1000)
        });
    // Percentages show as Codex reports them (it floors to whole percents,
    // so an untouched window can read 1%) — the Mac dropped its old ≤1%→0
    // normalization because it masked real early usage; near-empty windows
    // are kept calm on the pacing side instead.
    metrics.push(Metric::progress(label, used, None).with_reset(resets_at, Some(period_ms)));
}
