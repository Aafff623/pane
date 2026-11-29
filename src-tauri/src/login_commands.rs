//! OAuth / browser-login command surface.
//!
//! These wrappers exist only to satisfy Tauri's command registration: the
//! protocols, pending-login state and persistence live in `oauth`,
//! `cursor_oauth`, `codex_login`, `kiro_login`, `qoder_login`,
//! `codebuddy_login`, `windsurf_login`, `trae_login` and `zed_login`. Keeping
//! them here leaves `lib.rs` as the composition root instead of a second
//! command table.
//!
//! `cursor_oauth_poll` is the one exception with policy in it: importing and
//! deduplicating a Cursor account is the ONLY place a Cursor OAuth login
//! becomes a stored account, so that rule stays next to its command.

use crate::{
    codebuddy_login, codex_login, cursor_accounts, cursor_oauth, kiro_login, oauth, qoder_login,
    trae_login, windsurf_login, zed_login,
};

/// Starts Pane's own OAuth device-code login (Codex / Grok). Returns the
/// user code + verification URL for the panel to show and open; the
/// frontend then polls oauth_poll.
#[tauri::command]
pub async fn oauth_start(provider: String) -> Result<oauth::StartResponse, String> {
    oauth::start(&provider).await
}

/// Starts a Cursor PKCE browser login (cockpit-style deep link + poll).
#[tauri::command]
pub fn cursor_oauth_start() -> Result<cursor_oauth::CursorOAuthStart, String> {
    cursor_oauth::start_login()
}

/// One poll tick of a pending Cursor login. `done` carries the imported
/// account once the browser login completes; error on terminal failure.
/// On success the account is deduped by token fingerprint and persisted —
/// this is the ONLY place an OAuth login becomes a stored account.
#[tauri::command]
pub async fn cursor_oauth_poll(login_id: String) -> cursor_oauth::CursorOAuthPoll {
    let mut poll = cursor_oauth::poll_login(&login_id).await;
    if let Some(account) = poll.account.take() {
        let id = cursor_accounts::card_id_for_account(&account);
        let mut accounts = cursor_accounts::load_accounts();
        if accounts
            .iter()
            .any(|a| cursor_accounts::card_id_for_account(a) == id)
        {
            poll.error = Some("该 Cursor 账号已存在".into());
        } else {
            accounts.push(account);
            if let Err(error) = cursor_accounts::save_accounts(&accounts) {
                poll.error = Some(error);
            }
        }
    }
    poll
}

/// Cancels a pending Cursor login.
#[tauri::command]
pub fn cursor_oauth_cancel(login_id: Option<String>) {
    cursor_oauth::cancel_login(login_id.as_deref());
}

/// Imports Cursor accounts from a cockpit-compatible JSON (single object,
/// array, or {accounts:[...]}); fields accept camelCase/snake aliases.
#[tauri::command]
pub fn cursor_import(json_content: String) -> Result<usize, String> {
    cursor_accounts::import_from_json(&json_content).map(|accounts| accounts.len())
}

/// One poll tick of a pending device-code login. Not an Err while the
/// user is still authorizing — the `done`/`error` fields carry the state.
#[tauri::command]
pub async fn oauth_poll(provider: String, device_auth_id: String) -> oauth::PollResponse {
    oauth::poll(&provider, &device_auth_id).await
}

#[tauri::command]
pub fn oauth_cancel(provider: String, device_auth_id: String) {
    oauth::cancel(&provider, &device_auth_id);
}

/// Starts the Codex browser PKCE login (127.0.0.1:1455 loopback). Errors
/// with "CODEX_OAUTH_PORT_IN_USE" when the Codex CLI owns the port — the
/// frontend then falls back to the device-code flow.
#[tauri::command]
pub fn codex_login_start() -> Result<codex_login::LoginStart, String> {
    codex_login::start()
}

/// Manual callback fallback for the loopback login (#63-04): the pasted text
/// may be a full URL, a path with query, or only the query.
#[tauri::command]
pub fn codex_paste_callback(login_id: String, input: String) -> Result<(), String> {
    codex_login::submit_callback(&login_id, &input)
}

#[tauri::command]
pub async fn codex_login_poll(login_id: String) -> codex_login::LoginPoll {
    codex_login::poll(&login_id).await
}

#[tauri::command]
pub fn codex_login_cancel(login_id: String) {
    codex_login::cancel(&login_id);
}

/// Kiro browser PKCE login (app.kiro.dev portal + fixed-port callback):
/// start → open the auth URL → poll until the token exchange completes.
#[tauri::command]
pub fn kiro_login_start() -> Result<kiro_login::LoginStart, String> {
    kiro_login::start()
}

#[tauri::command]
pub async fn kiro_login_poll(login_id: String) -> kiro_login::LoginPoll {
    kiro_login::poll(&login_id).await
}

#[tauri::command]
pub fn kiro_login_cancel(login_id: String) {
    kiro_login::cancel(&login_id);
}

/// Qoder device login (qoder.com selection page + openapi deviceToken
/// poll): start → open the auth URL → poll until the token lands.
#[tauri::command]
pub fn qoder_login_start() -> Result<qoder_login::LoginStart, String> {
    qoder_login::start()
}

#[tauri::command]
pub async fn qoder_login_poll(login_id: String) -> qoder_login::LoginPoll {
    qoder_login::poll(&login_id).await
}

#[tauri::command]
pub fn qoder_login_cancel(login_id: String) {
    qoder_login::cancel(&login_id);
}

/// CodeBuddy family (Tencent) scan login: auth/state → browser page →
/// auth/token poll. The family table supplies host + platform, so each
/// member gets its own command triple under the frontend's
/// `<family>_login_*` naming convention.
#[tauri::command]
pub async fn codebuddy_login_start() -> Result<codebuddy_login::LoginStart, String> {
    codebuddy_login::start(codebuddy_login::known_family("codebuddy")).await
}

#[tauri::command]
pub async fn codebuddycn_login_start() -> Result<codebuddy_login::LoginStart, String> {
    codebuddy_login::start(codebuddy_login::known_family("codebuddycn")).await
}

#[tauri::command]
pub async fn workbuddy_login_start() -> Result<codebuddy_login::LoginStart, String> {
    codebuddy_login::start(codebuddy_login::known_family("workbuddy")).await
}

#[tauri::command]
pub async fn workbuddyai_login_start() -> Result<codebuddy_login::LoginStart, String> {
    codebuddy_login::start(codebuddy_login::known_family("workbuddyai")).await
}

#[tauri::command]
pub async fn codebuddy_login_poll(login_id: String) -> codebuddy_login::LoginPoll {
    codebuddy_login::poll(&login_id).await
}

#[tauri::command]
pub async fn codebuddycn_login_poll(login_id: String) -> codebuddy_login::LoginPoll {
    codebuddy_login::poll(&login_id).await
}

#[tauri::command]
pub async fn workbuddy_login_poll(login_id: String) -> codebuddy_login::LoginPoll {
    codebuddy_login::poll(&login_id).await
}

#[tauri::command]
pub async fn workbuddyai_login_poll(login_id: String) -> codebuddy_login::LoginPoll {
    codebuddy_login::poll(&login_id).await
}

#[tauri::command]
pub fn codebuddy_login_cancel(login_id: String) {
    codebuddy_login::cancel(&login_id);
}

#[tauri::command]
pub fn codebuddycn_login_cancel(login_id: String) {
    codebuddy_login::cancel(&login_id);
}

#[tauri::command]
pub fn workbuddy_login_cancel(login_id: String) {
    codebuddy_login::cancel(&login_id);
}

#[tauri::command]
pub fn workbuddyai_login_cancel(login_id: String) {
    codebuddy_login::cancel(&login_id);
}

/// Windsurf browser login (implicit flow on an ephemeral loopback port,
/// then the seat-management key exchange): start → open the auth URL →
/// poll until the callback lands.
#[tauri::command]
pub fn windsurf_login_start() -> Result<windsurf_login::LoginStart, String> {
    windsurf_login::start()
}

#[tauri::command]
pub async fn windsurf_login_poll(login_id: String) -> windsurf_login::LoginPoll {
    windsurf_login::poll(&login_id).await
}

#[tauri::command]
pub fn windsurf_login_cancel(login_id: String) {
    windsurf_login::cancel(&login_id);
}

/// Trae (international) browser login: GetLoginGuidance → the IDE's
/// authorization page → loopback /authorize → auth-code exchange.
#[tauri::command]
pub async fn trae_login_start() -> Result<trae_login::LoginStart, String> {
    trae_login::start().await
}

#[tauri::command]
pub async fn trae_login_poll(login_id: String) -> trae_login::LoginPoll {
    trae_login::poll(&login_id).await
}

#[tauri::command]
pub fn trae_login_cancel(login_id: String) {
    trae_login::cancel(&login_id);
}

/// Zed native-app sign-in (ephemeral loopback port + an RSA-sealed
/// access token): start → open the auth URL → poll until the callback
/// lands.
#[tauri::command]
pub fn zed_login_start() -> Result<zed_login::LoginStart, String> {
    zed_login::start()
}

#[tauri::command]
pub async fn zed_login_poll(login_id: String) -> zed_login::LoginPoll {
    zed_login::poll(&login_id).await
}

#[tauri::command]
pub fn zed_login_cancel(login_id: String) {
    zed_login::cancel(&login_id);
}

/// Deletes Pane's own OAuth credential file for the provider. The CLI's
/// sign-in is untouched.
#[tauri::command]
pub fn oauth_logout(provider: String) -> Result<(), String> {
    oauth::logout(&provider)
}
