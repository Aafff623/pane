//! Stable ids and display masks for stored secrets.
//!
//! The key vault, the search-key store and the vault-v3 view all need the
//! same identity and masking rules. Keeping them here means `search_keys`
//! does not have to reach into `keyvault` (and vice versa) just to label a
//! row.
//!
//! The mask intentionally shows the head: vault rows are meant to be
//! recognisable at a glance. `accounts::mask_key` is a different display
//! (3-head) and is not merged into this one.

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

/// Six leading characters and the last four. Short values collapse to stars
/// so a two-character secret never reveals half of itself.
pub(crate) fn mask_key(key: &str) -> String {
    let k = key.trim();
    if k.len() <= 10 {
        return "*".repeat(k.len().max(3));
    }
    format!("{}…{}", &k[..6], &k[k.len() - 4..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_head_and_tail_only() {
        assert_eq!(mask_key("sk-abcdefghijklmnop"), "sk-abc…mnop");
        assert_eq!(mask_key("short"), "*****");
        assert_eq!(mask_key(""), "***");
    }

    #[test]
    fn ids_are_stable_and_service_scoped() {
        assert_eq!(entry_id("Tavily", "k1"), entry_id("tavily", "k1"));
        assert_ne!(entry_id("tavily", "k1"), entry_id("tavily", "k2"));
        assert_ne!(entry_id("tavily", "k1"), entry_id("bocha", "k1"));
    }
}
