// Browser transport for the real Pane frontend. No native IPC, vendor requests,
// account files, API keys, analytics or loopback connections are used here.
// 'pane-source/providerCatalog' is aliased by build-demo.mjs to the catalog of
// the project passed on the command line, so the demo always mirrors it.
import { providerCatalog } from 'pane-source/providerCatalog';
import { installDemoGuide } from './guide';
import type { RoutingRead, RoutingAccount } from '../../src/magpieRouting';

declare const __SOURCE_VERSION__: string;

const families = providerCatalog.map(provider => provider.familyId);
const params = new URLSearchParams(location.search);
const locale = params.get('lang') === 'en' ? 'en' : params.get('lang') === 'ru' ? 'ru' : 'zh';
const version = __SOURCE_VERSION__;
const paletteStorageKey = 'pane-demo.colorPalette';
let keyboardDemoEnabled = false;

const designAccounts = [
  { id: 'opendesign@demo-studio', label: 'Studio', maskedKey: 'demo…0001', magpieRouteKey: 'demo-route-a' },
  { id: 'opendesign@demo-review', label: 'Review', maskedKey: 'demo…0002' },
  { id: 'opendesign@demo-backup', label: 'Backup', maskedKey: 'demo…0003', magpieRouteKey: 'demo-route-c' },
];

function demoRouting(): RoutingRead {
  const team: RoutingAccount = {
    id: 'a01823fixture', key: 'demo-team', label: 'Team', provider: 'codex', plan: 'Team', model: 'GPT-6', effort: 'high',
    state: 'responding', exhausted: false,
    quota: { used: 56, amount: null, limit: null, balance: null, unit: null, window: 'Weekly', reset: '2026-12-10T12:00:00Z' },
  };
  const enterprise: RoutingAccount = {
    ...team, id: 'e52017fixture', key: 'demo-enterprise', plan: 'Enterprise', state: 'fallback',
    quota: { used: 40, amount: 200, limit: 500, balance: null, unit: 'USD', window: 'Monthly', reset: '2027-01-01T00:00:00Z' },
  };
  const claude: RoutingAccount = { ...team, id: 'fixture-claude', key: 'demo-claude', label: null, provider: 'claude', plan: 'Pro', model: 'Sonnet', state: 'waiting', effort: null, quota: null };
  const openDesign: RoutingAccount = { ...team, id: 'design-a', key: 'demo-route-a', bindable: true, label: 'demo…0001', provider: 'opendesign', plan: null, quota: null };
  const group = { id: 'group/sample-development', name: 'Sample development' };
  const other = { id: 'group/sample-testing', name: 'Sample testing' };
  return {
    status: 'ready', cursor: { pid: 1, seq: 4 }, reset: true, ids: [1, 2, 3, 4], groups: [group, other],
    configuration: {
      groups: [{ ...group, members: ['opendesign/GPT-6', 'claude/Sonnet'], dynamic: false }],
      visible: { codex: [group.id] },
      bindings: [{ harness: 'codex', groups: [group.id], source: 1 }],
    },
    routes: [
      { id: 4, seq: 4, observed: '2026-12-05T04:30:00Z', agent: 'codex', session: 'sample01', session_title: 'Review a change', group, accounts: [openDesign, { ...openDesign, id: 'key-b-design', key: 'demo-route-b', label: 'demo…0002', state: enterprise.state }, claude] },
      { id: 3, seq: 3, observed: '2026-12-05T04:29:00Z', agent: 'codex', session: 'sample02', session_title: 'Check keyboard navigation', group, accounts: [{ ...openDesign, state: 'waiting' }, { ...openDesign, id: 'key-c-design', key: 'demo-route-c', label: 'demo…0003', state: 'idle' }] },
      { id: 2, seq: 2, observed: '2026-12-05T04:27:00Z', agent: 'codex', session: 'sample03', group: other, accounts: [{ ...team, state: 'responded' }] },
      { id: 1, seq: 1, observed: '2026-12-05T04:23:00Z', agent: 'claude', session: 'sample04', group, accounts: [claude] },
    ],
  };
}

// The demo mirrors the floating window layout with sanitized sample families,
// groups, notes, account pool and regular density.
const DISABLED = ['devin', 'openrouter', 'elevenlabs', 'ollama', 'codebuff', 'kilo', 'aihubmix', 'qwen', 'hermes', 'opencode', 'deepseek', 'claude', 'moonshot', 'grok', 'cursor', 'siliconflow', 'novita', 'relaybalance', 'clawsgo', 'stepfun', 'onenewapi', 'traecn'];
const LAYOUT_ORDER = ['codex', 'opencode', 'copilot', 'minimax', 'zai', 'antigravity', 'deepseek', 'stepfun-plan', 'qodercn', 'doubao', 'clawsgo', 'shandianshuo', 'tavily', 'kimi', 'stepfun', 'commandcode@63592739d4022730c40f340504638dfd', 'bocha', 'firecrawl', 'brave', 'clinepass', 'clinepass@67ae0d8e0f651d5c85389d55b439010d', 'clinepass@061fa48ec8ce213347f645f9ba6e85b6', 'clinepass@37364f9058253ce13c44730f4761c3e0', 'clinepass@6dd83003c55ed8d3b87dbe698f82a6e6', 'clinepass@bf604e26e7d5a98163f51d4148e714e8', 'sensenova', 'apigoto', 'claude', 'traecn', 'onenewapi@BjhOUJrUH3GNZO0milB15Q', 'commandcode', 'cursor', 'grok', 'devin', 'openrouter', 'moonshot', 'elevenlabs', 'ollama', 'codebuff', 'kilo', 'aihubmix', 'onenewapi', 'qwen', 'hermes', 'siliconflow', 'novita', 'relaybalance', 'mcode', 'qoder'];
const NOTES: Record<string, string> = {
  antigravity: 'Antigravity', clinepass: 'ClinePass', codex: 'GPT', commandcode: 'Command Code',
  copilot: 'Copilot', doubao: 'Doubao', kimi: 'Kimi', minimax: 'MiniMax', qodercn: 'Qoder CN',
  'stepfun-plan': 'stepfun', zai: 'GLM',
};
const POOL_NOTES: Record<string, string> = locale === 'en'
  ? {
    'clinepass@67ae0d8e0f651d5c85389d55b439010d': 'Account 1', 'clinepass@061fa48ec8ce213347f645f9ba6e85b6': 'Account 2',
    'clinepass@37364f9058253ce13c44730f4761c3e0': 'Account 3', 'clinepass@6dd83003c55ed8d3b87dbe698f82a6e6': 'Account 4',
    'clinepass@bf604e26e7d5a98163f51d4148e714e8': 'Account 5',
  }
  : {
    'clinepass@67ae0d8e0f651d5c85389d55b439010d': '账号一', 'clinepass@061fa48ec8ce213347f645f9ba6e85b6': '账号二',
    'clinepass@37364f9058253ce13c44730f4761c3e0': '账号三', 'clinepass@6dd83003c55ed8d3b87dbe698f82a6e6': '账号四',
    'clinepass@bf604e26e7d5a98163f51d4148e714e8': '账号五',
  };
const GROUPS: Record<string, string> = { antigravity: 'g6', codex: 'g6', commandcode: 'g6', kimi: 'g6', minimax: 'g6', zai: 'g6', copilot: 'g5', doubao: 'g5' };

let config: Record<string, any> = {
  refreshMinutes: 5, disabled: [...DISABLED],
  pinned: null, trayProviders: [],
  notifyAlmostOut: false, notifyCuttingClose: false, notifyWillRunOut: false, notifyResetSoon: true,
  spendTab: 'today', overviewTab: '5h', overviewCategory: 'coding', overviewStyle: 'bars',
  categoryOverrides: {}, spendMetric: 'tokens', spendGrouping: 'model', meterMode: params.get('meter') === 'left' ? 'left' : 'used', showTrend: false,
  resetExact: false, timeFormat: 'auto', layout: {
    providerOrder: [...LAYOUT_ORDER],
    groups: locale === 'en'
      ? [{ id: 'g5', name: 'Primary', collapsed: false }, { id: 'g6', name: 'Work', collapsed: false }]
      : [{ id: 'g5', name: '默认分组', collapsed: false }, { id: 'g6', name: '工作分组', collapsed: false }],
    providers: Object.fromEntries([...families, ...Object.keys(POOL_NOTES)].map(id => [id, {
      metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false,
      ...(NOTES[id] ? { note: NOTES[id] } : {}), ...(POOL_NOTES[id] ? { note: POOL_NOTES[id] } : {}), ...(GROUPS[id] ? { group: GROUPS[id] } : {}),
    }])),
  },
  appearance: params.get('theme') === 'light' ? 'light' : 'dark', density: 'regular', uiFont: '',
  colorPalette: sessionStorage.getItem(paletteStorageKey) ?? 'default',
  glassEffects: true, shortcut: 'Alt+2', categoryShortcut: 'Shift+1', localShortcuts: {},
  // Sample accounts are already curated; visitors should land in the panel.
  proxy: { enabled: false, url: '' }, showTotalSpend: true, welcomeDismissed: true, setupPicked: true, setupPickedVersion: '1',
  lastSeenVersion: version, configNoticeVersion: version, reduceAnimations: matchMedia('(prefers-reduced-motion: reduce)').matches,
  jumpAnimation: 'smooth', hideUsageWhileSharing: false, locale, windowForm: 'floating',
  silentStart: false, startupAnimation: false, lastStartupBootId: 1, overviewExpanded: [],
  experimentalFeatures: false, spendIconTiers: null, overviewCatFull: false,
  minimal: false, mainScrollTop: 0, spendHeadRange: 'today',
  // Keys the app expects to exist: the Customize drawer's "removed" section
  // reads config.removedProviders.includes(...) and crashes on undefined.
  qoderCheckin: false, removedProviders: [],
};

const copy = <T>(v: T): T => structuredClone(v);
const demoListeners = new Map<string, Set<(payload: unknown) => void>>();
function emitDemo(event: string, payload: unknown): void {
  for (const handler of demoListeners.get(event) ?? []) handler(payload);
}
window.addEventListener('storage', event => {
  if (event.storageArea !== sessionStorage || event.key !== paletteStorageKey) return;
  config.colorPalette = event.newValue ?? 'default';
  emitDemo('color-palette-changed', config.colorPalette);
});
// Test the real onboarding gate with disposable demo settings only.
if (params.get('tour') === 'fresh' || params.get('tour') === 'seen') {
  config.lastSeenVersion = '';
  config.welcomeDismissed = false;
  config.tourSeen = params.get('tour') === 'seen';
}
let wakeSettings = { zai: false, minimax: false, zaiRegion: 'global', minimaxRegion: 'global' };
const now = Date.now();
const hours = (h: number) => now + h * 3_600_000;
const quota = (used: number, resetHours: number, periodHours = 5) => ({
  label: 'Session', kind: 'progress', used_percent: used, detail: null, value: null,
  resets_at: resetHours == null ? null : hours(resetHours), period_ms: periodHours * 3_600_000,
});

// Per-family sample data shaped after the author's real panel screenshot:
// two exhausted cards (Qoder CN, Kimi), two in peak (GLM, Command Code), a
// ClinePass 6-account pool, "not started" cards and MCP no-data rows.
const snapshotDefs: Record<string, () => Record<string, unknown>> = {
  'stepfun-plan': () => ({ metrics: [quota(12, 10 * 24 + 18, 24 * 30)] }),
  qodercn: () => ({ metrics: [
    { label: 'Session', kind: 'progress', used_percent: 100, detail: '已用 2500 / 2500 额度', value: null, resets_at: hours(24 + 2), period_ms: 5 * 3_600_000 },
    { label: 'Add-on credits', kind: 'progress', used_percent: 100, detail: '已用 500 / 500 额度', value: null, resets_at: null, period_ms: null },
  ] }),
  clinepass: () => ({ metrics: [
    { label: '会话', kind: 'progress', used_percent: 0, detail: null, value: null, resets_at: null, period_ms: 5 * 3_600_000 },
    { label: '每周', kind: 'progress', used_percent: 16, detail: null, value: null, resets_at: hours(2 * 24 + 21), period_ms: 168 * 3_600_000 },
    { label: '每月', kind: 'progress', used_percent: 8, detail: null, value: null, resets_at: hours(25 * 24 + 21), period_ms: 24 * 30 * 3_600_000 },
  ] }),
  sensenova: () => ({ metrics: [
    { ...quota(9, 2 + 50 / 60), label: 'Credits' },
    { ...quota(27, 102, 168), label: 'Credits Weekly' },
    { ...quota(4, 3 + 50 / 60), label: 'Flash-Lite' },
    { ...quota(14, 112, 168), label: 'Flash-Lite Weekly' },
  ] }),
  apigoto: () => ({ metrics: [quota(0, 26 * 24 + 22, 24 * 30)] }),
  copilot: () => ({ metrics: [
    { ...quota(13, 24 * 24 + 15, 24 * 30), label: 'Premium requests' },
    { label: 'Chat', kind: 'text', value: 'Unlimited', detail: null, period_ms: null, resets_at: null },
  ] }),
  doubao: () => ({ metrics: [quota(0, null, 24)] }),
  codex: () => ({ metrics: [
    { label: 'Session', kind: 'progress', used_percent: 48, detail: null, value: '1.1B tokens', resets_at: hours(1 + 14 / 60), period_ms: 5 * 3_600_000 },
    { label: 'Weekly', kind: 'progress', used_percent: 20, detail: null, value: '1.1B tokens', resets_at: hours(6 * 24 + 20), period_ms: 168 * 3_600_000 },
  ] }),
  minimax: () => ({ plan: 'Coding Plan', metrics: [quota(0, 3 + 26 / 60), { ...quota(25, 80, 168), label: 'Weekly' }] }),
  zai: () => ({ metrics: [
    quota(82, 1 + 42 / 60),
    { ...quota(57, 100, 168), label: 'Weekly' },
    { ...quota(10, 360, 720), label: 'Web Searches' },
  ] }),
  antigravity: () => ({ metrics: [
    quota(24, 4 + 54 / 60),
    { ...quota(35, 120, 168), label: 'Weekly' },
    { ...quota(12, 3), label: 'Claude' },
    { ...quota(29, 124, 168), label: 'Claude Weekly' },
  ] }),
  cursor: () => ({ metrics: [
    { ...quota(19, 420, 720), label: 'Cursor Models' },
    { ...quota(46, 420, 720), label: 'Other Models' },
  ] }),
  kimi: () => ({ metrics: [quota(100, 4 * 24 + 7)] }),
  commandcode: () => ({ metrics: [
    quota(12, 2 + 32 / 60),
    { ...quota(29, 86, 168), label: 'Weekly' },
    { ...quota(41, 450, 720), label: 'Monthly' },
  ] }),
  shandianshuo: () => ({ metrics: [
    { ...quota(16, 26 * 24 + 21), label: '直接说', detail: '96 / 600 分钟', period_ms: null },
    { ...quota(62, 26 * 24 + 21), label: 'Agent 执行积分', detail: '620 / 1000 积分', period_ms: null },
  ] }),
  tavily: () => ({ metrics: [{ label: 'Requests', kind: 'progress', used_percent: 9, detail: null, value: null, resets_at: hours(30 * 24), period_ms: 24 * 30 * 3_600_000 }] }),
  bocha: () => ({ metrics: [{ label: 'Requests', kind: 'progress', used_percent: 0, detail: null, value: null, resets_at: hours(30 * 24), period_ms: 24 * 30 * 3_600_000 }] }),
  firecrawl: () => ({ metrics: [{ label: 'Requests', kind: 'progress', used_percent: 80, detail: null, value: null, resets_at: hours(29 * 24), period_ms: 24 * 30 * 3_600_000 }] }),
  brave: () => ({ metrics: [{ label: 'Requests', kind: 'progress', used_percent: 7, detail: null, value: null, resets_at: hours(30 * 24), period_ms: 24 * 30 * 3_600_000 }] }),
  mcode: () => ({ metrics: [{ label: 'Credits', kind: 'progress', used_percent: 0, detail: null, value: null, resets_at: null, period_ms: null }] }),
  qoder: () => ({ metrics: [{ label: 'Credits', kind: 'progress', used_percent: 0, detail: null, value: null, resets_at: null, period_ms: null }] }),
};

const enabledIds = families.filter(id => !DISABLED.includes(id));
const poolAccounts = locale === 'en'
  ? ([
    ['clinepass@67ae0d8e0f651d5c85389d55b439010d', 'Account 1', 12], ['clinepass@061fa48ec8ce213347f645f9ba6e85b6', 'Account 2', 28],
    ['clinepass@37364f9058253ce13c44730f4761c3e0', 'Account 3', 44], ['clinepass@6dd83003c55ed8d3b87dbe698f82a6e6', 'Account 4', 0],
    ['clinepass@bf604e26e7d5a98163f51d4148e714e8', 'Account 5', 100],
  ] as const)
  : ([
    ['clinepass@67ae0d8e0f651d5c85389d55b439010d', '账号一', 12], ['clinepass@061fa48ec8ce213347f645f9ba6e85b6', '账号二', 28],
    ['clinepass@37364f9058253ce13c44730f4761c3e0', '账号三', 44], ['clinepass@6dd83003c55ed8d3b87dbe698f82a6e6', '账号四', 0],
    ['clinepass@bf604e26e7d5a98163f51d4148e714e8', '账号五', 100],
  ] as const);

const snapshots = [
  // Only providers with sample data: a catalog entry without a snapshotDefs
  // entry renders as an empty "no usage data" card, which makes the panel look
  // nothing like the real window (the desktop app hides credential-less
  // providers). Filtering here — rather than narrowing enabledIds — keeps the
  // blocklist semantics intact for everything else that reads it.
  ...enabledIds.filter(id => snapshotDefs[id]).map(id => ({
    id,
    name: NOTES[id] || providerCatalog.find(p => p.familyId === id)?.displayName || id,
    plan: 'Pro', status: 'ok', error: null, stale: false, warning: null,
    ...(snapshotDefs[id] ? snapshotDefs[id]() : { metrics: [] }),
    dashboard_url: null,
  })),
  ...poolAccounts.map(([id, , used]) => ({
    id, name: `ClinePass · ${id.split('@')[1].slice(0, 4)}`, plan: 'Pro', status: used >= 100 ? 'exhausted' : 'ok',
    error: null, stale: false, warning: null,
    metrics: [
      { label: '会话', kind: 'progress', used_percent: used, detail: null, value: null, resets_at: null, period_ms: 5 * 3_600_000 },
      { label: '每周', kind: 'progress', used_percent: Math.min(100, used + 16), detail: null, value: null, resets_at: hours(2 * 24 + 21), period_ms: 168 * 3_600_000 },
    ],
    dashboard_url: null,
  })),
  ...designAccounts.map(({ id, label }, index) => ({
    id: index === 0 ? 'opendesign' : id,
    account_card_id: id, name: `OpenDesign — ${label}`, plan: 'Go', status: 'ok',
    error: null, stale: false, warning: null,
    metrics: [quota(10 + 10 * index, 2), { ...quota(40 + 10 * index, 120, 168), label: 'Weekly' }],
    dashboard_url: null,
  })),
];

const spendModels = [
  { model: 'gemini-3.8-flash-n', cost: 1.36, tokens: 136_300_000 },
  { model: 'MiniMax-M3.1-Flash-Preview', cost: 1.06, tokens: 106_000_000 },
  { model: 'step-5-preview', cost: 0.87, tokens: 86_700_000 },
  { model: 'GLM-5.3', cost: 0.32, tokens: 32_100_000 },
  { model: 'gpt-6.1-sol', cost: 0.27, tokens: 26_700_000 },
  { model: 'Other', cost: 0.02, tokens: 428_700 },
];
const routedModels = [
  { model: 'Commandcode · deepseek/deepseek-v4.1-flash-fast', cost: 5.67, tokens: 567_000_000 },
  { model: 'OpenDesign · deepseek-v4.1-flash', cost: 1.27, tokens: 127_000_000 },
  { model: 'deepseek/deepseek-v4.1-flash-1017', cost: 1.19, tokens: 119_000_000 },
];
// Token proportions mirror the supplied floating-panel screenshot. Dollar
// amounts are illustrative demo values, not model prices or live account data.
// Every period scales this same window for consistent totals and breakdowns.
const round2 = (n: number) => Math.round(n * 100) / 100;
const tokenWindow = (source: typeof spendModels, factor: number) => {
  const models = source.map(m => ({ ...m, cost: round2(m.cost * factor), tokens: Math.round(m.tokens * factor) }));
  return {
    cost: round2(models.reduce((sum, m) => sum + m.cost, 0)),
    tokens: models.reduce((sum, m) => sum + m.tokens, 0),
    models,
  };
};
const spendSources = [
  { id: 'codex', models: spendModels },
  { id: 'zcode', models: routedModels },
];
const spend = spendSources.map(({ id, models }) => ({
  id, name: NOTES[id] || providerCatalog.find(provider => provider.familyId === id)?.displayName || id,
  today: tokenWindow(models, 1), yesterday: tokenWindow(models, 0.72), last30: tokenWindow(models, 18),
  trend: [1, 3, 2, 6, 4, 7, 5].map(n => n * 24_000_000), trend_cost: [2, 3, 1, 5, 4, 6, 8],
  unpriced: 0, unpriced_models: [],
}));
const daily = Array.from({ length: 365 }, (_, dayIndex) => {
  const date = new Date(); date.setDate(date.getDate() - dayIndex);
  const day = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
  const factor = dayIndex === 0 ? 1 : dayIndex === 1 ? 0.72 : ((dayIndex * 13) % 19) / 12;
  return spendSources.map(({ id, models }) => ({ day, id, ...tokenWindow(models, factor) }));
}).flat();

const nativeOnly = () => locale === 'zh'
  ? '请在桌面版 Pane 中连接账户。网页体验不会连接真实账户。'
  : 'Connect your account in the desktop app. This web experience uses no real accounts.';

// Demo key-vault rows (masked) so the settings vault section is operable.
let vaultRows = [
  { id: 'kv-glm', service: 'Z.ai', label: 'Z.ai', masked: 'sk-…9f2a', note: 'CN 区' },
  { id: 'kv-brave', service: 'Brave Search', label: 'Brave Search', masked: 'BSA…x7q', note: '' },
  { id: 'kv-tavily', service: 'Tavily', label: 'Tavily', masked: 'tvly…4c1', note: 'MCP 搜索' },
];
const maskDemo = (key: unknown) => {
  const s = String(key ?? '');
  return s.length > 6 ? `${s.slice(0, 4)}…${s.slice(-4)}` : 'sk-…demo';
};

const demoRtkDaily = Array.from({ length: 48 }, (_, index) => {
  const day = new Date();
  day.setDate(day.getDate() - (47 - index));
  const date = `${day.getFullYear()}-${String(day.getMonth() + 1).padStart(2, '0')}-${String(day.getDate()).padStart(2, '0')}`;
  const commands = index % 6 === 0 ? 0 : 15 + (index * 29 % 120);
  return { date, commands, savedTokens: commands * 170, outputTokens: commands * 230, compressionPct: commands ? 42.5 : null };
});
const demoRtkSummary = demoRtkDaily.reduce((sum, day) => ({
  savedTokens: sum.savedTokens + day.savedTokens,
  outputTokens: sum.outputTokens + day.outputTokens,
  commands: sum.commands + day.commands,
  compressionPct: 42.5,
}), { savedTokens: 0, outputTokens: 0, commands: 0, compressionPct: 42.5 });
const demoRtkSavings = {
  status: 'ok',
  error: null,
  capturedAt: Date.now(),
  summary: demoRtkSummary,
  daily: demoRtkDaily,
};
const demoRtkTargets = [
  ['codex', 'Codex', 'codex', true, 'exact'],
  ['claude', 'Claude Code', 'claude', true, 'fuzzy'],
  ['cursor', 'Cursor', 'cursor', false, 'none'],
  ['trae', 'Trae', 'traecn', false, 'none'],
  ['windsurf', 'Windsurf', 'windsurf', false, 'none'],
  ['cline', 'Cline', 'clinepass', false, 'none'],
  ['kilocode', 'Kilo Code', 'kilo', false, 'none'],
  ['antigravity', 'Antigravity', 'antigravity', false, 'none'],
  ['kimi', 'Kimi Code', 'kimi', false, 'none'],
  ['copilot', 'GitHub Copilot', 'copilot', false, 'none'],
  ['gemini', 'Gemini CLI', 'gemini', false, 'none'],
  ['opencode', 'OpenCode', 'opencode', false, 'none'],
  ['droid', 'Factory Droid', 'factory', false, 'none'],
  ['vibe', 'Mistral Vibe', 'mistral', false, 'none'],
  ['hermes', 'Hermes', 'hermes', false, 'none'],
  ['pi', 'Pi', 'pi', false, 'none'],
  ['omp', 'Oh My Pi', 'omp', false, 'none'],
].map(([id, label, iconKey, detected, matchKind]) => ({ id, label, iconKey, detected, matchKind }));

export async function invoke<T>(command: string, args: Record<string, any> = {}): Promise<T> {
  let result: unknown;
  switch (command) {
    case 'get_config': result = config; break;
    case 'set_config':
      if (args.patch?.colorPalette !== undefined && args.patch.colorPalette !== config.colorPalette) {
        sessionStorage.setItem(paletteStorageKey, args.patch.colorPalette);
      }
      config = { ...config, ...args.patch };
      if (args.patch?.overviewTab) publishDemoPeriod();
      result = config; break;
    case 'cached_usage': case 'fetch_usage':
      // No network in the demo: answer immediately so the first paint is
      // instant instead of waiting on a simulated round-trip.
      result = snapshots; break;
    case 'refresh_provider': result = snapshots.find(s => s.id === args.providerId); break;
    case 'fetch_spend': result = spend; break;
    case 'fetch_spend_history': {
      const rangeDays = args.rangeDays ?? 365;
      const rows = daily.slice(0, rangeDays * spendSources.length);
      result = spendSources.map(({ id, models }) => {
        const days = rows.filter(row => row.id === id && row.tokens > 0);
        const history = models.map((model, i) => ({
          ...model,
          cost: round2(days.reduce((sum, row) => sum + row.models[i].cost, 0)),
          tokens: days.reduce((sum, row) => sum + row.models[i].tokens, 0),
        }));
        return { id, ...tokenWindow(history, 1), active_days: days.length };
      });
      break;
    }
    case 'fetch_spend_daily': result = daily; break;
    case 'read_magpie_routing': result = args.cursor
      ? { ...demoRouting(), cursor: args.cursor, reset: false, routes: [], groups: null }
      : demoRouting(); break;
    case 'fetch_modeldial_quota': result = {
      demo: true, published: '2026-12-04', source: 'ModelDial', source_url: 'https://modeldial.com/subscriptions',
      plans: {
        'Claude · Pro': { five_hour: { low: 80_000_000, high: 120_000_000, samples: 2 }, weekly: { low: 650_000_000, high: 950_000_000, samples: 2 }, monthly: null },
        'Kimi CN · Plus': { five_hour: { low: 17_000_000, high: 36_000_000, samples: 2 }, weekly: null, monthly: { low: 210_000_000, high: 450_000_000, samples: 2 } },
        'MiniMax · CN Go · MiniMax M4': { five_hour: null, weekly: { low: 40_000_000, high: 40_000_000, samples: 1 }, monthly: null },
        'MiniMax · CN Go · MiniMax M3.1 Flash': { five_hour: { low: 20_000_000, high: 20_000_000, samples: 1 }, weekly: { low: 200_000_000, high: 200_000_000, samples: 1 }, monthly: null },
      },
    }; break;
    case 'fetch_modeldial_radar': result = {
      demo: true,
      overview: {
        published: '2026-12-04T03:00:00Z', policy: 'pane-demo',
        axes: [['backend', 30], ['frontend', 15], ['knowledge', 25], ['aesthetic', 15], ['maintainability', 15]],
        entries: [
          { model: 'gpt-6.1-sol', name: 'GPT-6.1 Sol', effort: 'high', route: 'Sample route A', scores: [78, 80, 85, 70, 76], overall: 79, backendMs: 122000, backendMsEstimated: false, backendUsd: 0.14 },
          { model: 'gpt-6.1-sol', name: 'GPT-6.1 Sol', effort: 'max', route: 'Sample route B', scores: [84, 82, 85, 76, 79], overall: 82, backendMs: 187000, backendMsEstimated: false, backendUsd: 0.22 },
        ],
      },
      changes: {
        current: '2026-12-04T03:00:00Z', baseline: '2026-12-03T03:00:00Z', comparable: true, costComparable: false,
        entries: [{ model: 'gpt-6.1-sol', route: 'Sample route B', effort: 'max', status: 'continued', score: 2, rank: null, elapsedMs: -25000, usd: null }],
      },
    }; break;
    case 'fetch_rtk_savings': result = demoRtkSavings; break;
    case 'rtk_update_status': result = { installed: '1.3.0', latest: '1.3.0', canUpdate: false, channel: null, error: null }; break;
    case 'rtk_integration_targets': result = demoRtkTargets; break;
    case 'install_rtk': case 'install_rtk_integration': result = null; break;
    case 'fetch_credit_history': result = Object.fromEntries(['qodercn', 'traecn'].map((id, i) => [id, Array.from({length:30}, (_,day) => day < 3 ? null : (day * 31 + i * 17) % 300)])); break;
    case 'font_pack_list': result = []; break;
    case 'reset_wake_settings': result = wakeSettings; break;
    case 'reset_wake_status': result = []; break;
    case 'reset_wake_set': wakeSettings = { ...wakeSettings, ...args.settings }; result = null; break;
    case 'replay_tour':
      if (params.get('settings') === '1' && parent !== window) parent.postMessage({ type: 'pane-demo', action: 'tour-replay' }, location.origin);
      else emitDemo('tour-replay', null);
      result = null; break;
    case 'system_ui_locale': result = locale; break;
    case 'get_autostart': result = false; break;
    case 'get_boot_id': result = 1; break;
    case 'check_update':
    case 'update_progress': result = null; break;
    case 'list_system_fonts': result = ['Segoe UI', 'Arial', 'MV Boli']; break;
    case 'account_list': result = args.provider === 'clinepass'
      ? Object.entries(POOL_NOTES).map(([id, note]) => ({ id, label: note, maskedKey: `sk-…${id.slice(-4)}`, baseUrl: null }))
      : args.provider === 'opendesign' ? designAccounts : []; break;
    case 'archived_accounts': case 'onenewapi_list_sites': case 'auth_center_list': result = []; break;
    // Key vault: a real in-memory list so add / remove / note / copy flows
    // actually respond to clicks in the demo.
    case 'keyvault_status': result = { has_password: false, unlocked: true, count: vaultRows.length }; break;
    case 'keyvault_unlock': case 'keyvault_set_password': result = { has_password: false, unlocked: true, count: vaultRows.length }; break;
    case 'keyvault_lock': result = { has_password: false, unlocked: true, count: vaultRows.length }; break;
    case 'keyvault_list': result = vaultRows.map(r => ({ ...r })); break;
    case 'keyvault_add': {
      vaultRows.push({ id: `kv-${Date.now()}`, service: String(args.service ?? ''), label: String(args.label ?? ''), masked: maskDemo(args.key), note: String(args.note ?? '') });
      result = vaultRows.map(r => ({ ...r })); break;
    }
    case 'keyvault_remove': vaultRows = vaultRows.filter(r => r.id !== args.id); result = vaultRows.map(r => ({ ...r })); break;
    case 'keyvault_set_note': { const row = vaultRows.find(r => r.id === args.id); if (row) row.note = String(args.note ?? ''); result = vaultRows.map(r => ({ ...r })); break; }
    case 'keyvault_rename': { const row = vaultRows.find(r => r.id === args.id); if (row) row.label = String(args.label ?? '').trim(); result = vaultRows.map(r => ({ ...r })); break; }
    case 'keyvault_copy': case 'keyvault_reveal': result = 'sk-demo-0000000000000000000000000000'; break;
    case 'test_provider': result = 'ok:0'; break;
    case 'test_api_key': case 'stepfun_plan_test': result = { ok: true, metrics: 2, message: '连接成功 · 2 个指标' }; break;
    case 'get_credential_status': result = { source: 'demo', hasKey: false }; break;
    case 'get_base_url': result = null; break;
    case 'open_panel_window':
      if (params.get('settings') !== '1') {
        parent.postMessage({ type: 'pane-demo', action: 'settings' }, location.origin);
      }
      result = null; break;
    case 'close_panel_window': document.body.classList.remove('settings-open'); result = null; break;
    case 'open_link': {
      const url = new URL(args.url);
      if (url.protocol !== 'https:') throw new Error('Only HTTPS links are available.');
      window.open(url.href, '_blank', 'noopener,noreferrer'); result = null; break;
    }
    case 'hide_popover':
      if (keyboardDemoEnabled) parent.postMessage({ type: 'pane-demo-hide' }, location.origin);
      result = null; break;
    case 'sync_tray_surfaces': case 'set_window_form': case 'set_popover_scale': case 'popover_ui_ready': result = null; break;
    default: throw new Error(nativeOnly());
  }
  return copy(result) as T;
}
export async function listen<T>(event: string, handler: (event: { payload: T }) => void) {
  const callback = (payload: unknown) => handler({ payload: payload as T });
  const callbacks = demoListeners.get(event) ?? new Set();
  callbacks.add(callback); demoListeners.set(event, callbacks);
  return () => { callbacks.delete(callback); };
}
export async function emit<T>(event: string, payload?: T) {
  emitDemo(event, payload);
}
export async function getVersion() { return version; }
// The only caller is the panel-form reset-size button, which looks up the
// "main" window. The web demo has no window manager, so there is nothing to
// resize and the lookup resolves to null.
export const WebviewWindow = {
  getByLabel: async (_label: string): Promise<null> => null,
};
// The desktop settings surface is the "panel" window: the same bundle with
// label=panel renders the large settings panel (IS_PANEL_FORM branch).
export function getCurrentWebviewWindow() {
  return {
    label: params.get('settings') === '1' ? 'panel' : 'main',
    isVisible: async () => true,
    // The desktop app pins WebView2's native chrome (select popups, scrollbars)
    // to its own theme. The demo has no native chrome, but the call must still
    // resolve — a missing method aborts the app's boot at "Starting…".
    setTheme: async (_theme?: string | null) => {},
    // Window-manager calls the real app makes. The browser has no native
    // window to pin, move or resize; every call must resolve so boot and the
    // settings/screenshot interactions keep working.
    setAlwaysOnTop: async (_on: boolean) => {},
    outerPosition: async () => ({ x: 0, y: 0 }),
    center: async () => {},
    startDragging: async () => {},
    startResizeDragging: async (_direction: string) => {},
    innerSize: async () => ({ width: 450, height: 640 }),
    scaleFactor: async () => 1,
    setSize: async (_size: unknown) => {},
    onFocusChanged: async (_handler: unknown) => () => {},
    onResized: async (_handler: unknown) => () => {},
    onMoved: async (_handler: unknown) => () => {},
    onCloseRequested: async (_handler: unknown) => () => {},
  };
}

function publishDemoPeriod() {
  if (params.get('settings') !== '1') parent.postMessage({ type: 'pane-demo-period', period: config.overviewTab }, location.origin);
}

function closeCustomizeDrawer() {
  document.querySelector('[data-customize-close]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
}

// Alt+2 is a native global shortcut in Pane. The web demo forwards it to
// its host; Shift is left to the real frontend's press/release handler.
window.addEventListener('keydown', event => {
  if (!keyboardDemoEnabled || event.repeat || !event.altKey || event.ctrlKey || event.metaKey || event.code !== 'Digit2') return;
  event.preventDefault();
  event.stopImmediatePropagation();
  parent.postMessage({ type: 'pane-demo-toggle' }, location.origin);
}, true);

window.addEventListener('message', event => {
  if (event.source !== parent || event.origin !== location.origin || event.data?.type !== 'pane-demo') return;
  const action = event.data.action;
  if (action === 'tour-replay') emitDemo('tour-replay', null);
  if (action === 'keyboard-demo') { keyboardDemoEnabled = event.data.enabled === true; publishDemoPeriod(); }
  if (action === 'cycle-period') {
    const periods = ['5h', 'week', 'month'];
    const next = periods[(periods.indexOf(config.overviewTab) + 1) % periods.length];
    document.querySelector<HTMLElement>(`[data-overview-tab="${next}"]`)?.click();
    document.querySelector('.content')?.scrollTo({ top: 0, behavior: 'auto' });
  }
  if (action === 'settings') document.body.classList.add('settings-open');
  if (action === 'overview') {
    document.body.classList.remove('settings-open');
    document.querySelector('#settings-close')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    document.querySelector('[data-spend-detail-close]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    closeCustomizeDrawer();
    document.querySelector('.content')?.scrollTo({ top: 0, behavior: 'auto' });
  }
  if (action === 'spend') {
    document.body.classList.remove('settings-open');
    closeCustomizeDrawer();
    document.querySelector('[data-spend-details]')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  }
  if (action === 'refresh') document.querySelector('#refresh')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  if (action === 'theme') document.querySelector('#theme-btn')?.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  if (action === 'cycle-category') {
    const cats = ['coding', 'mcp'];
    const active = document.querySelector<HTMLElement>('[data-overview-cat].active')?.dataset.overviewCat || 'coding';
    const next = cats[(cats.indexOf(active) + 1) % cats.length];
    const btn = document.querySelector<HTMLElement>(`[data-overview-cat="${next}"]`);
    btn?.click();
    if (btn) parent.postMessage({ type: 'pane-demo-category', category: next, label: btn.textContent?.trim() || next }, location.origin);
  }
  if (action === 'customize') document.querySelector<HTMLElement>('#customize-btn')?.click();
  // T (expiring list) is keyboard-only in the app; replay it inside the demo.
  if (action === 'expiring') window.dispatchEvent(new KeyboardEvent('keydown', { key: 't', code: 'KeyT', bubbles: true }));
});

// A settings=1 query renders the standalone panel-form settings window,
// mirroring the desktop app's dedicated settings window (975×677 CSS).
// No body.settings-open: the IS_PANEL_FORM branch owns the whole page.

function collectAnnotationAnchors() {
  const anchor = (selector: string) => {
    const element = document.querySelector(selector);
    if (!element) return null;
    const rect = element.getBoundingClientRect();
    return { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
  };
  return {
    anchors: {
      sample: anchor('.donut-wrap'), categories: anchor('[data-overview-cat="coding"]') || anchor('button.tab'),
      periods: anchor('[data-overview-tab="5h"]') || anchor('.overview-tabs'),
      left: anchor('#side-zone'), right: anchor('#side-zone-right'),
      spend: anchor('.total-spend .legend-row') || anchor('.total-spend svg'),
      accounts: anchor('[data-provider="clinepass"] .provider-account-badge') || anchor('[data-provider="clinepass"]'),
      pool: anchor('[data-provider="clinepass"] .provider-account-badge') || anchor('[data-provider="clinepass"]'),
      groups: anchor('.card-group-head') || anchor('.category-head'),
      settings: anchor('#side-zone') || anchor('.panel-head'),
      refresh: anchor('#status') || anchor('.panel-foot') || anchor('footer'),
      status: anchor('#status') || anchor('.panel-foot') || anchor('footer'),
    },
    height: innerHeight, width: innerWidth, settings: document.body.classList.contains('settings-open'),
  };
}
// Publish anchors on a change-gated rAF loop instead of a zoo of scroll /
// resize / mutation listeners: every scroll, entry animation and re-render
// is picked up next frame, and quiet frames cost one getBoundingClientRect
// round per anchor and a string compare.
window.addEventListener('DOMContentLoaded', () => {
  installDemoGuide();
  parent.postMessage({ type: 'pane-demo-ready' }, location.origin);
  let lastSignature = '';
  const tick = () => {
    const snapshot = collectAnnotationAnchors();
    const signature = JSON.stringify(snapshot);
    if (signature !== lastSignature) {
      lastSignature = signature;
      parent.postMessage({ type: 'pane-demo-anchors', ...snapshot }, location.origin);
    }
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
});
