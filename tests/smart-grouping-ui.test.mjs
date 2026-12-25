import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
import { setActiveLocale, t } from '../src/i18n.ts';
import {
  SMART_GROUPING_FAMILY_IDS,
  buildSmartGroupingCards,
  normalizeSmartGroupingConfig,
  openSmartGroupingSession,
  smartGroupingRequestCards,
  smartGroupingSessionAiFailure,
  smartGroupingSessionAiLoading,
  smartGroupingSessionAiResult,
  smartGroupingSessionApply,
  smartGroupingSessionSetOfflineName,
  smartGroupingSessionShowOffline,
  smartGroupingConfigReady,
  smartGroupingCategory,
} from '../src/smartGrouping.ts';

const mainSource = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
const source = ts.createSourceFile('main.ts', mainSource, ts.ScriptTarget.Latest, true);

const DIALOG_FUNCTIONS = [
  'smartGroupingBoardFamilies',
  'smartGroupingErrorText',
  'smartGroupingCardLabel',
  'smartGroupingCardChips',
  'renderSmartGroupingDialog',
  'openSmartGroupingDialog',
  'runSmartGroupingAi',
  'applySmartGroupingDialog',
];

function loadDialogContext(bindings) {
  const functions = source.statements.filter(node =>
    ts.isFunctionDeclaration(node) && node.body && DIALOG_FUNCTIONS.includes(node.name?.text),
  );
  assert.equal(functions.length, DIALOG_FUNCTIONS.length);
  const context = vm.createContext({
    SMART_GROUPING_FAMILY_IDS,
    buildSmartGroupingCards,
    normalizeSmartGroupingConfig,
    openSmartGroupingSession,
    smartGroupingCategory,
    smartGroupingConfigReady,
    smartGroupingRequestCards,
    smartGroupingSessionAiFailure,
    smartGroupingSessionAiLoading,
    smartGroupingSessionAiResult,
    smartGroupingSessionApply,
    smartGroupingSessionSetOfflineName,
    smartGroupingSessionShowOffline,
    t,
    escapeHtml: value => String(value).replace(/[&<>"']/g, ch => ({
      '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
    }[ch])),
    uiIcon: name => `<svg aria-hidden="true">${name}</svg>`,
    CSS: { escape: value => value },
    closeGroupMenu: () => {},
    lockBackgroundScroll: () => () => {},
    smartGroupingSession: null,
    smartGroupingDialogHost: null,
    smartGroupingDialogClose: null,
    smartGroupingKeyConfigured: false,
    ...bindings,
  });
  vm.runInContext(
    ts.transpile(functions.map(node => node.getText(source)).join('\n'), { target: ts.ScriptTarget.ES2020 }),
    context,
  );
  return context;
}

function makeDialogHarness(initialConfig, options = {}) {
  const layout = {
    providerOrder: [],
    providers: {
      codex: { metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false, group: 'keep' },
    },
    groups: [{ id: 'keep', name: 'Existing' }],
  };
  const snapshots = [
    { id: 'claude' }, { id: 'codex' }, { id: 'openai-api' }, { id: 'deepseek' }, { id: 'tavily' },
  ];
  setActiveLocale('en');
  const calls = { invoke: [], patch: [], toast: [], render: [], drawer: [] };
  let keyConfigured = options.keyConfigured === true;
  let pendingGenerate = null;
  const config = {
    layout,
    smartGrouping: { baseUrl: 'https://api.example.com/v1', model: 'test-model' },
    ...initialConfig,
  };
  const shells = [];
  let currentHost = null;
  let currentBody = null;
  let currentApply = null;
  let currentFocusSelect = { focus() {} };

  const mountDialogShell = (shellOptions = {}) => {
    const body = { innerHTML: '' };
    const applyBtn = { disabled: false };
    const host = {
      innerHTML: '',
      listeners: new Map(),
      querySelector(selector) {
        if (selector.includes('[data-smart-grouping-body]')) return body;
        if (selector.includes('[data-smart-grouping-apply]')) return applyBtn;
        if (selector.includes('[data-smart-grouping-name=')) return currentFocusSelect;
        if (selector.includes('[data-smart-grouping-close]')) return { focus() {} };
        return null;
      },
      addEventListener(type, fn) { host.listeners.set(type, fn); },
    };
    let closed = false;
    const shell = {
      host,
      opener: null,
      close() {
        if (closed) return;
        closed = true;
        shellOptions.onClose?.();
      },
      focusFirst() {},
    };
    shells.push(shell);
    currentHost = host;
    currentBody = body;
    currentApply = applyBtn;
    return shell;
  };

  const invoke = (command, args = {}) => {
    calls.invoke.push({ command, args });
    if (command === 'smart_grouping_key_status') return Promise.resolve(keyConfigured);
    if (command === 'smart_grouping_generate') {
      return new Promise((resolve, reject) => { pendingGenerate = { resolve, reject, args }; });
    }
    if (command === 'open_panel_window') return Promise.resolve();
    return Promise.reject(new Error(`unexpected command ${command}`));
  };

  const context = loadDialogContext({
    config,
    orderedSnapshots: () => snapshots,
    providerFamily: id => id.split('@')[0],
    accountsCache: new Map([['claude', [{ id: 'claude@a' }, { id: 'claude@b' }]]]),
    mountDialogShell,
    invoke,
    patchConfig: patch => {
      calls.patch.push(patch);
      Object.assign(config, patch);
      return Promise.resolve();
    },
    settingsToast: (message, isError = false) => calls.toast.push({ message, isError }),
    requestRender: () => calls.render.push(1),
    renderDrawerBody: () => calls.drawer.push(1),
  });
  return {
    context,
    config,
    calls,
    shells,
    get body() { return currentBody; },
    get host() { return currentHost; },
    get applyBtn() { return currentApply; },
    get pendingGenerate() { return pendingGenerate; },
    setKeyConfigured(value) { keyConfigured = value; },
    click(attr) {
      const listener = currentHost.listeners.get('click');
      assert.ok(listener, 'dialog click listener mounted');
      listener({
        target: {
          closest(selector) {
            return selector.split(',').some(part => part.trim() === `[${attr}]`) ? {} : null;
          },
        },
      });
    },
    changeGroupName(key, value) {
      const listener = currentHost.listeners.get('change');
      assert.ok(listener, 'dialog change listener mounted');
      const select = { dataset: { smartGroupingName: key }, value };
      currentFocusSelect = { focus() {} };
      listener({
        target: { closest: selector => selector === '[data-smart-grouping-name]' ? select : null },
      });
    },
  };
}

async function flush() {
  await Promise.resolve();
  await Promise.resolve();
  await Promise.resolve();
}

test('ui wiring exposes smart grouping entry points in the overview, customize bar, and settings', () => {
  assert.match(mainSource, /data-overview-smart-grouping/);
  assert.match(mainSource, /smartGroupingEntry[\s\S]*openSmartGroupingDialog\(\)/);
  assert.match(mainSource, /data-smart-grouping-open/);
  assert.match(mainSource, /handleCustomizeClick[\s\S]*data-smart-grouping-open[\s\S]*openSmartGroupingDialog\(\)/);
  assert.match(mainSource, /buildSmartGroupingSettingsSection\(\)/);
  assert.match(mainSource, /st-general-smart-grouping/);
  assert.match(mainSource, /smartGroupingSaveConfig/);
  assert.match(mainSource, /smartGroupingSaveKey/);
  assert.match(mainSource, /smartGroupingClearKey/);
  assert.match(mainSource, /smartGroupingTest/);
  assert.match(mainSource, /smart_grouping_save_key/);
  assert.match(mainSource, /smart_grouping_key_status/);
  assert.match(mainSource, /smart_grouping_test/);
  assert.match(mainSource, /smart_grouping_generate/);
  assert.match(mainSource, /data-smart-grouping-apply/);
  assert.match(mainSource, /data-smart-grouping-cancel/);
  // AI name input never receives the raw key from settings; key input is a password field.
  assert.match(mainSource, /keyInput\.type = "password"/);
  const css = readFileSync(new URL('../src/styles.css', import.meta.url), 'utf8');
  assert.match(css, /\.smart-grouping-overlay\s*\{[\s\S]*position: fixed;[\s\S]*z-index: 96;/);
  assert.match(css, /\.smart-grouping-dialog\s*\{/);
});

test('offline dialog shows preview, supports built-in name switching, applies only on confirm, and cancel persists nothing', async () => {
  const harness = makeDialogHarness({}, { keyConfigured: false });
  harness.context.openSmartGroupingDialog();
  await flush();
  assert.equal(harness.context.smartGroupingSession.mode, 'offline');
  const html = harness.body.innerHTML;
  assert.match(html, /data-smart-grouping-ai[^>]*disabled/);
  assert.match(html, /Add a compatible API base URL/);
  assert.match(html, /data-smart-grouping-name="offline:subscription"/);
  assert.match(html, /data-smart-grouping-name="offline:api"/);
  assert.match(html, /data-smart-grouping-name="offline:tool"/);
  assert.match(html, /data-smart-grouping-preserved/);
  assert.match(html, /Codex/);
  assert.match(html, /data-smart-grouping-group="offline:subscription"[\s\S]*Claude ×2/);
  assert.equal(harness.applyBtn.disabled, false);
  assert.deepEqual(harness.calls.patch, [], 'opening preview must not persist anything');

  // Switching a built-in name changes the preview only, not the layout or config.
  harness.changeGroupName('offline:tool', 'Productivity tools');
  assert.match(harness.body.innerHTML, /Productivity tools/);
  assert.equal(harness.context.smartGroupingSession.preview.groups.find(g => g.key === 'offline:tool').name, 'Productivity tools');
  assert.deepEqual(harness.calls.patch, []);

  // Cancel closes without persisting the layout or the chosen name.
  harness.click('data-smart-grouping-cancel');
  assert.equal(harness.context.smartGroupingSession, null);
  assert.deepEqual(harness.calls.patch, []);
  assert.equal(harness.config.layout.providers.claude, undefined);

  // Reopen resets to defaults, then apply persists through patchConfig.
  harness.context.openSmartGroupingDialog();
  await flush();
  assert.match(harness.body.innerHTML, /data-smart-grouping-name="offline:tool"[\s\S]*?<option value="Tools" selected>/);
  harness.click('data-smart-grouping-apply');
  await flush();
  assert.equal(harness.calls.patch.length, 1);
  assert.ok(harness.calls.patch[0].layout);
  assert.equal(harness.calls.patch[0].layout.providers.codex.group, 'keep');
  const subscription = harness.calls.patch[0].layout.groups.find(group => group.name === 'AI subscriptions');
  const api = harness.calls.patch[0].layout.groups.find(group => group.name === 'API platforms');
  const tools = harness.calls.patch[0].layout.groups.find(group => group.name === 'Tools');
  assert.equal(harness.calls.patch[0].layout.providers.claude.group, subscription.id);
  assert.equal(harness.calls.patch[0].layout.providers['openai-api'].group, api.id);
  assert.equal(harness.calls.patch[0].layout.providers.deepseek.group, api.id);
  assert.equal(harness.calls.patch[0].layout.providers.tavily.group, tools.id);
  assert.equal(harness.calls.render.length, 1);
  assert.equal(harness.calls.drawer.length, 1);
  assert.equal(harness.calls.toast.length, 1);
  assert.equal(harness.calls.toast[0].isError, false);
  assert.equal(harness.context.smartGroupingSession, null, 'dialog closes after apply');
  assert.deepEqual(harness.calls.invoke.filter(call => call.command === 'smart_grouping_generate'), []);
});

test('AI grouping sends sanitized cards, shows loading, previews AI names, and persists only after confirmation', async () => {
  const harness = makeDialogHarness({}, { keyConfigured: true });
  harness.context.openSmartGroupingDialog();
  await flush();
  assert.doesNotMatch(harness.body.innerHTML, /data-smart-grouping-ai[^>]*disabled/);
  harness.click('data-smart-grouping-ai');
  await flush();
  assert.equal(harness.context.smartGroupingSession.stage, 'loading');
  assert.match(harness.body.innerHTML, /Grouping with your AI model/);
  assert.equal(harness.applyBtn.disabled, true);
  assert.deepEqual(harness.calls.patch, []);
  const generate = harness.calls.invoke.find(call => call.command === 'smart_grouping_generate');
  assert.ok(generate);
  assert.equal(generate.args.baseUrl, 'https://api.example.com/v1');
  assert.equal(generate.args.model, 'test-model');
  assert.equal(generate.args.key, null);
  assert.deepEqual(generate.args.cards.map(card => card.family), ['claude', 'openai-api', 'deepseek', 'tavily']);
  for (const card of generate.args.cards) {
    assert.deepEqual(Object.keys(card).sort(), ['family', 'hint', 'name'].concat(card.accountCount ? ['accountCount'] : []).sort());
    assert.ok(!card.name.includes('@'));
  }
  const claude = generate.args.cards.find(card => card.family === 'claude');
  assert.deepEqual(claude, { family: 'claude', name: 'Claude', hint: 'ai_subscription', accountCount: 2 });
  assert.ok(!JSON.stringify(generate.args).includes('codex'), 'already-grouped cards are not sent');
  assert.ok(!JSON.stringify(generate.args).includes('@'));

  harness.pendingGenerate.resolve(JSON.stringify({
    groups: [
      { name: 'Coding agents', families: ['claude', 'openai-api'] },
      { name: 'Everyday tools', families: ['deepseek', 'tavily'] },
    ],
  }));
  await flush();
  assert.equal(harness.context.smartGroupingSession.mode, 'ai');
  assert.equal(harness.context.smartGroupingSession.stage, 'preview');
  assert.match(harness.body.innerHTML, /Coding agents/);
  assert.match(harness.body.innerHTML, /Everyday tools/);
  assert.match(harness.body.innerHTML, /data-smart-grouping-preserved/);
  assert.deepEqual(harness.calls.patch, [], 'AI preview must not persist before clicking apply');
  assert.equal(harness.applyBtn.disabled, false);

  harness.click('data-smart-grouping-apply');
  await flush();
  assert.equal(harness.calls.patch.length, 1);
  const layout = harness.calls.patch[0].layout;
  const coding = layout.groups.find(group => group.name === 'Coding agents');
  const everyday = layout.groups.find(group => group.name === 'Everyday tools');
  assert.equal(layout.providers.claude.group, coding.id);
  assert.equal(layout.providers['openai-api'].group, coding.id);
  assert.equal(layout.providers.deepseek.group, everyday.id);
  assert.equal(layout.providers.tavily.group, everyday.id);
  assert.equal(layout.providers.codex.group, 'keep', 'existing manual group preserved');
  assert.equal(layout.groups.find(group => group.id === 'keep').name, 'Existing');
});

test('AI failure or invalid response falls back to the offline preview with an explicit error', async () => {
  const harness = makeDialogHarness({}, { keyConfigured: true });
  harness.context.openSmartGroupingDialog();
  await flush();

  harness.click('data-smart-grouping-ai');
  await flush();
  harness.pendingGenerate.reject(new Error('HTTP 500: upstream down'));
  await flush();
  assert.equal(harness.context.smartGroupingSession.mode, 'offline');
  assert.equal(harness.context.smartGroupingSession.stage, 'error');
  assert.equal(harness.context.smartGroupingSession.error.code, 'request');
  assert.match(harness.body.innerHTML, /The AI request failed\./);
  assert.match(harness.body.innerHTML, /HTTP 500: upstream down/);
  assert.match(harness.body.innerHTML, /Showing the offline grouping instead\./);
  assert.match(harness.body.innerHTML, /data-smart-grouping-name="offline:api"/);
  assert.equal(harness.applyBtn.disabled, false);
  assert.deepEqual(harness.calls.patch, [], 'failed AI request persists nothing');

  // Invalid JSON response also falls back and shows the parse error.
  harness.click('data-smart-grouping-ai');
  await flush();
  harness.pendingGenerate.resolve('this is not json');
  await flush();
  assert.equal(harness.context.smartGroupingSession.stage, 'error');
  assert.equal(harness.context.smartGroupingSession.error.code, 'invalidJson');
  assert.match(harness.body.innerHTML, /The AI response was not valid JSON\./);
  assert.match(harness.body.innerHTML, /data-smart-grouping-name="offline:subscription"/);

  // The offline fallback can still be applied.
  harness.click('data-smart-grouping-apply');
  await flush();
  assert.equal(harness.calls.patch.length, 1);
  assert.equal(harness.calls.patch[0].layout.providers.codex.group, 'keep');
  assert.ok(harness.calls.patch[0].layout.groups.some(group => group.name === 'AI subscriptions'));
});

test('AI button stays disabled when endpoint configuration is incomplete or invalid', async () => {
  for (const smartGrouping of [
    { baseUrl: '', model: 'test-model' },
    { baseUrl: 'https://api.example.com/v1', model: '' },
    { baseUrl: 'http://api.example.com/v1', model: 'test-model' },
  ]) {
    const harness = makeDialogHarness({ smartGrouping }, { keyConfigured: true });
    harness.context.openSmartGroupingDialog();
    await flush();
    assert.match(harness.body.innerHTML, /data-smart-grouping-ai[^>]*disabled/, JSON.stringify(smartGrouping));
    assert.match(harness.body.innerHTML, /Add a compatible API base URL/);
    harness.click('data-smart-grouping-ai');
    await flush();
    assert.equal(harness.calls.invoke.filter(call => call.command === 'smart_grouping_generate').length, 0);
    assert.equal(harness.calls.toast.at(-1).isError, true);
  }
});
