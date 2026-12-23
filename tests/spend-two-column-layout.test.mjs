import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const main = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8").replace(/\r\n/g, "\n");
const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");

test("Total Spend uses a container-query panel for its two-column layout", () => {
  assert.match(main, /<div class="card-panel spend-panel">/);
  assert.match(css, /\.spend-panel \{\s*container-type: inline-size;\s*\}/);
});

test("wide spend panels put model/tool rows and usage meters in two columns", () => {
  const block = css.slice(css.indexOf("@container (min-width: 480px)"));
  const query = block.slice(0, block.indexOf("\n}\n") + 3);
  assert.match(query, /\.spend-panel \.legend \{[\s\S]*display: grid;[\s\S]*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\);/);
  assert.match(query, /\.spend-panel \.legend > \.spend-model \+ \.spend-model \{ margin-top: 0; \}/);
  assert.match(query, /\.spend-panel \.spend-credits \{[\s\S]*display: grid;[\s\S]*grid-template-columns: repeat\(2, minmax\(0, 1fr\)\);/);
  assert.match(query, /\.spend-panel \.spend-credits-label \{ grid-column: 1 \/ -1; \}/);
  // Model blocks stay whole in one track so a head can never separate from channels.
  assert.match(query, /\.spend-panel \.legend > \.legend-row \{ margin-inline: 0; \}/);
});

test("narrow spend panels keep the single-column stack without horizontal overflow", () => {
  const beforeQuery = css.slice(0, css.indexOf("@container (min-width: 480px)"));
  assert.match(beforeQuery, /\.legend \{\s*flex: 1;[\s\S]*flex-direction: column;/);
  assert.match(beforeQuery, /\.spend-credits \{\s*display: flex;\s*flex-direction: column;/);
  assert.doesNotMatch(beforeQuery, /\.spend-panel \.legend \{[\s\S]*grid-template-columns/);
});
