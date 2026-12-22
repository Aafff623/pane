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
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ',' | '}'))
            .unwrap_or(tail.len());
        out.push_str(MARK);
        rest = &tail[end..];
    }
}

/// Maximum length of a user-visible error detail, in Unicode scalar values.
pub(crate) const DETAIL_MAX_CHARS: usize = 240;

/// Redacts credential-shaped content from provider error text while keeping
/// enough of it to diagnose the failure: URLs keep scheme/host/path (userinfo
/// and sensitive query values are replaced), tokens/keys/e-mails/PEM blocks
/// become placeholders, whitespace collapses to one line, and the result is
/// truncated to `max_chars` (with a trailing `…`).
///
/// Used at error creation time so the desktop UI, cache, notifications and LAN
/// sharing all receive already-redacted text. The HTTP API still runs
/// [`sanitize_text`] on top to hide private origins entirely.
pub(crate) fn redact_for_display(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    // Terminal control characters and newlines must never reach the UI or a
    // single-line log; map them to spaces, then fold every whitespace run.
    let mut cleaned = String::with_capacity(text.len());
    for ch in text.chars() {
        cleaned.push(if ch.is_control() { ' ' } else { ch });
    }
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");

    let mut out = redact_urls(&collapsed);
    out = replace(&out, pem_block_re(), "[redacted]");
    out = replace(&out, pem_begin_re(), "[redacted]");
    out = replace(&out, authorization_re(), "Authorization: [redacted]");
    out = replace(&out, bearer_re(), "Bearer [redacted]");
    out = replace(&out, sk_re(), "[redacted]");
    out = replace(&out, github_re(), "[redacted]");
    out = replace(&out, jwt_re(), "[redacted]");
    out = replace(&out, aws_re(), "[redacted]");
    out = replace(&out, assignment_re(), "$1$2[redacted]");
    out = replace(&out, email_re(), "[email]");

    let folded: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&folded, max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn replace(text: &str, re: &regex::Regex, replacement: &str) -> String {
    re.replace_all(text, replacement).into_owned()
}

fn redact_urls(text: &str) -> String {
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
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ',' | '}'))
            .unwrap_or(tail.len());
        out.push_str(&redact_one_url(&tail[..end]));
        rest = &tail[end..];
    }
}

fn redact_one_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let scheme = &url[..scheme_end + 3];
    let rest = &url[scheme_end + 3..];
    // Fragments are never needed for diagnosis and can carry state tokens.
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path_and_query) = match rest.find(|c| c == '/' || c == '?') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    let authority = match authority.rfind('@') {
        Some(index) => format!("[redacted]@{}", &authority[index + 1..]),
        None => authority.to_string(),
    };
    let (path, query) = match path_and_query.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (path_and_query, None),
    };
    let mut out = format!("{scheme}{authority}{path}");
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((key, _)) if sensitive_query_key(key) => format!("{key}=[redacted]"),
                Some(_) => pair.to_string(),
                None if sensitive_query_key(pair) => format!("{pair}=[redacted]"),
                None => pair.to_string(),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

fn sensitive_query_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "api_key"
            | "apikey"
            | "api-key"
            | "key"
            | "token"
            | "access_token"
            | "refresh_token"
            | "secret"
            | "client_secret"
            | "password"
            | "passwd"
            | "sig"
            | "signature"
            | "auth"
            | "authorization"
    ) || key.contains("token")
        || key.contains("secret")
        || key.contains("password")
}

fn cached_regex(
    cell: &'static std::sync::OnceLock<regex::Regex>,
    pattern: &str,
) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pattern).expect("valid redaction regex"))
}

fn pem_block_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(
        &RE,
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
    )
}

fn pem_begin_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"-----BEGIN [A-Z0-9 ]*-----")
}

fn authorization_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"(?i)\bauthorization\s*[:=]\s*(?:bearer\s+)?[^\s,;]+")
}

fn bearer_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+")
}

fn sk_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"\b(?:sk|pk|rk)-[A-Za-z0-9_-]{8,}")
}

fn github_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"\b(?:gh[pousr]_[A-Za-z0-9]{8,}|github_pat_[A-Za-z0-9_]{8,})")
}

fn jwt_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(
        &RE,
        r"\beyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b",
    )
}

fn aws_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")
}

fn assignment_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(
        &RE,
        r#"(?i)\b(api[_-]?key|apikey|key|access[_-]?token|refresh[_-]?token|token|secret|client[_-]?secret|password|passwd|sig|signature|auth)\b(\s*[:=]\s*)("?)([^\s&"',;)}]+)"#,
    )
}

fn email_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")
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

    #[test]
    fn redact_for_display_keeps_url_shape_and_drops_userinfo_and_sensitive_query() {
        let raw = "GET https://alice:hunter2@relay.example.com/v1/usage?api_key=sk-secret123456789&foo=bar&token=abc#frag failed";
        let out = redact_for_display(raw, DETAIL_MAX_CHARS);
        assert!(!out.contains("alice"), "{out}");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(!out.contains("sk-secret123456789"), "{out}");
        assert!(!out.contains("token=abc"), "{out}");
        assert!(!out.contains("frag"), "{out}");
        assert!(out.contains("https://[redacted]@relay.example.com/v1/usage"), "{out}");
        assert!(out.contains("api_key=[redacted]"), "{out}");
        assert!(out.contains("foo=bar"), "{out}");
        assert!(out.ends_with("failed"), "{out}");
    }

    #[test]
    fn redact_for_display_masks_tokens_keys_emails_and_assignments() {
        let cases = [
            ("Bearer sk-abcdefgh12345678 leaked", "sk-abcdefgh12345678"),
            ("token sk-proj-ABCDEFGH12345678", "sk-proj-ABCDEFGH12345678"),
            ("github ghp_ABCDEFGH12345678", "ghp_ABCDEFGH12345678"),
            ("aws AKIAABCDEFGHIJKLMNOP", "AKIAABCDEFGHIJKLMNOP"),
            ("jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJl", "eyJhbGciOiJIUzI1NiJ9"),
            ("api_key=super-secret-value", "super-secret-value"),
            ("password: hunter2", "hunter2"),
            ("mail person@example.com here", "person@example.com"),
        ];
        for (raw, secret) in cases {
            let out = redact_for_display(raw, DETAIL_MAX_CHARS);
            assert!(!out.contains(secret), "{raw} -> {out}");
            assert!(out.contains("[redacted]") || out.contains("[email]"), "{raw} -> {out}");
        }
        let pem = "-----BEGIN RSA PRIVATE KEY----- MIIEowIBAAKCAQEA -----END RSA PRIVATE KEY-----";
        let out = redact_for_display(pem, DETAIL_MAX_CHARS);
        assert_eq!(out, "[redacted]");
    }

    #[test]
    fn redact_for_display_collapses_lines_and_truncates() {
        let raw = format!("line one\n\tline two{}", "x".repeat(400));
        let out = redact_for_display(&raw, DETAIL_MAX_CHARS);
        assert!(!out.contains('\n'), "{out}");
        assert!(out.starts_with("line one line two"), "{out}");
        assert_eq!(out.chars().count(), DETAIL_MAX_CHARS);
        assert!(out.ends_with('…'));
        // Short, harmless text is untouched.
        assert_eq!(
            redact_for_display("usage endpoint: HTTP 503 Service Unavailable", DETAIL_MAX_CHARS),
            "usage endpoint: HTTP 503 Service Unavailable"
        );
    }
}
