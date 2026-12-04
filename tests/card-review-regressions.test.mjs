import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
import { keyAvailabilityCounts } from '../src/keyAvailability.ts';
import { overviewResetAt, overviewTextReading } from '../src/overviewTextMetrics.ts';

// Evaluate the real pure functions without starting Tauri or the DOM entrypoint.
const source = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
const ast = ts.createSourceFile('main.ts', source, ts.ScriptTarget.Latest, true);
const names = ['cardMetricRows', 'isCoreQuotaMetric', 'isDerivedCeilingDetail', 'isSnapshotMaxed', 'extractOverviewQuota', 'overviewCardHint', 'overviewWindowLabel', 'healthDotTitle', 'metricNotStarted', 'metricWindow'];
const functions = ast.statements.filter((node) => ts.isFunctionDeclaration(node) && names.includes(node.name?.text));
assert.equal(functions.length, names.length);
const context = vm.createContext({
  TREND_KEY: '__trend__', WORKSPACE_SPENDING_LIMIT: 'Workspace spending limit', MAXED_PCT: 99.5, METRIC_POOLS: {},
  OVERVIEW_PRIMARY_LABEL: {}, OVERVIEW_KEEP_BINDING: new Set(), overviewTab: 'week',
  providerFamily: (id) => id.split('@')[0],
  is5hPeriod: () => false, is5hLabel: () => false,
  overviewResetAt, fmtDuration: () => '2 days',
  windowLabelKey: { '5h': 'overview.win5h', week: 'overview.winWeek', month: 'overview.winMonth' },
  keyAvailabilityCounts, displayMetricDetail: (value) => value, displayMetricLabel: (label) => label,
  lastSnapshots: [], supportsExtraAccounts: () => true, isParallelAccountFamily: () => false,
  cardHealthDot: () => 'green', t: (key) => key,
});
vm.runInContext(ts.transpile(functions.map((node) => node.getText(ast)).join('\n')), context);
const plain = (value) => JSON.parse(JSON.stringify(value));
const layout = (extra = {}) => ({ metricOrder: [], hidden: [], onDemand: [], ...extra });
const metrics = ['Balance', 'Cash', 'Vouchers'].map((label) => ({ label }));

test('obsolete labels and all-on-demand rows retain one visible reading without mutating layout', () => {
  const saved = layout({ metricOrder: ['Credits', ...metrics.map((m) => m.label)], onDemand: metrics.map((m) => m.label) });
  const before = structuredClone(saved);
  assert.deepEqual(plain(context.cardMetricRows(saved, metrics)), { always: ['Balance'], onDemand: ['Cash', 'Vouchers'] });
  assert.deepEqual(saved, before);
});

test('empty-layout fallback respects explicitly hidden metrics', () => {
  assert.deepEqual(plain(context.cardMetricRows(layout({ hidden: ['Cash'] }), metrics)), {
    always: ['Balance', 'Vouchers'], onDemand: [],
  });
  assert.deepEqual(plain(context.cardMetricRows(layout({ hidden: metrics.map((m) => m.label) }), metrics)), {
    always: [], onDemand: [],
  });
});

test('existing Enterprise cards show the spending limit above the trend', () => {
  const limit = 'Workspace spending limit';
  const trend = '__trend__';
  const saved = layout({ metricOrder: [trend, limit, 'Extra credits'] });
  const rows = [{ label: limit }, { label: 'Extra credits' }];
  assert.deepEqual(plain(context.cardMetricRows(saved, rows)).always, [limit, trend, 'Extra credits']);
  assert.deepEqual(saved.metricOrder, [trend, limit, 'Extra credits']);
  assert.deepEqual(plain(context.cardMetricRows(saved, [{ label: 'Extra credits' }])).always, [trend, 'Extra credits']);
  assert.deepEqual(plain(context.cardMetricRows({ ...saved, hidden: [limit] }, rows)).always, [trend, 'Extra credits']);
  assert.deepEqual(
    plain(context.cardMetricRows(layout({ metricOrder: [trend, limit], onDemand: [limit] }), [{ label: limit }])),
    { always: [limit], onDemand: [trend] },
  );
});

test('historical derived ceiling stays visible in overview without exhausting live provider', () => {
  const derived = { kind: 'progress', label: 'app', used_percent: 100, detail: '2400 of 2400 calls · last completed day 2026-10-14 · ceiling derived from 100 calls/hour × 24', period_ms: null, resets_at: null };
  const snap = { id: 'giphy', status: 'ok', plan: null, metrics: [derived] };
  assert.equal(context.isSnapshotMaxed(snap), false);
  const quota = context.extractOverviewQuota(snap);
  assert.equal(quota.usedPercent, 100);
  assert.equal(quota.derivedCeiling, true);
  assert.equal(quota.isMaxed, false);
  assert.equal(quota.status, 'ok');
  assert.equal(context.overviewCardHint(snap, quota, null, null).text, 'overview.derivedCeiling');
  assert.equal(context.isSnapshotMaxed({ ...snap, metrics: [{ ...derived, detail: 'live usage' }] }), true);
  const searchApp = { ...derived, label: 'hermes-search', used_percent: 70 };
  assert.equal(context.isCoreQuotaMetric(searchApp), true);
  assert.equal(context.extractOverviewQuota({ ...snap, metrics: [{ ...derived, used_percent: 10 }, searchApp] }).usedPercent, 70);
  assert.equal(context.isCoreQuotaMetric({ ...searchApp, detail: 'ordinary web searches quota' }), false);
});

test('healthy peak-hour account does not inherit sibling setup tooltip', () => {
  context.lastSnapshots = [{ id: 'stepfun-plan@a', status: 'ok' }, { id: 'stepfun-plan@b', status: 'needs_setup' }];
  assert.equal(context.healthDotTitle('yellow', 'stepfun-plan@a'), 'customize.acctDotYellow');
  assert.equal(context.healthDotTitle('yellow', 'stepfun-plan@b'), 'customize.acctDotSetup');
});

test('monthly overview prefers the real month and never treats an annual window as monthly', () => {
  context.overviewTab = 'month';
  const day = 86_400_000;
  const bar = (label, used_percent, period_ms) => ({ label, used_percent, period_ms, kind: 'progress', resets_at: null });
  const weekly = bar('Weekly', 83, 7 * day);
  const annual = bar('Annual budget', 95, 365 * day);
  const monthly = bar('Key limit', 24, 30 * day);
  const snap = { id: 'openrouter', status: 'ok', metrics: [weekly, annual, monthly] };
  assert.equal(context.extractOverviewQuota(snap).usedPercent, 24);
  const fallback = context.extractOverviewQuota({ ...snap, metrics: [weekly, annual] });
  assert.equal(fallback.window, 'week');
  assert.equal(fallback.periodFallback, true);
  assert.equal(context.overviewCardHint(snap, fallback, null, null).text, 'overview.winWeek');
  const balance = { kind: 'text', label: 'Monthly', value: '$20.00 credits left', period_ms: null, resets_at: 2000000000000 };
  const text = context.extractOverviewQuota({ ...snap, metrics: [weekly, balance] });
  assert.equal(text.status, 'text');
  assert.equal(text.valueText, balance.value);
  assert.equal(text.resetsAt, balance.resets_at);
  context.overviewTab = 'week';
});

test('Firecrawl keeps separate key balances in the expanded rows on every overview tab', () => {
  const first = { kind: 'text', label: 'Key 1', value: '剩余 10959 credits（套餐 1000；含额外额度）', available: true, period_ms: 30 * 86_400_000, resets_at: 2000000000000 };
  const second = { ...first, label: 'Key 2', value: '剩余 1000 credits（套餐 1000）' };
  const summary = { kind: 'text', label: 'Credits', value: '2/2 keys · 团队余额分别显示（可能共享）', period_ms: null };
  const multi = { id: 'firecrawl', status: 'ok', metrics: [summary, first, second] };
  try {
    for (const tab of ['5h', 'week', 'month']) {
      context.overviewTab = tab;
      const quota = context.extractOverviewQuota(multi);
      assert.equal(quota.status, 'text');
      assert.equal(quota.valueText, null);
      assert.equal(quota.resetsAt, null);
      assert.equal(context.overviewCardHint(multi, quota, null, null).text, 'overview.keyBalances');
    }
    const single = context.extractOverviewQuota({ ...multi, metrics: [first] });
    assert.equal(single.valueText, first.value);
    assert.equal(single.resetsAt, first.resets_at);
  } finally {
    context.overviewTab = 'week';
  }
});

test('overview shows one hint for the visible reading and ignores unrelated or eternal resets', () => {
  const wallet = { id: 'bocha', status: 'ok', metrics: [{ kind: 'text', label: 'Balance', value: '¥0.00 — 余额耗尽 (open.bocha.cn)', resets_at: null }] };
  const balance = context.extractOverviewQuota(wallet);
  const reading = overviewTextReading(balance.valueText);
  assert.equal(reading, '¥0.00');
  assert.deepEqual(plain(context.overviewCardHint(wallet, balance, reading, reading)), { text: 'overview.balanceDepleted' });

  const session = { kind: 'progress', label: '5-hour', used_percent: 0, period_ms: 18_000_000, resets_at: null, pace: { not_started: true } };
  const monthly = { ...session, label: 'Monthly', used_percent: 100, period_ms: 2_592_000_000, resets_at: Date.UTC(2040, 0, 1), pace: null };
  const card = { id: 'commandcode', status: 'ok', metrics: [session, monthly] };
  assert.deepEqual(plain(context.overviewCardHint(card, context.extractOverviewQuota(card), null, null)), { text: 'card.notStarted' });
  assert.deepEqual(plain(context.overviewCardHint(card, context.extractOverviewQuota({ ...card, metrics: [monthly] }), null, null)), {
    text: '2 days', resetAt: monthly.resets_at,
  });
  const qoder = { id: 'qodercn', status: 'ok', metrics: [{ ...monthly, resets_at: Date.UTC(9999, 11, 31) }] };
  const exhausted = context.extractOverviewQuota(qoder);
  assert.equal(exhausted.resetsAt, null);
  assert.deepEqual(plain(context.overviewCardHint(qoder, exhausted, null, null)), { text: 'overview.exhausted' });
});

test('fixed StepFun hints localize without changing English API messages', () => {
  const i18nSource = readFileSync(new URL('../src/i18n.ts', import.meta.url), 'utf8');
  const exports = {};
  vm.runInNewContext(ts.transpile(i18nSource, { module: ts.ModuleKind.CommonJS }), { exports });
  const rust = readFileSync(new URL('../src-tauri/src/providers/stepfun_plan.rs', import.meta.url), 'utf8');
  const hints = [...rust.slice(rust.indexOf('fn setup_hint('), rust.indexOf('/// The stored Oasis-Webid')).matchAll(/"((?:[^"\\]|\\.)*)"\.into\(\)/g)].map((m) => JSON.parse(`"${m[1]}"`));
  assert.equal(hints.length, 4);
  for (const locale of ['zh', 'ru']) {
    exports.setActiveLocale(locale);
    for (const hint of hints) {
      assert.notEqual(exports.displayCardHint(hint), hint, `${locale} must localize ${hint.slice(0, 30)}`);
    }
    const day = exports.displayMetricDetail('23 calls · last completed day 2026-10-14');
    assert.match(day, /23/);
    assert.match(day, /2026-10-14/);
    assert.doesNotMatch(day, /last completed day/);
    assert.equal(exports.displayCardHint('unrecognized server message'), 'unrecognized server message');
  }
});
