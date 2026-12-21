import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const fixture = JSON.parse(readFileSync(new URL("../docs/fixtures/openusage-limits-v2.example.json", import.meta.url), "utf8"));

test("v2 fixture keeps render, observation, identity and resource units separate", () => {
  assert.equal(fixture.schema, "openusage.limits.v2");
  assert.notEqual(fixture.generatedAt, fixture.providers[0].observedAt);
  assert.match(fixture.providers[0].providerId, /^provider_[0-9a-f]{16}$/);
  assert.match(fixture.providers[0].accountKey, /^account_[0-9a-f]{16}$/);
  const resource = fixture.providers[0].resources[0];
  assert.match(resource.resourceId, /^res_[0-9a-f]{16}$/);
  assert.equal(resource.unit, "percent");
  assert.equal(resource.estimated, false);
  assert.equal(resource.windowSeconds, 604800);
  assert.ok(resource.resetsAt);
  const restored = fixture.providers[1];
  assert.equal(Object.hasOwn(restored, "observedAt"), false);
  assert.equal(restored.cacheState, "unknown");
  assert.equal(restored.stale, true);
  assert.ok(!JSON.stringify(fixture).includes("private-key"));
});
