import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { atomicWriteViolations, checkRules, configReaderViolations, importsOf, mainImportViolations, platformSeamViolations, rustEdgeViolations } from "../scripts/architecture-rules.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

// Leaf modules must not import the composition root, and the Rust platform
// seam must not import crate modules. Both rules are green today; the
// synthetic cases below prove the scanner can fail, so a future import
// cannot slip through unnoticed.

test("the current tree holds the import-direction rules", () => {
  assert.deepEqual(checkRules(), []);
});

test("importsOf sees static, dynamic and require forms", () => {
  const source = [
    'import { a } from "./a";',
    'import type { B } from "../b.ts";',
    'const c = await import("./c");',
    'const d = require("./d");',
    'import "./side-effect.css";',
  ].join("\n");
  assert.deepEqual(importsOf(source), ["./a", "../b.ts", "./c", "./d", "./side-effect.css"]);
});

test("a leaf importing main is a violation", () => {
  assert.equal(mainImportViolations("src/ui/example.ts", 'import { t } from "../main";').length, 1);
  assert.equal(mainImportViolations("src/example.ts", 'import { t } from "./main.ts";').length, 1);
  assert.equal(mainImportViolations("src/ui/example.ts", 'export * from "../main.js";').length, 1);
  assert.equal(mainImportViolations("src/ui/example.ts", 'const main = import(`/src/main.ts`);').length, 1);
});

test("a leaf importing a sibling module is not", () => {
  assert.deepEqual(mainImportViolations("src/ui/example.ts", 'import { place } from "./tooltip";'), []);
  assert.deepEqual(mainImportViolations("src/main.ts", 'import { place } from "./ui/tooltip";'), []);
  assert.deepEqual(mainImportViolations("src/ui/example.ts", '// import "../main.js"'), []);
});

test("the platform seam may not reference crate modules", () => {
  assert.equal(platformSeamViolations("src-tauri/src/platform/windows.rs", "use crate::providers::Config;").length, 1);
  assert.equal(platformSeamViolations("src-tauri/src/platform/windows.rs", "use crate as root;").length, 1);
  assert.equal(platformSeamViolations("src-tauri/src/platform/mod.rs", "use super::providers;").length, 1);
  assert.deepEqual(platformSeamViolations("src-tauri/src/platform/windows.rs", "use super::RegistryEnvironment;"), []);
  assert.deepEqual(platformSeamViolations("src-tauri/src/platform/windows.rs", "// Called by crate::providers."), []);
  assert.deepEqual(platformSeamViolations("src-tauri/src/platform/windows.rs", "use windows::Win32::Foundation::HWND;"), []);
});

test("the two broken cycles may not grow back", () => {
  assert.equal(
    rustEdgeViolations("src-tauri/src/limits.rs", "crate::httpapi::sanitize_text(x)").length,
    1,
  );
  assert.equal(
    rustEdgeViolations("src-tauri/src/search_keys.rs", "crate::keyvault::entry_id(s, k)").length,
    1,
  );
  for (const source of ["use crate::{secret_identity, keyvault::entry_id};", "use super::keyvault::entry_id;"]) {
    assert.equal(rustEdgeViolations("src-tauri/src/search_keys.rs", source).length, 1);
  }
  assert.deepEqual(
    rustEdgeViolations("src-tauri/src/limits.rs", "crate::text_scrub::sanitize_text(x)"),
    [],
  );
  assert.deepEqual(
    rustEdgeViolations("src-tauri/src/search_keys.rs", "crate::secret_identity::mask_key(k)"),
    [],
  );
  assert.equal(
    rustEdgeViolations("src-tauri/src/secretstore.rs", "crate::accounts::write_json_atomic(p, s)").length,
    1,
  );
  assert.deepEqual(
    rustEdgeViolations("src-tauri/src/secretstore.rs", "crate::state_file::write_json_atomic(p, s)"),
    [],
  );
});

test("the checked leaf set is non-empty", () => {
  const ui = fs.readdirSync(path.join(ROOT, "src/ui")).filter((name) => name.endsWith(".ts"));
  assert.ok(ui.length > 0);
});

test("atomic writes outside state_file are rejected", () => {
  assert.equal(
    atomicWriteViolations("src-tauri/src/pricing.rs", 'path.with_extension("json.tmp")').length,
    1,
  );
  assert.equal(
    atomicWriteViolations("src-tauri/src/backup.rs", 'path.with_extension("backup.tmp")').length,
    1,
  );
  assert.equal(atomicWriteViolations("src-tauri/src/backup.rs", 'path.with_extension("tmp")').length, 1);
  assert.deepEqual(atomicWriteViolations("src-tauri/src/backup.rs", 'dir.join("tmp")'), []);
  assert.deepEqual(atomicWriteViolations("src-tauri/src/backup.rs", '// Previously used dest.with_extension("tmp").'), []);
  assert.deepEqual(
    atomicWriteViolations("src-tauri/src/pricing.rs", "crate::state_file::write_json_atomic(&path, raw)"),
    [],
  );
  assert.deepEqual(
    atomicWriteViolations("src-tauri/src/state_file.rs", 'path.with_extension("json.{}.{}.tmp")'),
    [],
  );
});

test("direct config.json readers outside config.rs are rejected", () => {
  assert.equal(
    configReaderViolations("src-tauri/src/wsl.rs", 'config_dir().join("config.json")').length,
    1,
  );
  assert.equal(
    configReaderViolations("src-tauri/src/wsl.rs", 'let dir = providers::config_dir(); std::fs::read(dir.join("config.json"));').length,
    1,
  );
  assert.deepEqual(
    configReaderViolations("src-tauri/src/config.rs", 'dir.join("config.json")'),
    [],
  );
  assert.deepEqual(
    configReaderViolations("src-tauri/src/httpapi.rs", "crate::config::load_config_from(&dir)"),
    [],
  );
  // Another app's config and a test fixture are not Pane config reads.
  assert.deepEqual(
    configReaderViolations("src-tauri/src/import_sources.rs", 'home.join(".cc-switch").join("config.json")'),
    [],
  );
  assert.deepEqual(
    configReaderViolations("src-tauri/src/lib.rs", 'tmp.dir.join("config.json")'),
    [],
  );
});
