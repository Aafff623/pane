//! Controlled QuickJS usage scripts.
//!
//! A script is plain JS evaluated in a blank QuickJS runtime: it reads the
//! host-injected credential variables, returns a request description, and
//! (optionally) an `extractor(response)` function. There is no network,
//! filesystem, environment, module loader, or other host binding exposed.
//!
//! Security boundaries (stricter than cc-switch's reference script):
//! - 5 s execution timeout, 16 MiB JS heap, 256 KiB stack per evaluation.
//! - `baseUrl` and the script's request URL must both be `https://` and share
//!   the exact same origin; credentials in URLs, foreign hosts/ports and
//!   redirects are rejected.
//! - Secrets arrive only as injected globals (`apiKey`, `accessToken`) and
//!   are scrubbed from every error message and from `Debug` output. Nothing
//!   in this module writes files or logs.
//! - Response bodies are size-capped before JSON parsing.

use rquickjs::{Context, Function, Object, Runtime};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(5);
pub const MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_STACK_BYTES: usize = 256 * 1024;
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 32;
const MAX_HEADER_VALUE_BYTES: usize = 8 * 1024;

/// Built-in example: a generic relay balance endpoint. The script sees the
/// host-injected `baseUrl` and `apiKey` globals; it never contains the secret.
pub const EXAMPLE_SCRIPT: &str = r#"
({
  request: {
    url: `${baseUrl}/user/balance`,
    method: "GET",
    headers: {
      Authorization: `Bearer ${apiKey}`,
      Accept: "application/json",
    },
  },
  extractor(response) {
    return {
      remaining: response.balance ?? null,
      unit: response.currency ?? "USD",
      planName: response.plan ?? null,
    };
  },
});
"#;

/// Host-injected variables. `Debug` never prints secrets.
#[derive(Clone, Default)]
pub struct ScriptVars {
    pub api_key: String,
    pub base_url: String,
    pub access_token: String,
    pub user_id: String,
}

impl ScriptVars {
    fn secrets(&self) -> impl Iterator<Item = &str> {
        [self.api_key.as_str(), self.access_token.as_str()]
            .into_iter()
            .filter(|value| !value.is_empty())
    }
}

impl fmt::Debug for ScriptVars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptVars")
            .field("api_key", &redacted_flag(&self.api_key))
            .field("base_url", &self.base_url)
            .field("access_token", &redacted_flag(&self.access_token))
            .field("user_id", &self.user_id)
            .finish()
    }
}

fn redacted_flag(value: &str) -> &'static str {
    if value.is_empty() {
        ""
    } else {
        "[redacted]"
    }
}

/// The request description the script asked the host to send. `Debug` hides
/// header values, body contents and any URL query string.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestSpec {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

impl fmt::Debug for RequestSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let url_without_query = self.url.split('?').next().unwrap_or(&self.url);
        let header_names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("RequestSpec")
            .field("url", &url_without_query)
            .field("method", &self.method)
            .field("headers", &header_names)
            .field("body_len", &self.body.as_ref().map(String::len))
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptErrorKind {
    Script,
    Timeout,
    MemoryOrStack,
    InvalidRequest,
    InvalidUrl,
    Http,
    InvalidResult,
}

impl ScriptErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Timeout => "timeout",
            Self::MemoryOrStack => "memory_or_stack",
            Self::InvalidRequest => "invalid_request",
            Self::InvalidUrl => "invalid_url",
            Self::Http => "http",
            Self::InvalidResult => "invalid_result",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    kind: ScriptErrorKind,
    message: String,
}

impl ScriptError {
    fn new(kind: ScriptErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ScriptErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    fn sanitized(mut self, vars: &ScriptVars) -> Self {
        self.message = scrub_secrets(&self.message, vars);
        self
    }
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "usage script {}: {}", self.kind.as_str(), self.message)
    }
}

impl std::error::Error for ScriptError {}

fn scrub_secrets(text: &str, vars: &ScriptVars) -> String {
    let mut out = text.to_string();
    for secret in vars.secrets() {
        out = out.replace(secret, "[redacted]");
    }
    out
}

fn js_error_text(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if matches!(err, rquickjs::Error::Exception) {
        let caught = ctx.catch();
        if caught.is_error() {
            if let Some(object) = caught.as_object() {
                if let Ok(Some(message)) = object.get::<_, Option<String>>("message") {
                    return message;
                }
            }
        }
        if let Some(text) = caught.as_string() {
            if let Ok(text) = text.to_string() {
                return text;
            }
        }
        return format!("{caught:?}");
    }
    err.to_string()
}

fn classify_js_error(
    message: String,
    timed_out: &AtomicBool,
    vars: &ScriptVars,
) -> ScriptError {
    let kind = if timed_out.load(Ordering::SeqCst) {
        ScriptErrorKind::Timeout
    } else {
        let lower = message.to_ascii_lowercase();
        if lower.contains("out of memory")
            || lower.contains("allocation")
            || lower.contains("stack overflow")
            || lower.contains("maximum call stack")
        {
            ScriptErrorKind::MemoryOrStack
        } else {
            ScriptErrorKind::Script
        }
    };
    ScriptError::new(kind, message).sanitized(vars)
}

fn create_runtime() -> Result<(Runtime, Arc<AtomicBool>), String> {
    let runtime = Runtime::new().map_err(|e| format!("create JS runtime: {e}"))?;
    runtime.set_memory_limit(MEMORY_LIMIT_BYTES);
    runtime.set_max_stack_size(MAX_STACK_BYTES);
    let timed_out = Arc::new(AtomicBool::new(false));
    let flag = timed_out.clone();
    let deadline = Instant::now() + SCRIPT_TIMEOUT;
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() >= deadline {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    })));
    Ok((runtime, timed_out))
}

fn eval_with_globals<'js>(
    ctx: &rquickjs::Ctx<'js>,
    script: &str,
    vars: &ScriptVars,
) -> Result<Object<'js>, String> {
    let globals = ctx.globals();
    globals
        .set("apiKey", vars.api_key.as_str())
        .map_err(|e| js_error_text(ctx, e))?;
    globals
        .set("baseUrl", vars.base_url.as_str())
        .map_err(|e| js_error_text(ctx, e))?;
    globals
        .set("accessToken", vars.access_token.as_str())
        .map_err(|e| js_error_text(ctx, e))?;
    globals
        .set("userId", vars.user_id.as_str())
        .map_err(|e| js_error_text(ctx, e))?;
    ctx.eval::<Object, _>(script)
        .map_err(|e| js_error_text(ctx, e))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestWire {
    url: String,
    method: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
}

/// Evaluate the script and return the request it asks for, after validating
/// the URL against `vars.base_url` and the method/headers/body limits.
pub fn build_request(script: &str, vars: &ScriptVars) -> Result<RequestSpec, ScriptError> {
    let (runtime, timed_out) = create_runtime()
        .map_err(|message| ScriptError::new(ScriptErrorKind::Script, message).sanitized(vars))?;
    let context = Context::full(&runtime).map_err(|e| {
        ScriptError::new(ScriptErrorKind::Script, format!("create JS context: {e}")).sanitized(vars)
    })?;
    let request_json = context.with(|ctx| {
        let config = eval_with_globals(&ctx, script, vars)?;
        let request: Object = config
            .get("request")
            .map_err(|e| format!("missing request object: {}", js_error_text(&ctx, e)))?;
        let stringified = ctx
            .json_stringify(request)
            .map_err(|e| format!("serialize request: {}", js_error_text(&ctx, e)))?
            .ok_or_else(|| "request is not JSON-serializable".to_string())?;
        stringified
            .to_string()
            .map_err(|e| format!("read serialized request: {e}"))
    });
    let request_json = request_json
        .map_err(|message| classify_js_error(message, &timed_out, vars))?;
    let wire: RequestWire = serde_json::from_str(&request_json)
        .map_err(|e| ScriptError::new(ScriptErrorKind::InvalidRequest, format!("request shape: {e}")).sanitized(vars))?;
    let headers: Vec<(String, String)> = wire.headers.into_iter().collect();
    let request = RequestSpec {
        url: wire.url,
        method: wire.method,
        headers,
        body: wire.body,
    };
    validate_request(&request, vars)?;
    Ok(request)
}

fn parse_request_url(url: &str, what: &str) -> Result<reqwest::Url, ScriptError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|e| ScriptError::new(ScriptErrorKind::InvalidUrl, format!("invalid {what}: {e}")))?;
    if parsed.scheme() != "https" {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidUrl,
            format!("{what} must use https"),
        ));
    }
    if parsed.host_str().is_none() || parsed.host_str() == Some("") {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidUrl,
            format!("{what} must include a host"),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidUrl,
            format!("{what} must not embed credentials"),
        ));
    }
    Ok(parsed)
}

fn validate_request(request: &RequestSpec, vars: &ScriptVars) -> Result<(), ScriptError> {
    let fail = |message: String| ScriptError::new(ScriptErrorKind::InvalidUrl, message).sanitized(vars);
    let base = parse_request_url(&vars.base_url, "base_url").map_err(|e| e.sanitized(vars))?;
    let target = parse_request_url(&request.url, "request url").map_err(|e| e.sanitized(vars))?;
    if target.origin() != base.origin() {
        return Err(fail(
            "request url must share the origin of base_url (host and port must match)".into(),
        ));
    }

    let method = request.method.to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidRequest,
            "unsupported HTTP method",
        )
        .sanitized(vars));
    }
    if request.headers.len() > MAX_HEADERS {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidRequest,
            format!("too many request headers (max {MAX_HEADERS})"),
        )
        .sanitized(vars));
    }
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        let forbidden = lower == "host"
            || lower == "connection"
            || lower == "content-length"
            || lower == "transfer-encoding"
            || lower == "upgrade"
            || lower.starts_with("proxy-");
        if forbidden {
            return Err(ScriptError::new(
                ScriptErrorKind::InvalidRequest,
                format!("request header '{lower}' is not allowed"),
            )
            .sanitized(vars));
        }
        if value.len() > MAX_HEADER_VALUE_BYTES {
            return Err(ScriptError::new(
                ScriptErrorKind::InvalidRequest,
                format!("request header '{lower}' is too large"),
            )
            .sanitized(vars));
        }
        reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            ScriptError::new(ScriptErrorKind::InvalidRequest, "invalid request header name")
                .sanitized(vars)
        })?;
        reqwest::header::HeaderValue::from_str(value).map_err(|_| {
            ScriptError::new(
                ScriptErrorKind::InvalidRequest,
                format!("invalid value for request header '{lower}'"),
            )
            .sanitized(vars)
        })?;
    }
    if request
        .body
        .as_ref()
        .is_some_and(|body| body.len() > MAX_REQUEST_BODY_BYTES)
    {
        return Err(ScriptError::new(
            ScriptErrorKind::InvalidRequest,
            format!("request body too large (max {MAX_REQUEST_BODY_BYTES} bytes)"),
        )
        .sanitized(vars));
    }
    Ok(())
}

/// Re-run the script and call its `extractor(response)` with the parsed JSON
/// response. The result must be a JSON object or a non-empty array.
pub fn extract_result(
    script: &str,
    vars: &ScriptVars,
    response: &Value,
) -> Result<Value, ScriptError> {
    let response_json = serde_json::to_string(response).map_err(|e| {
        ScriptError::new(ScriptErrorKind::InvalidResult, format!("encode response: {e}")).sanitized(vars)
    })?;
    let (runtime, timed_out) = create_runtime()
        .map_err(|message| ScriptError::new(ScriptErrorKind::Script, message).sanitized(vars))?;
    let context = Context::full(&runtime).map_err(|e| {
        ScriptError::new(ScriptErrorKind::Script, format!("create JS context: {e}")).sanitized(vars)
    })?;
    let result_json = context.with(|ctx| {
        let config = eval_with_globals(&ctx, script, vars)?;
        let extractor: Function = config
            .get("extractor")
            .map_err(|e| format!("missing extractor function: {}", js_error_text(&ctx, e)))?;
        let response_js = ctx
            .json_parse(response_json.as_str())
            .map_err(|e| format!("parse response JSON in script: {}", js_error_text(&ctx, e)))?;
        let result_js = extractor
            .call::<_, rquickjs::Value>((response_js,))
            .map_err(|e| format!("extractor failed: {}", js_error_text(&ctx, e)))?;
        let stringified = ctx
            .json_stringify(result_js)
            .map_err(|e| format!("serialize extractor result: {}", js_error_text(&ctx, e)))?
            .ok_or_else(|| "extractor returned undefined".to_string())?;
        stringified
            .to_string()
            .map_err(|e| format!("read extractor result: {e}"))
    });
    let result_json = result_json
        .map_err(|message| classify_js_error(message, &timed_out, vars))?;
    let value: Value = serde_json::from_str(&result_json).map_err(|e| {
        ScriptError::new(ScriptErrorKind::InvalidResult, format!("extractor result must be JSON: {e}"))
            .sanitized(vars)
    })?;
    validate_result(&value).map_err(|e| e.sanitized(vars))?;
    Ok(value)
}

fn validate_result(value: &Value) -> Result<(), ScriptError> {
    match value {
        Value::Object(_) => Ok(()),
        Value::Array(items) if !items.is_empty() => Ok(()),
        Value::Array(_) => Err(ScriptError::new(
            ScriptErrorKind::InvalidResult,
            "extractor returned an empty array",
        )),
        _ => Err(ScriptError::new(
            ScriptErrorKind::InvalidResult,
            "extractor must return an object or a non-empty array",
        )),
    }
}

async fn send_request(request: &RequestSpec, vars: &ScriptVars) -> Result<Value, ScriptError> {
    let method = reqwest::Method::from_bytes(request.method.to_ascii_uppercase().as_bytes())
        .map_err(|_| ScriptError::new(ScriptErrorKind::InvalidRequest, "unsupported HTTP method"))?;
    let mut builder = crate::providers::http_no_redirect()
        .request(method, &request.url)
        .timeout(HTTP_TIMEOUT);
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some(body) = &request.body {
        builder = builder.body(body.clone());
    }
    let mut response = builder.send().await.map_err(|e| {
        ScriptError::new(ScriptErrorKind::Http, format!("request failed: {e}")).sanitized(vars)
    })?;
    if !response.status().is_success() {
        return Err(ScriptError::new(
            ScriptErrorKind::Http,
            format!("HTTP {}", response.status().as_u16()),
        )
        .sanitized(vars));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err(ScriptError::new(
            ScriptErrorKind::Http,
            format!("response too large (max {MAX_RESPONSE_BYTES} bytes)"),
        )
        .sanitized(vars));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| {
        ScriptError::new(ScriptErrorKind::Http, format!("read response: {e}")).sanitized(vars)
    })? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(ScriptError::new(
                ScriptErrorKind::Http,
                format!("response too large (max {MAX_RESPONSE_BYTES} bytes)"),
            )
            .sanitized(vars));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|e| {
        ScriptError::new(ScriptErrorKind::InvalidResult, format!("response JSON: {e}")).sanitized(vars)
    })
}

/// Full pipeline: build request → validate origin → HTTP GET/POST/etc. →
/// run the extractor. No redirects are followed; the response is capped.
pub async fn execute(script: &str, vars: &ScriptVars) -> Result<Value, ScriptError> {
    let request = build_request(script, vars)?;
    let response = send_request(&request, vars).await?;
    extract_result(script, vars, &response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vars() -> ScriptVars {
        ScriptVars {
            api_key: "sk-super-secret-key-123".into(),
            base_url: "https://api.example.com/v1".into(),
            access_token: "tok-super-secret-token-456".into(),
            user_id: "user-42".into(),
        }
    }

    #[test]
    fn built_in_example_builds_request_and_extracts_result() {
        let vars = vars();
        let request = build_request(EXAMPLE_SCRIPT, &vars).expect("example request");
        assert_eq!(request.method, "GET");
        assert_eq!(request.url, "https://api.example.com/v1/user/balance");
        assert!(request
            .headers
            .contains(&("Authorization".into(), format!("Bearer {}", vars.api_key))));
        assert!(request.headers.contains(&("Accept".into(), "application/json".into())));

        let extracted = extract_result(
            EXAMPLE_SCRIPT,
            &vars,
            &json!({"balance": 12.5, "currency": "CNY", "plan": "pro"}),
        )
        .expect("extractor");
        assert_eq!(
            extracted,
            json!({"remaining": 12.5, "unit": "CNY", "planName": "pro"})
        );

        let fallback = extract_result(EXAMPLE_SCRIPT, &vars, &json!({})).expect("extractor");
        assert_eq!(
            fallback,
            json!({"remaining": null, "unit": "USD", "planName": null})
        );
    }

    #[test]
    fn injected_values_are_data_not_code() {
        let vars = ScriptVars {
            api_key: "secret\"; throw new Error(\"injected".into(),
            base_url: "https://api.example.com".into(),
            access_token: String::new(),
            user_id: String::new(),
        };
        let script = r#"({
            request: {
                url: `${baseUrl}/x?user=${userId}`,
                method: "GET",
                headers: { "X-Key": apiKey }
            }
        })"#;
        let request = build_request(script, &vars).expect("must not execute string as code");
        assert!(request
            .headers
            .contains(&("X-Key".into(), vars.api_key.clone())));
        assert!(!format!("{vars:?}").contains(&vars.api_key));
        assert!(!format!("{request:?}").contains(&vars.api_key));
    }

    #[test]
    fn non_https_and_cross_origin_requests_are_rejected() {
        let mut vars = vars();
        vars.base_url = "http://api.example.com".into();
        let script = r#"({ request: { url: `${baseUrl}/x`, method: "GET" } })"#;
        let err = build_request(script, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::InvalidUrl);
        assert!(err.message().contains("https"));

        let vars = ScriptVars {
            api_key: "sk-secret".into(),
            base_url: "https://api.example.com".into(),
            access_token: String::new(),
            user_id: String::new(),
        };
        for url in [
            "http://api.example.com/x",
            "https://evil.example/x",
            "https://api.example.com:8443/x",
            "https://api.example.com./x",
            "https://user:pass@api.example.com/x",
        ] {
            let script = format!(r#"({{ request: {{ url: "{url}", method: "GET" }} }})"#);
            let err = build_request(&script, &vars).unwrap_err();
            assert_eq!(err.kind(), ScriptErrorKind::InvalidUrl, "url={url}");
            assert!(!err.to_string().contains("sk-secret"));
        }

        // Same origin with an explicit default port is allowed.
        let script = r#"({ request: { url: "https://api.example.com:443/x", method: "GET" } })"#;
        assert!(build_request(script, &vars).is_ok());

        // A successful extractor uses the response JSON passed by the host.
        let script = r#"({
            request: { url: `${baseUrl}/x`, method: "GET" },
            extractor(response) { return { used: response.used, total: response.total }; }
        })"#;
        let extracted = extract_result(script, &vars, &json!({"used": 3, "total": 10})).unwrap();
        assert_eq!(extracted, json!({"used": 3, "total": 10}));
    }

    #[test]
    fn secrets_never_appear_in_error_messages() {
        let vars = vars();
        let script = r#"(() => { throw new Error(`leak ${apiKey} and ${accessToken}`); })()"#;
        let err = build_request(script, &vars).unwrap_err();
        let text = err.to_string();
        assert!(!text.contains(&vars.api_key), "api key leaked: {text}");
        assert!(!text.contains(&vars.access_token), "token leaked: {text}");
        assert!(text.contains("[redacted]"), "text={text}");

        let script = r#"({
            request: { url: "https://api.example.com/x", method: "GET" },
            extractor(response) { throw new Error(apiKey); }
        })"#;
        let err = extract_result(script, &vars, &json!({})).unwrap_err();
        assert!(!err.to_string().contains(&vars.api_key));
        assert!(err.to_string().contains("[redacted]"));
    }

    #[test]
    fn forbidden_headers_and_bad_methods_are_rejected() {
        let vars = vars();
        let host_script = r#"({
            request: { url: `${baseUrl}/x`, method: "GET", headers: { Host: "evil.example" } }
        })"#;
        let err = build_request(host_script, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::InvalidRequest);

        let bad_method = r#"({ request: { url: `${baseUrl}/x`, method: "TRACE" } })"#;
        let err = build_request(bad_method, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::InvalidRequest);

        let crlf = r#"({
            request: { url: `${baseUrl}/x`, method: "GET", headers: { "X-Test": "a\r\nX-Evil: 1" } }
        })"#;
        let err = build_request(crlf, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::InvalidRequest);
    }

    #[test]
    fn extractor_result_shape_is_validated() {
        let vars = vars();
        let base = r#"({
            request: { url: `${baseUrl}/x`, method: "GET" },
            extractor(response) { return __RESULT__; }
        })"#;
        let ok = build_request(
            &base.replace("__RESULT__", "({ remaining: 1 })"),
            &vars,
        )
        .unwrap();
        assert_eq!(ok.url, "https://api.example.com/v1/x");
        assert!(extract_result(&base.replace("__RESULT__", "({ remaining: 1 })"), &vars, &json!({})).is_ok());
        assert!(extract_result(&base.replace("__RESULT__", "[{ remaining: 1 }]"), &vars, &json!({})).is_ok());
        assert_eq!(
            extract_result(&base.replace("__RESULT__", "42"), &vars, &json!({})).unwrap_err().kind(),
            ScriptErrorKind::InvalidResult
        );
        assert_eq!(
            extract_result(&base.replace("__RESULT__", "[]"), &vars, &json!({})).unwrap_err().kind(),
            ScriptErrorKind::InvalidResult
        );
    }

    #[test]
    fn sandbox_has_no_filesystem_environment_or_network_bindings() {
        let vars = vars();
        let script = r#"({
            request: {
                url: `${baseUrl}/probe`,
                method: "GET",
                headers: {
                    "x-process": typeof process,
                    "x-require": typeof require,
                    "x-fetch": typeof fetch,
                    "x-env": typeof env,
                    "x-std": typeof std,
                    "x-fs": typeof readFile,
                    "x-import": typeof importScripts,
                }
            }
        })"#;
        let request = build_request(script, &vars).expect("probe script");
        for (name, value) in &request.headers {
            if name.starts_with("x-") {
                assert_eq!(value, "undefined", "global {name} must be undefined");
            }
        }
    }

    #[test]
    fn infinite_loop_is_interrupted_by_the_five_second_timeout() {
        let vars = vars();
        let script = r#"
            while (true) { Math.sqrt(Math.random()); }
            ({ request: { url: `${baseUrl}/x`, method: "GET" } })
        "#;
        let start = Instant::now();
        let err = build_request(script, &vars).unwrap_err();
        let elapsed = start.elapsed();
        assert_eq!(err.kind(), ScriptErrorKind::Timeout);
        assert!(elapsed >= Duration::from_secs(4), "returned too early: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(10), "timeout took too long: {elapsed:?}");
    }

    #[test]
    fn stack_overflow_and_memory_bomb_are_blocked() {
        let vars = vars();
        let recursion = r#"
            function recurse() { return recurse(); }
            recurse();
            ({ request: { url: `${baseUrl}/x`, method: "GET" } })
        "#;
        let err = build_request(recursion, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::MemoryOrStack, "{err:?}");

        let memory = r#"
            const keep = [];
            while (true) { keep.push(new Array(100000).fill(1)); }
            ({ request: { url: `${baseUrl}/x`, method: "GET" } })
        "#;
        let err = build_request(memory, &vars).unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::MemoryOrStack, "{err:?}");
    }

    #[tokio::test]
    async fn execute_rejects_non_https_before_sending() {
        let mut vars = vars();
        vars.base_url = "http://api.example.com".into();
        let script = r#"({ request: { url: `${baseUrl}/x`, method: "GET" } })"#;
        let err = execute(script, &vars).await.unwrap_err();
        assert_eq!(err.kind(), ScriptErrorKind::InvalidUrl);
        assert!(!err.to_string().contains(&vars.api_key));
    }
}
