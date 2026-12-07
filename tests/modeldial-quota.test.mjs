import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("../src/modeldialQuota.ts", import.meta.url), "utf8");
const compiled = ts.transpile(source, { module: ts.ModuleKind.ESNext });
const { isModelDialQuotaMetric, modelDialQuotaOutcome, modelDialReferenceFresh, modelDialRemaining, modelDialOptions, modelDialWindowId, quotaRange, supportsModelDial } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString("base64")}`);
const hour = 3_600_000;
const reference = {
  published: "2026-11-25",
  source: "ModelDial",
  source_url: "https://modeldial.com/subscriptions",
  plans: {
    Plus: {
      five_hour: { low: 100, high: 200, samples: 2 },
      weekly: { low: 400, high: 800, samples: 2 },
    },
    "Pro 100": { five_hour: null, weekly: { low: 4_000, high: 8_000, samples: 2 } },
  },
};

test("ModelDial remains a third-party reference and never becomes an implicit plan match", () => {
  assert.equal(supportsModelDial("codex"), true);
  assert.equal(supportsModelDial("claude"), true);
  assert.equal(supportsModelDial("openrouter"), false);
  assert.equal(modelDialRemaining(reference, "codex", 5 * hour, 25), null);
  assert.equal(modelDialRemaining(reference, "codex", 168 * hour, 50), null);
  assert.deepEqual(modelDialRemaining(reference, "codex", 5 * hour, 25, "Plus"), {
    low: 75,
    high: 150,
    highKnown: true,
    samples: 2,
    published: "2026-11-25",
    source: "ModelDial",
    sourceUrl: "https://modeldial.com/subscriptions",
  });
  assert.equal(modelDialRemaining(reference, "codex", 168 * hour, 50, "Pro 100").high, 4_000);
  assert.equal(modelDialRemaining(reference, "codex", 168 * hour, 50, "Pro 100").samples, 2);
});

test("unknown, unrelated and out-of-range windows never produce an estimate", () => {
  assert.equal(modelDialRemaining(null, "codex", 168 * hour, 50, "Plus"), null);
  assert.equal(modelDialRemaining(reference, "codex", 5 * hour, 50, "Plus").high, 100);
  assert.equal(modelDialRemaining(reference, "codex", 5 * hour, 50, "Pro 100"), null);
  assert.equal(modelDialRemaining(reference, "claude", 168 * hour, 50, "Plus"), null);
  assert.equal(modelDialRemaining(reference, "codex", 168 * hour, 120, "Plus"), null);
  assert.equal(modelDialRemaining(reference, "codex", 168 * hour, 50, "Pro 500"), null);
});

test("unknown high bounds stay open and stale references are rejected", () => {
  const openHigh = {
    published: "2026-11-25",
    plans: { Plus: { weekly: { low: 400, high: 400, high_known: false, samples: 1 } } },
  };
  assert.equal(modelDialRemaining(openHigh, "codex", 168 * hour, 50, "Plus").highKnown, false);
  const lastFresh = Date.parse("2026-11-25T00:00:00Z");
  assert.equal(modelDialReferenceFresh(openHigh, Date.parse("2027-01-09T00:00:00Z")), true);
  assert.equal(modelDialReferenceFresh(openHigh, Date.parse("2027-01-10T00:00:00Z")), false);
  assert.equal(modelDialReferenceFresh({ ...openHigh, published: "2026-12-31" }, lastFresh), false);
  assert.equal(modelDialReferenceFresh(null, lastFresh), false);
});

test("quota ranges keep open and exhausted bounds honest", () => {
  const format = (value) => `${value}`;
  assert.equal(quotaRange({ low: 60, high: 120, high_known: true }, format), "60–120");
  assert.equal(quotaRange({ low: 60, high: 120, high_known: false }, format), "60+");
  assert.equal(quotaRange({ low: 60, high: 60, high_known: true }, format), "60");
  assert.equal(quotaRange({ low: 0, high: 0, high_known: false }, format), "0");
});

test("a successful quota load followed by a rejection clears the previous reference", () => {
  const now = Date.parse("2026-12-05T12:00:00Z");
  const loaded = modelDialQuotaOutcome({ status: "fulfilled", value: reference }, now);
  assert.equal(loaded.clear, false);
  assert.equal(loaded.reference, reference);
  const rejected = modelDialQuotaOutcome({ status: "rejected" }, now);
  assert.equal(rejected.clear, true);
  assert.equal(rejected.reference, null);
  const stale = modelDialQuotaOutcome({ status: "fulfilled", value: { ...reference, published: "2025-01-01" } }, now);
  assert.equal(stale.clear, true);
});

test("options expose only exact provider windows for an explicit binding", () => {
  const catalog = {
    published: "2026-11-25",
    plans: {
      Plus: { five_hour: { low: 100, high: 200, samples: 2 }, weekly: { low: 400, high: 800, samples: 2 } },
      "Pro 100": { five_hour: null, weekly: { low: 4_000, high: 8_000, samples: 2 } },
      "Claude · Max 5x": { weekly: { low: 40, high: 80, samples: 2 } },
      "Claude · Max 5x · Sonnet": { weekly: { low: 80, high: 120, samples: 2 } },
      "GLM · Pro · China": { weekly: { low: 40, high: 40, samples: 1 } },
      "GLM · Pro · International": { weekly: { low: 20, high: 30, samples: 1 } },
    },
  };
  assert.deepEqual(modelDialOptions(catalog, "codex", 5 * hour), ["Plus"]);
  assert.deepEqual(modelDialOptions(catalog, "codex", 168 * hour), ["Plus", "Pro 100"]);
  assert.deepEqual(modelDialOptions(catalog, "claude", 168 * hour), ["Claude · Max 5x", "Claude · Max 5x · Sonnet"]);
  assert.deepEqual(modelDialOptions(catalog, "zai", 168 * hour), ["GLM · Pro · China", "GLM · Pro · International"]);
  assert.deepEqual(modelDialOptions(catalog, "codex", 30 * 24 * hour), []);
});

test("the card keeps exact, third-party and local readings visibly separate", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const context = vm.createContext({
    modelDialReferenceFresh: (value, now = Date.parse("2026-12-05T12:00:00Z")) => modelDialReferenceFresh(value, now),
    modelDialRemaining,
    quotaRange,
    isModelDialQuotaMetric,
    modelDialWindowId,
    supportsModelDial,
    providerFamily: () => "codex",
    providerLayout: () => ({}),
    lastSnapshots: [{ id: "codex", status: "ok" }],
    modelDialQuota: {
      published: "2026-11-25",
      source: "ModelDial",
      source_url: "https://modeldial.com/subscriptions",
      plans: { Plus: { weekly: { low: 42_690_815, high: 475_126_904, samples: 7 } } },
    },
    lastSpend: [{ id: "codex", trend: Array(30).fill(1_139_000_000) }],
    t: (key, vars) => `${key} ${vars ? Object.values(vars).join(" ") : ""}`.trim(),
  });
  vm.runInContext(ts.transpile(functions), context);
  const metric = { kind: "progress", label: "Weekly", period_ms: 168 * hour, used_percent: 67, resets_at: Date.now() + 5 * 86_400_000 };
  assert.equal(context.windowTokenEstimate(metric, "codex", "team"), null);
  const exact = context.windowTokenEstimate({ ...metric, usage: { unit: "tokens", used: 670, total: 1000 } }, "codex", "team");
  assert.equal(exact.text, "spend.windowExact 330");
  context.providerLayout = (id) => id === "codex"
    ? { modelDialReferences: { reportedPlan: "team", windows: { "weekly|Weekly": "Plus" } } }
    : {};
  const explicit = context.windowTokenEstimate(metric, "codex", "team");
  assert.equal(explicit.text, "spend.windowEstimate spend.modelDialSource 14.1M–156.8M");
  assert.match(explicit.tip, /spend.modelDialBoundTip 2026-11-25 Plus 7/);
  assert.equal(context.windowTokenEstimate(metric, "codex@other", "team"), null);
  assert.equal(context.windowTokenEstimate(metric, "codex", "unrecognized"), null);

  const enterprise = {
    ...metric,
    label: "Workspace spending limit",
    period_ms: null,
    used_percent: 39.02,
    quota: { unit: "USD", used: 195.10, limit: 500 },
  };
  assert.equal(context.windowTokenEstimate(enterprise, "codex", "Enterprise"), null);
});

test("stale references clear every display path and bindings stay removable offline", () => {
  const settings = readFileSync(new URL("../src/settings/modeldial.ts", import.meta.url), "utf8");
  assert.match(settings, /modelDialQuotaOutcome\(result\)/);
  assert.match(settings, /if \(next\.clear\) \{[\s\S]*?quotas\.body\.innerHTML = "";/);
  assert.match(settings, /if \(!reference \|\| !modelDialReferenceFresh\(reference\)\) \{[\s\S]*?quotas\.body\.innerHTML = "";/);
  const main = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
  assert.match(main, /const options = reference \? modelDialOptions\(reference, family, metric\.period_ms\) : \[\];/);
  assert.match(main, /save\.disabled = rendered\.size === 0;/);
  assert.match(main, /hasSavedReference \|\| shownSnapshot\?\.metrics\.some/);
  assert.match(main, /data-modeldial-clear/);
  assert.match(main, /modeldial\.crossPlanSelected/);
  assert.doesNotMatch(main, /spend\.windowLocalSource|spend\.windowEstimateTip/);
});
