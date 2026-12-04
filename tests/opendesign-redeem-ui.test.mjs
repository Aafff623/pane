import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const source = ts.createSourceFile(
  "main.ts",
  readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"),
  ts.ScriptTarget.Latest,
  true,
);
const renderMetric = source.statements.find(
  (node) => ts.isFunctionDeclaration(node) && node.name?.text === "renderMetric",
);
assert.ok(renderMetric, "renderMetric is present");
const context = vm.createContext({
  t: (key) => ({
    "card.expires": "Expires {when}",
    "card.available": "Available",
    "card.use": "Use",
    "opendesign.redeemTitle": "Use an OpenDesign reset card?",
    "card.useTip": "Use this credit",
  })[key] ?? key,
  escapeHtml: (value) => String(value),
  displayMetricLabel: (label) => label,
  displayMetricDetail: (value) => value,
  fmtExact: () => "2026-12-15 10:00",
  fmtDuration: () => "1 day",
  providerFamily: (id) => id.split("@")[0],
});
vm.runInContext(
  ts.transpile(renderMetric.getText(source), { target: ts.ScriptTarget.ES2020 }),
  context,
);

const metric = {
  label: "OpenDesign reset card",
  kind: "action",
  used_percent: null,
  detail: "opendesign@one/space/card",
  value: "Studio",
  resets_at: Date.now() + 86_400_000,
  period_ms: null,
};

test("an OpenDesign reset card carries its account/workspace/card target", () => {
  const html = context.renderMetric(metric, "opendesign@one");
  assert.match(html, /data-opendesign-redeem="opendesign@one\/space\/card"/);
  assert.match(html, /data-workspace-name="Studio"/);
  assert.doesNotMatch(html, /data-redeem=/);
  assert.match(html, />Use<\/button>/);
});

test("Codex reset credits keep their own redeem path", () => {
  const html = context.renderMetric(metric, "codex");
  assert.match(html, /data-redeem="opendesign@one\/space\/card"/);
  assert.doesNotMatch(html, /data-opendesign-redeem=/);
});
