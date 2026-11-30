import test from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { applyFacts, catalogRows, checkFacts, isReleaseVersion, versionFacts } from "../scripts/sync-facts.mjs";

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
  assert.ok(isReleaseVersion(pkg));
  assert.ok(!isReleaseVersion("01.2.3"));
  assert.ok(!isReleaseVersion("1.2.3-rc.01"));
});

function factsFixture(t) {
  const root = mkdtempSync(join(tmpdir(), "pane-facts-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const files = ["package.json", "CHANGELOG.md", "README.md", "README_EN.md", "src/providerCatalog.ts",
    "src-tauri/tauri.conf.json", "src-tauri/Cargo.toml", "src-tauri/Cargo.lock", "site/src/content/facts.ts"];
  for (const file of files) {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    copyFileSync(new URL(`../${file}`, import.meta.url), join(root, file));
  }
  return root;
}

test("an app-visible preview version synchronizes through Cargo.lock", (t) => {
  const root = factsFixture(t);
  const version = "123.45.6-rc.1";
  const pkgPath = join(root, "package.json");
  const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
  writeFileSync(pkgPath, JSON.stringify({ ...pkg, version }));
  const changelog = join(root, "CHANGELOG.md");
  writeFileSync(changelog, `## ${version}\n\n${readFileSync(changelog, "utf8")}`);
  applyFacts(root);
  assert.deepEqual(checkFacts(root).problems, []);
  assert.ok(Object.values(versionFacts(root)).every((value) => value === version));
});

test("CRLF alone is not drift, and a malformed README blocks all generated writes", (t) => {
  const root = factsFixture(t);
  for (const file of ["README.md", "README_EN.md"]) {
    const path = join(root, file);
    writeFileSync(path, readFileSync(path, "utf8").replace(/\r?\n/g, "\r\n"));
  }
  const otherDetails = "<details>\r\n<summary><b>Other providers</b></summary>\r\n\r\nManual note\r\n\r\n</details>\r\n";
  const enPath = join(root, "README_EN.md");
  writeFileSync(enPath, otherDetails + readFileSync(enPath, "utf8"));
  assert.deepEqual(checkFacts(root).problems, []);
  const enWithDrift = readFileSync(enPath, "utf8").replace(/Providers-\d+-2563EB/, "Providers-1-2563EB");
  writeFileSync(enPath, enWithDrift);
  const zhPath = join(root, "README.md");
  const zh = readFileSync(zhPath, "utf8").replace("<!-- providers:generated -->", "<!-- providers:generated -->\r\nManual note");
  writeFileSync(zhPath, zh);
  assert.throws(() => applyFacts(root), /README.md: expected one provider list line/);
  assert.equal(readFileSync(zhPath, "utf8"), zh);
  assert.equal(readFileSync(enPath, "utf8"), enWithDrift);
});
