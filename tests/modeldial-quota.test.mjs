import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("../src/modeldialQuota.ts", import.meta.url), "utf8");
const compiled = ts.transpile(source, { module: ts.ModuleKind.ESNext });
const { enterpriseWorkspaceUsd, isModelDialQuotaMetric, modelDialEnterpriseRemaining, modelDialPlanBudgetRemaining, modelDialRemaining, modelDialOptions, modelDialWindowId, supportsModelDial } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString("base64")}`);
const hour = 3_600_000;
const reference = {
  published: "2026-11-25",
  plans: {
    Plus: { five_hour: { low: 100, high: 200, standard: 100 }, weekly: { low: 400, high: 800, standard: 400 } },
    "Pro 100": { five_hour: null, weekly: { low: 4_000, high: 8_000, standard: 4_000 } },
  },
};

test("uses each Codex account's live percentage against the matching reference window", () => {
  assert.deepEqual(modelDialRemaining(reference, "codex", "Plus", "Session", 5 * hour, 25), {
    low: 75, high: 150, standard: 75, published: "2026-11-25", usesPlusProxy: false,
  });
  assert.deepEqual(modelDialRemaining(reference, "codex", "Team", "Weekly", 168 * hour, 50), {
    low: 200, high: 400, standard: 200, published: "2026-11-25", usesPlusProxy: true,
  });
  assert.equal(modelDialRemaining(reference, "codex", "prolite", "Weekly", 168 * hour, 100).high, 0);
});

test("leaves unknown and unrelated quotas to the existing estimator", () => {
  assert.equal(modelDialRemaining(null, "codex", "Plus", "Weekly", 168 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "codex", "Enterprise", "Weekly", 168 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "codex", "pro", "Weekly", 168 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "codex", "prolite", "Session", 5 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "codex", "Plus", "Spark", 5 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "claude", "Plus", "Weekly", 168 * hour, 50), null);
  assert.equal(modelDialRemaining(reference, "codex", "Plus", "Weekly", 168 * hour, 120), null);
});

test("uses only the matching provider window, published tier and pool", () => {
  const one = { low: 40, high: 80, standard: 40 };
  Object.assign(reference.plans, {
    "Claude · Max 5x": { weekly: one },
    "Claude · Max 5x · Sonnet": { weekly: { low: 80, high: 120, standard: 80 } },
    "Antigravity · AI Pro": { five_hour: one, weekly: one },
    "GLM · Pro · China": { weekly: one },
    "GLM · Pro · International": { weekly: { low: 20, high: 30, standard: 20 } },
    "Kimi CN · Plus": { monthly: one },
    "MiniMax · Go": { weekly: one },
  });
  const estimate = (family, plan, label, hours) =>
    modelDialRemaining(reference, family, plan, label, hours * hour, 50)?.low;
  assert.equal(estimate("claude", "Max 5×", "Weekly", 168), 20);
  assert.equal(estimate("claude", "Max 5×", "Sonnet weekly", 168), 40);
  assert.equal(estimate("antigravity", "Pro", "Session", 5), 20);
  assert.equal(estimate("antigravity", "Pro", "Weekly", 168), undefined);
  assert.equal(estimate("antigravity", "Ultra", "Session", 5), undefined);
  assert.equal(estimate("zai", "GLM Coding Plan Pro", "Weekly", 168), undefined);
  assert.equal(estimate("zai", "Pro · International", "Weekly", 168), 10);
  assert.equal(estimate("kimi", "CN Plus", "Monthly", 720), 20);
  assert.equal(estimate("kimi", "CN Plus", "Weekly", 168), undefined);
  assert.equal(estimate("minimax", "Coding Plan", "Weekly", 168), undefined);
});

test("uses a single ModelDial plan-level budget reference for Command Code and OpenDesign", () => {
  const command = modelDialPlanBudgetRemaining("commandcode", { unit: "USD", used: 14, limit: 70 });
  assert.equal(command.tokens, 56 * 387_000_000);
  const design = modelDialPlanBudgetRemaining("opendesign", { unit: "credits", used: 50_000, limit: 150_000 });
  assert.equal(design.tokens, 100_000 * (5_870_000_000 / 150_000));
  assert.equal(modelDialPlanBudgetRemaining("commandcode", { unit: "credits", used: 1, limit: 2 }), null);
  assert.equal(modelDialPlanBudgetRemaining("unknown", { unit: "USD", used: 1, limit: 2 }), null);
});

test("unknown tiers can bind a matching window without mixing providers or quota pools", () => {
  const catalog = {
    published: "2026-11-25",
    plans: {
      "MiniMax · CN Go · MiniMax M4": { weekly: { low: 40, high: 40, standard: 40 } },
      "MiniMax · CN Go · MiniMax M3.1 Flash": { five_hour: { low: 10, high: 10, standard: 10 }, weekly: { low: 100, high: 100, standard: 100 } },
      "MiMo · CN Pro": { monthly: { low: 400, high: 600, standard: 400 } },
      "MiMo · Pro": { monthly: { low: 400, high: 600, standard: 400 } },
      "Kimi CN · Plus": { monthly: { low: 200, high: 300, standard: 200 } },
    },
  };
  const m4 = "MiniMax · CN Go · MiniMax M4";
  const flash = "MiniMax · CN Go · MiniMax M3.1 Flash";
  assert(supportsModelDial("mimo"));
  assert.deepEqual(modelDialOptions(catalog, "minimax", 5 * hour), [flash]);
  assert.deepEqual(modelDialOptions(catalog, "minimax", 168 * hour), [m4, flash]);
  assert.equal(modelDialRemaining(catalog, "minimax", "Coding Plan", "Weekly", 168 * hour, 25, m4).low, 30);
  assert.equal(modelDialRemaining(catalog, "minimax", "Coding Plan", "Session", 5 * hour, 25, m4), null);
  assert.equal(modelDialRemaining(catalog, "kimi", "Kimi Coding", "Monthly", 720 * hour, 25, m4), null);
  assert.equal(modelDialRemaining(catalog, "mimo", "MiMo · Pro", "Monthly tokens", 744 * hour, 25).high, 450);
  assert.equal(modelDialRemaining(catalog, "kimi", "Kimi Coding", "Monthly", 744 * hour, 25, "Kimi CN · Plus").low, 150);
});

test("the card uses the ModelDial standard baseline for a Team account at 33% remaining", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const context = vm.createContext({
    modelDialRemaining,
    modelDialEnterpriseRemaining,
    modelDialPlanBudgetRemaining,
    enterpriseWorkspaceUsd,
    isModelDialQuotaMetric,
    modelDialWindowId,
    supportsModelDial,
    providerFamily: () => "codex",
    providerLayout: () => ({}),
    lastSnapshots: [{ id: "codex", status: "ok" }],
    modelDialQuota: {
      published: "2026-11-25",
      plans: { Plus: { weekly: { low: 42_690_815, high: 475_126_904 } } },
    },
    lastSpend: [{ id: "codex", trend: Array(30).fill(1_139_000_000) }],
    t: (key, vars) => `${key} ${vars ? Object.values(vars).join(" ") : ""}`.trim(),
  });
  vm.runInContext(ts.transpile(functions), context);
  const metric = { kind: "progress", label: "Weekly", period_ms: 168 * hour, used_percent: 67, resets_at: Date.now() + 5 * 86_400_000 };
  const estimated = context.windowTokenEstimate(metric, "codex", "team");
  assert.equal(estimated.text, "spend.windowEstimate ModelDial 14.1M");
  assert.equal(estimated.tip, "spend.modelDialPlusTip 2026-11-25");
  const exact = context.windowTokenEstimate({ ...metric, usage: { unit: "tokens", used: 670, total: 1000 } }, "codex", "team");
  assert.equal(exact.text, "spend.windowExact 330");
  context.modelDialQuota = null;
  assert.match(context.windowTokenEstimate(metric, "codex", "team").text, /spend.windowLocalSource/);
  context.lastSnapshots.push({ id: "codex@other", status: "needs_setup" });
  assert.equal(context.windowTokenEstimate(metric, "codex", "team"), null);
  assert.equal(context.windowTokenEstimate(metric, "codex@other", "team"), null);
  context.modelDialQuota = { published: "2026-11-25", plans: { "Pro 100": { weekly: { low: 1000, high: 1000 } } } };
  context.providerLayout = (id) => id === "codex"
    ? { modelDialReferences: { reportedPlan: "pro", windows: { "weekly|Weekly": "Pro 100" } } }
    : {};
  assert.match(context.windowTokenEstimate(metric, "codex", "pro").tip, /spend.modelDialBoundTip/);
  assert.equal(context.windowTokenEstimate(metric, "codex", "unrecognized"), null);
  assert.equal(context.windowTokenEstimate(metric, "codex@other", "pro"), null);

  context.providerFamily = () => "commandcode";
  const commandBudget = context.windowTokenEstimate({
    ...metric, label: "Monthly", period_ms: 30 * 86_400_000,
    quota: { unit: "USD", used: 14, limit: 70 },
  }, "commandcode", "GOAT");
  assert.match(commandBudget.text, /ModelDial 21\.7B/);
  assert.match(commandBudget.tip, /spend\.modelDialPlanTip Command Code · GOAT 2026-12-07/);
  context.providerFamily = () => "codex";

  const enterprise = {
    ...metric, label: "Workspace spending limit", period_ms: null, used_percent: 39.02,
    quota: { unit: "USD", used: 195.10, limit: 500 },
  };
  context.modelDialQuota.enterprise_tokens_per_usd = { low: 1_000_000 / 0.788, high: 1_000_000 / 0.0985 };
  const enterpriseEstimate = context.windowTokenEstimate(enterprise, "codex", "Enterprise");
  assert.equal(enterpriseEstimate.text, "spend.windowEstimate ModelDial 386.9M");
  assert.match(enterpriseEstimate.tip, /spend.modelDialEnterpriseTip \$304\.90 2026-11-25/);
  assert.equal(enterpriseEstimate.separateRow, true);
  assert.equal(context.windowTokenEstimate(enterprise, "codex", "team"), null);
  assert.equal(context.windowTokenEstimate({ ...enterprise, quota: { ...enterprise.quota, unit: "credits" } }, "codex", "Enterprise"), null);
  assert.match(context.windowTokenEstimate({ ...enterprise, quota: { ...enterprise.quota, used: 501 } }, "codex", "Enterprise").text, /ModelDial 0$/);
  context.modelDialQuota = null;
  assert.equal(context.windowTokenEstimate(enterprise, "codex", "Enterprise"), null);
});
