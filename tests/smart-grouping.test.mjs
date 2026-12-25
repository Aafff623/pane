import test from 'node:test';
import assert from 'node:assert/strict';
import { providerCatalog } from '../src/providerCatalog.ts';
import { setActiveLocale, t } from '../src/i18n.ts';
import {
  FAMILY_CATEGORIES,
  SMART_CATEGORY_NAME_KEYS,
  SMART_GROUP_CATEGORIES,
  SMART_GROUPING_FAMILY_IDS,
  applySmartGroupingLayout,
  buildAiSmartGroupingPreview,
  buildOfflineSmartGroupingPreview,
  buildSmartGroupingCards,
  normalizeSmartGroupingBaseUrl,
  normalizeSmartGroupingConfig,
  normalizeSmartGroupingModel,
  openSmartGroupingSession,
  smartGroupingConfigReady,
  smartGroupingRequestCards,
  smartGroupingSessionAiFailure,
  smartGroupingSessionAiLoading,
  smartGroupingSessionAiResult,
  smartGroupingSessionApply,
  smartGroupingSessionDrafts,
  smartGroupingSessionSetOfflineName,
  smartGroupingSessionShowOffline,
  validateAiGroupingResponse,
} from '../src/smartGrouping.ts';

const baseLayout = () => ({
  providerOrder: [],
  providers: {
    claude: { metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false, group: 'manual1', note: 'keep me' },
    codex: { metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false, group: 'keep2' },
  },
  groups: [
    { id: 'manual1', name: '常用' },
    { id: 'keep2', name: 'AI 订阅' },
  ],
  overviewCollapsed: false,
});

const boardFamilies = [
  { family: 'claude', accountCount: 2 },
  { family: 'codex' },
  { family: 'openai-api' },
  { family: 'deepseek' },
  { family: 'tavily' },
  { family: 'ollama' },
];

test('offline knowledge base classifies every Pane catalog family into one of three categories', () => {
  const catalogIds = providerCatalog.map(entry => entry.familyId);
  assert.equal(catalogIds.length, 83);
  assert.equal(SMART_GROUPING_FAMILY_IDS.size, catalogIds.length);
  assert.deepEqual([...SMART_GROUPING_FAMILY_IDS].sort(), [...catalogIds].sort());
  for (const family of catalogIds) {
    assert.ok(SMART_GROUP_CATEGORIES.includes(FAMILY_CATEGORIES[family]), `${family} must be classified`);
  }
  for (const [family, expected] of Object.entries({
    claude: 'subscription',
    codex: 'subscription',
    antigravity: 'subscription',
    cursor: 'subscription',
    copilot: 'subscription',
    opencode: 'subscription',
    'openai-api': 'api',
    deepseek: 'api',
    moonshot: 'api',
    groq: 'api',
    openrouter: 'api',
    volcengine: 'api',
    onenewapi: 'api',
    clawsgo: 'api',
    tokenrhythm: 'api',
    tavily: 'tool',
    firecrawl: 'tool',
    brave: 'tool',
    bocha: 'tool',
    giphy: 'tool',
    deepl: 'tool',
    bibigpt: 'tool',
    shandianshuo: 'tool',
    ollama: 'tool',
  })) {
    assert.equal(FAMILY_CATEGORIES[family], expected, family);
  }
  // Every category offers the three selectable built-in names.
  for (const category of SMART_GROUP_CATEGORIES) {
    assert.equal(SMART_CATEGORY_NAME_KEYS[category].length, 3);
  }
  // Every key used by the module exists in all three i18n dictionaries.
  const keys = [
    ...Object.values(SMART_CATEGORY_NAME_KEYS).flat(),
    ...SMART_GROUP_CATEGORIES.map(category => `smartGrouping.category.${category}`),
    ...['open', 'openHint', 'title', 'offline', 'aiButton', 'aiHint', 'aiNeedsConfig', 'openSettings', 'loading', 'apply', 'applied', 'preserved', 'preservedHint', 'unassigned', 'unassignedHint', 'noneUngrouped', 'groupName', 'fallbackOffline'].map(name => `smartGrouping.${name}`),
    ...['invalidJson', 'invalidShape', 'groupCount', 'emptyName', 'nameTooLong', 'duplicateName', 'emptyFamilies', 'unknownFamily', 'duplicateFamily', 'emptyResult', 'request'].map(name => `smartGrouping.error.${name}`),
    ...['smartGrouping', 'smartGroupingHint', 'smartGroupingBaseUrl', 'smartGroupingModel', 'smartGroupingKey', 'smartGroupingKeySet', 'smartGroupingKeyUnset', 'smartGroupingSaveConfig', 'smartGroupingSaveKey', 'smartGroupingClearKey', 'smartGroupingTest', 'smartGroupingTesting', 'smartGroupingTestOk', 'smartGroupingSaved', 'smartGroupingKeySaved', 'smartGroupingKeyCleared', 'smartGroupingKeyEmpty', 'smartGroupingInvalidUrl', 'smartGroupingInvalidModel'].map(name => `settings.${name}`),
  ];
  for (const locale of ['en', 'zh', 'ru']) {
    setActiveLocale(locale);
    for (const key of keys) {
      assert.notEqual(t(key), key, `${locale} is missing ${key}`);
    }
  }
  setActiveLocale('en');
});

test('offline preview groups only ungrouped cards and keeps manual groups untouched', () => {
  setActiveLocale('zh');
  const cards = buildSmartGroupingCards(boardFamilies, baseLayout());
  const preview = buildOfflineSmartGroupingPreview(cards, t);
  assert.deepEqual(preview.groups.map(group => group.name), ['API 平台', '工具']);
  assert.deepEqual(preview.groups.map(group => group.families), [
    ['openai-api', 'deepseek'],
    ['tavily', 'ollama'],
  ]);
  assert.deepEqual(preview.preserved.map(card => card.family), ['claude', 'codex']);
  assert.equal(preview.preserved[0].groupName, '常用');
  assert.deepEqual(preview.unassigned, []);
  // Pending subscription cards form the third group with its built-in names.
  const withPendingSubscription = buildSmartGroupingCards(
    [...boardFamilies, { family: 'antigravity', accountCount: 2 }],
    baseLayout(),
  );
  const full = buildOfflineSmartGroupingPreview(withPendingSubscription, t);
  assert.deepEqual(full.groups.map(group => group.name), ['AI 订阅', 'API 平台', '工具']);
  assert.deepEqual(full.groups.map(group => group.families), [
    ['antigravity'],
    ['openai-api', 'deepseek'],
    ['tavily', 'ollama'],
  ]);
  assert.deepEqual(full.preserved.map(card => card.family), ['claude', 'codex']);
  assert.equal(full.preserved[0].groupName, '常用');
  assert.deepEqual(full.unassigned, []);
  // Group name options come from the built-in names, default first.
  assert.deepEqual(full.groups[0].nameOptions, ['AI 订阅', '平台订阅', '编程订阅']);
  assert.deepEqual(full.groups[1].nameOptions, ['API 平台', '模型厂商', '按量 API']);
  assert.deepEqual(full.groups[2].nameOptions, ['工具', 'MCP 与工具', '效率工具']);
  setActiveLocale('en');
});

test('switching a built-in group name updates the offline preview and the applied draft', () => {
  const layout = baseLayout();
  const cards = buildSmartGroupingCards(
    [...boardFamilies, { family: 'antigravity' }],
    layout,
  );
  let session = openSmartGroupingSession(cards, t);
  const subscriptionKey = session.preview.groups.find(group => group.key === 'offline:subscription').key;
  session = smartGroupingSessionSetOfflineName(session, subscriptionKey, '平台订阅');
  assert.equal(session.preview.groups[0].name, '平台订阅');
  assert.equal(session.offlinePreview.groups[0].name, '平台订阅');
  const drafts = smartGroupingSessionDrafts(session);
  assert.equal(drafts[0].name, '平台订阅');
  const result = smartGroupingSessionApply(session, layout);
  assert.equal(result.layout.groups.find(group => group.id === result.layout.providers.antigravity.group).name, '平台订阅');
});

test('applying offline groups preserves existing manual groups and reuses same-name groups', () => {
  setActiveLocale('zh');
  const layout = baseLayout();
  const original = JSON.stringify(layout);
  const cards = buildSmartGroupingCards(
    [...boardFamilies, { family: 'antigravity', accountCount: 2 }],
    layout,
  );
  const session = openSmartGroupingSession(cards, t);
  const result = smartGroupingSessionApply(session, layout);
  assert.ok(result);
  assert.equal(JSON.stringify(layout), original, 'input layout must not be mutated');
  // Existing groups are never renamed or deleted.
  assert.equal(result.layout.groups[0].id, 'manual1');
  assert.equal(result.layout.groups[0].name, '常用');
  assert.equal(result.layout.groups[1].id, 'keep2');
  assert.equal(result.layout.groups[1].name, 'AI 订阅');
  assert.equal(result.layout.groups.length, 4);
  // The subscription group reused the existing "AI 订阅" group instead of duplicating it.
  assert.deepEqual(result.reusedGroups, ['keep2']);
  assert.equal(result.layout.providers.antigravity.group, 'keep2');
  assert.equal(result.createdGroups.length, 2);
  // Existing grouped cards keep their exact group and extra fields.
  assert.equal(result.layout.providers.claude.group, 'manual1');
  assert.equal(result.layout.providers.claude.note, 'keep me');
  assert.equal(result.layout.providers.codex.group, 'keep2');
  assert.ok(!result.skippedFamilies.includes('claude'));
  // Only ungrouped cards were assigned; new provider skeletons are complete.
  const apiGroup = result.layout.groups.find(group => group.name === 'API 平台');
  const toolGroup = result.layout.groups.find(group => group.name === '工具');
  assert.equal(result.layout.providers['openai-api'].group, apiGroup.id);
  assert.equal(result.layout.providers.deepseek.group, apiGroup.id);
  assert.equal(result.layout.providers.tavily.group, toolGroup.id);
  assert.equal(result.layout.providers.ollama.group, toolGroup.id);
  assert.deepEqual(result.layout.providers['openai-api'], {
    metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false, group: apiGroup.id,
  });
  assert.deepEqual(result.assignedFamilies, ['antigravity', 'openai-api', 'deepseek', 'tavily', 'ollama']);
  assert.deepEqual(result.skippedFamilies, []);
  // Applying again changes nothing: already grouped cards are skipped.
  const second = applySmartGroupingLayout(result.layout, smartGroupingSessionDrafts(session));
  assert.deepEqual(second.assignedFamilies, []);
  assert.deepEqual(second.createdGroups, []);
  setActiveLocale('en');
});

test('apply skips families that already have a group and uses the first draft when families repeat', () => {
  const layout = {
    providerOrder: [],
    providers: {
      claude: { metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false, group: 'manual' },
    },
    groups: [{ id: 'manual', name: 'Manual' }],
  };
  const result = applySmartGroupingLayout(layout, [
    { name: 'One', families: ['claude', 'codex'] },
    { name: 'Two', families: ['codex', 'openai-api'] },
  ]);
  assert.equal(result.layout.providers.claude.group, 'manual');
  assert.equal(result.layout.providers.codex.group, result.layout.groups.find(group => group.name === 'One').id);
  assert.equal(result.layout.providers['openai-api'].group, result.layout.groups.find(group => group.name === 'Two').id);
  assert.deepEqual(result.skippedFamilies, ['claude', 'codex']);
  assert.equal(result.layout.groups.length, 3);
  // A draft whose families are all already grouped must not create an empty group.
  const empty = applySmartGroupingLayout(layout, [{ name: 'Empty', families: ['claude'] }]);
  assert.deepEqual(empty.createdGroups, []);
  assert.deepEqual(empty.assignedFamilies, []);
  assert.deepEqual(empty.skippedFamilies, ['claude']);
  assert.deepEqual(empty.layout.groups, layout.groups);
});

test('smart grouping endpoint config validates URL, model, and readiness', () => {
  assert.equal(normalizeSmartGroupingBaseUrl('https://api.example.com/v1/'), 'https://api.example.com/v1');
  assert.equal(normalizeSmartGroupingBaseUrl(' http://127.0.0.1:8080/v1/ '), 'http://127.0.0.1:8080/v1');
  assert.equal(normalizeSmartGroupingBaseUrl('http://localhost:11434/v1'), 'http://localhost:11434/v1');
  assert.equal(normalizeSmartGroupingBaseUrl('http://api.example.com/v1'), null);
  assert.equal(normalizeSmartGroupingBaseUrl('https://user:pass@api.example.com/v1'), null);
  assert.equal(normalizeSmartGroupingBaseUrl('https://api.example.com/v1?key=1'), null);
  assert.equal(normalizeSmartGroupingBaseUrl('https://api.example.com/v1#x'), null);
  assert.equal(normalizeSmartGroupingBaseUrl('ftp://api.example.com/v1'), null);
  assert.equal(normalizeSmartGroupingBaseUrl(''), null);
  assert.equal(normalizeSmartGroupingBaseUrl('https://api.example.com/v1/' + 'a'.repeat(500)), null);
  assert.equal(normalizeSmartGroupingModel('  gpt-4o-mini  '), 'gpt-4o-mini');
  assert.equal(normalizeSmartGroupingModel(''), null);
  assert.equal(normalizeSmartGroupingModel('bad\nmodel'), null);
  assert.equal(normalizeSmartGroupingModel('x'.repeat(121)), null);
  assert.deepEqual(normalizeSmartGroupingConfig({ baseUrl: ' https://x.test/v1 ', model: ' m ' }), {
    baseUrl: 'https://x.test/v1', model: 'm',
  });
  assert.deepEqual(normalizeSmartGroupingConfig(null), { baseUrl: '', model: '' });
  assert.equal(smartGroupingConfigReady({ baseUrl: 'https://api.example.com/v1', model: 'gpt-4o-mini' }), true);
  assert.equal(smartGroupingConfigReady({ baseUrl: 'http://api.example.com/v1', model: 'gpt-4o-mini' }), false);
  assert.equal(smartGroupingConfigReady({ baseUrl: 'https://api.example.com/v1', model: '' }), false);
});

test('AI request payload contains only catalog names, families, category hints and account counts', () => {
  const cards = [
    {
      family: 'claude', name: 'user@example.com sk-secret $99 /home/alice quota', category: 'subscription',
      accountCount: 3, grouped: false, groupId: undefined, groupName: undefined,
      email: 'user@example.com', apiKey: 'sk-secret', quota: 99, path: '/home/alice',
    },
    {
      family: 'openai-api', name: 'OpenAI API', category: 'api', accountCount: 1, grouped: false,
    },
    {
      family: 'codex', name: 'Codex', category: 'subscription', accountCount: 2, grouped: true,
      groupId: 'g1', groupName: 'Custom',
    },
  ];
  const payload = smartGroupingRequestCards(cards);
  assert.deepEqual(payload, [
    { family: 'claude', name: 'Claude', hint: 'ai_subscription', accountCount: 3 },
    { family: 'openai-api', name: 'OpenAI API', hint: 'api_platform' },
  ]);
  const raw = JSON.stringify(payload);
  for (const forbidden of ['@', 'sk-secret', '$99', '/home', 'quota', 'email', 'apiKey', 'codex', 'Custom']) {
    assert.ok(!raw.includes(forbidden), `payload leaked ${forbidden}: ${raw}`);
  }
});

test('AI response validation accepts strict JSON and rejects every invalid shape', () => {
  const allowed = SMART_GROUPING_FAMILY_IDS;
  const valid = validateAiGroupingResponse(
    JSON.stringify({ groups: [{ name: 'Coding', families: ['claude', 'codex'] }, { name: 'Tools', families: ['tavily'] }] }),
    allowed,
  );
  assert.equal(valid.ok, true);
  assert.deepEqual(valid.groups, [
    { name: 'Coding', families: ['claude', 'codex'] },
    { name: 'Tools', families: ['tavily'] },
  ]);
  const fenced = validateAiGroupingResponse(
    '```json\n{"groups":[{"name":"A","families":["claude"]},{"name":"B","families":["tavily"]}]}\n```',
    allowed,
  );
  assert.equal(fenced.ok, false);
  assert.equal(fenced.code, 'invalidJson');
  const cases = [
    ['not json', 'invalidJson'],
    ['[]', 'invalidShape'],
    ['{"groups":"x"}', 'invalidShape'],
    ['{"groups":[{"name":"Only","families":["claude"]}]}', 'groupCount'],
    [JSON.stringify({ groups: Array.from({ length: 7 }, (_, i) => ({ name: `G${i}`, families: ['claude'] })) }), 'groupCount'],
    [JSON.stringify({ groups: [{ name: ' ', families: ['claude'] }, { name: 'B', families: ['tavily'] }] }), 'emptyName'],
    [JSON.stringify({ groups: [{ name: 'x'.repeat(25), families: ['claude'] }, { name: 'B', families: ['tavily'] }] }), 'nameTooLong'],
    [JSON.stringify({ groups: [{ name: 'Same', families: ['claude'] }, { name: 'same', families: ['tavily'] }] }), 'duplicateName'],
    [JSON.stringify({ groups: [{ name: 'A', families: [] }, { name: 'B', families: ['tavily'] }] }), 'emptyFamilies'],
    [JSON.stringify({ groups: [{ name: 'A', families: ['not-real'] }, { name: 'B', families: ['tavily'] }] }), 'unknownFamily'],
    [JSON.stringify({ groups: [{ name: 'A', families: ['claude'] }, { name: 'B', families: ['claude'] }] }), 'duplicateFamily'],
  ];
  for (const [raw, code] of cases) {
    const result = validateAiGroupingResponse(raw, allowed);
    assert.equal(result.ok, false, raw);
    assert.equal(result.code, code, raw);
  }
});

test('AI preview becomes a normal preview that only assigns ungrouped cards', () => {
  const layout = baseLayout();
  const cards = buildSmartGroupingCards(
    [...boardFamilies, { family: 'antigravity' }],
    layout,
  );
  const preview = buildAiSmartGroupingPreview([
    { name: 'AI Coding', families: ['claude', 'antigravity', 'openai-api'] },
    { name: 'Utilities', families: ['tavily'] },
  ], cards);
  assert.equal(preview.source, 'ai');
  assert.deepEqual(preview.groups.map(group => group.name), ['AI Coding', 'Utilities']);
  // Already-grouped claude is filtered out of the AI group and shown as preserved.
  assert.deepEqual(preview.groups[0].families, ['antigravity', 'openai-api']);
  assert.deepEqual(preview.groups[1].families, ['tavily']);
  assert.deepEqual(preview.preserved.map(card => card.family), ['claude', 'codex']);
  assert.deepEqual(preview.unassigned.map(card => card.family), ['deepseek', 'ollama']);
  const result = applySmartGroupingLayout(layout, preview.groups.map(group => ({ name: group.name, families: group.families })));
  assert.equal(result.layout.providers.claude.group, 'manual1');
  assert.equal(result.layout.providers.antigravity.group, result.layout.groups.find(group => group.name === 'AI Coding').id);
  assert.equal(result.layout.providers.deepseek?.group, undefined);
  assert.equal(result.layout.providers.ollama?.group, undefined);
});

test('online session transitions: loading, error fallback to offline, success, retry, apply', () => {
  const layout = baseLayout();
  const cards = buildSmartGroupingCards(
    [...boardFamilies, { family: 'antigravity' }],
    layout,
  );
  const initial = openSmartGroupingSession(cards, t);
  assert.equal(initial.mode, 'offline');
  assert.equal(initial.stage, 'preview');
  const loading = smartGroupingSessionAiLoading(initial);
  assert.equal(loading.stage, 'loading');
  assert.equal(smartGroupingSessionApply(loading, layout), null, 'loading session cannot apply');

  const invalid = smartGroupingSessionAiResult(loading, '{"groups":[]}', SMART_GROUPING_FAMILY_IDS);
  assert.equal(invalid.mode, 'offline');
  assert.equal(invalid.stage, 'error');
  assert.equal(invalid.error.code, 'groupCount');
  assert.deepEqual(invalid.preview, initial.offlinePreview);
  assert.ok(smartGroupingSessionApply(invalid, layout), 'fallback preview still applies offline');

  const requestFailure = smartGroupingSessionAiFailure(loading, 'network down');
  assert.equal(requestFailure.mode, 'offline');
  assert.equal(requestFailure.stage, 'error');
  assert.equal(requestFailure.error.code, 'request');
  assert.equal(requestFailure.error.detail, 'network down');

  const raw = JSON.stringify({
    groups: [
      { name: 'Coding tools', families: ['antigravity', 'openai-api'] },
      { name: 'Utilities', families: ['tavily', 'ollama'] },
    ],
  });
  const success = smartGroupingSessionAiResult(loading, raw, SMART_GROUPING_FAMILY_IDS);
  assert.equal(success.mode, 'ai');
  assert.equal(success.stage, 'preview');
  assert.equal(success.error, undefined);
  assert.deepEqual(success.preview.groups.map(group => group.name), ['Coding tools', 'Utilities']);
  const applied = smartGroupingSessionApply(success, layout);
  assert.equal(applied.layout.providers.antigravity.group, applied.layout.groups.find(group => group.name === 'Coding tools').id);
  assert.equal(applied.layout.providers['openai-api'].group, applied.layout.groups.find(group => group.name === 'Coding tools').id);
  assert.equal(applied.layout.providers.claude.group, 'manual1');
  assert.equal(applied.layout.providers.codex.group, 'keep2');

  // Switching back to offline after an AI result restores the offline preview with chosen names.
  let switched = smartGroupingSessionSetOfflineName(initial, 'offline:tool', '效率工具');
  switched = smartGroupingSessionAiResult(smartGroupingSessionAiLoading(switched), raw, SMART_GROUPING_FAMILY_IDS);
  assert.equal(switched.mode, 'ai');
  const back = smartGroupingSessionShowOffline(switched);
  assert.equal(back.mode, 'offline');
  assert.equal(back.stage, 'preview');
  assert.equal(back.error, undefined);
  assert.equal(back.preview.groups.find(group => group.key === 'offline:tool').name, '效率工具');
});

test('AI result with only already-grouped families falls back to offline with emptyResult', () => {
  const layout = baseLayout();
  const cards = buildSmartGroupingCards(boardFamilies, layout);
  const loading = smartGroupingSessionAiLoading(openSmartGroupingSession(cards, t));
  const raw = JSON.stringify({
    groups: [
      { name: 'A', families: ['claude'] },
      { name: 'B', families: ['codex'] },
    ],
  });
  const result = smartGroupingSessionAiResult(loading, raw, SMART_GROUPING_FAMILY_IDS);
  assert.equal(result.stage, 'error');
  assert.equal(result.error.code, 'emptyResult');
  assert.equal(result.mode, 'offline');
});
