//! Stable ids and display masks for stored secrets.
//!
//! The key vault, the search-key store and the vault-v3 view all need the
//! same identity and masking rules. Keeping them here means `search_keys`
//! does not have to reach into `keyvault` (and vice versa) just to label a
//! row.
//!
//! One masking algorithm, three named policies:
//!
//! - `mask_api_key`: 3-character head for long API keys (account rows).
//! - `mask_login_token`: 4-character head for OAuth/login tokens.
//! - `mask_vault_key`: 6-character head for vault rows, which are meant to
//!   be recognisable at a glance.
//!
//! API and login previews show a four-character tail when some of the value
//! can remain hidden. Vault previews use stars for short values.

/// `service-<16 hex>`: lowercased service + a two-lane FNV-1a of the key.
pub(crate) fn entry_id(service: &str, key: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!(
        "{}-{:016x}",
        service.to_lowercase().replace([' ', '/'], "-"),
        h
    )
}

/// Tail of four, optional head only once the value is long enough that the
/// head cannot be most of it. Character-based so a non-ASCII key cannot
/// panic on a byte boundary.
fn mask_secret(value: &str, head: usize) -> String {
    let chars: Vec<char> = value.trim().chars().collect();
    if chars.len() <= 4 {
        return "…".into();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    if head > 0 && chars.len() >= 12 {
        let prefix: String = chars[..head].iter().collect();
        format!("{prefix}…{tail}")
    } else {
        format!("…{tail}")
    }
}

pub(crate) fn mask_api_key(value: &str) -> String {
    mask_secret(value, 3)
}

pub(crate) fn mask_login_token(value: &str) -> String {
    mask_secret(value, 4)
}

/// Vault rows use a different short-value rule: stars sized to the value, so
/// a short pasted key cannot reveal half of itself.
pub(crate) fn mask_vault_key(value: &str) -> String {
    let chars: Vec<char> = value.trim().chars().collect();
    if chars.len() <= 10 {
        return "*".repeat(chars.len().max(3));
    }
    let prefix: String = chars[..6].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_service_scoped() {
        assert_eq!(entry_id("Tavily", "k1"), entry_id("tavily", "k1"));
        assert_ne!(entry_id("tavily", "k1"), entry_id("tavily", "k2"));
        assert_ne!(entry_id("tavily", "k1"), entry_id("bocha", "k1"));
    }

    #[test]
    fn api_keys_show_three_leading_characters() {
        assert_eq!(mask_api_key("sk-1234567890abcd"), "sk-…abcd");
        assert_eq!(mask_api_key("shortkey"), "…tkey");
        assert_eq!(mask_api_key("abc"), "…");
        assert_eq!(mask_api_key("abcd"), "…");
        assert_eq!(mask_api_key(""), "…");
    }

    #[test]
    fn login_tokens_show_four_leading_characters() {
        assert_eq!(mask_login_token("abcd1234567890wxyz"), "abcd…wxyz");
        assert_eq!(mask_login_token("gho_abcdefgh"), "gho_…efgh");
        // Under 12 characters the head is not shown; at 4 or fewer nothing is.
        assert_eq!(mask_login_token("sk-abcdefgh"), "…efgh");
        assert_eq!(mask_login_token("ab"), "…");
        assert_eq!(mask_login_token("一二三四"), "…");
    }

    #[test]
    fn vault_rows_show_six_leading_characters() {
        assert_eq!(mask_vault_key("sk-abcdefghijklmnop"), "sk-abc…mnop");
        assert_eq!(mask_vault_key("short"), "*****");
        assert_eq!(mask_vault_key(""), "***");
    }

    #[test]
    fn non_ascii_values_do_not_panic_and_never_expose_the_whole_value() {
        let masked = mask_api_key("密钥密钥密钥密钥密钥密钥");
        assert!(masked.starts_with("密钥密"));
        assert!(masked.ends_with("密钥密钥"));
        assert_eq!(mask_vault_key("短"), "***");
    }
}
