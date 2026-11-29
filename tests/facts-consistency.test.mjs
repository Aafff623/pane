import test from "node:test";
import assert from "node:assert/strict";
import { catalogRows, checkFacts, versionFacts } from "../scripts/sync-facts.mjs";

// These are the copies no release workflow reads: the Cargo crate version,
// the two README provider lists and the site facts. They drifted silently
// (Cargo stayed on 0.12.4 through 0.13.0; the READMEs claimed 71/72/78 while
// the catalog had 80), so the reconciliation is a test rather than a habit.

test("hand-copied versions and provider facts agree", () => {
  const { problems } = checkFacts();
  assert.deepEqual(problems, [], "run `node scripts/sync-facts.mjs --write`");
});

test("the canonical provider list is unique and non-trivial", () => {
  const rows = catalogRows();
  assert.ok(rows.length > 50, `catalog parser found only ${rows.length} rows`);
  assert.equal(new Set(rows.map((row) => row.family)).size, rows.length, "duplicate family");
});

test("the canonical version is semver", () => {
  const { pkg } = versionFacts();
  assert.match(pkg, /^\d+\.\d+\.\d+$/);
});
