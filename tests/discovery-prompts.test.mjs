import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";
import {
  DISCOVERY_WHITELIST,
  discoveryCandidateDetail,
  isDiscoveryWhitelisted,
  visibleDiscoveryCandidates,
} from "../src/discoveryPrompts.ts";

const mainSource = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
const source = ts.createSourceFile("main.ts", mainSource, ts.ScriptTarget.Latest, true);

function load(names, bindings = {}) {
  const functions = source.statements.filter((n) => ts.isFunctionDeclaration(n) && names.includes(n.name?.text));
  assert.equal(functions.length, names.length, `missing from main.ts: ${names.filter((name) => !functions.some((f) => f.name?.text === name)).join(", ")}`);
  const context = vm.createContext({
    escapeHtml: (value) => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll('"', "&quot;"),
    ...bindings,
  });
  vm.runInContext(ts.transpile(functions.map((n) => n.getText(source)).join("\n"), { target: ts.ScriptTarget.ES2020 }), context);
  return context;
}

test("frontend and Rust discovery whitelists stay in lockstep", () => {
  const rust = readFileSync(new URL("../src-tauri/src/discovery_prompts.rs", import.meta.url), "utf8");
  const block = rust.match(/pub const WHITELIST: &\[&str\] = &\[([\s\S]*?)\];/)?.[1] ?? "";
  const rustList = [...block.matchAll(/"([a-z0-9-]+)"/g)].map((m) => m[1]);
  assert.deepEqual([...DISCOVERY_WHITELIST], rustList);
  assert.equal(new Set(DISCOVERY_WHITELIST).size, DISCOVERY_WHITELIST.length, "duplicate whitelist entry");
});

test("niche third-party families are never advertised", () => {
  for (const family of ["openkodo", "api88", "zenmux", "aihubmix", "onenewapi", "apigoto", "clawsgo", "tokenrhythm", "sub2api", "relaybalance"]) {
    assert.equal(isDiscoveryWhitelisted(family), false, family);
  }
  const rows = visibleDiscoveryCandidates([
    { family: "openrouter", name: "OpenRouter", plan: "Pro", source: "env:OPENROUTER_API_KEY" },
    { family: "openkodo", name: "OpenKodo", source: "env:OPENKODO_API_KEY" },
    { family: "deepseek", name: "DeepSeek", source: "local" },
    { family: "deepseek", name: "DeepSeek duplicate", source: "local" },
    { family: "  ", name: "blank", source: "x" },
  ]);
  assert.deepEqual(rows.map((row) => row.family), ["openrouter", "deepseek"]);
  assert.equal(discoveryCandidateDetail(rows[0]), "Pro");
  assert.equal(discoveryCandidateDetail(rows[1]), "local");
});

test("multiple candidates render as one aggregate top-right prompt with plan/detail and one-click actions", () => {
  const context = load(["renderDiscoveryPromptHtml"], {
    t: (key, vars) => (vars?.n !== undefined ? `${key}:${vars.n}` : key),
    providerDisplayName: (family) => family.toUpperCase(),
    visibleDiscoveryCandidates,
    discoveryCandidateDetail,
  });
  const html = context.renderDiscoveryPromptHtml([
    { family: "openrouter", name: "OpenRouter", plan: "Pro", source: "env:OPENROUTER_API_KEY" },
    { family: "deepseek", name: "DeepSeek", plan: null, source: "env:DEEPSEEK_API_KEY" },
    { family: "openkodo", name: "OpenKodo", plan: null, source: "env:OPENKODO_API_KEY" },
  ]);
  assert.equal((html.match(/class="discovery-prompt"/g) ?? []).length, 1, "one aggregate prompt only");
  assert.equal((html.match(/data-discovery-enable-all/g) ?? []).length, 1);
  assert.equal((html.match(/data-discovery-dismiss/g) ?? []).length, 1);
  assert.equal((html.match(/data-discovery-enable="/g) ?? []).length, 2, "niche family filtered out");
  assert.match(html, /discovery\.title:2/);
  assert.match(html, /OpenRouter[\s\S]*?Pro[\s\S]*?data-discovery-enable="openrouter"/);
  assert.match(html, /DeepSeek[\s\S]*?env:DEEPSEEK_API_KEY/);
  assert.ok(!html.includes("OpenKodo"));
  assert.equal(context.renderDiscoveryPromptHtml([]), "");
});

test("enabling candidates calls setProviderEnabled(true) for each family", async () => {
  const calls = [];
  const context = load(["enableDiscoveryFamilies"], {
    setProviderEnabled: (family, enable) => calls.push({ family, enable }),
  });
  await context.enableDiscoveryFamilies(["openrouter", "deepseek"]);
  assert.deepEqual(calls, [
    { family: "openrouter", enable: true },
    { family: "deepseek", enable: true },
  ]);
});

test("not-now dismisses through the persistent backend command", async () => {
  const calls = [];
  const context = load(["dismissDiscoveryFamilies"], {
    invoke: async (command, args) => {
      calls.push({ command, ...args });
      return [];
    },
    visibleDiscoveryCandidates,
  });
  const remaining = await context.dismissDiscoveryFamilies(["openrouter", "deepseek"]);
  assert.deepEqual(calls, [{ command: "discovery_prompts_dismiss", families: ["openrouter", "deepseek"] }]);
  assert.deepEqual(remaining, []);
});

test("banner mounts once in the main popover and enable/close sync prompt state", () => {
  const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  assert.equal((html.match(/id="discovery-prompt"/g) ?? []).length, 1);
  assert.match(html, /<main class="popover">[\s\S]*id="discovery-prompt"/);
  assert.match(mainSource, /invoke<DiscoveryCandidate\[\]>\("discovery_prompts_state"\)/);
  assert.match(mainSource, /listen<DiscoveryCandidate\[\]>\("discovery-prompts-updated"/);
  assert.match(mainSource, /discovery_prompts_accept/);
  assert.match(mainSource, /discovery_prompts_mark_closed/);
  assert.match(mainSource, /data-discovery-enable-all/);
  assert.match(mainSource, /data-discovery-dismiss/);
});

test("no credential clue or failed read payload renders nothing (no prompt)", () => {
  const context = load(["renderDiscoveryPromptHtml"], {
    t: (key, vars) => (vars?.n !== undefined ? `${key}:${vars.n}` : key),
    providerDisplayName: (family) => family.toUpperCase(),
    visibleDiscoveryCandidates,
    discoveryCandidateDetail,
  });
  assert.equal(context.renderDiscoveryPromptHtml([]), "");
  assert.equal(context.renderDiscoveryPromptHtml(null), "");
  assert.equal(context.renderDiscoveryPromptHtml([{ family: "openrouter", name: "", plan: null, source: "" }]).includes("discovery-prompt-row"), true,
    "a valid candidate without detail still renders its row from backend data");
  assert.equal(context.renderDiscoveryPromptHtml([{ family: "openkodo", name: "OpenKodo", plan: "Pro", source: "env:X" }]), "",
    "configured/niche payloads outside the whitelist never render");
});
