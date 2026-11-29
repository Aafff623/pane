import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

// `lensField` is the pure half of the liquid-glass lens: the RGBA
// displacement map. The canvas encoding and the DOM wiring stay in the
// browser-only half, so the SDF shape is testable here.

const src = readFileSync(new URL("../src/liquidGlass.ts", import.meta.url), "utf8");
const js = ts
  .transpile(src, { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext })
  .replace(/^export\s+(function|const|type)/gm, "$1")
  .replace(/^export\s+\{[^}]*\};?$/gm, "");
const context = vm.createContext({ Uint8ClampedArray });
vm.runInContext(`${js}\nthis.lensField = lensField;`, context);
const { lensField } = context;

const W = 64;
const H = 64;
const field = lensField(W, H);
const pixel = (x, y) => {
  const i = (y * W + x) * 4;
  return [field[i], field[i + 1], field[i + 2], field[i + 3]];
};

test("the map is one opaque RGBA value per pixel", () => {
  assert.equal(field.length, W * H * 4);
  for (const [x, y] of [[0, 0], [32, 32], [63, 63], [10, 50]]) {
    assert.equal(pixel(x, y)[3], 255, `alpha at ${x},${y}`);
  }
});

test("the center stays optically flat", () => {
  const [r, g, b] = pixel(32, 32);
  assert.equal(r, 128);
  assert.equal(g, 128);
  assert.equal(b, 128);
});

test("the rim bends red and green toward the edge", () => {
  const left = pixel(0, 32)[0];
  const right = pixel(63, 32)[0];
  const top = pixel(32, 0)[1];
  const bottom = pixel(32, 63)[1];
  assert.ok(left < 60, `left red ${left}`);
  assert.ok(right > 196, `right red ${right}`);
  assert.ok(top < 60, `top green ${top}`);
  assert.ok(bottom > 196, `bottom green ${bottom}`);
  // Blue is the fixed channel of the displacement map.
  assert.equal(pixel(0, 32)[2], 128);
});

test("the same size produces the same map", () => {
  assert.deepEqual([...lensField(32, 32)], [...lensField(32, 32)]);
});
