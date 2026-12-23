import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("../src/modeldialQuota.ts", import.meta.url), "utf8");
const compiled = ts.transpile(source, { module: ts.ModuleKind.ESNext });
const { isModelDialQuotaMetric, modelDialAutoPlan, modelDialQuotaOutcome, modelDialReferenceFresh, modelDialRemaining, modelDialOptions, modelDialWindowId, quotaRange, supportsModelDial } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString("base64")}`);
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
  assert.equal(supportsModelDial("stepfun-plan"), true);
  assert.equal(supportsModelDial("opendesign"), true);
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
      "StepFun · Plus": { five_hour: null, weekly: null, monthly: { low: 1_677_000_000, high: 1_677_000_000, standard: 1_677_000_000, high_known: false, samples: 1 } },
      "OpenDesign · Go": { five_hour: null, weekly: { low: 1_467_962_500, high: 1_467_962_500, standard: 1_467_962_500, high_known: false, samples: 2 }, monthly: { low: 5_871_850_000, high: 5_871_850_000, standard: 5_871_850_000, high_known: false, samples: 2 } },
    },
  };
  assert.deepEqual(modelDialOptions(catalog, "codex", 5 * hour), ["Plus"]);
  assert.deepEqual(modelDialOptions(catalog, "codex", 168 * hour), ["Plus", "Pro 100"]);
  assert.deepEqual(modelDialOptions(catalog, "claude", 168 * hour), ["Claude · Max 5x", "Claude · Max 5x · Sonnet"]);
  assert.deepEqual(modelDialOptions(catalog, "zai", 168 * hour), ["GLM · Pro · China", "GLM · Pro · International"]);
  assert.deepEqual(modelDialOptions(catalog, "codex", 30 * 24 * hour), []);
  assert.deepEqual(modelDialOptions(catalog, "stepfun-plan", 30 * 24 * hour), ["StepFun · Plus"]);
  assert.deepEqual(modelDialOptions(catalog, "stepfun-plan", 5 * hour), []);
  const stepfun = modelDialRemaining(catalog, "stepfun-plan", 30 * 24 * hour, 25, "StepFun · Plus");
  assert.equal(stepfun.standard, 1_257_750_000);
  assert.equal(stepfun.low, 1_257_750_000);
  assert.equal(stepfun.highKnown, false);
  assert.deepEqual(modelDialOptions(catalog, "opendesign", 168 * hour), ["OpenDesign · Go"]);
  assert.deepEqual(modelDialOptions(catalog, "opendesign", 5 * hour), []);
  assert.equal(modelDialAutoPlan(catalog, "opendesign", 168 * hour, "Go"), "OpenDesign · Go");
  assert.equal(modelDialAutoPlan(catalog, "opendesign", 168 * hour, "Pro"), undefined);
  assert.equal(modelDialAutoPlan(catalog, "opendesign", 168 * hour, null), undefined);
  const design = modelDialRemaining(catalog, "opendesign", 168 * hour, 50, "OpenDesign · Go");
  assert.equal(design.standard, 733_981_250);
  assert.equal(design.highKnown, false);
});

test("the card keeps exact, third-party and local readings visibly separate", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const context = vm.createContext({
    modelDialReferenceFresh: (value, now = Date.parse("2026-12-05T12:00:00Z")) => modelDialReferenceFresh(value, now),
    modelDialAutoPlan,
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

test("bundled ModelDial reference includes StepFun Step Plan monthly token pools", async () => {
  const { readFileSync } = await import("node:fs");
  const bundled = JSON.parse(readFileSync(new URL("../src-tauri/src/modeldial_reference.json", import.meta.url), "utf8"));
  for (const plan of ["StepFun · Plus", "StepFun · Pro", "StepFun · Max"]) {
    const entry = bundled.plans[plan];
    assert.ok(entry, `${plan} missing from bundled reference`);
    assert.equal(entry.five_hour, null);
    assert.equal(entry.weekly, null);
    assert.ok(entry.monthly.standard > 0);
    assert.equal(entry.monthly.high_known, false);
  }
  const go = bundled.plans["OpenDesign · Go"];
  assert.ok(go, "OpenDesign · Go missing from bundled reference");
  assert.equal(go.monthly.standard, 5_871_850_000);
  assert.equal(go.weekly.standard, 1_467_962_500);
  assert.equal(go.five_hour, null);
});

test("StepFun monthly Credit window uses the ModelDial token baseline", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const catalog = {
    published: "2026-12-19",
    source: "ModelDial",
    source_url: "https://modeldial.com/subscriptions",
    plans: {
      "StepFun · Plus": {
        five_hour: null,
        weekly: null,
        monthly: { low: 1_677_148_846.9601676, high: 1_677_148_846.9601676, standard: 1_677_148_846.9601676, high_known: false, samples: 1 },
      },
    },
  };
  const context = vm.createContext({
    modelDialReferenceFresh: (value, now = Date.parse("2026-12-23T00:00:00Z")) => modelDialReferenceFresh(value, now),
    modelDialAutoPlan,
    modelDialRemaining,
    quotaRange,
    isModelDialQuotaMetric,
    modelDialWindowId,
    supportsModelDial,
    providerFamily: () => "stepfun-plan",
    providerLayout: () => ({ modelDialReferences: { reportedPlan: "Plus", windows: { "monthly|Credit": "StepFun · Plus" } } }),
    lastSnapshots: [{ id: "stepfun-plan", status: "ok" }],
    modelDialQuota: catalog,
    lastSpend: [],
    t: (key, vars) => `${key} ${vars ? Object.values(vars).join(" ") : ""}`.trim(),
  });
  vm.runInContext(ts.transpile(functions), context);
  const metric = { kind: "progress", label: "Credit", period_ms: 30 * 86_400_000, used_percent: 25, resets_at: Date.now() + 20 * 86_400_000 };
  const estimate = context.windowTokenEstimate(metric, "stepfun-plan", "Plus");
  assert.match(estimate.text, /spend\.windowEstimate spend\.modelDialSource 1\.3B$/);
  assert.match(estimate.tip, /spend\.modelDialBoundTip 2026-12-19 StepFun · Plus 1/);
  assert.doesNotMatch(estimate.text, /credit|积分|point/i);
});

test("OpenDesign Go auto-resolves its unique ModelDial plan to token estimates", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const catalog = {
    published: "2026-12-19",
    source: "ModelDial",
    source_url: "https://modeldial.com/subscriptions",
    plans: {
      "OpenDesign · Go": {
        five_hour: null,
        weekly: { low: 1_467_962_500, high: 1_467_962_500, standard: 1_467_962_500, high_known: false, samples: 2 },
        monthly: { low: 5_871_850_000, high: 5_871_850_000, standard: 5_871_850_000, high_known: false, samples: 2 },
      },
    },
  };
  const context = vm.createContext({
    modelDialReferenceFresh: (value, now = Date.parse("2026-12-23T00:00:00Z")) => modelDialReferenceFresh(value, now),
    modelDialAutoPlan,
    modelDialRemaining,
    quotaRange,
    isModelDialQuotaMetric,
    modelDialWindowId,
    supportsModelDial,
    providerFamily: () => "opendesign",
    providerLayout: () => ({}),
    lastSnapshots: [{ id: "opendesign", status: "ok" }],
    modelDialQuota: catalog,
    lastSpend: [],
    t: (key, vars) => `${key} ${vars ? Object.values(vars).join(" ") : ""}`.trim(),
  });
  vm.runInContext(ts.transpile(functions), context);
  const weekly = { kind: "progress", label: "7 天额度", period_ms: 168 * hour, used_percent: 50, resets_at: Date.now() + 4 * 86_400_000 };
  const estimate = context.windowTokenEstimate(weekly, "opendesign", "Go");
  assert.match(estimate.text, /spend\.windowEstimate spend\.modelDialSource 734\.0M$/);
  assert.match(estimate.tip, /spend\.modelDialBoundTip 2026-12-19 OpenDesign · Go 2/);
  assert.equal(context.windowTokenEstimate({ ...weekly, label: "5 小时额度", period_ms: 5 * hour }, "opendesign", "Go"), null);
  assert.equal(context.windowTokenEstimate({ ...weekly, label: "7 天额度" }, "opendesign", "Pro"), null);
});

test("ModelDial families never render a credits meter trend where a token reference exists", async () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["familyFallbackAllowed", "localSpendFor", "trendSnapshotFor", "trendSourceFor"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const { primaryMeterTrend } = await import("../src/usageUnits.ts");
  const context = vm.createContext({
    primaryMeterTrend,
    supportsModelDial,
    providerFamily: (id) => id.split("@")[0],
    providerLayout: () => ({}),
    lastSnapshots: [],
    lastSpend: [],
    config: { spendMetric: "tokens" },
    lastMeterTrend: [
      { id: "opendesign", unit: "credits", trend: [12, 34] },
      { id: "opendesign@acct", unit: "credits", trend: [5, 6] },
      { id: "qodercn", unit: "credits", trend: [7, 8] },
    ],
    lastCreditTrend: { qodercn: [7, 8] },
    fmtTokens: (value) => `${value}`,
    fmtCredits: (value) => `${value}`,
    fmtMoney: (value) => `${value}`,
    formatUsageQuantity: (value, unit) => `${value} ${unit}`,
    localeTag: () => "en",
    t: (key) => key,
  });
  vm.runInContext(ts.transpile(functions), context);
  assert.equal(context.trendSourceFor("opendesign"), undefined);
  assert.equal(context.trendSourceFor("opendesign@acct"), undefined);
  const qoder = context.trendSourceFor("qodercn");
  assert.equal(qoder.unit, "credits", "real credit-only cards keep their own ledger");
});

test("ModelDial reference loads without any explicit binding when a supported card exists", async () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const source = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && node.name?.text === "refreshModelDialQuota")
    .map((node) => node.getText(main)).join("\n");
  const run = async (lastSnapshots, providerLayout = () => ({})) => {
    const calls = [];
    const context = vm.createContext({
      Date,
      nextModelDialRead: 0,
      lastSnapshots,
      providerLayout,
      providerFamily: (id) => id.split("@")[0],
      supportsModelDial,
      readModelDialQuota: async (force) => { calls.push(force); return null; },
    });
    vm.runInContext(ts.transpile(source), context);
    await context.refreshModelDialQuota();
    return calls;
  };
  assert.deepEqual(await run([{ id: "opendesign", status: "ok" }]), [false]);
  assert.deepEqual(await run([{ id: "opendesign@acct", status: "ok" }]), [false]);
  assert.deepEqual(await run([{ id: "stepfun-plan", status: "ok" }]), [false]);
  assert.deepEqual(await run([{ id: "openrouter", status: "ok" }]), []);
  assert.deepEqual(await run([{ id: "opendesign", status: "error" }]), []);
  assert.deepEqual(
    await run([{ id: "openrouter", status: "ok" }], () => ({ modelDialReferences: { windows: { "weekly|Weekly": "Plus" } } })),
    [false],
    "an explicit binding still triggers a reference load",
  );
});

test("empty bindings still load the bundled reference and estimate OpenDesign weekly tokens", async () => {
  const bundled = JSON.parse(readFileSync(new URL("../src-tauri/src/modeldial_reference.json", import.meta.url), "utf8"));
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements
    .filter((node) => ts.isFunctionDeclaration(node) && ["refreshModelDialQuota", "windowTokenEstimate", "fmtTokens", "fmtMoney"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const context = vm.createContext({
    Date,
    nextModelDialRead: 0,
    modelDialQuota: null,
    modelDialStats: undefined,
    pendingModelDialRead: undefined,
    modelDialReferenceFresh: (value, now = Date.parse("2026-12-23T00:00:00Z")) => modelDialReferenceFresh(value, now),
    modelDialAutoPlan,
    modelDialRemaining,
    quotaRange,
    isModelDialQuotaMetric,
    modelDialWindowId,
    supportsModelDial,
    providerFamily: (id) => id.split("@")[0],
    providerLayout: () => ({}),
    lastSnapshots: [{ id: "opendesign", status: "ok", plan: "Go" }],
    lastSpend: [],
    readModelDialQuota: async () => {
      if (!modelDialReferenceFresh(bundled, Date.parse("2026-12-23T00:00:00Z"))) return null;
      context.modelDialQuota = bundled;
      return bundled;
    },
    requestRender: () => {},
    t: (key, vars) => `${key} ${vars ? Object.values(vars).join(" ") : ""}`.trim(),
  });
  vm.runInContext(ts.transpile(functions), context);
  await context.refreshModelDialQuota();
  assert.equal(context.modelDialQuota, bundled);
  const weekly = { kind: "progress", label: "7 天额度", period_ms: 168 * hour, used_percent: 11.27, detail: "1690 / 15000 · 剩 13310", resets_at: Date.now() + 4 * 86_400_000, quota: { unit: "credits", used: 1690, limit: 15000 } };
  const estimate = context.windowTokenEstimate(weekly, "opendesign", "Go");
  assert.equal(estimate.text, "spend.windowEstimate spend.modelDialSource 1.3B");
  assert.match(estimate.tip, /spend.modelDialBoundTip 2026-12-19 OpenDesign · Go 2/);
});

test("the ModelDial estimate renders on its own unclipped line, not inside the ellipsized detail", () => {
  const text = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
  assert.match(text, /<div class="metric-estimate"><span class="window-estimate" title="\$\{escapeHtml\(windowEstimate\.tip\)\}">/);
  assert.match(text, /const detailHtml = \[resetHtml, detailText \? escapeHtml\(detailText\) : ""\]/);
  assert.doesNotMatch(text, /detailHtml = \[[^\]]*estimateHtml/);
});
