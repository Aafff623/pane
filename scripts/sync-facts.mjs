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
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");
const write = (rel, text) => fs.writeFileSync(path.join(ROOT, rel), text);

// The English README keeps English names for the four families whose
// displayName is Chinese.
const EN_NAMES = {
  shandianshuo: "Shandianshuo",
  orcaterm: "Tencent Cloud OrcaTerm",
  xfyun: "iFlytek Spark",
  "xfyun-speech": "iFlytek Speech",
};

export function catalogRows() {
  const rows = [];
  for (const line of read("src/providerCatalog.ts").split(/\r?\n/)) {
    const family = line.match(/^\s*\{\s*familyId:\s*"([a-z0-9-]+)"/);
    if (!family) continue;
    const name = line.match(/displayName: "([^"]+)"/);
    if (!name) throw new Error(`catalog row ${family[1]} has no displayName`);
    rows.push({ family: family[1], name: name[1] });
  }
  if (rows.length === 0) throw new Error("catalog parser found no rows");
  return rows;
}

export function versionFacts() {
  const pkg = JSON.parse(read("package.json")).version;
  const tauri = JSON.parse(read("src-tauri/tauri.conf.json")).version;
  const cargo = read("src-tauri/Cargo.toml").match(/^version = "([^"]+)"/m)?.[1];
  const facts = read("site/src/content/facts.ts").match(/version: "([^"]+)"/)?.[1];
  const changelog = read("CHANGELOG.md").match(/^## (\d+\.\d+\.\d+)/m)?.[1];
  return { pkg, tauri, cargo, facts, changelog };
}

function replaceOnce(text, pattern, replacement, label, problems) {
  if (!pattern.test(text)) {
    problems.push(`${label}: pattern not found`);
    return text;
  }
  return text.replace(pattern, replacement);
}

/// Rebuild both README summaries. The list paragraph sits between the
/// `<summary>` line and `</details>`; everything in between is replaced.
function rewriteReadme(text, names, style, problems, label) {
  const joiner = style === "zh" ? "、" : ", ";
  const lines = text.split(/\r?\n/);
  const summaryAt = lines.findIndex((line) =>
    style === "zh" ? line.includes("个服务商一览") : line.includes("providers</b>"),
  );
  if (summaryAt < 0) {
    problems.push(`${label}: provider summary not found`);
    return text;
  }
  const endAt = lines.findIndex((line, index) => index > summaryAt && line.includes("</details>"));
  if (endAt < 0) {
    problems.push(`${label}: provider </details> not found`);
    return text;
  }
  const body = lines.slice(summaryAt + 1, endAt).filter((line) => line.trim() !== "");
  if (body.length !== 1) {
    problems.push(`${label}: expected one provider list line, found ${body.length}`);
    return text;
  }
  lines.splice(summaryAt + 1, endAt - summaryAt - 1, "", names.join(joiner), "");
  return lines.join("\n");
}

export function checkFacts() {
  const problems = [];
  const rows = catalogRows();
  const count = rows.length;
  const versions = versionFacts();
  for (const [key, value] of Object.entries(versions)) {
    if (!value) problems.push(`version: ${key} missing`);
    else if (value !== versions.pkg) problems.push(`version: ${key} is ${value}, package.json is ${versions.pkg}`);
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
    const original = read(file);
    let text = original;
    for (const [pattern, replacement, label] of spec.patterns) {
      text = replaceOnce(text, pattern, replacement, `${file}: ${label}`, problems);
    }
    text = rewriteReadme(text, spec.names, spec.style, problems, file);
    desired[file] = text;
    if (text !== original) problems.push(`${file}: provider facts differ`);
  }

  const factsPath = "site/src/content/facts.ts";
  const factsText = read(factsPath);
  const factsCount = Number(factsText.match(/providers: (\d+)/)?.[1]);
  if (factsCount !== count) problems.push(`site facts providers ${factsCount}, catalog has ${count}`);
  const wantsFacts = factsCount !== count || versions.facts !== versions.pkg;
  if (wantsFacts) {
    desired[factsPath] = factsText
      .replace(/providers: \d+/, `providers: ${count}`)
      .replace(/version: "[^"]+"/, `version: "${versions.pkg}"`);
  }

  return { problems, desired, count, versions };
}

export function applyFacts() {
  const { problems, desired, versions } = checkFacts();
  const blocking = problems.filter((problem) => problem.includes("changelog"));
  if (blocking.length > 0) {
    throw new Error(`cannot generate:\n${blocking.join("\n")}`);
  }
  if (!versions.pkg) throw new Error("package.json has no version");
  for (const [file, text] of Object.entries(desired)) write(file, text);

  const tauriPath = "src-tauri/tauri.conf.json";
  const tauriText = read(tauriPath);
  write(tauriPath, tauriText.replace(/"version": "[^"]+"/, `"version": "${versions.pkg}"`));
  const cargoPath = "src-tauri/Cargo.toml";
  const cargoText = read(cargoPath);
  write(cargoPath, cargoText.replace(/^version = "[^"]+"/m, `version = "${versions.pkg}"`));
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
