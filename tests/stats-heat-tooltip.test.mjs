import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const source = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
const functions = ["fmtMoney", "fmtTokens", "localDayKey", "statsToday", "statsDayTotals", "statsHeatTipAttributes", "sumStatsHeatTotals", "statsHeatHtml"];
const code = source.statements
  .filter((node) => ts.isFunctionDeclaration(node) && functions.includes(node.name?.text))
  .map((node) => node.getText(source))
  .join("\n");

class FixedDate extends Date {
  constructor(...args) {
    super(...(args.length ? args : [2026, 11, 2, 12]));
  }
}

const context = vm.createContext({
  Date: FixedDate,
  STATS_HEAT_WEEKS: 52,
  statsSelectedDay: "2026-12-02",
  escapeHtml: String,
  t: (key, { n } = {}) => ({ "stats.tools": `${n} tools`, "stats.dayTokens": "Token", "stats.dayCost": "Cost" })[key],
  localeTag: () => "en",
  lastSpendDaily: [
    { day: "2026-11-28", id: "previous", tokens: 40, cost: 4 },
    { day: "2026-11-29", id: "shared", tokens: 10, cost: 1 },
    { day: "2026-12-02", id: "shared", tokens: 20, cost: 2.5 },
    { day: "2026-12-02", id: "new", tokens: 30, cost: 0.75 },
    { day: "2026-12-03", id: "future", tokens: 9000, cost: 9000 },
  ],
});
vm.runInContext(ts.transpile(code, { target: ts.ScriptTarget.ES2020 }), context);

function cells(mode) {
  context.statsHeatMode = mode;
  return context.statsHeatHtml(context.statsDayTotals()).match(/<button[^>]+>/g);
}

test("the 52-week daily grid includes today and disables the remaining dates", () => {
  const daily = cells("daily");
  assert.equal(daily.length, 52 * 7);
  assert.match(daily.at(-7), /data-stats-day="2026-11-29"/);
  assert.match(daily.at(-4), /selected" data-stats-day="2026-12-02"/);
  assert.match(daily.at(-3), /disabled data-stats-day="2026-12-03"/);
  assert.match(daily.at(-1), /disabled data-stats-day="2026-12-05"/);
  assert.match(daily.at(-4), /aria-label="2026-12-02 · Token 50 · Cost \$3\.25 · 2 tools"/);
});

test("week and cumulative hover use dollar totals and count each tool once per range", () => {
  assert.match(cells("weekly").at(-1), /aria-label="2026-12-02 · Token 60 · Cost \$4\.25 · 2 tools"/);
  assert.match(cells("cumulative").at(-1), /aria-label="2026-12-02 · Token 100 · Cost \$8\.25 · 3 tools"/);
});
