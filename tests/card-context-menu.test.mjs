import assert from "node:assert/strict";
import test from "node:test";
import { placeContextSubmenu } from "../src/ui/contextMenuPlacement.ts";

const child = { width: 190, height: 120 };

test("opens to the right at the trigger when both sides have room", () => {
  const parent = { left: 246, right: 446, top: 80 };
  assert.deepEqual(placeContextSubmenu(parent, 150, child, { width: 700, height: 400 }), {
    side: "right", x: 450, y: 150,
  });
});

test("opens to the left when the right-side menu would overflow", () => {
  const parent = { left: 246, right: 446, top: 80 };
  assert.deepEqual(placeContextSubmenu(parent, 350, child, { width: 548, height: 400 }), {
    side: "left", x: 52, y: 272,
  });
});

test("uses an inline menu that stays inside a narrow viewport", () => {
  const parent = { left: 64, right: 244, top: 168 };
  assert.deepEqual(placeContextSubmenu(parent, 228, { width: 220, height: 156 }, { width: 252, height: 260 }), {
    side: "inline", x: 24, y: 96,
  });
});
