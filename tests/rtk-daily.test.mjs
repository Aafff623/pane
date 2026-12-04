import test from "node:test";
import assert from "node:assert/strict";
import { rtkDailySeries } from "../src/rtkDaily.ts";

const row = (date, savedTokens, outputTokens) => ({
  date, savedTokens, outputTokens, commands: 1, compressionPct: null,
});

test("30 days includes today, fills gaps and uses both parts of each bar", () => {
  const chart = rtkDailySeries([
    row("2026-10-31", 100, 100),
    row("2026-11-01", 12, 5),
    row("2026-11-30", 3, 20),
    row("2026-12-01", 400, 300),
  ], 30, "2026-11-30");
  assert.equal(chart.buckets.length, 30);
  assert.equal(chart.buckets[0].date, "2026-11-01");
  assert.equal(chart.buckets[1].commands, 0);
  assert.deepEqual(chart.total, { savedTokens: 15, outputTokens: 25, commands: 2 });
  assert.equal(chart.peak, 23);
});

test("all-time ranges beyond 92 days combine rows into weeks without changing totals", () => {
  const chart = rtkDailySeries([row("2026-08-01", 15, 6), row("2026-08-07", 1, 8)], 0, "2026-11-30");
  assert.equal(chart.weekly, true);
  assert.deepEqual(chart.buckets[0], { date: "2026-08-01", savedTokens: 16, outputTokens: 14, commands: 2 });
  assert.deepEqual(chart.total, { savedTokens: 16, outputTokens: 14, commands: 2 });
});
