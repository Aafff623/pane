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
import ts from "typescript";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const configPath = path.join(ROOT, "tsconfig.json");
const { config } = ts.readConfigFile(configPath, ts.sys.readFile);
const { options } = ts.parseJsonConfigFileContent(config, ts.sys, ROOT);
const resolutionCache = ts.createModuleResolutionCache(ROOT, ts.sys.useCaseSensitiveFileNames ? (name) => name : (name) => name.toLowerCase(), options);

/// Every static import, side-effect import, re-export, dynamic import() and
/// require() specifier.
export function importsOf(source, file = "example.ts") {
  const specifiers = [];
  function visit(node) {
    let specifier;
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) {
      specifier = node.moduleSpecifier;
    } else if (ts.isExternalModuleReference(node)) {
      specifier = node.expression;
    } else if (ts.isCallExpression(node) && (
      node.expression.kind === ts.SyntaxKind.ImportKeyword ||
      (ts.isIdentifier(node.expression) && node.expression.text === "require")
    )) {
      [specifier] = node.arguments;
    } else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument)) {
      specifier = node.argument.literal;
    }
    if (specifier && ts.isStringLiteralLike(specifier)) specifiers.push(specifier.text);
    ts.forEachChild(node, visit);
  }
  visit(ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true));
  return specifiers;
}

/// A violation is a leaf importing the composition root. `main` is matched
/// after resolving the specifier, so `../main`, `./main.ts` and a future
/// alias all fail the same way.
export function mainImportViolations(relFile, source) {
  const problems = [];
  const file = path.resolve(ROOT, relFile);
  const main = path.join(ROOT, "src", "main.ts");
  for (const specifier of importsOf(source, file)) {
    const bare = specifier.split(/[?#]/, 1)[0];
    const request = bare.startsWith("/") ? path.resolve(ROOT, `.${bare}`) : bare;
    const resolved = ts.resolveModuleName(request, file, options, ts.sys, resolutionCache).resolvedModule;
    if (resolved && path.resolve(resolved.resolvedFileName) === main) {
      problems.push(`${relFile}: imports the composition root (${specifier})`);
    }
  }
  return problems;
}

function withoutRustComments(source) {
  return source.replace(/r(#+)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    (token) => token.startsWith("/") ? " " : token);
}

/// `platform/` is the OS seam and must not depend on any other crate module:
/// one upward edge is how a seam stops being a seam.
export function platformSeamViolations(relFile, source) {
  const code = withoutRustComments(source);
  const root = relFile.replace(/\\/g, "/") === "src-tauri/src/platform/mod.rs";
  const parentImport = root ? /\bsuper\s*::\s*[A-Za-z_]/ : /\bsuper\s*::\s*super\s*::/;
  if (/\bcrate\s*(?:::|as\b)|\buse\s+crate\s*;/.test(code) || parentImport.test(code)) {
    return [`${relFile}: platform/ must not reference crate modules`];
  }
  return [];
}

/// Edges that used to be real module cycles. The shared primitive moved to a
/// leaf module; neither side may grow the old edge back.
export const FORBIDDEN_RUST_EDGES = [
  {
    file: "src-tauri/src/limits.rs",
    target: "httpapi",
    why: "sanitize_text lives in text_scrub; limits must not depend on httpapi",
  },
  {
    file: "src-tauri/src/search_keys.rs",
    target: "keyvault",
    why: "ids/masks live in secret_identity; search_keys must not depend on keyvault",
  },
  {
    file: "src-tauri/src/secretstore.rs",
    target: "accounts",
    why: "the atomic writer lives in state_file; secretstore must not depend on accounts",
  },
];

export function rustEdgeViolations(relFile, source) {
  const code = withoutRustComments(source);
  return FORBIDDEN_RUST_EDGES
    .filter((edge) => edge.file === relFile.replace(/\\/g, "/") &&
      new RegExp(String.raw`\b(?:crate|super)\s*::\s*(?:\{[^;]*?\b)?${edge.target}\b`).test(code))
    .map((edge) => `${relFile}: forbidden crate edge (${edge.why})`);
}

/// One atomic writer: `state_file`. A fixed or ad-hoc `.tmp` name outside it
/// is either a second implementation or a collision bug waiting to happen.
const HAND_ROLLED_TEMP = /(?:\.with_extension\(\s*(?:format!\(\s*)?"(?:[^"\n]*\.)?tmp\b|\.join\(\s*(?:format!\(\s*)?"[^"\n]*\.tmp\b)/;

export function atomicWriteViolations(relFile, source) {
  if (relFile.replace(/\\/g, "/") === "src-tauri/src/state_file.rs") return [];
  return HAND_ROLLED_TEMP.test(withoutRustComments(source))
    ? [`${relFile}: hand-rolled temp write; use crate::state_file`]
    : [];
}

/// `config.rs` is the one reader of *Pane's* config.json. A direct
/// `config_dir().join("config.json")` elsewhere re-implements BOM handling,
/// the backup fallback and the error log. Other apps' config files
/// (cc-switch, ZCode, Shandianshuo) and temp-dir test fixtures are not this
/// rule's business.
export function configReaderViolations(relFile, source) {
  if (relFile.replace(/\\/g, "/") === "src-tauri/src/config.rs") return [];
  const code = withoutRustComments(source);
  const joinedConfig = String.raw`\s*\.\s*join\s*\(\s*"config\.json"`;
  const direct = new RegExp(String.raw`\bconfig_dir\s*\(\s*\)${joinedConfig}`).test(code);
  const aliases = code.matchAll(/\blet\s+(?:mut\s+)?(\w+)(?:\s*:\s*[^=;]+)?\s*=\s*(?:\w+\s*::\s*)*config_dir\s*\(\s*\)\s*;/g);
  const viaAlias = [...aliases].some((binding) =>
    new RegExp(String.raw`(?<![.\w])${binding[1]}${joinedConfig}`).test(code.slice(binding.index + binding[0].length)));
  return direct || viaAlias
    ? [`${relFile}: reads Pane config.json directly; use crate::config`]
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
