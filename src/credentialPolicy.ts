export type CredentialFailure =
  | "network"
  | "rateLimit"
  | "credential"
  | "permission"
  | "unsupported"
  | "subscription"
  | "empty"
  | "server"
  | "unknown";

export type CredentialFinality = "revoked" | "transient";

export const ERROR_KINDS = [
  "auth_rejected",
  "auth_expired",
  "permission_denied",
  "subscription_expired",
  "cli_missing",
  "cli_failed",
  "network",
  "rate_limited",
  "server_error",
  "parse",
  "empty",
  "unsupported",
  "unknown",
] as const;

export type ErrorKind = (typeof ERROR_KINDS)[number];

export interface ErrorInfo {
  kind: string;
  httpStatus?: number | null;
  exitCode?: number | null;
  retryAfterSecs?: number | null;
  detail?: string | null;
}

/// Only an explicit revocation makes a credential dead. A generic 401/403,
/// a timeout or a proxy failure is recoverable and must not send the user
/// through a re-login flow (cockpit lesson: transient failures were being
/// promoted to dead accounts).
export function credentialFinality(
  message: string,
  authMode: "oauth" | "api_key" | "local" | "unknown" = "unknown",
): CredentialFinality {
  if (authMode === "api_key" || authMode === "local") return "transient";
  if (/network|timeout|timed out|dns|failed to connect|connection (?:reset|refused|closed|error)|error sending request|transport|proxy|tls|HTTP 5\d\d| 429 |rate.?limit|网络|超时|连接失败/i.test(message)) {
    return "transient";
  }
  return /token_revoked|token_invalidated|invalid_grant|refresh[_ -]?token.*(?:revoked|invalidated|invalid)|(?:revoked|invalidated).*(?:token|grant)/i.test(message)
    ? "revoked"
    : "transient";
}

/// Structured kind → legacy failure bucket. Returns null when the structured
/// kind cannot decide (missing or `unknown`), so the regex fallback runs.
export function structuredFailure(info?: ErrorInfo | null): CredentialFailure | null {
  switch (info?.kind) {
    case "auth_rejected":
    case "auth_expired":
      return "credential";
    case "permission_denied":
      return "permission";
    case "subscription_expired":
      return "subscription";
    case "network":
      return "network";
    case "rate_limited":
      return "rateLimit";
    case "server_error":
      return "server";
    case "empty":
      return "empty";
    case "unsupported":
      return "unsupported";
    case "cli_missing":
    case "cli_failed":
    case "parse":
      return "unknown";
    case "unknown":
    case undefined:
    case null:
      return null;
    default:
      return null;
  }
}

/// Structured entry point: the backend `errorInfo.kind` wins; old snapshots
/// without it fall back to the legacy message regex.
export function snapshotFailure(
  message: string,
  status = "error",
  info?: ErrorInfo | null,
): CredentialFailure {
  return structuredFailure(info) ?? credentialFailure(message, status);
}

// Unknown responses stay unknown. A failed quota read alone never proves
// that an inference key is invalid or that the subscription is exhausted.
// Subscription states are checked before credentials so "subscription
// expired" is not flattened into "sign in again".
export function credentialFailure(message: string, status = "error"): CredentialFailure {
  if (/\b429\b|too many requests|限流/i.test(message)) return "rateLimit";
  // A 5xx is the provider's failure, never proof that the user's network or
  // proxy is at fault.
  if (/\bHTTP 5\d\d\b|\b5\d\d (?:internal server error|bad gateway|service unavailable|gateway timeout)\b/i.test(message)) return "server";
  if (/network|timeout|timed out|dns|failed to connect|connection (?:reset|refused|closed|error)|error sending request|temporarily unavailable|transport|proxy|tls|网络|超时|连接失败/i.test(message)) return "network";
  if (/(?:subscription|plan|membership).*(?:expired|ended|cancel(?:l)?ed|inactive|not active)|no active (?:subscription|plan)|订阅.*(?:到期|过期|失效|已结束|未生效)|套餐.*(?:到期|过期|失效|已结束)|会员.*(?:到期|过期|失效)|续费/i.test(message)) return "subscription";
  // The request succeeded but produced no displayable windows (StepFun's
  // "no quota data"): that is an empty result, not a rejected credential and
  // not an unsupported API.
  if (/no (?:quota|usage)(?: data| windows)?|returned no (?:quota|usage|windows)|no recognizable|empty (?:quota|usage)|未返回.*额度|没有.*额度数据|无可显示.*额度|未获取到.*额度/i.test(message)) return "empty";
  if (/rate.?limit/i.test(message)) return "rateLimit";
  if (/no quota|not published|not supported|no .*headers|unavailable.*api|(?:api.*discontinued|discontinued.*api)|不支持|未公开/i.test(message)) return "unsupported";
  if (status === "needs_setup" || /\b403\b|permission|scope|admin key|management key|billing read|forbidden|权限/i.test(message)) return "permission";
  if (/\b401\b|unauthori[sz]ed|invalid.*key|key.*invalid|rejected|expired|sign.in|log.in|invalid.*(?:cookie|token|credential)|(?:cookie|token|credential).*(?:invalid|missing|expired)|凭据|密钥|登录|过期/i.test(message)) return "credential";
  return "unknown";
}

const SECRET_RULES: [RegExp, string][] = [
  [/\b(https?:\/\/)([^\s/@]+)@/gi, "$1[redacted]@"],
  [/([?&](?:api[_-]?key|apikey|key|token|access[_-]?token|refresh[_-]?token|secret|password|passwd|sig|signature|auth|authorization)=)[^&\s"'<>]+/gi, "$1[redacted]"],
  [/\bauthorization\s*[:=]\s*(?:bearer\s+)?[^\s,;]+/gi, "Authorization: [redacted]"],
  [/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, "Bearer [redacted]"],
  [/\b(?:sk|pk|rk)-[A-Za-z0-9_-]{8,}\b/g, "[redacted]"],
  [/\b(?:gh[pousr]_[A-Za-z0-9]{8,}|github_pat_[A-Za-z0-9_]{8,})\b/g, "[redacted]"],
  [/\beyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b/g, "[redacted]"],
  [/\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/g, "[redacted]"],
  [/\b(api[_-]?key|apikey|key|access[_-]?token|refresh[_-]?token|token|secret|client[_-]?secret|password|passwd|sig|signature|auth)\b(\s*[:=]\s*)("?)([^\s&"',;)}]+)/gi, "$1$2[redacted]"],
  [/\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g, "[email]"],
];

/// Defense-in-depth mirror of the Rust `redact_for_display` for old cached
/// snapshots and any provider text that predates the backend sanitizer.
export function redactForDisplay(raw: string, maxChars = 240): string {
  if (maxChars <= 0) return "";
  let text = String(raw ?? "").replace(/[\u0000-\u001f\u007f]/g, " ");
  for (const [pattern, replacement] of SECRET_RULES) {
    text = text.replace(pattern, replacement);
  }
  text = text.replace(/\s+/g, " ").trim();
  if (text.length <= maxChars) return text;
  return `${text.slice(0, Math.max(0, maxChars - 1))}…`;
}

export function accountFormReady(key: string, label: string, baseUrl: string, needsUrl: boolean): boolean {
  return Boolean(key.trim() && label.trim() && (!needsUrl || baseUrl.trim()));
}

export function enabledAccountCount(entries: readonly { id?: string }[], disabled: readonly string[]): number {
  return entries.filter((entry) => !entry.id || !disabled.includes(entry.id)).length;
}
