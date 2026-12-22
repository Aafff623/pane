//! Structured provider failure facts shared by every adapter, the snapshot
//! store, and both HTTP API envelopes. `Snapshot.error` stays the legacy
//! human-readable string; `ErrorInfo` carries the machine-readable cause plus
//! a redacted detail produced where the error originates.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    AuthRejected,
    AuthExpired,
    PermissionDenied,
    SubscriptionExpired,
    CliMissing,
    CliFailed,
    Network,
    RateLimited,
    ServerError,
    Parse,
    Empty,
    Unsupported,
    #[default]
    Unknown,
}

impl ErrorKind {
    pub fn from_http_status(status: u16) -> Self {
        match status {
            401 => Self::AuthRejected,
            402 => Self::SubscriptionExpired,
            403 => Self::PermissionDenied,
            429 => Self::RateLimited,
            500..=599 => Self::ServerError,
            _ => Self::Unknown,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    #[serde(default)]
    pub kind: ErrorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ErrorInfo {
    pub fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            ..Default::default()
        }
    }

    pub fn http(kind: ErrorKind, status: u16) -> Self {
        Self {
            kind,
            http_status: Some(status),
            ..Default::default()
        }
    }

    pub fn with_detail(mut self, detail: impl AsRef<str>) -> Self {
        let detail = clean_detail(detail.as_ref());
        self.detail = (!detail.is_empty()).then_some(detail);
        self
    }

    pub fn with_http_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    pub fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = Some(exit_code);
        self
    }

    pub fn with_retry_after_secs(mut self, seconds: Option<u64>) -> Self {
        self.retry_after_secs = seconds;
        self
    }

    /// Re-apply display redaction (old cached snapshots may predate it).
    pub fn redacted(mut self) -> Self {
        self.detail = self
            .detail
            .take()
            .map(|detail| clean_detail(&detail))
            .filter(|detail| !detail.is_empty());
        self
    }

    /// Best-effort structured classification for adapters that still return
    /// plain strings (and for old snapshots without `error_info`).
    pub fn from_message(message: &str) -> Self {
        let status = http_status_re()
            .captures(message)
            .and_then(|caps| caps[1].parse::<u16>().ok());
        let retry_after_secs = retry_value_re()
            .captures(message)
            .and_then(|caps| caps[1].parse::<u64>().ok());
        let exit_code = exit_code_re()
            .captures(message)
            .and_then(|caps| caps[1].parse::<i32>().ok());
        let kind = classify_message(message, status);
        let mut info = Self::new(kind);
        info.http_status = status;
        info.retry_after_secs = retry_after_secs;
        info.exit_code = if kind == ErrorKind::CliFailed {
            exit_code
        } else {
            None
        };
        info.detail = Some(clean_detail(message)).filter(|detail| !detail.is_empty());
        info
    }
}

fn classify_message(message: &str, status: Option<u16>) -> ErrorKind {
    if let Some(status) = status {
        match status {
            401 | 402 | 403 | 429 | 500..=599 => return ErrorKind::from_http_status(status),
            _ => {}
        }
    }
    let lower = message.to_ascii_lowercase();

    // Chinese provider strings (Antigravity, Codex, gateway hints).
    if contains_any(&lower, &["订阅"]) && contains_any(&lower, &["到期", "过期", "失效", "已结束", "未生效"])
        || contains_any(&lower, &["套餐"]) && contains_any(&lower, &["到期", "过期", "失效", "已结束"])
        || contains_any(&lower, &["续费"])
    {
        return ErrorKind::SubscriptionExpired;
    }
    if contains_any(&lower, &["限流"]) {
        return ErrorKind::RateLimited;
    }
    if contains_any(&lower, &["登录已过期", "授权已失效", "会话已过期", "重新登录"]) {
        return ErrorKind::AuthExpired;
    }
    if contains_any(&lower, &["凭据", "密钥"]) && contains_any(&lower, &["拒绝", "失效", "过期", "无效"]) {
        return ErrorKind::AuthRejected;
    }
    if contains_any(&lower, &["权限"]) {
        return ErrorKind::PermissionDenied;
    }
    if contains_any(&lower, &["未安装", "找不到命令"]) {
        return ErrorKind::CliMissing;
    }
    if contains_any(&lower, &["网络", "超时", "连接失败", "无法访问"]) {
        return ErrorKind::Network;
    }
    if contains_any(&lower, &["不支持", "未公开"]) {
        return ErrorKind::Unsupported;
    }
    if contains_any(&lower, &["没有", "未返回", "无可显示"]) && contains_any(&lower, &["额度"]) {
        return ErrorKind::Empty;
    }

    if (contains_any(&lower, &["subscription", "membership", "plan"])
        && contains_any(&lower, &["expired", "ended", "cancel", "inactive", "not active"]))
        || contains_any(&lower, &["no active subscription", "needs payment", "payment required"])
    {
        return ErrorKind::SubscriptionExpired;
    }
    if contains_any(&lower, &["rate limit", "rate-limit", "rate limited", "too many requests"]) {
        return ErrorKind::RateLimited;
    }
    if contains_any(
        &lower,
        &[
            "login expired",
            "sign-in expired",
            "session expired",
            "token expired",
            "access token expired",
            "was rotated",
            "no refresh token",
            "run `claude`",
            "run `codex login`",
            "run `kimi login`",
            "run `grok`",
            "run the grok cli",
            "sign in again from the auth center",
            "open cursor once to refresh",
            "run `aws sso login",
        ],
    ) {
        return ErrorKind::AuthExpired;
    }
    if contains_any(
        &lower,
        &[
            "api_key_expired",
            "invalid api key",
            "invalid_api_key",
            "key expired",
            "key was rejected",
            "key rejected",
            "rejected this key",
            "token was rejected",
            "rejected or has expired",
            "api key was rejected",
            "credential was rejected",
            "unauthorized",
            "invalid_grant",
            "revoked",
            "invalidated",
            "identity mismatch",
            "认证失败",
        ],
    ) {
        return ErrorKind::AuthRejected;
    }
    if contains_any(
        &lower,
        &[
            "permission",
            "missing scope",
            "insufficient scope",
            "forbidden",
            "admin key",
            "management key",
            "billing read",
        ],
    ) {
        return ErrorKind::PermissionDenied;
    }
    if contains_any(
        &lower,
        &[
            "command not found",
            "not runnable",
            "cli not installed",
            "cli missing",
            "not recognized as an internal or external command",
        ],
    ) {
        return ErrorKind::CliMissing;
    }
    if contains_any(&lower, &["exited with code", "exit code", "exit status"]) {
        return ErrorKind::CliFailed;
    }
    if contains_any(
        &lower,
        &[
            "error sending request",
            "request failed after retries",
            "network",
            "dns",
            "timed out",
            "timeout",
            "failed to connect",
            "connection refused",
            "connection reset",
            "connection closed",
            "connection error",
            "tls",
            "proxy",
            "transport",
            "unreachable",
            "name or service not known",
        ],
    ) {
        return ErrorKind::Network;
    }
    if contains_any(
        &lower,
        &[
            "parse",
            "no recognizable",
            "unexpected billing response shape",
            "unexpected response shape",
            "could not parse",
            "no readable",
            "response too large",
            "missing access_token",
            "no displaytext",
            "no claudeaioauth entry",
            "auth.json is empty",
        ],
    ) {
        return ErrorKind::Parse;
    }
    if contains_any(
        &lower,
        &[
            "not supported",
            "unsupported",
            "not published",
            "discontinued",
            "不支持",
            "未公开",
        ],
    ) {
        return ErrorKind::Unsupported;
    }
    if contains_any(
        &lower,
        &[
            "no quota data",
            "no usage data",
            "returned no quota",
            "no windows",
            "no balance info",
            "empty quota",
            "empty usage",
        ],
    ) {
        return ErrorKind::Empty;
    }
    if status == Some(404) {
        return ErrorKind::Unsupported;
    }
    ErrorKind::Unknown
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn clean_detail(text: &str) -> String {
    let stripped = retry_suffix_re().replace_all(text, "");
    crate::text_scrub::redact_for_display(&stripped, crate::text_scrub::DETAIL_MAX_CHARS)
}

fn cached_regex(
    cell: &'static std::sync::OnceLock<regex::Regex>,
    pattern: &str,
) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pattern).expect("valid error-classification regex"))
}

fn http_status_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"(?i)\bhttp\s+(\d{3})\b")
}

fn retry_value_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"retry_after_s=(\d+)")
}

fn retry_suffix_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(&RE, r"\s*\(?retry_after_s=\d+\)?")
}

fn exit_code_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)(?:exited with code|exit code|exit status)\s+(-?\d+)",
    )
}

/// Internal adapter failure: the legacy message plus the structured facts.
/// Adapters that still return `Result<_, String>` convert through `From`,
/// which classifies the message; new code constructs the kind explicitly.
#[derive(Debug, Clone)]
pub struct ProviderError {
    pub message: String,
    pub info: ErrorInfo,
}

impl ProviderError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        let message = message.into();
        let info = ErrorInfo::new(kind).with_detail(&message);
        Self { message, info }
    }

    pub fn http(status: u16, message: impl Into<String>, retry_after_secs: Option<u64>) -> Self {
        let message = message.into();
        let info = ErrorInfo::http(ErrorKind::from_http_status(status), status)
            .with_retry_after_secs(retry_after_secs)
            .with_detail(&message);
        Self { message, info }
    }

    pub fn network(what: &str, err: &dyn std::error::Error) -> Self {
        Self::new(ErrorKind::Network, format!("{what}: {}", super::error_chain(err)))
    }

    pub fn network_message(what: &str, detail: impl std::fmt::Display) -> Self {
        Self::new(ErrorKind::Network, format!("{what}: {detail}"))
    }

    pub fn parse(what: &str, detail: impl std::fmt::Display) -> Self {
        Self::new(ErrorKind::Parse, format!("{what} parse: {detail}"))
    }

    pub fn cli_missing(program: &str, detail: impl std::fmt::Display) -> Self {
        let detail = detail.to_string();
        let detail = detail.trim();
        let message = if detail.is_empty() {
            format!("`{program}` not found")
        } else {
            format!("`{program}` is not runnable: {detail}")
        };
        Self::new(ErrorKind::CliMissing, message)
    }

    pub fn cli_failed(program: &str, exit_code: i32, stderr: &str) -> Self {
        let line = stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .last()
            .unwrap_or("");
        let message = if line.is_empty() {
            format!("`{program}` exited with code {exit_code}")
        } else {
            format!("`{program}` exited with code {exit_code}: {line}")
        };
        let detail = if line.is_empty() {
            format!("exit code {exit_code}")
        } else {
            line.to_string()
        };
        let info = ErrorInfo::new(ErrorKind::CliFailed)
            .with_exit_code(exit_code)
            .with_detail(detail);
        Self { message, info }
    }

    pub fn with_info(mut self, info: ErrorInfo) -> Self {
        self.info = info;
        self
    }
}

impl From<String> for ProviderError {
    fn from(message: String) -> Self {
        let info = ErrorInfo::from_message(&message);
        Self { message, info }
    }
}

impl From<&str> for ProviderError {
    fn from(message: &str) -> Self {
        Self::from(message.to_string())
    }
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_status_classification_truth_table() {
        assert_eq!(ErrorKind::from_http_status(401), ErrorKind::AuthRejected);
        assert_eq!(ErrorKind::from_http_status(402), ErrorKind::SubscriptionExpired);
        assert_eq!(ErrorKind::from_http_status(403), ErrorKind::PermissionDenied);
        assert_eq!(ErrorKind::from_http_status(429), ErrorKind::RateLimited);
        assert_eq!(ErrorKind::from_http_status(500), ErrorKind::ServerError);
        assert_eq!(ErrorKind::from_http_status(503), ErrorKind::ServerError);
        assert_eq!(ErrorKind::from_http_status(400), ErrorKind::Unknown);

        let unauthorized = ProviderError::http(401, "usage endpoint: HTTP 401 Unauthorized", None);
        assert_eq!(unauthorized.info.kind, ErrorKind::AuthRejected);
        assert_eq!(unauthorized.info.http_status, Some(401));

        let forbidden = ProviderError::http(403, "usage endpoint: HTTP 403", None);
        assert_eq!(forbidden.info.kind, ErrorKind::PermissionDenied);

        let limited = ProviderError::http(429, "usage endpoint: HTTP 429 retry_after_s=60", Some(60));
        assert_eq!(limited.info.kind, ErrorKind::RateLimited);
        assert_eq!(limited.info.retry_after_secs, Some(60));
        assert_eq!(limited.info.detail.as_deref(), Some("usage endpoint: HTTP 429"));
        assert!(limited.message.contains("retry_after_s=60"));

        let server = ProviderError::http(503, "usage endpoint: HTTP 503 Service Unavailable", None);
        assert_eq!(server.info.kind, ErrorKind::ServerError);
        assert_eq!(server.info.http_status, Some(503));
    }

    #[test]
    fn message_classification_covers_legacy_strings_and_redacts_details() {
        let cases = [
            ("usage endpoint: HTTP 401 Unauthorized", ErrorKind::AuthRejected, Some(401)),
            ("HTTP 403 forbidden", ErrorKind::PermissionDenied, Some(403)),
            ("usage endpoint: HTTP 429 (retry_after_s=30)", ErrorKind::RateLimited, Some(429)),
            ("HTTP 503: access token check failed", ErrorKind::ServerError, Some(503)),
            ("billing request: error sending request for url (https://relay.example.com/v1?api_key=sk-abcdefgh12345678): connection refused", ErrorKind::Network, None),
            ("usage parse: expected value at line 1", ErrorKind::Parse, None),
            ("no recognizable usage windows in response", ErrorKind::Parse, None),
            ("Step Plan returned no quota data", ErrorKind::Empty, None),
            ("API discontinued", ErrorKind::Unsupported, None),
            ("Codex login expired and has no refresh token — sign in again from the auth center", ErrorKind::AuthExpired, None),
            ("Kimi Coding API key was rejected — check it in Settings", ErrorKind::AuthRejected, None),
            ("subscription expired", ErrorKind::SubscriptionExpired, None),
            ("unexpected response; request id 142903", ErrorKind::Unknown, None),
        ];
        for (message, kind, status) in cases {
            let info = ErrorInfo::from_message(message);
            assert_eq!(info.kind, kind, "{message}");
            assert_eq!(info.http_status, status, "{message}");
            let detail = info.detail.unwrap_or_default();
            assert!(!detail.contains("sk-abcdefgh12345678"), "{detail}");
            assert!(!detail.contains("retry_after_s="), "{detail}");
        }
        let limited = ErrorInfo::from_message("usage endpoint: HTTP 429 (retry_after_s=30)");
        assert_eq!(limited.retry_after_secs, Some(30));
    }

    #[test]
    fn cli_failure_keeps_exit_code_and_last_stderr_line() {
        let err = ProviderError::cli_failed(
            "aws",
            1,
            "first line\n\n  the config profile could not be found  \n",
        );
        assert_eq!(err.info.kind, ErrorKind::CliFailed);
        assert_eq!(err.info.exit_code, Some(1));
        assert_eq!(
            err.info.detail.as_deref(),
            Some("the config profile could not be found")
        );
        assert!(err.message.contains("`aws` exited with code 1"));

        let missing = ProviderError::cli_missing("aws", "No such file or directory");
        assert_eq!(missing.info.kind, ErrorKind::CliMissing);
    }

    #[test]
    fn network_errors_keep_the_source_chain() {
        #[derive(Debug)]
        struct Inner;
        impl std::fmt::Display for Inner {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("dns lookup failed")
            }
        }
        impl std::error::Error for Inner {}
        #[derive(Debug)]
        struct Outer(Inner);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("error sending request")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let err = ProviderError::network("usage request", &Outer(Inner));
        assert_eq!(err.info.kind, ErrorKind::Network);
        assert!(err.message.contains("error sending request"));
        assert!(err.message.contains("dns lookup failed"));
    }

    #[test]
    fn error_info_serializes_with_the_public_camel_case_contract() {
        let info = ErrorInfo::http(ErrorKind::AuthRejected, 401)
            .with_retry_after_secs(Some(5))
            .with_detail("usage endpoint: HTTP 401 Unauthorized");
        let value = serde_json::to_value(&info).unwrap();
        assert_eq!(value["kind"], "auth_rejected");
        assert_eq!(value["httpStatus"], 401);
        assert_eq!(value["retryAfterSecs"], 5);
        assert_eq!(value["detail"], "usage endpoint: HTTP 401 Unauthorized");
        assert!(value.get("exitCode").is_none());
    }
}
