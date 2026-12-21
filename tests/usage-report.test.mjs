// node --test tests/usage-report.test.mjs — #106 read-only usage report adapter.
import test from "node:test";
import assert from "node:assert/strict";
import {
  buildUsageReport,
  dayInRange,
  rangeDayKeys,
  sanitizeReportLabel,
} from "../src/usageReport.ts";

test("local-day windows match the panel: today, yesterday, 7d, 30d, all", () => {
  assert.deepEqual(rangeDayKeys("2026-03-01", "today"), ["2026-03-01"]);
  assert.deepEqual(rangeDayKeys("2026-03-01", "yesterday"), ["2026-02-28"]);
  const d7 = rangeDayKeys("2026-03-01", "d7");
  assert.equal(d7.length, 7);
  assert.equal(d7[0], "2026-02-23");
  assert.equal(d7[6], "2026-03-01");
  const d30 = rangeDayKeys("2024-03-01", "d30");
  assert.equal(d30.length, 30);
  assert.equal(d30[0], "2024-02-01", "leap-year February is crossed correctly");
  assert.equal(d30[29], "2024-03-01");
  assert.deepEqual(rangeDayKeys("2026-03-01", "all"), []);

  assert.equal(dayInRange("2026-03-01", "2026-03-01", "today"), true);
  assert.equal(dayInRange("2026-03-01", "2026-02-28", "yesterday"), true);
  assert.equal(dayInRange("2026-03-01", "2026-02-28", "today"), false);
  assert.equal(dayInRange("2026-03-01", "2026-02-23", "d7"), true);
  assert.equal(dayInRange("2026-03-01", "2026-02-22", "d7"), false);
  assert.equal(dayInRange("2026-03-01", "2026-01-31", "d30"), true);
  assert.equal(dayInRange("2026-03-01", "2026-01-30", "d30"), false, "30d includes 29 prior days");
  assert.equal(dayInRange("2026-03-01", "2026-03-02", "all"), false, "future clock-skew rows stay out");
  assert.equal(dayInRange("2026-03-01", "not-a-day", "all"), false);
});

test("unavailable and empty are distinct; neither pretends missing data is zero", () => {
  const unavailable = buildUsageReport({
    range: "d7",
    today: "2026-12-21",
    ready: false,
    providers: [{ id: "claude", cost: 5, tokens: 100, models: [] }],
    credits: [{ id: "traecn", value: 3, unit: "credits" }],
    daily: [],
  });
  assert.equal(unavailable.state, "unavailable");
  assert.equal(unavailable.totals.cost.value, null);
  assert.equal(unavailable.totals.cost.status, "unavailable");
  assert.equal(unavailable.totals.tokens.value, null);
  assert.equal(unavailable.totals.requests.value, null);
  assert.equal(unavailable.totals.activeDays, null);
  assert.equal(unavailable.totals.credits.length, 0);
  assert.deepEqual(unavailable.providers, []);
  assert.equal(unavailable.unavailable.requests, true);
  assert.equal(unavailable.unavailable.activeDays, true);

  const empty = buildUsageReport({
    range: "d7",
    today: "2026-12-21",
    ready: true,
    providers: [],
    credits: [],
    daily: [],
  });
  assert.equal(empty.state, "empty");
  assert.equal(empty.totals.cost.value, 0);
  assert.equal(empty.totals.tokens.value, 0);
  assert.equal(empty.totals.activeDays, 0);
  assert.equal(empty.totals.requests.status, "unavailable");
  assert.equal(empty.daily.length, 7);
  assert.ok(empty.daily.every((day) => day.tokens === 0 && day.cost === 0));
});

test("folds account providers, separates channels from model vendors, and keeps units apart", () => {
  const report = buildUsageReport({
    range: "d7",
    today: "2026-12-21",
    ready: true,
    providers: [
      {
        id: "claude@abc123",
        name: "work@example.com",
        cost: 12.5,
        tokens: 1_000_000,
        models: [{ model: "claude-sonnet-5.5", cost: 12.5, tokens: 1_000_000 }],
      },
      {
        id: "claude@def456",
        name: "personal@example.com",
        cost: 2.5,
        tokens: 200_000,
        models: [{ model: "claude-sonnet-5.5", cost: 2.5, tokens: 200_000 }],
      },
      {
        id: "zcode",
        name: "ZCode",
        cost: 3.75,
        tokens: 202_600_000,
        models: [
          { model: "Commandcode · deepseek/deepseek-v4.1-flash-fast", cost: 3, tokens: 165_700_000 },
          { model: "OpenDesign · deepseek-v4.1-flash", cost: 0.75, tokens: 36_900_000 },
        ],
      },
    ],
    credits: [
      { id: "qodercn-local", name: "Qoder CN local", value: 42, unit: "credits" },
      { id: "traecn", name: "Trae CN", value: 7, unit: "credits" },
      { id: "shandianshuo", name: "Shandian", value: 12, unit: "minutes" },
    ],
    daily: [
      { day: "2026-12-21", id: "claude", cost: 12.5, tokens: 1_000_000 },
      { day: "2026-12-20", id: "zcode", cost: 3.75, tokens: 202_600_000 },
      { day: "2026-12-19", id: "claude", cost: 2.5, tokens: 200_000 },
      { day: "2026-12-15", id: "claude", cost: 0.001, tokens: 0 }, // below the panel's noise floor
      { day: "2026-12-13", id: "claude", cost: 9, tokens: 999 }, // outside 7d
      { day: "2026-12-22", id: "claude", cost: 9, tokens: 999 }, // future skew
    ],
  });

  assert.equal(report.state, "ready");
  assert.deepEqual(
    report.providers.map((row) => [row.id, row.name, row.cost, row.tokens]),
    [
      ["zcode", "ZCode", 3.75, 202_600_000],
      ["claude", "Claude", 15, 1_200_000],
    ],
  );
  assert.equal(report.totals.cost.value, 18.75);
  assert.equal(report.totals.tokens.value, 203_800_000);

  // Model vendors are catalog identities; channels are the route prefixes.
  assert.deepEqual(
    report.models.map((row) => [row.name, row.tokens, row.cost]),
    [
      ["DeepSeek V4.1 Flash", 202_600_000, 3.75],
      ["Claude Sonnet 5.5", 1_200_000, 15],
    ],
  );
  const channelNames = report.channels.map((row) => row.name).sort();
  assert.deepEqual(channelNames, ["Claude", "Command Code", "OpenDesign"]);
  const channelTokens = report.channels.reduce((sum, row) => sum + row.tokens, 0);
  assert.equal(channelTokens, report.totals.tokens.value, "channels add up to the same total");
  const modelTokens = report.models.reduce((sum, row) => sum + row.tokens, 0);
  assert.equal(modelTokens, report.totals.tokens.value, "models add up to the same total");
  const providerTokens = report.providers.reduce((sum, row) => sum + row.tokens, 0);
  assert.equal(providerTokens, report.totals.tokens.value, "providers add up to the same total");

  // Credits and meters keep their own units and never enter cost/tokens.
  assert.equal(report.credits.length, 3);
  const creditRow = (name) => report.credits.find((row) => row.name === name);
  assert.deepEqual(
    [creditRow("Qoder CN local")?.unit, creditRow("Qoder CN local")?.value],
    ["credits", 42],
  );
  assert.deepEqual([creditRow("Trae CN")?.unit, creditRow("Trae CN")?.value], ["credits", 7]);
  assert.deepEqual([creditRow("闪电说")?.unit, creditRow("闪电说")?.value], ["minutes", 12]);
  assert.equal(report.totals.cost.value, 18.75, "credits are not added to dollars");

  // Active days use the same local window and ignore below-floor rows.
  assert.equal(report.totals.activeDays, 3);
  assert.equal(report.activeDaysCoverage, "range");
  assert.deepEqual(
    report.daily.filter((day) => day.tokens > 0 || day.cost > 0.004).map((day) => day.day),
    ["2026-12-19", "2026-12-20", "2026-12-21"],
  );

  // Export whitelist: no account ids, e-mails or notes leak into the report.
  const serialized = JSON.stringify(report);
  for (const secret of ["claude@", "abc123", "def456", "example.com", "work@", "personal@"]) {
    assert.ok(!serialized.includes(secret), `report leaked ${secret}`);
  }
  assert.equal(report.unavailable.requests, true);
  assert.equal(report.totals.requests.value, null);
});

test("estimated and derived figures stay marked; measured rows stay measured", () => {
  const report = buildUsageReport({
    range: "d30",
    today: "2026-12-21",
    ready: true,
    providers: [
      {
        id: "qodercn",
        name: "Qoder CN",
        cost: 0,
        tokens: 500,
        models: [{ model: "qwen3.8", cost: 0, tokens: 500 }],
        estimated: true,
      },
      {
        id: "claude",
        name: "Claude",
        cost: 10,
        tokens: 1_000,
        models: [{ model: "claude-sonnet-5.5", cost: 10, tokens: 1_000 }],
        estimatedDays: 3,
      },
    ],
    credits: [{ id: "qodercn-local", name: "Qoder CN local", value: 9, unit: "credits" }],
    daily: [{ day: "2026-12-21", id: "claude", cost: 10, tokens: 1_000 }],
  });
  assert.equal(report.totals.tokens.value, 1_500);
  assert.equal(report.totals.tokens.estimated, 500);
  assert.equal(report.totals.tokens.status, "estimated");
  assert.equal(report.totals.cost.value, 10);
  assert.equal(report.totals.cost.status, "estimated", "backfilled days mark the cost as estimated");
  assert.equal(report.estimatedDays, 3);
  const qoder = report.providers.find((row) => row.id === "qodercn");
  assert.equal(qoder?.estTokens, 500);
  const qoderModel = report.models.find((row) => row.name === "Qwen 3.8");
  assert.equal(qoderModel?.estTokens, 500);
  const qoderChannel = report.channels.find((row) => row.name === "Qoder CN");
  assert.equal(qoderChannel?.estTokens, 500);
  assert.equal(report.credits[0].estimated, false);

  const measured = buildUsageReport({
    range: "today",
    today: "2026-12-21",
    ready: true,
    providers: [{ id: "claude", cost: 1, tokens: 10, models: [] }],
    credits: [],
  });
  assert.equal(measured.totals.tokens.status, "measured");
  assert.equal(measured.totals.cost.status, "measured");
  assert.equal(measured.totals.activeDays, null, "without the daily ledger active days is unavailable");
  assert.equal(measured.activeDaysCoverage, "unavailable");
  assert.equal(measured.unavailable.activeDays, true);
});

test("all-time daily series keeps observed days sorted and excludes future rows", () => {
  const report = buildUsageReport({
    range: "all",
    today: "2026-12-21",
    ready: true,
    providers: [{ id: "claude", cost: 3, tokens: 300, models: [] }],
    credits: [],
    daily: [
      { day: "2026-12-20", id: "claude", cost: 1, tokens: 100 },
      { day: "2025-01-02", id: "claude", cost: 1, tokens: 100 },
      { day: "2026-12-21", id: "claude", cost: 1, tokens: 100 },
      { day: "2026-12-22", id: "claude", cost: 9, tokens: 900 },
    ],
  });
  assert.deepEqual(report.daily.map((day) => day.day), ["2025-01-02", "2026-12-20", "2026-12-21"]);
  assert.equal(report.totals.activeDays, 3);
  assert.equal(report.activeDaysCoverage, "daily-365", "all-time active days come from the 365-day ledger");
});

test("long model names are preserved intact and labels are scrubbed", () => {
  const longName = "VeryLongProviderName · some-extremely-long-model-name-with-many-segments-and-version-2026-12-21-preview-build";
  const report = buildUsageReport({
    range: "today",
    today: "2026-12-21",
    ready: true,
    providers: [
      {
        id: "mystery",
        name: "user@example.com sk-abcdefghijklmnopqrstuvwxyz",
        cost: 1,
        tokens: 10,
        models: [{ model: longName, cost: 1, tokens: 10 }],
      },
    ],
    credits: [],
  });
  assert.ok(report.models.some((row) => row.name.includes("some-extremely-long-model-name-with-many-segments")));
  assert.ok(!JSON.stringify(report).includes("example.com"));
  assert.ok(!JSON.stringify(report).includes("sk-abcdefghijklmnopqrstuvwxyz"));
  assert.equal(sanitizeReportLabel("a@b.co sk-1234567890abcdef", "fallback"), "fallback");
  assert.equal(sanitizeReportLabel("  ", "fallback"), "fallback");
});
