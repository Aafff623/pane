import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";
import {
  ERROR_KINDS,
  credentialFailure,
  redactForDisplay,
  snapshotFailure,
  structuredFailure,
} from "../src/credentialPolicy.ts";

const source = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
const ast = ts.createSourceFile("main.ts", source, ts.ScriptTarget.Latest, true);
const mainFunctions = [
  "errorKindLabel",
  "errorKindMessage",
  "structuredErrorRows",
  "credentialLabelKey",
  "credentialMethod",
  "repairKind",
  "repairView",
  "repairLink",
  "repairPanelHtml",
];

function transpiledMain(names) {
  const nodes = ast.statements.filter(
    (node) => ts.isFunctionDeclaration(node) && names.includes(node.name?.text),
  );
  assert.equal(nodes.length, names.length, "every requested main.ts function exists");
  return ts.transpile(
    nodes.map((node) => node.getText(ast)).join("\n"),
    { target: ts.ScriptTarget.ES2020 },
  );
}

test("structured classification takes priority over legacy regexes", () => {
  assert.equal(snapshotFailure("network timeout", "error", { kind: "auth_rejected" }), "credential");
  assert.equal(snapshotFailure("HTTP 503", "error", { kind: "server_error" }), "server");
  assert.equal(snapshotFailure("session expired", "error", { kind: "network" }), "network");
  assert.equal(snapshotFailure("HTTP 503", "error", { kind: "unknown" }), "server");
  assert.equal(snapshotFailure("session expired", "error", null), "credential");
  assert.equal(snapshotFailure("HTTP 503", "error", null), "server");
  assert.equal(structuredFailure({ kind: "rate_limited" }), "rateLimit");
  assert.equal(structuredFailure({ kind: "cli_failed" }), "unknown");
  assert.equal(structuredFailure({ kind: "parse" }), "unknown");
  assert.equal(structuredFailure({ kind: "unknown" }), null);
  assert.equal(structuredFailure(null), null);
  // 5xx is a provider failure, never the user's network.
  assert.equal(credentialFailure("HTTP 503: access token check failed"), "server");
  assert.equal(credentialFailure("HTTP 502 Bad Gateway"), "server");
  assert.equal(credentialFailure("error sending request: connection reset"), "network");
});

test("frontend redaction mirrors backend redaction for cached text", () => {
  const cases = [
    ["Bearer sk-abcdefgh12345678", "sk-abcdefgh12345678"],
    ["api_key=super-secret-value", "super-secret-value"],
    ["https://alice:hunter2@relay.example.com/v1?token=abc&foo=bar", "hunter2"],
    ["mail person@example.com", "person@example.com"],
    ["jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.c2lnbmF0dXJl", "eyJhbGciOiJIUzI1NiJ9"],
  ];
  for (const [raw, secret] of cases) {
    const out = redactForDisplay(raw);
    assert.ok(!out.includes(secret), `${raw} -> ${out}`);
  }
  const long = redactForDisplay("x".repeat(400));
  assert.equal(long.length, 240);
  assert.ok(long.endsWith("…"));
});

test("i18n carries labels and messages for every structured error kind", () => {
  const src = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");
  const keysFor = (name) => {
    const start = src.indexOf(`const ${name}: Dict`);
    assert.ok(start >= 0, `dictionary ${name} not found`);
    const bounds = ["en", "zh", "ru"]
      .filter((n) => n !== name)
      .map((n) => src.indexOf(`const ${n}:`, start + 10))
      .concat([src.indexOf("const METRIC_KEYS")])
      .filter((i) => i > start);
    const block = src.slice(start, Math.min(...bounds));
    return new Set([...block.matchAll(/"([^"]+)":/g)].map((m) => m[1]));
  };
  const dictionaries = ["en", "zh", "ru"].map((name) => [name, keysFor(name)]);
  const required = [
    ...ERROR_KINDS.map((kind) => `errorKind.label.${kind}`),
    "errorKind.message.auth_rejected",
    "errorKind.message.auth_expired",
    "errorKind.message.auth_expiredNoCmd",
    "errorKind.message.permission_denied",
    "errorKind.message.subscription_expired",
    "errorKind.message.cli_missing",
    "errorKind.message.cli_failed",
    "errorKind.message.network",
    "errorKind.message.networkNoDetail",
    "errorKind.message.rate_limited",
    "errorKind.message.rate_limitedNoRetry",
    "errorKind.message.server_error",
    "errorKind.message.server_errorNoStatus",
    "errorKind.message.parse",
    "errorKind.message.parseNoDetail",
    "errorKind.message.empty",
    "errorKind.message.unsupported",
    "errorKind.message.unknown",
    "errorKind.message.unknownNoDetail",
    "quotaState.meta.kind",
    "quotaState.meta.httpStatus",
    "quotaState.meta.exitCode",
    "quotaState.meta.retryAfter",
    "quotaState.status.server",
    "quotaState.title.server",
    "quotaState.desc.server",
    "credential.error.server",
    "overview.failure.server",
  ];
  for (const [name, keys] of dictionaries) {
    const missing = required.filter((key) => !keys.has(key));
    assert.deepEqual(missing, [], `${name} missing keys`);
  }
});

function mainContext() {
  const dict = {
    "errorKind.label.auth_rejected": "Sign-in expired",
    "errorKind.label.cli_failed": "Command failed",
    "errorKind.label.rate_limited": "Rate limited",
    "errorKind.label.parse": "Unrecognized response",
    "errorKind.label.unknown": "Query failed",
    "errorKind.message.auth_rejected": "{provider} rejected the current key. Replace it in Settings.",
    "errorKind.message.cli_failed": "`{cmd}` exited with code {exitCode}: {detail}",
    "errorKind.message.rate_limited": "{provider} is temporarily rate limited. Try again in {retryAfter}.",
    "errorKind.message.parse": "{provider} returned unrecognized data; the API may have changed. Detail: {detail}",
    "errorKind.retryAfterValue": "{n}s",
    "quotaState.meta.kind": "Error type",
    "quotaState.meta.httpStatus": "HTTP status",
    "quotaState.meta.exitCode": "Exit code",
    "quotaState.meta.retryAfter": "Retry after",
    "quotaState.meta.source": "Credential source",
    "quotaState.meta.install": "Install state",
    "quotaState.meta.provider": "Provider response",
    "quotaState.label": "Quota status",
    "quotaState.source.none": "Not detected",
    "quotaState.install.unknown": "Unknown",
    "quotaState.none": "—",
    "quotaState.details": "View details",
    "quotaState.hideDetails": "Hide details",
    "quotaState.help": "Setup notes",
    "quotaState.action.retry": "Query again",
    "quotaState.action.help": "View setup notes",
    "quotaState.action.loginHelp": "See how to sign in",
    "quotaState.status.signIn": "Sign in again",
    "quotaState.status.failed": "Query failed",
    "quotaState.status.server": "Provider outage",
    "quotaState.title.credential": "Sign-in has expired",
    "quotaState.title.server": "Provider server error",
    "quotaState.desc.credential": "legacy credential desc",
    "quotaState.desc.failed": "legacy failed desc",
    "quotaState.desc.server": "legacy server desc",
    "quotaState.step.credential.key.1": "step key 1",
    "quotaState.step.credential.key.2": "step key 2",
    "quotaState.step.credential.key.3": "step key 3",
    "quotaState.step.server.1": "server step 1",
    "quotaState.step.server.2": "server step 2",
    "quotaState.step.server.3": "server step 3",
    "quotaState.step.unknown.1": "step unknown 1",
    "quotaState.step.unknown.2": "step unknown 2",
    "quotaState.step.unknown.3": "step unknown 3",
    "customize.acctKeyLabel": "API key",
  };
  const t = (key, vars = {}) => {
    let text = dict[key] ?? key;
    for (const [name, value] of Object.entries(vars)) text = text.split(`{${name}}`).join(String(value));
    return text;
  };
  const context = vm.createContext({
    t,
    ERROR_KINDS,
    LOGIN_COMMANDS: { claude: "claude", codex: "codex login" },
    CLI_COMMANDS: { bedrock: "aws", amp: "amp" },
    redactForDisplay,
    credentialFailure,
    snapshotFailure,
    providerDisplayName: () => "DeepSeek",
    providerFamily: (id) => id.split("@")[0],
    providerDefinition: () => ({ supportsApiKey: true }),
    isWebSessionFamily: () => false,
    sourceProbeFor: () => undefined,
    credentialLabelKey: () => "customize.acctKeyLabel",
    displayCardHint: (text) => text,
    escapeHtml: (value) => String(value).replace(/[&<>"']/g, (char) => ({
      "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
    }[char])),
    quotaDetailsOpen: new Set(),
    PROVIDER_LINKS: {},
    MECHANISMS: { deepseek: { credential: "key" }, claude: { credential: "local" }, bedrock: { credential: "cloud" } },
  });
  vm.runInContext(transpiledMain(mainFunctions), context);
  return context;
}

test("details panel renders structured fields and never leaks secrets into the DOM", () => {
  const context = mainContext();
  const snapshot = {
    id: "deepseek",
    name: "DeepSeek",
    plan: null,
    status: "error",
    error: "raw provider failure",
    warning: null,
    stale: false,
    metrics: [],
    error_info: {
      kind: "auth_rejected",
      httpStatus: 401,
      detail: "Bearer sk-abcdefgh12345678 api_key=super-secret-value person@example.com",
    },
  };
  const html = context.repairPanelHtml(snapshot);
  assert.match(html, /data-quota-kind="credential"/);
  assert.match(html, /Sign-in expired/);
  assert.match(html, /rejected the current key/);
  assert.match(html, /Error type/);
  assert.match(html, /HTTP status/);
  assert.match(html, /HTTP 401/);
  assert.ok(!html.includes("sk-abcdefgh12345678"), "sk- token leaked into DOM");
  assert.ok(!html.includes("super-secret-value"), "api_key value leaked into DOM");
  assert.ok(!html.includes("person@example.com"), "e-mail leaked into DOM");
  assert.match(html, /Bearer \[redacted\]/);
  assert.match(html, /\[email\]/);
});

test("details panel renders CLI exit code, retry wait and parse detail", () => {
  const context = mainContext();
  const cli = context.repairPanelHtml({
    id: "bedrock",
    name: "AWS Bedrock",
    plan: null,
    status: "error",
    error: "aws failed",
    warning: null,
    stale: false,
    metrics: [],
    error_info: { kind: "cli_failed", exitCode: 255, detail: "AccessDenied: not authorized" },
  });
  assert.match(cli, /Exit code/);
  assert.match(cli, /255/);
  assert.match(cli, /`aws` exited with code 255: AccessDenied: not authorized/);

  const limited = context.repairPanelHtml({
    id: "claude",
    name: "Claude",
    plan: null,
    status: "error",
    error: "HTTP 429",
    warning: null,
    stale: false,
    metrics: [],
    error_info: { kind: "rate_limited", httpStatus: 429, retryAfterSecs: 90, detail: "usage endpoint: HTTP 429" },
  });
  assert.match(limited, /Retry after/);
  assert.match(limited, /90s/);
  assert.match(limited, /Try again in 90s/);

  const parse = context.repairPanelHtml({
    id: "deepseek",
    name: "DeepSeek",
    plan: null,
    status: "error",
    error: "usage parse: expected value",
    warning: null,
    stale: false,
    metrics: [],
    error_info: { kind: "parse", detail: "usage parse: expected value at line 1" },
  });
  assert.match(parse, /Unrecognized response/);
  assert.match(parse, /Detail: usage parse: expected value at line 1/);
});

test("legacy snapshots without error_info still render with an unknown kind fallback", () => {
  const context = mainContext();
  const html = context.repairPanelHtml({
    id: "deepseek",
    name: "DeepSeek",
    plan: null,
    status: "error",
    error: "HTTP 503 Service Unavailable",
    warning: null,
    stale: false,
    metrics: [],
  });
  assert.match(html, /data-quota-kind="server"/);
  assert.match(html, /Error type/);
  assert.match(html, /Query failed/);
  assert.match(html, /legacy server desc/);
});
