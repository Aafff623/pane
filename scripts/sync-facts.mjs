#!/usr/bin/env node
// Reconcile the facts that are copied by hand: the app version and the
// provider list. `--check` (the default) exits non-zero on drift; `--write`
// updates the copies that are safe to generate.
//
// Canonical version: package.json. Canonical provider list:
// src/providerCatalog.ts (the same mirror the Rust catalog gate reads).

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (root, rel) => fs.readFileSync(path.join(root, rel), "utf8");
const NUMBER = String.raw`(?:0|[1-9]\d*)`;
const PRERELEASE = String.raw`(?:${NUMBER}|\d*[A-Za-z-][0-9A-Za-z-]*)`;
const VERSION = String.raw`${NUMBER}\.${NUMBER}\.${NUMBER}(?:-${PRERELEASE}(?:\.${PRERELEASE})*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?`;
const RELEASE_VERSION = new RegExp(`^${VERSION}$`);
export const isReleaseVersion = (value) => typeof value === "string" && RELEASE_VERSION.test(value);
const CHANGELOG_VERSION = new RegExp(`^## (${VERSION})(?=\\s|$)`, "m");
const CARGO_VERSION = /^version = "([^"]+)"/m;
const LOCK_VERSION = /(\[\[package\]\]\r?\nname = "pane"\r?\nversion = ")([^"]+)(")/;

// The English README keeps English names for the four families whose
// displayName is Chinese.
const EN_NAMES = {
  shandianshuo: "Shandianshuo",
  orcaterm: "Tencent Cloud OrcaTerm",
  xfyun: "iFlytek Spark",
  "xfyun-speech": "iFlytek Speech",
};

export function catalogRows(root = ROOT) {
  const rows = [];
  for (const line of read(root, "src/providerCatalog.ts").split(/\r?\n/)) {
    const family = line.match(/^\s*\{\s*familyId:\s*"([a-z0-9-]+)"/);
    if (!family) continue;
    const name = line.match(/displayName: "([^"]+)"/);
    if (!name) throw new Error(`catalog row ${family[1]} has no displayName`);
    rows.push({ family: family[1], name: name[1] });
  }
  if (rows.length === 0) throw new Error("catalog parser found no rows");
  return rows;
}

export function versionFacts(root = ROOT) {
  const pkg = JSON.parse(read(root, "package.json")).version;
  const tauri = JSON.parse(read(root, "src-tauri/tauri.conf.json")).version;
  const cargo = read(root, "src-tauri/Cargo.toml").match(CARGO_VERSION)?.[1];
  const lock = read(root, "src-tauri/Cargo.lock").match(LOCK_VERSION)?.[2];
  const facts = read(root, "site/src/content/facts.ts").match(/version: "([^"]+)"/)?.[1];
  const changelog = read(root, "CHANGELOG.md").match(CHANGELOG_VERSION)?.[1];
  return { pkg, tauri, cargo, lock, facts, changelog };
}

function replaceOnce(text, pattern, replacement, label, problems) {
  if (!pattern.test(text)) {
    problems.push(`${label}: pattern not found`);
    return text;
  }
  return text.replace(pattern, replacement);
}

/// Replace only the marked provider list inside the README details block.
function rewriteReadme(text, names, style, problems, label) {
  const joiner = style === "zh" ? "、" : ", ";
  const newline = text.includes("\r\n") ? "\r\n" : "\n";
  const lines = text.split(/\r?\n/);
  const summary = style === "zh" ? /^<summary><b>全部 \d+ 个服务商一览<\/b>/ : /^<summary><b>All \d+ providers<\/b>/;
  const summaryAt = lines.findIndex((line) => summary.test(line));
  if (summaryAt < 0) {
    problems.push(`${label}: provider summary not found`);
    return text;
  }
  const endAt = lines.findIndex((line, index) => index > summaryAt && line.includes("</details>"));
  if (endAt < 0) {
    problems.push(`${label}: provider </details> not found`);
    return text;
  }
  const start = lines.indexOf("<!-- providers:generated -->", summaryAt + 1);
  const end = lines.indexOf("<!-- /providers:generated -->", start + 1);
  if (start < 0 || end < 0 || end >= endAt) {
    problems.push(`${label}: provider list markers missing inside details`);
    return text;
  }
  const body = lines.slice(start + 1, end).filter((line) => line.trim() !== "");
  if (body.length !== 1) {
    problems.push(`${label}: expected one provider list line, found ${body.length}`);
    return text;
  }
  lines.splice(start + 1, end - start - 1, "", names.join(joiner), "");
  return lines.join(newline);
}

export function checkFacts(root = ROOT) {
  const blocking = [];
  const drift = [];
  const rows = catalogRows(root);
  const count = rows.length;
  const versions = versionFacts(root);
  if (!isReleaseVersion(versions.pkg)) blocking.push("package.json: invalid version");
  for (const [key, value] of Object.entries(versions)) {
    if (!value) blocking.push(`version: ${key} missing`);
    else if (value !== versions.pkg) {
      (key === "changelog" ? blocking : drift).push(`version: ${key} is ${value}, package.json is ${versions.pkg}`);
    }
  }

  const files = {
    "README.md": {
      style: "zh",
      names: rows.map((row) => row.name),
      patterns: [
        [/Providers-\d+-2563EB/, `Providers-${count}-2563EB`, "badge"],
        [/当前目录收录 \*\*\d+ 个来源\*\*/, `当前目录收录 **${count} 个来源**`, "body count"],
        [/(<summary><b>全部 )\d+( 个服务商一览<\/b>)/, `$1${count}$2`, "summary count"],
        [/\d+ 家按三种认证形态接入/, `${count} 家按三种认证形态接入`, "feature count"],
      ],
    },
    "README_EN.md": {
      style: "en",
      names: rows.map((row) => EN_NAMES[row.family] ?? row.name),
      patterns: [
        [/Providers-\d+-2563EB/, `Providers-${count}-2563EB`, "badge"],
        [/\*\*\d+ sources\*\*/, `**${count} sources**`, "body count"],
        [/(<summary><b>All )\d+( providers<\/b>)/, `$1${count}$2`, "summary count"],
        [/\d+ sources connect through/, `${count} sources connect through`, "feature count"],
      ],
    },
  };

  const desired = {};
  for (const [file, spec] of Object.entries(files)) {
    const original = read(root, file);
    let text = original;
    for (const [pattern, replacement, label] of spec.patterns) {
      text = replaceOnce(text, pattern, replacement, `${file}: ${label}`, blocking);
    }
    text = rewriteReadme(text, spec.names, spec.style, blocking, file);
    if (text !== original) {
      desired[file] = text;
      drift.push(`${file}: provider facts differ`);
    }
  }

  const factsPath = "site/src/content/facts.ts";
  const factsText = read(root, factsPath);
  const factsCount = Number(factsText.match(/providers: (\d+)/)?.[1]);
  if (!Number.isFinite(factsCount)) blocking.push("site facts: provider count missing");
  else if (factsCount !== count) drift.push(`site facts providers ${factsCount}, catalog has ${count}`);
  const wantsFacts = factsCount !== count || versions.facts !== versions.pkg;
  if (wantsFacts) {
    desired[factsPath] = factsText
      .replace(/providers: \d+/, `providers: ${count}`)
      .replace(/version: "[^"]+"/, `version: "${versions.pkg}"`);
  }

  const versionFiles = [
    ["tauri", "src-tauri/tauri.conf.json", /"version"\s*:\s*"[^"]+"/, `"version": "${versions.pkg}"`],
    ["cargo", "src-tauri/Cargo.toml", CARGO_VERSION, `version = "${versions.pkg}"`],
    ["lock", "src-tauri/Cargo.lock", LOCK_VERSION, (_, prefix, _old, suffix) => `${prefix}${versions.pkg}${suffix}`],
  ];
  for (const [key, file, pattern, replacement] of versionFiles) {
    if (versions[key] !== versions.pkg) {
      desired[file] = replaceOnce(read(root, file), pattern, replacement, file, blocking);
    }
  }
  return { problems: [...blocking, ...drift], blocking, desired, count, versions };
}

export function applyFacts(root = ROOT) {
  const { blocking, desired } = checkFacts(root);
  if (blocking.length > 0) throw new Error(`cannot generate:\n${blocking.join("\n")}`);
  for (const [file, text] of Object.entries(desired)) fs.writeFileSync(path.join(root, file), text);
}

const invokedDirectly = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  const writeMode = process.argv.includes("--write");
  if (writeMode) {
    applyFacts();
    console.log("facts reconciled");
  } else {
    const { problems } = checkFacts();
    if (problems.length > 0) {
      console.error(problems.join("\n"));
      process.exitCode = 1;
    } else {
      console.log("facts agree");
    }
  }
}
