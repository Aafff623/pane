import assert from "node:assert/strict";
import test from "node:test";
import { groupSpendModels } from "../src/spendModels.ts";

const catalog = [
  { familyId: "commandcode", displayName: "Command Code" },
  { familyId: "opendesign", displayName: "OpenDesign" },
];

test("merges routed Flash variants while keeping channel totals and source IDs", () => {
  const [group] = groupSpendModels([{
    id: "zcode",
    name: "ZCode",
    models: [
      { model: "Commandcode · deepseek/deepseek-v4.1-flash-fast", cost: 3, tokens: 165_700_000 },
      { model: "OpenDesign · deepseek-v4.1-flash", cost: 0.75, tokens: 36_900_000 },
      { model: "deepseek/deepseek-v4.1-flash-1017", cost: 0.5, tokens: 34_800_000 },
    ],
  }], catalog);
  assert.equal(group.name, "DeepSeek V4.1 Flash");
  assert.equal(group.w.tokens, 237_400_000);
  assert.equal(group.w.cost, 4.25);
  assert.deepEqual(group.parts.map(({ id, name, w }) => [id, name, w.tokens, w.cost]), [
    ["commandcode", "Command Code", 165_700_000, 3],
    ["opendesign", "OpenDesign", 36_900_000, 0.75],
    ["zcode", "ZCode", 34_800_000, 0.5],
  ]);
  assert.equal(group.parts[0].w.models[0].model, "deepseek/deepseek-v4.1-flash-fast");
});

test("keeps different models and unknown channels distinct", () => {
  const groups = groupSpendModels([{
    id: "zcode",
    name: "ZCode",
    models: [
      { model: "Office proxy · deepseek-v4.1-flash", cost: 1, tokens: 2 },
      { model: "deepseek-v4.1-pro", cost: 1, tokens: 3 },
      { model: "deepseek-v4.1-flash-reasoning", cost: 0, tokens: 4, missing_pricing: true },
    ],
  }, {
    id: "commandcode",
    name: "Command Code",
    estimated: true,
    models: [{ model: "DEEPSEEK-V4.1-FLASH", cost: 0, tokens: 5 }],
  }], catalog);
  assert.deepEqual(groups.map(({ key }) => key), [
    "deepseek-v4.1-flash", "deepseek-v4.1-pro", "deepseek-v4.1-flash-reasoning",
  ]);
  const flash = groups[0];
  assert.equal(flash.w.tokens, 7);
  assert.equal(flash.estTokens, 5);
  assert.equal(flash.parts[0].id, "route:office proxy");
  assert.equal(flash.parts[0].name, "Office proxy");
  assert.equal(flash.parts[1].estimated, true);
  assert.equal(groups[2].parts[0].w.models[0].missing_pricing, true);
});
