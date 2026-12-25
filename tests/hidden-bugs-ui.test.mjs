// Regression tests for the nine hidden UI/frontend bugs fixed in the
// v0.13.8 polish round. Each test evaluates the real function from
// src/main.ts (or the shared module) without starting Tauri or the DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
import { overviewQuotaPools } from '../src/overviewQuotaPools.ts';
import { linkedRoutingAccount } from '../src/magpieRouting.ts';

const sourceText = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
const source = ts.createSourceFile('main.ts', sourceText, ts.ScriptTarget.Latest, true);
const rustLib = readFileSync(new URL('../src-tauri/src/lib.rs', import.meta.url), 'utf8');
const rustUsageHistory = readFileSync(new URL('../src-tauri/src/usage_history.rs', import.meta.url), 'utf8');

function loadMain(fnNames, bindings = {}, varNames = []) {
  const functions = source.statements.filter(
    (node) => ts.isFunctionDeclaration(node) && fnNames.includes(node.name?.text),
  );
  const vars = source.statements.filter(
    (node) => ts.isVariableStatement(node)
      && node.declarationList.declarations.some((d) => varNames.includes(d.name.getText(source))),
  );
  assert.equal(functions.length, fnNames.length, `missing from main.ts: ${fnNames.filter((name) => !functions.some((f) => f.name?.text === name)).join(', ')}`);
  assert.equal(vars.length, varNames.length, `missing vars from main.ts: ${varNames.join(', ')}`);
  const context = vm.createContext({ ...bindings });
  const code = ts.transpile(
    [...vars, ...functions].map((node) => node.getText(source)).join('\n'),
    { target: ts.ScriptTarget.ES2020 },
  );
  vm.runInContext(code, context);
  return context;
}

test('1. usage heat thresholds match 0-60 blue / 60-75 amber / 75-100 red', () => {
  const context = loadMain(['usageHeatTone']);
  assert.equal(context.usageHeatTone(59.9), '');
  assert.equal(context.usageHeatTone(60), 'warn');
  assert.equal(context.usageHeatTone(74.9), 'warn');
  assert.equal(context.usageHeatTone(75), 'low');
  assert.equal(context.usageHeatTone(100), 'low');
  assert.equal(context.usageHeatTone(Number.NaN), '');
});

test('2. extra account cards do not borrow the family default spend or snapshot', () => {
  const familySpend = { id: 'deepseek', trend: [1], trend_cost: [1] };
  const ownSpend = { id: 'deepseek@a', trend: [2], trend_cost: [2] };
  const context = loadMain(
    ['familyFallbackAllowed', 'localSpendFor', 'trendSnapshotFor'],
    {
      providerFamily: (id) => id.split('@')[0],
      lastSpend: [familySpend, ownSpend],
      lastSnapshots: [
        { id: 'deepseek', name: 'DeepSeek' },
        { id: 'deepseek@a', name: 'DeepSeek A' },
        { id: 'deepseek@b', name: 'DeepSeek B' },
      ],
    },
  );

  assert.equal(context.localSpendFor('deepseek'), familySpend);
  assert.equal(context.localSpendFor('deepseek@a'), ownSpend);
  assert.equal(context.localSpendFor('deepseek@b'), undefined, 'sibling accounts must not borrow the default ledger');
  assert.equal(context.trendSnapshotFor('deepseek@b'), context.lastSnapshots[2]);
  assert.equal(context.trendSnapshotFor('deepseek@a'), context.lastSnapshots[1]);

  // A missing snapshot for an extra account must not fall back to the bare
  // family snapshot while sibling accounts exist.
  context.lastSnapshots = [
    { id: 'deepseek', name: 'DeepSeek' },
    { id: 'deepseek@a', name: 'DeepSeek A' },
  ];
  assert.equal(context.trendSnapshotFor('deepseek@b'), undefined);
  assert.equal(context.trendSnapshotFor('deepseek'), context.lastSnapshots[0]);

  // Without any sibling snapshot the lone extra account may use the family
  // row (matching the windowTokenEstimate guard).
  context.lastSnapshots = [{ id: 'deepseek@only', name: 'Only' }];
  assert.equal(context.localSpendFor('deepseek@only'), familySpend);
  assert.equal(context.trendSnapshotFor('deepseek@only'), context.lastSnapshots[0]);

  const trendContext = loadMain(
    ['familyFallbackAllowed', 'localSpendFor', 'trendSourceFor'],
    {
      providerFamily: (id) => id.split('@')[0],
      config: { spendMetric: 'tokens' },
      lastSpend: [familySpend],
      lastSnapshots: [{ id: 'deepseek' }, { id: 'deepseek@b' }],
      primaryMeterTrend: () => undefined,
      lastMeterTrend: [],
      lastCreditTrend: {},
    },
  );
  assert.equal(trendContext.trendSourceFor('deepseek@b'), undefined);
  assert.ok(sourceText.includes('const snapshot = trendSnapshotFor(source.id);'));
});

test('3. reset preferences use the backend fresh-install disabled list and full preferences', () => {
  const context = loadMain(['resetPreferencePatch', 'shortcutDefaults'], {
    SHORTCUT_COMMANDS: [{ id: 'wake', defaultBindings: ['Alt+2'] }],
  });
  const defaults = ['cohere', 'groq'];
  const patch = JSON.parse(JSON.stringify(context.resetPreferencePatch(defaults, false)));
  assert.deepEqual(patch.disabled, defaults);
  for (const [key, value] of Object.entries({
    spendIconTiers: null,
    overviewCatFull: false,
    startupAnimation: true,
    uiFont: '',
    uiFontCjk: '',
    highContrast: false,
    accentColor: '',
    sidebarMode: 'auto',
    overviewCategory: 'coding',
    wslMode: 'off',
    upstreamStatusProbe: true,
    removedProviders: [],
    windowResizeEnabled: true,
    uiTextSize: 'small',
    codeFont: '',
    codeFontWeight: '400',
    colorblindMode: false,
    popoverSize: null,
    windowScale: 1,
    popoverPin: false,
    popoverLock: true,
    overviewExpanded: [],
    setupPickedVersion: '',
    mainScrollTop: 0,
  })) {
    assert.deepEqual(patch[key], value, key);
  }
  assert.equal('welcomeDismissed' in patch, false);
  assert.equal('lastSeenVersion' in patch, false);
  assert.equal(patch.shortcut, 'Alt+2');
  assert.match(sourceText, /invoke\("set_shortcut", \{ shortcut: wakeDefault \}\)/);

  const fixed = JSON.parse(JSON.stringify(context.resetPreferencePatch(defaults, true)));
  assert.equal('shortcut' in fixed, false);
  assert.ok(sourceText.includes('invoke<string[]>("default_disabled_families")'));
  assert.match(rustLib, /fn default_disabled_families\(\) -> Vec<String>/);
  assert.match(rustLib, /\n\s*default_disabled_families,/);
});

test('4. Z.ai auxiliary Web Searches pool never keeps an exhausted core quota available', () => {
  const context = loadMain(
    ['extractOverviewPools', 'extractOverviewQuota', 'metricWindow', 'isCoreQuotaMetric', 'isDerivedCeilingDetail', 'overviewPoolsMaxed', 'isSnapshotMaxed'],
    {
      overviewQuotaPools,
      overviewTab: '5h',
      MAXED_PCT: 99.5,
      METRIC_POOLS: {},
      providerFamily: (id) => id.split('@')[0],
      is5hPeriod: (p) => p !== null && p >= 14_400_000 && p <= 21_600_000,
      is5hLabel: (label) => /session|5-?hour|5h/i.test(label) && !/week|month|day|year/i.test(label),
      OVERVIEW_PRIMARY_LABEL: {},
      OVERVIEW_KEEP_BINDING: new Set(),
      overviewResetAt: (value) => value,
      metricNotStarted: () => false,
    },
  );
  const metric = (label, used_percent, period_ms) => ({
    kind: 'progress', label, used_percent, detail: null, value: null, resets_at: null, period_ms,
  });
  const snapshot = (tokensUsed, searchUsed) => ({
    id: 'zai', name: 'Z.ai', status: 'ok', plan: null, metrics: [
      metric('Session', tokensUsed, 5 * 3_600_000),
      metric('Weekly', tokensUsed, 7 * 86_400_000),
      metric('Web Searches', searchUsed, 30 * 86_400_000),
    ],
  });

  const exhausted = snapshot(100, 20);
  const readings = JSON.parse(JSON.stringify(context.extractOverviewPools(exhausted)));
  const tokens = readings.find((reading) => reading.pool.id === 'tokens');
  const search = readings.find((reading) => reading.pool.id === 'search');
  assert.equal(tokens.core, true);
  assert.equal(tokens.maxed, true);
  assert.equal(search.core, false);
  assert.equal(search.maxed, false);
  assert.notEqual(search.quota.status, 'no_data', 'auxiliary pool still renders in details');
  const reported = context.extractOverviewPools(exhausted).filter((reading) => reading.quota.status !== 'no_data');
  assert.equal(context.overviewPoolsMaxed(exhausted, reported), true);

  // A maxed auxiliary pool while core quota has room must not mark the card maxed.
  const auxiliaryOnly = snapshot(10, 100);
  const auxiliaryReported = context.extractOverviewPools(auxiliaryOnly)
    .filter((reading) => reading.quota.status !== 'no_data');
  assert.equal(auxiliaryReported.find((reading) => reading.pool.id === 'search').maxed, false);
  assert.equal(context.overviewPoolsMaxed(auxiliaryOnly, auxiliaryReported), false);
});

test('5. default API-key routing seat matches the bare family snapshot', () => {
  const accounts = [
    { id: 'deepseek@defaultfp', label: '', maskedKey: 'sk-…abcd' },
    { id: 'deepseek@extra', label: 'Extra', maskedKey: 'sk-…wxyz' },
    { id: 'deepseek@nofp', label: 'No snapshot', maskedKey: 'sk-…qqqq' },
  ];
  const snapshots = [
    { id: 'deepseek', name: 'DeepSeek', status: 'ok', metrics: [] },
    { id: 'deepseek@extra', name: 'DeepSeek Extra', status: 'ok', metrics: [] },
  ];
  const context = loadMain(['paneRoutingAccountId', 'routingSnapshot'], {
    linkedRoutingAccount,
    accountsCache: new Map([['deepseek', accounts]]),
    config: {},
    providerFamily: (id) => id.split('@')[0],
    isCardDisabled: () => false,
    lastSnapshots: snapshots,
    labelForAccount: () => 'label',
  });
  assert.equal(context.routingSnapshot({ provider: 'deepseek', label: 'sk-…abcd' }), snapshots[0]);
  assert.equal(context.routingSnapshot({ provider: 'deepseek', label: 'sk-…wxyz' }), snapshots[1]);
  assert.equal(context.routingSnapshot({ provider: 'deepseek', label: 'sk-…qqqq' }), undefined);
});

test('6. the default Codex CLI row is never offered as archivable', async () => {
  const { archiveBlockReason, cardMenuArchiveTarget } = await import('../src/accountMenu.ts');
  assert.equal(archiveBlockReason('codex', 'codex'), 'codex-cli');
  assert.equal(archiveBlockReason('codex', undefined), 'unresolved');
  assert.equal(archiveBlockReason('codex', 'codex@extra'), undefined);
  const accounts = [{ id: 'codex', label: 'Default' }, { id: 'codex@extra', label: 'Extra' }];
  assert.equal(cardMenuArchiveTarget('codex', 'codex', 'codex', accounts, { id: 'codex' }), undefined);
  assert.equal(cardMenuArchiveTarget('codex', 'codex@extra', 'codex@extra', accounts, { id: 'codex@extra' })?.id, 'codex@extra');
  assert.ok(sourceText.includes('const archiveTarget = cardMenuArchiveTarget(family, contextAccount, shownId, familyAccounts, shownSnapshot);'));
});

test('7. spend history folding preserves provenance badges from both rows', () => {
  const context = loadMain(
    ['foldSpendId', 'foldRows', 'spendProductName', 'mergeModelSpends', 'mergeWindows', 'mergeSpendWindowDays', 'mergeBillingMode', 'mergePricingMode', 'mergeEstimatedDays', 'normalizeProviderSpend', 'normalizeHistory'],
    {},
    ['SPEND_FOLD', 'SPEND_SUM_GROUPS', 'SPEND_PRODUCT_NAME'],
  );
  const days = (today, yesterday, d7, d30, all) => ({ today, yesterday, d7, d30, all });
  const window = () => ({ cost: 1, tokens: 10, models: [] });
  const providerRow = (id, extra) => ({
    id,
    name: id,
    today: window(),
    yesterday: window(),
    last30: window(),
    trend: [1],
    trend_cost: [1],
    unpriced: 0,
    unpriced_models: [],
    estimated: false,
    billing_mode: 'api',
    pricing_mode: 'auto',
    cc_sourced_days: days(0, 0, 0, 0, 0),
    likely_undercount_days: days(0, 0, 0, 0, 0),
    estimated_days: days(0, 0, 0, 0, 0),
    ...extra,
  });
  const claude = providerRow('claude', {
    pricing_mode: 'auto',
    cc_sourced_days: days(0, 0, 1, 2, 3),
    likely_undercount_days: days(0, 0, 1, 2, 3),
    estimated_days: days(0, 0, 1, 2, 3),
  });
  const desktop = providerRow('claude-desktop', {
    estimated: true,
    billing_mode: 'subscription',
    pricing_mode: 'display',
    cc_sourced_days: days(1, 0, 1, 2, 4),
    likely_undercount_days: days(0, 1, 1, 0, 1),
    estimated_days: days(1, 0, 2, 3, 5),
  });
  for (const rows of [[claude, desktop], [desktop, claude]]) {
    const out = JSON.parse(JSON.stringify(context.normalizeProviderSpend(rows)));
    assert.equal(out.length, 1);
    assert.equal(out[0].id, 'claude');
    assert.equal(out[0].estimated, true);
    assert.equal(out[0].pricing_mode, 'display');
    assert.equal(out[0].billing_mode, 'subscription');
    assert.deepEqual(out[0].cc_sourced_days, days(1, 0, 1, 2, 4));
    assert.deepEqual(out[0].likely_undercount_days, days(0, 1, 1, 2, 3));
    assert.deepEqual(out[0].estimated_days, days(1, 0, 2, 3, 5));
  }

  const historyRow = (id, estimated_days) => ({ id, cost: 1, tokens: 10, active_days: 2, models: [], estimated_days });
  for (const rows of [
    [historyRow('claude', 1), historyRow('claude-desktop', 4)],
    [historyRow('claude-desktop', 4), historyRow('claude', 1)],
    [historyRow('claude', undefined), historyRow('claude-desktop', 4)],
  ]) {
    const out = JSON.parse(JSON.stringify(context.normalizeHistory(rows)));
    assert.equal(out.length, 1);
    assert.equal(out[0].id, 'claude');
    assert.equal(out[0].cost, 2);
    assert.equal(out[0].tokens, 20);
    assert.equal(out[0].estimated_days, 4);
  }
});

test('8. all-time lightning tier uses the retained daily span instead of 30 days', () => {
  const context = loadMain(['spendWindowDaysForTier']);
  assert.equal(context.spendWindowDaysForTier(false, 'all', [{ day: '2026-01-01' }]), 1);
  assert.equal(context.spendWindowDaysForTier(true, 'd7', [{ day: '2026-01-01' }]), 7);
  assert.equal(context.spendWindowDaysForTier(true, 'd30', [{ day: '2026-01-01' }]), 30);
  const daily = [{ day: '2026-01-01' }, { day: '2026-02-15' }, { day: '2026-01-10' }];
  assert.equal(context.spendWindowDaysForTier(true, 'all', daily), 46);
  assert.equal(context.spendWindowDaysForTier(true, 'all', []), 1);
  assert.equal(context.spendWindowDaysForTier(true, 'all', [{ day: 'bad' }]), 1);
  assert.ok(sourceText.includes('spendWindowDaysForTier(rangeSelected, rangeTab, lastSpendDaily)'));
});

test('9. provider delete clears usage history for every account card in the family', async () => {
  const calls = [];
  const context = loadMain(['removeProviderUsageHistory'], {
    invoke: async (command, args) => { calls.push({ command, args }); return null; },
  });
  await context.removeProviderUsageHistory('claude');
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
    { command: 'remove_family_usage_history', args: { family: 'claude' } },
  ]);
  assert.match(sourceText, /removeProviderUsageHistory\(family\)/);
  assert.match(sourceText, /removeProviderUsageHistory\(id\)/);
  assert.ok(!sourceText.includes('invoke("remove_usage_history", { cardId:'));
  assert.match(rustLib, /fn remove_family_usage_history\(family: String\)/);
  assert.match(rustLib, /\n\s*remove_family_usage_history,/);
  assert.match(rustUsageHistory, /pub fn remove_family_history\(family: &str\)/);
  assert.match(rustUsageHistory, /meter\.id != family && !meter\.id\.starts_with\(&prefix\)/);
  const rustSpendHistory = readFileSync(new URL('../src-tauri/src/spend_history.rs', import.meta.url), 'utf8');
  const rustSpend = readFileSync(new URL('../src-tauri/src/spend.rs', import.meta.url), 'utf8');
  assert.match(rustLib, /spend_history::remove_family_history\(&family\)/);
  assert.match(rustSpendHistory, /pub fn remove_family_history\(family: &str\)/);
  assert.match(rustSpendHistory, /pub fn merge_daily\(daily: &\[crate::spend::ProviderDays\], scope: &str\)/);
  // Routine spend collection and history merges must NOT drop or purge
  // `removedProviders` — local spend is objective historical fact, and only
  // explicit `remove_family_usage_history` (deleteKeepUsage = false) deletes it.
  assert.doesNotMatch(rustSpendHistory, /merge_with_removed\(&mut next, scope, daily, &removed\)/);
  assert.doesNotMatch(rustSpendHistory, /id_matches_removed_family\(&provider\.id, removed\)/);
  assert.doesNotMatch(rustSpend, /id_matches_removed_family\(&sp\.id, &removed\)/);
});

test('10. WSL spend mode stays in sync across windows and refresh reloads history', () => {
  assert.match(sourceText, /setCheck\("#wsl-spend", config\.wslMode === "running"\)/);
  const reload = sourceText.slice(sourceText.indexOf('async function reloadConfigFromBackend'));
  assert.ok(reload.includes('const wslModeChanged = config.wslMode !== fresh.wslMode;'));
  assert.match(reload, /if \(wslModeChanged\) \{[\s\S]*?lastSpendHistory = \{ d7: \[\], all: \[\] \};[\s\S]*?void refresh\(true\);/);
  const reset = sourceText.slice(sourceText.indexOf('async function resetAllSettings'));
  assert.match(reset, /const wasWslRunning = config\.wslMode === "running";/);
  assert.match(reset, /if \(wasWslRunning\) \{[\s\S]*?lastSpendHistory = \{ d7: \[\], all: \[\] \};[\s\S]*?void refresh\(true\);/);
});
