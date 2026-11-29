//! Which account cards exist right now.
//!
//! Two callers need this answer for different reasons, and they are not the
//! same set:
//! - `configured_card_ids` feeds the **cached first paint**: every account
//!   the stores can name, including the ones the live fan-out will later
//!   dedupe against a bare family card.
//! - `managed_identities` feeds **snapshot identity retention**: the managed
//!   single-login preview plus the bare family id each account belongs to.
//!
//! Keeping both here makes the difference explicit instead of hiding two
//! near-copies in the composition root. The UI account list is a third
//! shape (rows with labels) and stays in `lib.rs`.

use crate::{
    accounts, antigravity_accounts, codex_accounts, cursor_accounts, identity, login_accounts,
    oauth, provider_catalog, providers,
};
use std::collections::{HashMap, HashSet};

pub(crate) fn is_extra_account_card_id(id: &str) -> bool {
    id.split_once('@')
        .is_some_and(|(family, fingerprint)| {
            !fingerprint.is_empty() && provider_catalog::supports_extra_accounts(family)
        })
}

pub(crate) fn configured_card_ids() -> HashSet<String> {
    let mut ids: HashSet<String> = provider_catalog::provider_definitions()
        .iter()
        .filter(|definition| definition.supports_extra_accounts)
        .flat_map(|definition| {
            accounts::load_accounts(definition.family_id)
                .into_iter()
                .map(move |account| accounts::card_id_for_account(definition.family_id, &account))
        })
        .collect();
    // Antigravity slots and Cursor imported accounts use their own
    // fingerprint domains — without these the cached first paint would
    // filter their cards out until the live fetch lands.
    ids.extend(
        antigravity_accounts::load_slots()
            .iter()
            .map(antigravity_accounts::card_id_for_slot),
    );
    ids.extend(
        cursor_accounts::load_accounts()
            .iter()
            .map(cursor_accounts::card_id_for_account),
    );
    // Pane-managed Codex logins are accounts too (their own store file).
    ids.extend(
        codex_accounts::load_with_imported_single_login()
            .iter()
            .map(codex_accounts::card_id_for_account),
    );
    // ... except the one the bare `codex` card already renders. The live
    // fan-out dedupes by ChatGPT account id; without the same fingerprint
    // here, the boot cache paints that account twice until the fetch lands.
    let codex_default = providers::codex::default_identity();
    codex_accounts::remove_default_identity_card(&mut ids, codex_default.as_deref());
    // Pane-managed Copilot/Grok logins (login_accounts stores, same deal).
    for family in login_accounts::LOGIN_FAMILIES {
        ids.extend(
            login_accounts::load_with_imported_single_login(family)
                .iter()
                .map(|login| login_accounts::card_id_for_account(family, login)),
        );
    }
    // One/New API relay sites are accounts too — their card ids come from
    // the site store (one per key, plus token-only sites), not accounts.rs.
    ids.extend(providers::onenewapi::key_card_ids());
    ids
}

pub(crate) fn cached_extra_account_id_is_configured(
    id: &str,
    configured: &HashSet<String>,
) -> bool {
    !is_extra_account_card_id(id) || configured.contains(id)
}

/// `id -> identity` for the managed stores. Bare family ids map to the
/// account that bare card renders (the web-session's first row, the legacy
/// OAuth slot, or Codex's default identity).
pub(crate) fn managed_identities() -> HashMap<String, String> {
    let mut ids = HashMap::new();
    for slot in antigravity_accounts::load_slots() {
        let id = antigravity_accounts::card_id_for_slot(&slot);
        ids.insert(id.clone(), id);
    }
    for account in cursor_accounts::preview_accounts_from(&providers::config_dir()) {
        let id = cursor_accounts::card_id_for_account(&account);
        ids.insert(id.clone(), id);
    }
    for family in login_accounts::LOGIN_FAMILIES {
        let rows = login_accounts::preview_single_login_from(&providers::config_dir(), family);
        for row in &rows {
            let id = login_accounts::card_id_for_account(family, row);
            ids.insert(id.clone(), id);
        }
        let bare = if provider_catalog::is_web_session(family) {
            rows.first()
                .map(|row| login_accounts::card_id_for_account(family, row))
        } else {
            oauth::peek_from(&providers::config_dir().join("oauth"), family).map(|slot| {
                slot.account_id
                    .filter(|id| !id.is_empty())
                    .unwrap_or_else(|| {
                        identity::stable_card_id(
                            family,
                            b"oauth-slot",
                            slot.access_token.as_bytes(),
                        )
                    })
            })
        };
        ids.insert(family.to_string(), bare.unwrap_or_default());
    }
    for row in codex_accounts::preview_single_login_from(&providers::config_dir()) {
        let id = codex_accounts::card_id_for_account(&row);
        ids.insert(id.clone(), id);
    }
    let bare_codex = providers::codex::default_identity().or_else(|| {
        oauth::peek_from(&providers::config_dir().join("oauth"), "codex").map(|slot| {
            slot.account_id.unwrap_or_else(|| {
                identity::stable_card_id("codex", b"oauth-slot", slot.access_token.as_bytes())
            })
        })
    });
    ids.insert("codex".into(), bare_codex.unwrap_or_default());
    ids
}
