import test from "node:test";
import assert from "node:assert/strict";
import {
  accentCssVars,
  accentForeground,
  normalizeAccentColor,
  normalizeSidebarMode,
  sidebarModeIsCompact,
} from "../src/appearancePreferences.ts";

test("accent colours are accepted only as six-digit hex", () => {
  assert.equal(normalizeAccentColor(" #2563EB "), "#2563eb");
  assert.equal(normalizeAccentColor("#abc"), "");
  assert.equal(normalizeAccentColor("red"), "");
  assert.equal(normalizeAccentColor("url(https://example.com)"), "");
});

test("accent foreground flips at the readable threshold", () => {
  assert.equal(accentForeground("#2563eb"), "#ffffff");
  assert.equal(accentForeground("#facc15"), "#111114");
  assert.equal(accentForeground(""), "#ffffff");
});

test("accent vars map to Pane's brand token, not its hover surface", () => {
  const vars = accentCssVars("#0d9488");
  assert.equal(vars["--primary"], "#0d9488");
  assert.equal(vars["--chart-blue"], "#0d9488");
  assert.equal(vars["--accent"], undefined);
  assert.deepEqual(accentCssVars(""), {});
});

test("sidebar mode is validated and only auto folds with width", () => {
  assert.equal(normalizeSidebarMode("auto"), "auto");
  assert.equal(normalizeSidebarMode("compact"), "compact");
  assert.equal(normalizeSidebarMode("nonsense"), "auto");
  assert.equal(sidebarModeIsCompact("auto", false), false);
  assert.equal(sidebarModeIsCompact("auto", true), true);
  assert.equal(sidebarModeIsCompact("expanded", true), false);
  assert.equal(sidebarModeIsCompact("compact", false), true);
});
