import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";

const root = new URL("..", import.meta.url);
const source = readFileSync(new URL("src/providerCatalog.ts", root), "utf8");
const evidence = JSON.parse(readFileSync(new URL("docs/provider-evidence.json", root), "utf8"));

const catalog = [...source.matchAll(
  /familyId: "([^"]+)", displayName: "([^"]+)", primaryUnit: "([^"]+)", queryKind: "([^"]+)"([^\n]*)/g,
)].map(([, family, displayName, unit, queryKind, rest]) => ({
  family,
  displayName,
  unit,
  queryKind,
  apiKey: /supportsApiKey: true/.test(rest),
  oauth: /supportsOAuth: true/.test(rest),
  webSession: /webSession: true/.test(rest),
}));

const modelDialFamilies = new Set(["codex", "claude", "antigravity", "zai", "kimi", "minimax", "mimo"]);

// Auth types the catalog cannot express because the adapter reads a local
// credential or a search-provider key directly.
const adapterAccess = {
  claude: ["oauth", "local"],
  cursor: ["local", "web_session"],
  devin: ["local"],
  antigravity: ["oauth", "local"],
  onenewapi: ["api_key"],
  shandianshuo: ["local"],
  qodercn: ["local", "web_session"],
  orcaterm: ["oauth", "local"],
  traecn: ["local", "web_session"],
  doubao: ["local", "web_session"],
  bocha: ["api_key"],
  tavily: ["api_key"],
  firecrawl: ["api_key"],
  brave: ["api_key"],
  sensenova: ["web_session"],
  bedrock: ["api_key"],
  zcode: ["local", "web_session"],
};

const enums = {
  queryKind: new Set(["nativeSnapshot", "nativeBalance", "nativeCodingPlan", "composite", "localOnly"]),
  access: new Set(["api_key", "oauth", "web_session", "local", "unknown"]),
  sourceClass: new Set(["vendor_client", "vendor_api_key", "vendor_coding_plan", "self_hosted", "local_only", "deprecated"]),
  provenance: new Set(["vendor_documented", "vendor_observed", "deployment_defined", "local_observed", "unavailable"]),
  evidenceLevel: new Set(["A", "B", "C", "D", "E"]),
  verification: new Set(["real_account", "synthetic_test", "code_only", "doc_only"]),
  windowSource: new Set(["vendor_response", "vendor_balance", "local_log", "none"]),
  estimatePolicy: new Set(["none", "third_party_manual_binding"]),
};

function contractHash(text) {
  const lines = text.split(/\r?\n/).map((line) => line.trim()).filter((line) =>
    /https?:\/\/|UsageUnit::|period_ms|resets_at|"tokens"|"credits"|"requests"|"characters"|"minutes"|\bunit\b|window/i.test(line),
  );
  return createHash("sha256").update(lines.join("\n")).digest("hex").slice(0, 16);
}

test("every catalog family carries exactly one evidence entry", () => {
  const seen = new Set();
  for (const entry of evidence) {
    assert.ok(!seen.has(entry.family), `duplicate evidence entry: ${entry.family}`);
    seen.add(entry.family);
  }
  assert.deepEqual(
    [...seen].filter((family) => !catalog.some((item) => item.family === family)),
    [],
    "evidence entries without a catalog family",
  );
  assert.deepEqual(
    catalog.filter((item) => !seen.has(item.family)).map((item) => item.family),
    [],
    "catalog families without evidence",
  );
  assert.equal(evidence.length, catalog.length);
  assert.ok(evidence.some((entry) => entry.family === "mcode" && entry.queryKind === "localOnly"));
});

test("evidence keeps catalog identity and known status values", () => {
  for (const entry of evidence) {
    const definition = catalog.find((item) => item.family === entry.family);
    assert.equal(entry.displayName, definition.displayName, `${entry.family} display name drift`);
    assert.equal(entry.queryKind, definition.queryKind, `${entry.family} query kind drift`);
    assert.equal(entry.unit, definition.unit, `${entry.family} unit drift`);
    for (const [field, allowed] of Object.entries(enums)) {
      if (field === "access") continue;
      assert.ok(allowed.has(entry[field]), `${entry.family} has unknown ${field}: ${entry[field]}`);
    }
    assert.ok(Array.isArray(entry.access) && entry.access.length > 0, `${entry.family} access list`);
    assert.equal(new Set(entry.access).size, entry.access.length, `${entry.family} duplicate access`);
    for (const access of entry.access) {
      assert.ok(enums.access.has(access), `${entry.family} has unknown access: ${access}`);
      assert.notEqual(access, "none", `${entry.family} must use unknown, not none`);
    }
    assert.equal(typeof entry.docsVerified, "boolean", `${entry.family} docsVerified`);
    assert.match(entry.updatedAt, /^\d{4}-\d{2}-\d{2}$/, `${entry.family} updatedAt`);
    assert.ok(entry.notes?.length > 0, `${entry.family} needs a query path note`);
  }
});

test("evidence names a real adapter, needle, test state and contract hash", () => {
  for (const entry of evidence) {
    assert.ok(existsSync(new URL(entry.adapterRef, root)), `${entry.family} adapter missing: ${entry.adapterRef}`);
    const adapter = readFileSync(new URL(entry.adapterRef, root), "utf8");
    assert.ok(entry.adapterNeedle?.length > 3, `${entry.family} adapter needle is too vague`);
    assert.ok(adapter.includes(entry.adapterNeedle), `${entry.family} needle absent from ${entry.adapterRef}`);
    assert.equal(entry.contractHash, contractHash(adapter), `${entry.family} quota contract changed; update evidence`);
    if (entry.testRef === "unverified") {
      assert.ok(!adapter.includes("#[test]"), `${entry.family} has adapter tests; cite them`);
    } else {
      assert.ok(existsSync(new URL(entry.testRef, root)), `${entry.family} test missing: ${entry.testRef}`);
      assert.ok(readFileSync(new URL(entry.testRef, root), "utf8").includes("#[test]"), `${entry.family} test file has no test`);
    }
  }
});

test("catalog capabilities and adapter-only auth stay explicit", () => {
  for (const entry of evidence) {
    const definition = catalog.find((item) => item.family === entry.family);
    if (definition.apiKey) assert.ok(entry.access.includes("api_key"), `${entry.family} omits api_key`);
    if (definition.oauth) assert.ok(entry.access.includes("oauth"), `${entry.family} omits oauth`);
    if (definition.webSession) assert.ok(entry.access.includes("web_session"), `${entry.family} omits web_session`);
    if (definition.queryKind === "localOnly") assert.ok(entry.access.includes("local"), `${entry.family} omits local`);
    for (const access of adapterAccess[entry.family] ?? []) {
      assert.ok(entry.access.includes(access), `${entry.family} omits adapter auth: ${access}`);
    }
  }
});

test("evidence references real documents and third-party policy names its source", () => {
  for (const entry of evidence) {
    for (const ref of [entry.sourceRef, entry.apiRef]) {
      assert.ok(existsSync(new URL(ref, root)), `${entry.family} points at missing ${ref}`);
    }
    if (entry.estimatePolicy === "third_party_manual_binding") {
      assert.match(entry.modelDialSourceUrl ?? "", /^https:\/\/modeldial\.com\//, `${entry.family} source URL`);
    } else {
      assert.equal(entry.modelDialSourceUrl, undefined, `${entry.family} should not claim a ModelDial source`);
    }
    assert.equal(
      modelDialFamilies.has(entry.family),
      entry.estimatePolicy === "third_party_manual_binding",
      `${entry.family} ModelDial policy must match the runtime capability`,
    );
  }
  assert.deepEqual(evidence.filter((entry) => entry.estimatePolicy !== "none").map((entry) => entry.family).sort(), [...modelDialFamilies].sort());
});
