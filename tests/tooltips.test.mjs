import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

// The tooltip module owns the clamp/flip policy for every fixed tip in the
// app. `tipPosition` is pure, so these vectors pin the behaviour that used
// to live inline in main.ts without needing a DOM.

const src = readFileSync(new URL("../src/ui/tooltips.ts", import.meta.url), "utf8");
const js = ts
  .transpile(src, { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext })
  .replace(/^export\s+(function|const|type)/gm, "$1")
  .replace(/^export\s+\{[^}]*\};?$/gm, "");
const context = vm.createContext({});
vm.runInContext(`${js}\nthis.tipPosition = tipPosition;`, context);
const { tipPosition } = context;

const viewport = { width: 400, height: 300 };
const size = { width: 80, height: 20 };

test("centers above the anchor with the default gap", () => {
  const pos = tipPosition({ left: 100, top: 100, right: 200, bottom: 140 }, size, viewport, {
    gap: 8,
    placement: "above",
  });
  assert.equal(pos.x, 110);
  assert.equal(pos.y, 72);
});

test("places below on request", () => {
  const pos = tipPosition({ left: 100, top: 100, right: 200, bottom: 140 }, size, viewport, {
    gap: 8,
    placement: "below",
  });
  assert.equal(pos.x, 110);
  assert.equal(pos.y, 148);
});

test("flips below when there is no room above", () => {
  const pos = tipPosition({ left: 0, top: 10, right: 10, bottom: 50 }, size, viewport, {
    gap: 8,
    placement: "above",
  });
  assert.equal(pos.x, 6);
  assert.equal(pos.y, 58);
});

test("clamps to both viewport edges", () => {
  const right = tipPosition({ left: 390, top: 100, right: 400, bottom: 140 }, size, viewport, {
    placement: "above",
  });
  assert.equal(right.x, 314);
  const bottom = tipPosition({ left: 100, top: 280, right: 200, bottom: 320 }, size, viewport, {
    gap: 8,
    placement: "below",
  });
  assert.equal(bottom.y, 274);
});

test("align left applies the caller offset", () => {
  const pos = tipPosition({ left: 100, top: 100, right: 200, bottom: 140 }, size, viewport, {
    gap: 6,
    placement: "below",
    align: "left",
    offsetX: -50,
  });
  assert.equal(pos.x, 50);
  assert.equal(pos.y, 146);
});

test("CSS zoom divides anchor, gap and viewport together", () => {
  const pos = tipPosition(
    { left: 125, top: 125, right: 250, bottom: 175 },
    size,
    { width: 500, height: 375 },
    { gap: 10, placement: "above" },
    1.25,
  );
  // Layout-space: anchor 100..200 / 100..140, gap 8, viewport 400x300.
  assert.equal(pos.x, 110);
  assert.equal(pos.y, 72);
});
