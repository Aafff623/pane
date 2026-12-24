import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";
import { foldSpendLegend, SPEND_LEGEND_FOLD_LIMIT } from "../src/spendModels.ts";

const main = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const source = ts.createSourceFile("main.ts", main, ts.ScriptTarget.Latest, true);

function load(names, bindings) {
  const functions = source.statements.filter((n) => ts.isFunctionDeclaration(n) && names.includes(n.name?.text));
  assert.equal(functions.length, names.length);
  const context = vm.createContext({
    escapeHtml: (value) => String(value),
    uiIcon: (name) => `<svg data-icon="${name}"></svg>`,
    ...bindings,
  });
  vm.runInContext(ts.transpile(functions.map((n) => n.getText(source)).join("\n"), { target: ts.ScriptTarget.ES2020 }), context);
  return context;
}

test("Total Spend legend defaults to two columns and only falls back in a named narrow container", () => {
  assert.match(main, /<div class="card-panel spend-panel">/);
  assert.match(css, /\.spend-panel \{\s*container: spend-panel \/ inline-size;\s*\}/);
  assert.match(css, /\.spend-panel \.legend \{\s*display: grid;\s*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\);/);
  assert.match(css, /\.spend-panel \.spend-credits \{\s*display: grid;\s*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\);/);
  assert.match(css, /\.spend-panel \.legend > \.spend-model \+ \.spend-model \{ margin-top: 0; \}/);
  assert.match(css, /\.spend-panel \.legend > \.legend-row \{ margin-inline: 0; \}/);
  assert.match(css, /@container spend-panel \(max-width: 300px\) \{\s*\.spend-panel \.legend \{\s*display: flex;\s*flex-direction: column;/);
  assert.ok(!css.includes("@container (min-width: 480px)"), "the 480px threshold that never matched the floating popover is gone");
});

test("legend folds at four top-level entries and keeps model channel rows attached", () => {
  assert.equal(SPEND_LEGEND_FOLD_LIMIT, 4);
  const rows = Array.from({ length: 4 }, (_, index) => ({ id: index }));
  assert.deepEqual(foldSpendLegend(rows, false), { visible: rows, total: 4, hidden: 0, expanded: false, foldable: false });

  const models = Array.from({ length: 6 }, (_, index) => ({
    id: `model:${index}`,
    byModel: true,
    parts: [{ id: `channel:${index}:a` }, { id: `channel:${index}:b` }],
  }));
  const collapsed = foldSpendLegend(models, false);
  assert.equal(collapsed.visible.length, 4);
  assert.equal(collapsed.total, 6);
  assert.equal(collapsed.hidden, 2);
  assert.equal(collapsed.foldable, true);
  assert.equal(collapsed.visible[0].parts.length, 2, "channel rows travel inside their model entry");
  assert.equal(collapsed.visible.some((entry) => entry.parts.some((part) => part.id.includes(":4:") || part.id.includes(":5:"))), false);

  const expanded = foldSpendLegend(models, true);
  assert.equal(expanded.visible.length, 6);
  assert.equal(expanded.hidden, 0);
  assert.equal(expanded.expanded, true);
});

test("rendering shows four rows plus one toggle by default for both grouping modes", () => {
  for (const grouping of ["tool", "model"]) {
    const config = { spendGrouping: grouping };
    const expandedSpendLegends = new Set();
    const renderCalls = [];
    const context = load(["spendLegendKey", "renderSpendLegend", "toggleSpendLegend"], {
      config,
      expandedSpendLegends,
      foldSpendLegend,
      t: (key, vars) => `${key}:${vars ? JSON.stringify(vars) : ""}`,
      legendRowHtml: (entry) => entry.byModel
        ? `<div class="spend-model" data-pid="${entry.s.id}">${entry.parts.map((part) => `<div class="spend-model-channel">${part.name}</div>`).join("")}</div>`
        : `<div class="legend-row" data-pid="${entry.s.id}"></div>`,
      requestRender: () => renderCalls.push("render"),
    });
    const entries = Array.from({ length: 6 }, (_, index) => ({
      s: { id: `${grouping}-${index}`, name: `Item ${index}` },
      w: { cost: index, tokens: index },
      byModel: grouping === "model",
      parts: [{ name: `channel ${index}` }],
    }));
    const collapsed = context.renderSpendLegend(entries, "live", "today");
    const rowClass = grouping === "model" ? /class="spend-model"/g : /class="legend-row"/g;
    assert.equal((collapsed.match(rowClass) ?? []).length, 4, `${grouping}: default shows exactly four top-level rows`);
    assert.ok(!collapsed.includes(`${grouping}-4`), `${grouping}: fifth entry hidden`);
    assert.match(collapsed, /data-spend-legend-toggle="tool:live:today"|data-spend-legend-toggle="model:live:today"/);
    assert.match(collapsed, /spend\.legendExpand:\{"n":6\}/);
    assert.match(collapsed, /aria-expanded="false"/);
    if (grouping === "model") {
      assert.equal((collapsed.match(/class="spend-model-channel"/g) ?? []).length, 4, "visible channels follow visible models only");
    }

    const key = context.spendLegendKey("live", "today");
    expandedSpendLegends.add(key);
    const expanded = context.renderSpendLegend(entries, "live", "today");
    assert.equal((expanded.match(rowClass) ?? []).length, 6, `${grouping}: expanded shows all entries`);
    assert.match(expanded, /spend\.legendCollapse/);
    assert.match(expanded, /aria-expanded="true"/);

    context.toggleSpendLegend(key);
    assert.equal(expandedSpendLegends.has(key), false, "clicking again collapses");
    assert.deepEqual(renderCalls, ["render"]);

    const short = context.renderSpendLegend(entries.slice(0, 3), "live", "today");
    assert.doesNotMatch(short, /data-spend-legend-toggle/, "four or fewer rows need no toggle");
  }
});

test("both time-window columns use the folding legend instead of the old +N slices", () => {
  assert.match(main, /renderSpendLegend\(colEntries, "range", rangeTab\)/);
  assert.match(main, /renderSpendLegend\(leftEntries, "live", leftTab\)/);
  assert.match(main, /data-spend-legend-toggle/);
  assert.match(main, /toggleSpendLegend\(legendToggle\.dataset\.spendLegendToggle!\)/);
  const renderTotalSpend = source.statements.find((node) => ts.isFunctionDeclaration(node) && node.name?.text === "renderTotalSpend");
  const body = renderTotalSpend.getText(source);
  assert.doesNotMatch(body, /slice\(0, (9|10)\)/);
  assert.doesNotMatch(body, /legend-row more/);
});
