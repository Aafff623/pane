import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";

const root = new URL("..", import.meta.url);
const source = readFileSync(new URL("src/providerCatalog.ts", root), "utf8");
const evidence = JSON.parse(readFileSync(new URL("docs/provider-evidence.json", root), "utf8"));

const catalog = [...source.matchAll(
  /familyId: "([^"]+)", displayName: "([^"]+)", primaryUnit: "([^"]+)", queryKind: "([^"]+)"/g,
)].map(([, family, displayName, unit, queryKind]) => ({ family, displayName, unit, queryKind }));

const modelDialFamilies = new Set(["codex", "claude", "antigravity", "zai", "kimi", "minimax", "mimo"]);
const enums = {
  queryKind: new Set(["nativeSnapshot", "nativeBalance", "nativeCodingPlan", "composite", "localOnly"]),
  access: new Set(["api_key", "oauth", "web_session", "local", "none"]),
  sourceClass: new Set(["vendor_client", "vendor_api_key", "vendor_coding_plan", "self_hosted", "local_only", "deprecated"]),
  provenance: new Set(["vendor_documented", "vendor_observed", "deployment_defined", "local_observed", "unavailable"]),
  evidenceLevel: new Set(["A", "B", "C", "D", "E"]),
  verification: new Set(["real_account", "synthetic_test", "code_only", "doc_only"]),
  windowSource: new Set(["vendor_response", "vendor_balance", "local_log", "none"]),
  estimatePolicy: new Set(["none", "third_party_manual_binding"]),
};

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
      assert.ok(allowed.has(entry[field]), `${entry.family} has unknown ${field}: ${entry[field]}`);
    }
    assert.equal(typeof entry.docsVerified, "boolean", `${entry.family} docsVerified`);
    assert.match(entry.updatedAt, /^\d{4}-\d{2}-\d{2}$/, `${entry.family} updatedAt`);
    assert.ok(entry.notes?.length > 0, `${entry.family} needs a query path note`);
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
