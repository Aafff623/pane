import assert from "node:assert/strict";
import test from "node:test";
import { modelIdentity } from "../src/modelCatalog.ts";
import { groupSpendModels } from "../src/spendModels.ts";

const catalog = [
  { familyId: "commandcode", displayName: "Command Code" },
  { familyId: "opendesign", displayName: "OpenDesign" },
];

test("maps routed Flash aliases to the right release while keeping channel totals", () => {
  const groups = groupSpendModels([{
    id: "zcode",
    name: "ZCode",
    models: [
      { model: "Commandcode · deepseek/deepseek-v4.1-flash-fast", cost: 3, tokens: 165_700_000 },
      { model: "OpenDesign · deepseek-v4.1-flash", cost: 0.75, tokens: 36_900_000 },
      { model: "deepseek/deepseek-v4.1-flash-1017", cost: 0.5, tokens: 34_800_000 },
    ],
  }], catalog);
  const [group, dated] = groups;
  assert.equal(group.name, "DeepSeek V4.1 Flash");
  assert.equal(group.w.tokens, 202_600_000);
  assert.equal(group.w.cost, 3.75);
  assert.deepEqual(group.parts.map(({ id, name, w }) => [id, name, w.tokens, w.cost]), [
    ["commandcode", "Command Code", 165_700_000, 3],
    ["opendesign", "OpenDesign", 36_900_000, 0.75],
  ]);
  assert.equal(group.parts[0].w.models[0].model, "deepseek/deepseek-v4.1-flash-fast");
  assert.equal(group.parts[0].w.models[0].displayModel, "DeepSeek V4.1 Flash");
  assert.equal(dated.key, "deepseek-v4.1-flash-1017");
  assert.equal(dated.name, "DeepSeek V4.1 Flash 1017");
  assert.equal(dated.w.tokens, 34_800_000);
});

test("routes Magpie group aliases to the full official DeepSeek model name", () => {
  const groups = groupSpendModels([{
    id: "codex",
    name: "ChatGPT",
    models: [
      { model: "group/deepseek-1214", cost: 0, tokens: 464_100_000 },
      { model: "deepseek/deepseek-v4.1-flash-1214", cost: 0, tokens: 1_000 },
    ],
  }, {
    id: "claude",
    name: "Claude Code",
    models: [{ model: "group/deepseek-1214", cost: 0, tokens: 49_500_000 }],
  }, {
    id: "dsh",
    name: "DeepSeek Harness",
    models: [{ model: "deepseek-1214", cost: 0, tokens: 346_500 }],
  }], catalog);
  assert.equal(groups.length, 1);
  const [group] = groups;
  assert.equal(group.key, "deepseek-v4.1-flash-1214");
  assert.equal(group.name, "DeepSeek V4.1 Flash 1214");
  assert.equal(group.w.tokens, 513_947_500);
  assert.deepEqual(group.parts.map(({ id, name }) => [id, name]), [
    ["codex", "ChatGPT"],
    ["claude", "Claude Code"],
    ["dsh", "DeepSeek Harness"],
  ]);
  assert.equal(group.parts[0].w.models[0].displayModel, "DeepSeek V4.1 Flash 1214");
});

test("model catalog resolves exact aliases and fuzzy vendor/build names", () => {
  for (const raw of [
    "deepseek-1214",
    "group/deepseek-1214",
    "deepseek-v4.1-flash-1214",
    "deepseek/deepseek-v4.1-flash-1214",
    "deepseek-flash",
  ]) {
    assert.deepEqual(modelIdentity(raw), {
      key: "deepseek-v4.1-flash-1214",
      name: "DeepSeek V4.1 Flash 1214",
      matched: true,
    });
  }
  assert.equal(modelIdentity("DEEPSEEK-V4.1-FLASH").name, "DeepSeek V4.1 Flash");
  assert.equal(modelIdentity("deepseek-v4.1-flash-reasoning").matched, false);
  assert.equal(modelIdentity("deepseek-v4.1-flash-reasoning").name, "deepseek-v4.1-flash-reasoning");
});

test("model catalog handles compact, shorthand, vendor-prefixed and typo variants", () => {
  const cases = [
    ["DeepSeek 1214", "deepseek-v4.1-flash-1214", "DeepSeek V4.1 Flash 1214"],
    ["ds 1214", "deepseek-v4.1-flash-1214", "DeepSeek V4.1 Flash 1214"],
    ["deepseek_v41_flash_1214", "deepseek-v4.1-flash-1214", "DeepSeek V4.1 Flash 1214"],
    ["deepsek-1214", "deepseek-v4.1-flash-1214", "DeepSeek V4.1 Flash 1214"],
    ["DeepSeek V4.1 Flash 1214 Fast", "deepseek-v4.1-flash-1214", "DeepSeek V4.1 Flash 1214"],
    ["gpt63astra", "gpt-6.3-astra", "GPT-6.3 Astra"],
    ["gpt 6-3 astra", "gpt-6.3-astra", "GPT-6.3 Astra"],
    ["openai/gpt-6.3-astra", "gpt-6.3-astra", "GPT-6.3 Astra"],
    ["anthropic.claude-sonnet-55", "claude-sonnet-5.5", "Claude Sonnet 5.5"],
    ["sonnet55", "claude-sonnet-5.5", "Claude Sonnet 5.5"],
    ["Claude 5.5 Sonnet", "claude-sonnet-5.5", "Claude Sonnet 5.5"],
    ["kimi-k2p7-code", "kimi-k2.7-code", "Kimi K2.7 Code"],
    ["Gemini 4 Argon", "gemini-4-argon", "Gemini 4 Argon"],
    ["glm 5.3 flash", "glm-5.3-flash", "GLM-5.3 Flash"],
  ];
  for (const [raw, key, name] of cases) {
    assert.deepEqual(modelIdentity(raw), { key, name, matched: true }, raw);
  }
});

test("model fuzzy matching stays conservative for unknown suffixes and unrelated names", () => {
  for (const raw of [
    "deepseek-v4.1-flash-reasoning",
    "deepseek-v4.1-pro-unknown",
    "normal",
    "ProductX-Pro",
  ]) {
    assert.equal(modelIdentity(raw).matched, false, raw);
  }
  assert.equal(modelIdentity("normal").name, "normal");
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
