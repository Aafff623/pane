#!/usr/bin/env node
// Import-direction rules that keep the composition root a root.
//
// The frontend is one big `src/main.ts` plus extracted leaf modules. The
// extraction only pays off if a leaf never reaches back into `main.ts`; the
// same holds for the Rust platform seam, which must stay a leaf (ADR 0002).
// These rules are checked here and in `tests/architecture-rules.test.mjs`.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

/// Every static import, side-effect import, re-export, dynamic import() and
/// require() specifier.
export function importsOf(source) {
  const specifiers = [];
  const patterns = [
    /(?:import\s[^;]*?from\s*|import\s*\(\s*|require\s*\(\s*)["']([^"']+)["']/g,
    /^\s*import\s*["']([^"']+)["']/gm,
    /export\s[^;]*?from\s*["']([^"']+)["']/g,
  ];
  for (const pattern of patterns) {
    for (const match of source.matchAll(pattern)) specifiers.push(match[1]);
  }
  return specifiers;
}

/// A violation is a leaf importing the composition root. `main` is matched
/// after resolving the specifier, so `../main`, `./main.ts` and a future
/// alias all fail the same way.
export function mainImportViolations(relFile, source) {
  const problems = [];
  const dir = path.dirname(path.join(ROOT, relFile));
  for (const specifier of importsOf(source)) {
    if (!specifier.startsWith(".")) continue;
    const resolved = path.resolve(dir, specifier).replace(/\.(ts|tsx)$/, "");
    const main = path.join(ROOT, "src", "main");
    if (resolved === main) problems.push(`${relFile}: imports the composition root (${specifier})`);
  }
  return problems;
}

/// `platform/` is the OS seam and must not depend on any other crate module:
/// one upward edge is how a seam stops being a seam.
export function platformSeamViolations(relFile, source) {
  if (/\bcrate::/.test(source)) {
    return [`${relFile}: platform/ must not reference crate modules (found crate::)`];
  }
  return [];
}

/// Edges that used to be real module cycles. The shared primitive moved to a
/// leaf module; neither side may grow the old edge back.
export const FORBIDDEN_RUST_EDGES = [
  {
    file: "src-tauri/src/limits.rs",
    pattern: /\bcrate::httpapi\b/,
    why: "sanitize_text lives in text_scrub; limits must not depend on httpapi",
  },
  {
    file: "src-tauri/src/search_keys.rs",
    pattern: /\bcrate::keyvault\b/,
    why: "ids/masks live in secret_identity; search_keys must not depend on keyvault",
  },
  {
    file: "src-tauri/src/secretstore.rs",
    pattern: /\bcrate::accounts\b/,
    why: "the atomic writer lives in state_file; secretstore must not depend on accounts",
  },
];

export function rustEdgeViolations(relFile, source) {
  return FORBIDDEN_RUST_EDGES
    .filter((edge) => edge.file === relFile && edge.pattern.test(source))
    .map((edge) => `${relFile}: forbidden crate edge (${edge.why})`);
}

/// One atomic writer: `state_file`. A fixed or ad-hoc `.tmp` name outside it
/// is either a second implementation or a collision bug waiting to happen.
const HAND_ROLLED_TEMP = [
  /with_extension\(\s*"json\.tmp"/,
  /with_extension\(\s*format!\(\s*"json\.tmp/,
  /with_extension\(\s*"backup\.tmp"/,
  /"onenewapi\.\{\}\.tmp"/,
];

export function atomicWriteViolations(relFile, source) {
  if (relFile.replace(/\\/g, "/").endsWith("state_file.rs")) return [];
  return HAND_ROLLED_TEMP.some((pattern) => pattern.test(source))
    ? [`${relFile}: hand-rolled temp write; use crate::state_file`]
    : [];
}

/// `config.rs` is the one reader of *Pane's* config.json. A direct
/// `config_dir().join("config.json")` elsewhere re-implements BOM handling,
/// the backup fallback and the error log. Other apps' config files
/// (cc-switch, ZCode, Shandianshuo) and temp-dir test fixtures are not this
/// rule's business.
export function configReaderViolations(relFile, source) {
  if (relFile.replace(/\\/g, "/").endsWith("config.rs")) return [];
  return /config_dir\(\)\s*\.\s*join\(\s*"config\.json"/.test(source)
    ? [`${relFile}: reads Pane config.json directly; use crate::config::load_config_from`]
    : [];
}

function filesUnder(relDir, extensions) {
  const out = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(path.join(ROOT, dir), { withFileTypes: true })) {
      const rel = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(rel);
      else if (extensions.some((extension) => entry.name.endsWith(extension))) out.push(rel);
    }
  };
  walk(relDir);
  return out;
}

export function checkRules() {
  const problems = [];
  const leaves = [
    ...filesUnder("src/ui", [".ts", ".tsx"]),
    ...filesUnder("src/settings", [".ts", ".tsx"]),
    ...filesUnder("src", [".ts"]).filter((file) => path.dirname(file) === "src" && path.basename(file) !== "main.ts"),
  ];
  for (const file of leaves) {
    problems.push(...mainImportViolations(file, fs.readFileSync(path.join(ROOT, file), "utf8")));
  }
  for (const file of filesUnder("src-tauri/src/platform", [".rs"])) {
    problems.push(...platformSeamViolations(file, fs.readFileSync(path.join(ROOT, file), "utf8")));
  }
  for (const edge of FORBIDDEN_RUST_EDGES) {
    const source = fs.readFileSync(path.join(ROOT, edge.file), "utf8");
    problems.push(...rustEdgeViolations(edge.file, source));
  }
  for (const file of filesUnder("src-tauri/src", [".rs"])) {
    const source = fs.readFileSync(path.join(ROOT, file), "utf8");
    problems.push(...atomicWriteViolations(file, source));
    problems.push(...configReaderViolations(file, source));
  }
  return problems;
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  const problems = checkRules();
  if (problems.length > 0) {
    console.error(problems.join("\n"));
    process.exitCode = 1;
  } else {
    console.log("architecture rules hold");
  }
}
