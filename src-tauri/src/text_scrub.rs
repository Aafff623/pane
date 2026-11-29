//! Provider-supplied text that is safe to show or send to the diagnostic API.
//!
//! reqwest errors embed the whole request URL (`... error sending request for
//! url (https://host/path)`), which can carry a private relay hostname or a
//! tenant path — the same reason the usage wire format omits dashboard/origin.
//! Everything else in the message survives, so the diagnosis stays useful.
//!
//! Leaf module: both the HTTP API and the limits payload use it, so neither
//! has to depend on the other.

/// Replaces every `http://`/`https://` URL with `<endpoint>`.
pub(crate) fn sanitize_text(text: &str) -> String {
    const MARK: &str = "<endpoint>";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let at = ["http://", "https://"]
            .iter()
            .filter_map(|p| rest.find(p))
            .min();
        let Some(at) = at else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ',' | ']' | '}'))
            .unwrap_or(tail.len());
        out.push_str(MARK);
        rest = &tail[end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_text_strips_urls_keeps_the_rest() {
        // The reqwest shape that motivated this: the URL carries the relay
        // host/query, everything else is the diagnosis.
        let raw = "error sending request for url (https://relay.example.com/v1/usage?key=abc): connection refused";
        let out = sanitize_text(raw);
        assert!(!out.contains("relay.example.com"));
        assert!(!out.contains("key=abc"));
        assert!(out.contains("<endpoint>"));
        assert!(out.contains("connection refused"));
        // Plain text passes through untouched.
        assert_eq!(
            sanitize_text("token expired, run claude again"),
            "token expired, run claude again"
        );
        // Multiple URLs; surrounding punctuation survives.
        assert_eq!(
            sanitize_text("try http://a.test/x and https://b.test/y, then stop"),
            "try <endpoint> and <endpoint>, then stop"
        );
    }
}
