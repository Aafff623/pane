import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
import { fingerprintIdentity } from '../src/accountDiscovery.ts';
import { providerCatalog } from '../src/providerCatalog.ts';
import { enabledOverviewQuotaPools, hiddenOverviewPoolsAfterChange, overviewQuotaPools } from '../src/overviewQuotaPools.ts';

const source = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
function load(names, bindings) {
  const functions = source.statements.filter(n => ts.isFunctionDeclaration(n) && names.includes(n.name?.text));
  assert.equal(functions.length, names.length);
  const context = vm.createContext({
    isWebSessionFamily: family => providerCatalog.find(p => p.familyId === family)?.webSession === true,
    uiIcon: icon => `<svg aria-hidden="true">${icon}</svg>`,
    ...bindings,
  });
  vm.runInContext(ts.transpile(functions.map(n => n.getText(source)).join('\n'), { target: ts.ScriptTarget.ES2020 }), context);
  return context;
}

test('service menu configuration lands on the owning service surface', () => {
  const context = load(['serviceConfigurationDestination', 'isParallelAccountFamily'], {
    providerDefinition: family => providerCatalog.find(p => p.familyId === family),
    CORE_MCP_SERVICES: [{ id: 'firecrawl' }], ONA_FAMILY: 'onenewapi',
  });
  for (const [surface, families] of Object.entries({
    auth: ['codex', 'copilot', 'cursor', 'antigravity', 'tokenrhythm', 'opendesign'],
    keys: ['minimax', 'firecrawl'],
    local: ['shandianshuo', 'qodercn'],
    relay: ['onenewapi'],
  })) {
    for (const family of families) assert.equal(context.serviceConfigurationDestination(family), surface, family);
  }
});

test('provider and account keys continue after the shared vault unlock', async () => {
  const calls = [];
  const context = load(['readSettingsKey'], {
    vaultStatus: { has_password: true, unlocked: false },
    unlockVault: async () => { calls.push('unlock'); return true; },
    invoke: async (command, params) => { calls.push({ command, ...params }); return 'synthetic key'; },
  });
  assert.equal(await context.readSettingsKey('minimax', 'minimax@fixed'), 'synthetic key');
  assert.deepEqual(calls, ['unlock', {
    command: 'reveal_account_key', provider: 'minimax', id: 'minimax@fixed', password: '',
  }]);
  calls.length = 0;
  context.vaultStatus.unlocked = true;
  assert.equal(await context.readSettingsKey('minimax', null), 'synthetic key');
  assert.deepEqual(calls, [{ command: 'reveal_provider_key', provider: 'minimax', password: '' }]);
});

test('canceling vault unlock never reads a key and another window locking uses the same dialog', async () => {
  const calls = [];
  const context = load(['readSettingsKey'], {
    vaultStatus: { has_password: true, unlocked: true },
    unlockVault: async () => { calls.push('unlock'); return false; },
    renderVaultBar: () => calls.push('render'),
    invoke: async (command) => {
      calls.push(command);
      if (command === 'keyvault_status') return { has_password: true, unlocked: false };
      throw new Error('vault is locked');
    },
  });
  assert.equal(await context.readSettingsKey('minimax', null), null);
  assert.deepEqual(calls, ['reveal_provider_key', 'keyvault_status', 'render', 'unlock']);
  calls.length = 0;
  assert.equal(await context.readSettingsKey('minimax', null), null);
  assert.deepEqual(calls, ['unlock']);
});

test('each measured usage row resolves the brand independently of its unit and local source', () => {
  const context = load(['measuredUsageRow'], {
    providerVisual: id => id === 'unknown' ? undefined : { iconSvg: `<svg data-brand="${id}"></svg>` },
    spendColor: () => '#eee', escapeHtml: text => text.replaceAll('<', '&lt;'),
    formatUsageQuantity: (value, unit) => `${value} ${unit}`,
  });
  const render = (id, value, unit) => context.measuredUsageRow({ id, name: '<Service>', value, unit });
  assert.match(render('shandianshuo', 15, 'minutes'), /data-brand="shandianshuo"[\s\S]*15 minutes/);
  assert.match(render('shandianshuo', 394.08, 'credits'), /data-brand="shandianshuo"[\s\S]*394\.08 credits/);
  assert.match(render('qodercn-local', 2000, 'credits'), /data-brand="qodercn"[\s\S]*&lt;Service>/);
  assert.match(render('unknown', 1, 'credits'), /class="dot"/);
});

test('canceling a delete with the history checkbox leaves accounts untouched', async () => {
  let calls = 0;
  const context = load(['deleteAccountById'], {
    t: key => key, appConfirm: async () => ({ ok: false, checked: true }),
    invoke: async () => { calls++; },
  });
  assert.equal(await context.deleteAccountById('tokenrhythm', 'tokenrhythm@a', 'A'), false);
  assert.equal(calls, 0);
});

test('all deletion surfaces use stable identity and the chosen history policy', async () => {
  for (const family of ['tokenrhythm', 'codex', 'cursor', 'minimax']) {
    for (const checked of [false, true]) {
      const calls = [];
      const context = load(['deleteAccountById'], {
        t: key => key, appConfirm: async () => ({ ok: true, checked }),
        invoke: async (command, args) => { calls.push({ command, ...args }); return 0; },
        forgetAccountFromBoard: () => {}, afterCredentialMutation: async () => {}, renderSettingsProviderKeys: () => {},
      });
      assert.equal(await context.deleteAccountById(family, `${family}@stable`, 'A'), true);
      assert.equal(calls.length, 1);
      assert.equal(calls[0].command, 'account_delete');
      assert.equal(calls[0].cardId, `${family}@stable`);
      assert.equal(calls[0].keepUsage, checked);
      assert.equal(calls[0].index, undefined);
    }
  }
});

test('removing a login row never erases an unrelated native login card', () => {
  for (const family of ['copilot', 'tokenrhythm', 'minimax']) {
    const id = `${family}@a`;
    const context = load(['forgetAccountFromBoard'], {
      config: {}, patchConfig: async () => {},
      providerDefinition: family => providerCatalog.find(p => p.familyId === family),
      accountsCache: new Map([[family, [{ id }]]]), archivedAccountsCache: new Map(),
      lastSnapshots: [{ id: family }, { id }], lastSpend: [{ id: family }, { id }],
      accountProbeSnapshots: new Map(), userSelectedAccountFor: new Map(),
      reconcileAccountLayout: () => {}, requestRender: () => {}, customizeOpen: false,
    });
    context.forgetAccountFromBoard(family, id, 0, true);
    assert.equal(context.lastSnapshots.some(row => row.id === id), false);
    assert.equal(context.lastSnapshots.some(row => row.id === family), family === 'copilot');
  }
});

test('a canceled web sign-in restores its add button and keeps existing accounts', async () => {
  const calls = [];
  const context = load(['addWebSessionAccount'], {
    t: key => key, invoke: async (command, args) => { calls.push({ command, ...args }); throw new Error('window closed'); },
    settingsToast: () => {}, afterCredentialMutation: async () => assert.fail('failed login must not mutate accounts'),
    providerDisplayName: family => family,
  });
  const button = { textContent: 'Add account', disabled: false, classList: { contains: () => false } };
  await context.addWebSessionAccount(button, 'tokenrhythm');
  assert.deepEqual(calls, [{ command: 'web_session_login', family: 'tokenrhythm' }]);
  assert.equal(button.disabled, false);
  assert.equal(button.textContent, 'Add account');
});

test('feedback keeps the credential button icon-only and updates its accessible name', () => {
  const context = load(['setSettingsKeyButton'], { uiIcon: icon => `<svg>${icon}</svg>`, escapeHtml: text => text });
  const names = new Map();
  const button = {
    classList: { contains: value => value === 'skey-account-icon' },
    setAttribute: (name, value) => names.set(name, value),
  };
  for (const [icon, label] of [['eye', 'View'], ['eyeSlash', 'Hide'], ['checkCircle', 'Key copied'], ['copy', 'Copy']]) {
    context.setSettingsKeyButton(button, icon, label);
    assert.equal(button.innerHTML, `<svg>${icon}</svg>`);
    assert.equal(button.title, label);
    assert.equal(names.get('aria-label'), label);
  }
});

test('saving a key announces success only after the write and reports rejected saves inline', async () => {
  const events = [];
  const button = { dataset: {}, disabled: false };
  const feedback = { isConnected: true };
  const context = load(['saveKeyWithFeedback'], {
    t: key => key,
    settingsToast: message => events.push(['toast', message]),
    setSettingsFeedback: (_, message, tone) => events.push(['inline', message, tone]),
  });
  let complete;
  const pending = context.saveKeyWithFeedback(() => new Promise(resolve => { complete = resolve; }), button, feedback);
  assert.deepEqual(events, [['inline', 'settings.keySaving', 'pending']]);
  assert.equal(await context.saveKeyWithFeedback(() => assert.fail('duplicate save'), button, feedback), null);
  assert.equal(button.disabled, true);
  complete('saved');
  assert.equal(await pending, 'saved');
  assert.equal(button.disabled, false);
  assert.deepEqual(events[1], ['toast', 'settings.keySaved']);
  events.length = 0;
  assert.equal(await context.saveKeyWithFeedback(async () => { throw new Error('fixture failure'); }, button, feedback), null);
  assert.deepEqual(events.at(-1), ['inline', 'settings.keySaveFailed', undefined]);
  assert.equal(events.some(event => event[0] === 'toast'), false);
});

test('a gated key operation resumes once after unlock and remains canceled when dismissed', async () => {
  let accepted = true;
  let loads = 0;
  const context = load(['withVaultKeyAccess'], { unlockVault: async () => accepted });
  const read = async () => {
    if (++loads === 1) throw new Error('vault is locked');
    return 'ready';
  };
  assert.equal(await context.withVaultKeyAccess(read), 'ready');
  assert.equal(loads, 2);
  accepted = false;
  loads = 0;
  assert.equal(await context.withVaultKeyAccess(read), null);
  assert.equal(loads, 1);
});


test('an old OAuth poll cannot stop or replace a newer flow', async () => {
  for (const name of ['pollBrowserLogin', 'pollAuthOauth']) {
    for (const fails of [false, true]) {
      const old = { phase: name === 'pollBrowserLogin' ? 'browser' : 'polling', loginId: 'old', deviceAuthId: 'old' };
      const replacement = { phase: 'starting' };
      const authFlows = new Map([['codex', old]]);
      let settle;
      const context = load([name], {
        authFlows, invoke: () => new Promise((resolve, reject) => { settle = fails ? reject : resolve; }),
        stopAuthFlow: () => assert.fail('old poll canceled current flow'),
        renderAuthCenter: () => assert.fail('old poll rendered stale state'),
      });
      const task = context[name]('codex');
      authFlows.set('codex', replacement);
      settle(fails ? new Error('late failure') : { done: true, label: 'old account', error: null });
      await task;
      assert.equal(authFlows.get('codex'), replacement);
    }
  }
});


test('TokenRhythm retries use the dedicated web login and ignore obsolete outcomes', async () => {
  const authFlows = new Map();
  let settle;
  const calls = [];
  const context = load(['authAddAccount'], {
    authFlows, authFlowBusy: () => false, renderAuthCenter: () => {},
    invoke: (command, args) => { calls.push({ command, ...args }); return new Promise(resolve => { settle = resolve; }); },
    afterCredentialMutation: async () => {}, loadAuthCenter: async () => {},
  });
  context.authAddAccount('tokenrhythm');
  const first = authFlows.get('tokenrhythm');
  const replacement = { phase: 'starting' };
  authFlows.set('tokenrhythm', replacement);
  settle();
  await new Promise(setImmediate);
  assert.equal(authFlows.get('tokenrhythm'), replacement);
  assert.notEqual(first, replacement);
  context.authAddAccount('tokenrhythm');
  assert.deepEqual(calls, [
    { command: 'web_session_login', family: 'tokenrhythm' },
    { command: 'web_session_login', family: 'tokenrhythm' },
  ]);
  settle();
  await new Promise(setImmediate);
  assert.equal(authFlows.get('tokenrhythm').phase, 'success');
});

test('authorization rows show a distinct status for lost credentials, failed checks and verified sessions', () => {
  const context = load(['authRowHtml', 'authReloginReason'], {
    t: key => key, escapeHtml: value => value, authFlows: new Map(), authSelectMode: false,
    authSessionChecks: new Map(), authRowSnapshot: row => row.snapshot, authRowName: (_, row) => row.label,
    authLastChecked: () => null, authLastUsed: () => null, authQuotaHtml: () => '',
    authAvatarHtml: () => '',
  });
  const family = 'tokenrhythm';
  const row = { id: 'tokenrhythm@account', label: 'My account', kind: 'account' };
  assert.match(context.authRowHtml(family, row, 0), /auth.statusUnchecked/);
  for (const [reason, message] of [
    ['credential_missing', 'auth.reloginMissing'],
    ['session_expired', 'auth.reloginExpired'],
  ]) {
    const html = context.authRowHtml(family, { ...row, needsRelogin: true, lastErrorKind: reason }, 0);
    assert.match(html, /auth-pill reauth/);
    assert.ok(html.includes(message));
    assert.match(html, /data-auth-add="tokenrhythm"/);
    assert.doesNotMatch(html, /data-auth-check-session/);
  }
  const verified = { ...row, needsRelogin: false };
  assert.match(context.authRowHtml(family, verified, 0), /auth-pill healthy/);
  context.authSessionChecks.set(row.id, 'failed');
  const retry = context.authRowHtml(family, verified, 0);
  assert.match(retry, /auth-pill warning/);
  assert.match(retry, /data-auth-check-session/);
  assert.doesNotMatch(retry, /data-auth-add/);
});

test('merged official sign-in keeps managed controls and displays only the official quota', () => {
  const local = { id: 'codex', plan: 'Team', status: 'ok', metrics: [{ kind: 'progress', label: 'Session', used_percent: 58 }] };
  const managed = { id: 'codex@stable', status: 'error', error: 'revoked', metrics: [] };
  const context = load(['authRowHtml', 'authRowSnapshot', 'authQuotaHtml'], {
    t: key => key, escapeHtml: value => value, authFlows: new Map(), authSelectMode: true,
    authSelected: new Set(), authSessionChecks: new Map(), authRowName: (_, row) => row.label,
    lastSnapshots: [managed, local], authLastChecked: () => null, authLastUsed: () => null,
    displayMetricLabel: value => value,
    authAvatarHtml: () => '',
  });
  const row = {
    id: managed.id, label: 'Subscription', kind: 'account', localCardId: local.id, current: true,
    hint: 'Codex CLI sign-in', needsRelogin: true,
  };
  const html = context.authRowHtml('codex', row, 0);
  assert.match(html, /auth-pill local">auth.source.current/);
  assert.match(html, /auth-pill plan">Team/);
  assert.match(html, /Session 58%/);
  assert.match(html, /data-auth-check="codex@stable"/);
  assert.match(html, /data-auth-menu="codex\|0"/);
  assert.doesNotMatch(html, /auth.needsReauth|data-auth-add/);
  context.lastSnapshots = [managed];
  assert.equal(context.authRowSnapshot(row), undefined);
});

test('authorization avatars keep a local fallback and hide the native photo in privacy mode', () => {
  const avatarUrl = 'https://avatars.githubusercontent.com/u/123?s=64';
  const authAvatarRetryAt = new Map();
  const context = load(['authAvatarHtml'], {
    fingerprintIdentity, authAvatarRetryAt,
    authAvatarFallback: '/robot.webp', authPrivacyMasked: false, escapeHtml: value => value,
  });
  const row = { id: 'codex@stable', label: 'An account', avatarUrl };
  const native = context.authAvatarHtml(row);
  assert.match(native, /class="auth-avatar-fallback"[^>]+src="\/robot\.webp"/);
  assert.match(native, /referrerpolicy="no-referrer" data-auth-avatar/);
  assert.equal(context.authAvatarHtml({ ...row, label: 'Renamed' }), native);

  context.authPrivacyMasked = true;
  const masked = context.authAvatarHtml(row);
  assert.doesNotMatch(masked, /avatars\.githubusercontent\.com/);
  context.authPrivacyMasked = false;
  authAvatarRetryAt.set(avatarUrl, Date.now() + 1000);
  assert.equal(context.authAvatarHtml(row), masked);
  authAvatarRetryAt.set(avatarUrl, Date.now() - 1000);
  assert.equal(context.authAvatarHtml(row), native);
  assert.equal(context.authAvatarHtml({ ...row, avatarUrl: undefined }), masked);
});


test('default card menus resolve and capture the managed stable identity', () => {
  const context = load(['managedAccountForCard'], { providerDefinition: family => providerCatalog.find(p => p.familyId === family) });
  for (const family of ['tokenrhythm', 'minimax']) {
    const first = { id: family + '@stable-a' }, second = { id: family + '@stable-b' };
    const rows = [first, second];
    const captured = context.managedAccountForCard(family, family, rows);
    rows.reverse();
    assert.equal(captured, first);
    assert.equal(context.managedAccountForCard(family, second.id, rows), second);
  }
  for (const family of ['codex', 'cursor', 'antigravity', 'copilot', 'grok']) {
    assert.equal(context.managedAccountForCard(family, family, [{ id: family + '@managed' }]), undefined);
  }
});


test('default account notes follow credential identity after deletion and promotion', () => {
  const accountsCache = new Map([['minimax', [{ id: 'minimax@a', label: '' }, { id: 'minimax@b', label: '11-4' }]]]);
  const config = { layout: { providers: { 'minimax@a': { note: 'Old subscription' } } } };
  const context = load(['normalizeNote', 'managedAccountForCard', 'accountNoteKeys', 'accountNoteKey', 'accountNote', 'cardNote'], {
    accountsCache, config, providerDefinition: family => providerCatalog.find(p => p.familyId === family),
    providerFamily: id => id.split('@')[0], NOTE_MAX_CODE_POINTS: 48,
  });
  assert.equal(context.accountNoteKey('minimax'), 'minimax@a');
  assert.equal(context.accountNote('minimax'), 'Old subscription');
  accountsCache.set('minimax', [{ id: 'minimax@b', label: '11-4' }]);
  assert.equal(context.accountNoteKey('minimax'), 'minimax@b');
  assert.equal(context.accountNote('minimax'), '');
});

test('layout reconciliation keeps account notes and prunes pins', () => {
  const config = {disabled:[],layout:{providerOrder:['minimax','minimax@deleted'],providers:{
    minimax:{pinnedAccount:'minimax@deleted'},'minimax@a':{note:'A'},'minimax@deleted':{note:'Deleted'},
  }}};
  const context = load(['reconcileAccountLayout'], {config,lastSnapshots:[],lastSpend:[],
    providerDefinition:family=>providerCatalog.find(p=>p.familyId===family), providerFamily:id=>id.split('@')[0],patchConfig:async()=>{},
  });
  context.reconcileAccountLayout('minimax',[{id:'minimax@a'}]);
  assert.equal(config.layout.providers['minimax@a'].note,'A');
  // Notes are identity-bound: archive/delete/restore must not lose them.
  assert.equal(config.layout.providers['minimax@deleted'].note,'Deleted');
  assert.equal(config.layout.providers.minimax.pinnedAccount,undefined);
});


test('local CLI account notes remain separate from the provider title', () => {
  const accountsCache = new Map([['codex', [{id:'codex',label:'CLI'}, {id:'codex@managed',label:'Managed'}]]]);
  const context = load(['managedAccountForCard','accountNoteKey'], {
    accountsCache,providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),
  });
  assert.equal(context.accountNoteKey('codex'),'codex@__default__');
  assert.equal(context.accountNoteKey('codex@managed'),'codex@managed');
});


test('deleting the folded default drops its pin without touching a sibling pin', () => {
  for (const pinned of ['minimax', 'minimax@a', 'minimax@b']) {
    const config = {layout:{providers:{minimax:{pinnedAccount:pinned}}}};
    const context = load(['forgetAccountFromBoard'], {
      config,patchConfig:async()=>{}, providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),
      accountsCache:new Map([['minimax',[{id:'minimax@a'},{id:'minimax@b'}]]]),archivedAccountsCache:new Map(),
      lastSnapshots:[{id:'minimax'},{id:'minimax@b'}],lastSpend:[],accountProbeSnapshots:new Map(),userSelectedAccountFor:new Map(),
      reconcileAccountLayout:()=>{},requestRender:()=>{},customizeOpen:false,
    });
    context.forgetAccountFromBoard('minimax','minimax@a',0,true);
    assert.equal(config.layout.providers.minimax.pinnedAccount,pinned==='minimax@b'?pinned:undefined);
  }
});


test('the customize account note edits the same display note the card reads', () => {
  const list = [{id:'tokenrhythm@a',label:'我'},{id:'tokenrhythm@b',label:'老马'}];
  const accountsCache = new Map([['tokenrhythm',list]]);
  const config = {layout:{providers:{'tokenrhythm@__default__':{note:'旧备注'}}}};
  const context = load(['normalizeNote','managedAccountForCard','accountNoteKeys','accountNoteKey','accountNote','labelForAccount','cardNote','setAccountNote'], {
    accountsCache,config,patchConfig:async()=>{},requestRender:()=>{},customizeOpen:false,renderDrawerBody:()=>{},NOTE_MAX_CODE_POINTS:48,emitNoteUpdate:()=>{},
    providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),
    providerFamily:id=>id.split('@')[0], t:(key,{n})=>`${key}:${n}`, providerDisplayName:()=>'TokenRhythm',
  });
  // A note written before the stable id existed is still readable.
  assert.equal(context.accountNote('tokenrhythm@a'), '旧备注');
  context.setAccountNote('tokenrhythm@a', '新备注');
  assert.equal(config.layout.providers['tokenrhythm@a'].note, '新备注');
  assert.equal(config.layout.providers['tokenrhythm@__default__'].note, undefined);
  assert.equal(context.labelForAccount('tokenrhythm@a', list), '新备注');
});


test('missing account names never fall back to a hash or masked token', () => {
  const list = [{id:'minimax@a',label:'',email:''}];
  const context = load(['normalizeNote','managedAccountForCard','accountNoteKeys','accountNote','cardNote','labelForAccount'], {
    accountsCache:new Map([['minimax',list]]),config:{layout:{providers:{}}}, NOTE_MAX_CODE_POINTS:48,
    providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),
    providerFamily:id=>id.split('@')[0], t:(key,{n})=>`${key}:${n}`, providerDisplayName:()=>'MiniMax',
  });
  assert.equal(context.labelForAccount('minimax@a', list), 'customize.acctDefaultName:1');
});


function overviewFixture(family, snapshots, accounts, providers = {}, realQuota = false) {
  const config = {
    overviewStyle: 'bars', disabled: [], overviewExpanded: [],
    layout: { providerOrder: snapshots.map(snapshot => snapshot.id), providers },
  };
  const providerDefinition = id => providerCatalog.find(provider => provider.familyId === id);
  const used = snapshot => snapshot.metrics[0].used_percent;
  return load([
    'normalizeNote', 'overviewCardName', 'overviewAccountIdentity', 'accountNote', 'accountNoteKeys',
    'cardNote', 'notedName', 'labelForAccount', 'managedAccountForCard', 'orderedSnapshots',
    'overviewSnapshots', 'pickOverviewShown', 'resolveDisplayedAccount', 'isBareHintCard',
    'isParallelAccountFamily', 'isFoldableHintCard', 'overviewAccountSnapshots', 'overviewSectionHtml',
    'overviewHoverTip', 'renderQuotaOverview', 'nearestResetSeconds', 'metricNotStarted',
    'visibleOverviewPools', 'overviewPoolsMaxed',
    ...(realQuota ? ['extractOverviewPools', 'extractOverviewQuota', 'metricWindow'] : []),
  ], {
    config, lastSnapshots: snapshots, NOTE_MAX_CODE_POINTS: 48, MAXED_PCT: 99.5,
    accountsCache: new Map([[family, accounts]]), userSelectedAccountFor: new Map(),
    providerDefinition, providerFamily: id => id.split('@')[0],
    providerDisplayName: id => providerDefinition(id)?.displayName ?? id,
    overviewQuotaPools, enabledOverviewQuotaPools,
    providerLayout: id => config.layout.providers[id] ?? {},
    supportsExtraAccounts: id => providerDefinition(id)?.supportsExtraAccounts === true,
    isCardDisabled: () => false, rankSnapshot: () => 0, withOnaFamilyAnchor: rows => rows,
    isSnapshotMaxed: snapshot => used(snapshot) >= 99.5,
    accountHealthDot: id => used(snapshots.find(snapshot => snapshot.id === id)) >= 99.5 ? 'red' : 'green',
    extractOverviewPools: () => [],
    extractOverviewQuota: snapshot => ({ status: 'ok', window: '5h', usedPercent: used(snapshot),
      isMaxed: used(snapshot) >= 99.5, resetsAt: snapshot.metrics[0].resets_at }),
    isOverviewCollapsed: () => false,
    accountAvailabilitySummary: () => ({ total: snapshots.length, available: 1, unavailable: 0 }),
    overviewAccountCount: () => snapshots.length, overviewFoldCount: count => count,
    cardGroups: () => config.layout.groups ?? [], usedCardGroups: () => config.layout.groups ?? [],
    cardGroupId: id => config.layout.providers[id.split('@')[0]]?.group ?? "", isProviderInPeak: () => false,
    providerVisual: () => null, keyAvailabilitySummary: () => null,
    keyAvailabilityCounts: () => ({ total: 0 }), keyAvailabilityRows: () => [],
    overviewTextReading: () => null, overviewCardHint: () => ({ text: '', resetAt: null }),
    PEAK_RULES: {}, METRIC_POOLS: {}, OVERVIEW_HOVER_KEEP_RING: new Set(), isCoreQuotaMetric: () => true,
    OVERVIEW_KEEP_BINDING: new Set(['zai', 'copilot']), OVERVIEW_PRIMARY_LABEL: {}, isDerivedCeilingDetail: () => false,
    is5hPeriod: ms => ms !== null && ms >= 14_400_000 && ms <= 21_600_000,
    is5hLabel: label => /session|5-?hour|5h/i.test(label) && !/week|month|day|year/i.test(label),
    displayMetricDetail: value => value,
    formatHoverMetric: metric => metric.used_percent + '%', metricWindow: () => null,
    overviewWindowLabel: quota => quota.window,
    usageHeatTone: () => '', showsUsed: () => true, quotaPctLabel: pct => pct + '%', escapeHtml: String,
    overviewTab: '5h', overviewGroup: null, overviewExpiringOpen: false, uiIcon: () => '', t: key => key,
    fmtDuration: ms => Math.round(ms / 60_000) + 'min',
    overviewResetAt: value => value, windowLabelKey: { '5h': '5h', week: '7d', month: 'month', generic: 'generic' },
  });
}

function quotaSnapshot(id, name, used, minutes = 60) {
  return { id, name, status: 'ok', metrics: [{ kind: 'progress', label: 'Session',
    used_percent: used, resets_at: Date.now() + minutes * 60_000 }] };
}

test('overview groups update from the live layout and filter independently of the quota period', () => {
  const codex = quotaSnapshot('codex', 'ChatGPT', 25);
  const cursor = quotaSnapshot('cursor', 'Cursor', 60);
  const context = overviewFixture('codex', [codex, cursor], [{ id: 'codex' }]);
  const { layout } = context.config;
  assert.doesNotMatch(context.renderQuotaOverview(), /overview-group-tabs/);
  layout.groups = [{ id: 'agent', name: 'agent' }, { id: 'empty', name: 'Empty' }];
  layout.providers.codex = { group: 'agent' };
  assert.match(context.renderQuotaOverview(), /overview-group-tabs[\s\S]*data-overview-group="agent"[\s\S]*data-overview-tab="5h"/);
  context.overviewGroup = 'agent';
  context.overviewTab = 'week';
  const filtered = context.renderQuotaOverview();
  assert.match(filtered, /aria-pressed="true"\s+data-overview-group="agent"/);
  assert.match(filtered, /class="tab active" data-overview-tab="week"/);
  assert.match(filtered, /data-jump-provider="codex"/);
  assert.doesNotMatch(filtered, /data-jump-provider="cursor"/);
  context.overviewGroup = 'empty';
  assert.match(context.renderQuotaOverview(), /overview.groupNoCards/);
  context.overviewGroup = '';
  assert.match(context.renderQuotaOverview(), /data-jump-provider="cursor"/);
  assert.doesNotMatch(context.renderQuotaOverview(), /data-jump-provider="codex"/);
  context.overviewGroup = 'agent';
  layout.groups.shift();
  assert.match(context.renderQuotaOverview(), /aria-pressed="true"\s+data-overview-group-all/);
});

test('all overview views keep one vendor title and use the selected Cursor account for quota and navigation', () => {
  const a = quotaSnapshot('cursor@a', 'Cursor — first@example.test', 100, 20);
  const b = quotaSnapshot('cursor@b', 'Cursor — second@example.test', 24, 80);
  const context = overviewFixture('cursor', [a, b], [
    { id: a.id, email: 'first@example.test' }, { id: b.id, email: 'second@example.test' },
  ], { [a.id]: { note: 'first@example.test' }, [b.id]: { note: 'Second account' } });

  for (const style of ['bars', 'rings']) {
    context.config.overviewStyle = style;
    const html = context.renderQuotaOverview();
    assert.equal((html.match(/data-jump-provider=/g) ?? []).length, 1);
    assert.match(html, /data-jump-provider="cursor@b"[^>]*title="Cursor · Second account: 5h 24%/);
    assert.match(html, /<span class="overview-item-name">Cursor<\/span>/);
    assert.doesNotMatch(html, /first@example\.test/);
    assert.match(html, /data-overview-acct-fold="cursor" aria-expanded="false"/);
  }

  context.config.overviewExpanded.push('cursor');
  const expanded = context.renderQuotaOverview();
  const rows = [...expanded.matchAll(/class="overview-account-meter" title="([^"]+)"/g)];
  assert.deepEqual(rows.map(row => row[1]), ['first@example.test: 100% · ', 'Second account: 24% · ']);

  context.overviewExpiringOpen = true;
  let expiring = context.renderQuotaOverview();
  assert.match(expiring, /data-jump-provider="cursor@b"[^>]*title="Cursor · Second account"/);
  assert.match(expiring, /class="expiring-name">Cursor<\/span>/);
  assert.match(expiring, /class="expiring-remain">80min/);
  b.metrics[0].used_percent = 100;
  context.userSelectedAccountFor.set('cursor', b.id);
  expiring = context.renderQuotaOverview();
  assert.match(expiring, /class="expiring-remain">80min/);
});

test('overview identifies real bare defaults without borrowing an unrelated saved account', () => {
  const mini = quotaSnapshot('minimax', 'MiniMax', 18);
  const miniContext = overviewFixture('minimax', [mini], [{ id: 'minimax@a', label: 'Key A' }],
    { 'minimax@a': { note: '主账号' } });
  assert.match(miniContext.renderQuotaOverview(), /title="MiniMax · 主账号: 5h 18%/);
  assert.match(miniContext.renderQuotaOverview(), /overview-item-name">MiniMax<\/span>/);

  const codex = quotaSnapshot('codex', 'Codex', 23);
  const saved = quotaSnapshot('codex@b', 'other@example.test', 42);
  const codexContext = overviewFixture('codex', [codex, saved], [{ id: 'codex', email: 'default@example.test' },
    { id: saved.id, email: 'other@example.test' }], { codex: { note: 'ChatGPT' } });
  assert.match(codexContext.renderQuotaOverview(), /overview-item-name is-note">ChatGPT<\/span>/);
  assert.match(codexContext.renderQuotaOverview(), /title="ChatGPT · default@example\.test: 5h 23%/);
  codexContext.accountsCache.set('codex', [{ id: saved.id, email: 'other@example.test' }]);
  assert.match(codexContext.renderQuotaOverview(), /title="ChatGPT: 5h 23%/);
  codexContext.userSelectedAccountFor.set('codex', saved.id);
  assert.match(codexContext.renderQuotaOverview(), /title="ChatGPT · other@example\.test: 5h 42%/);
});

test('a ready discovered Claude account stands in for a bare sign-in hint', () => {
  const hint = { ...quotaSnapshot('claude', 'Claude', 0), status: 'no_credentials' };
  const account = quotaSnapshot('claude@discovered', 'Claude — local@example.test', 32);
  const context = overviewFixture('claude', [hint, account], [{ id: account.id }],
    { [account.id]: { note: 'local@example.test' } });
  const html = context.renderQuotaOverview();
  assert.equal((html.match(/data-jump-provider=/g) ?? []).length, 1);
  assert.match(html, /data-jump-provider="claude@discovered"[^>]*title="Claude · local@example\.test: 5h 32%/);
  assert.match(html, /overview-item-name">Claude<\/span>/);
});

function overviewPoolRows(html) {
  return [...html.matchAll(/class="overview-pool-label">([^<]+)<\/span>\s*(?:<span class="overview-pool-window">([^<]+)<\/span>\s*)?<b class="overview-pool-value">([^<]+)<\/b>/g)]
    .map(([, name, window = '', value]) => [name, window, value]);
}

function poolMetric(label, used, period = null, reset = 60) {
  return { label, kind: 'progress', used_percent: used, detail: null, value: null,
    period_ms: period, resets_at: Date.now() + reset * 60_000 };
}

test('speech minutes and agent credits keep separate readings in both styles across all periods', () => {
  const snap = { id: 'shandianshuo', name: '闪电说', status: 'ok',
    metrics: [poolMetric('直接说', 12), poolMetric('Agent 执行积分', 73)] };
  const context = overviewFixture(snap.id, [snap], [], {}, true);
  for (const style of ['bars', 'rings']) {
    context.config.overviewStyle = style;
    for (const tab of ['5h', 'week', 'month']) {
      context.overviewTab = tab;
      const html = context.renderQuotaOverview();
      assert.equal((html.match(/data-jump-provider=/g) ?? []).length, 1);
      assert.deepEqual(overviewPoolRows(html), [
        ['overview.pool.speech', '', '12%'], ['overview.pool.agent', '', '73%'],
      ]);
      assert.equal((html.match(/class="overview-pool-ring"/g) ?? []).length, style === 'rings' ? 2 : 0);
    }
  }
  context.config.layout.providers[snap.id] = { hiddenOverviewPools: ['agent'] };
  const html = context.renderQuotaOverview();
  assert.deepEqual(overviewPoolRows(html), [['overview.pool.speech', '', '12%']]);
  assert.doesNotMatch(html, /overview.pool.agent|73%/);
});

test('Antigravity selects each pool window independently and attributes the fastest visible reset', () => {
  const hour = 3_600_000;
  const snap = { id: 'antigravity', name: 'Antigravity', status: 'ok', metrics: [
    poolMetric('Session', 14, 5 * hour, 180), poolMetric('Weekly', 36, 168 * hour, 190),
    poolMetric('Claude', 62, 5 * hour, 75), poolMetric('Claude Weekly', 94, 168 * hour, 80),
  ] };
  const context = overviewFixture(snap.id, [snap], [], {}, true);
  assert.deepEqual(overviewPoolRows(context.renderQuotaOverview()), [
    ['overview.pool.gemini', '5h', '14%'], ['overview.pool.claude', '5h', '62%'],
  ]);
  for (const tab of ['week', 'month']) {
    context.overviewTab = tab;
    assert.deepEqual(overviewPoolRows(context.renderQuotaOverview()), [
      ['overview.pool.gemini', '7d', '36%'], ['overview.pool.claude', '7d', '94%'],
    ]);
  }
  context.overviewExpiringOpen = true;
  assert.match(context.renderQuotaOverview(), /overview.pool.claude · 7d[\s\S]*?>80min/);
  context.config.layout.providers[snap.id] = { hiddenOverviewPools: ['claude'] };
  const expiring = context.renderQuotaOverview();
  assert.match(expiring, /overview.pool.gemini · 7d[\s\S]*?>190min/);
  assert.doesNotMatch(expiring, /overview.pool.claude/);
});

test('a pool with no current reading never borrows a hidden pool reading', () => {
  const snap = { id: 'cursor', name: 'Cursor', status: 'ok', metrics: [poolMetric('Cursor Models', 23)] };
  const context = overviewFixture(snap.id, [snap], [], {}, true);
  assert.deepEqual(overviewPoolRows(context.renderQuotaOverview()), [['overview.pool.cursorAuto', '', '23%']]);
  context.config.layout.providers[snap.id] = { hiddenOverviewPools: ['auto'] };
  assert.deepEqual(overviewPoolRows(context.renderQuotaOverview()), [['overview.pool.cursorApi', '', 'overview.noData']]);
});

test('expanded account groups keep their own visible pool readings', () => {
  const a = { id: 'cursor@a', name: 'Cursor — First', status: 'ok', metrics: [
    poolMetric('Cursor Models', 100), poolMetric('Other Models', 82),
  ] };
  const b = { id: 'cursor@b', name: 'Cursor — Second', status: 'ok', metrics: [
    poolMetric('Cursor Models', 13), poolMetric('Other Models', 47),
  ] };
  const context = overviewFixture('cursor', [a, b], [{ id: a.id, label: 'First' }, { id: b.id, label: 'Second' }],
    { cursor: { hiddenOverviewPools: ['api'] } }, true);
  context.config.overviewExpanded.push('cursor');
  const html = context.renderQuotaOverview();
  assert.match(html, /data-jump-provider="cursor@b"[^>]*title="Cursor · Second · overview.pool.cursorAuto: 13%/);
  assert.deepEqual(overviewPoolRows(html), [
    ['overview.pool.cursorAuto', '', '13%'],
    ['overview.pool.cursorAuto', '', '100%'],
    ['overview.pool.cursorAuto', '', '13%'],
  ]);
  assert.match(html, /title="First · overview.pool.cursorAuto: 100%/);
  assert.match(html, /title="Second · overview.pool.cursorAuto: 13%/);
  assert.doesNotMatch(html, /overview.pool.cursorApi/);
});

test('Z.ai selects the actual weekly model window without replacing the searches pool', () => {
  const day = 86_400_000;
  const snap = { id: 'zai', name: 'Z.ai', status: 'ok', metrics: [
    poolMetric('Session', 10, 5 * 3_600_000), poolMetric('Weekly', 32, 7 * day),
    poolMetric('Web Searches', 48, 30 * day),
  ] };
  const context = overviewFixture(snap.id, [snap], [], {}, true);
  context.overviewTab = 'week';
  assert.deepEqual(overviewPoolRows(context.renderQuotaOverview()), [
    ['overview.pool.zaiTokens', '7d', '32%'], ['overview.pool.webSearch', 'month', '48%'],
  ]);
});

test('pool display preferences can hide either allowance but cannot hide the last one', () => {
  const family = 'shandianshuo';
  const hidden = hiddenOverviewPoolsAfterChange(family, undefined, 'speech', false);
  assert.deepEqual(hidden, ['speech']);
  assert.equal(hiddenOverviewPoolsAfterChange(family, hidden, 'agent', false), undefined);
  assert.deepEqual(hiddenOverviewPoolsAfterChange(family, hidden, 'speech', true), []);
  assert.deepEqual(hiddenOverviewPoolsAfterChange(family, [], 'agent', false), ['agent']);
  assert.deepEqual(enabledOverviewQuotaPools(family, ['speech', 'agent']).map(pool => pool.id), ['speech']);
});


test('display notes are single-line and capped by code points', () => {
  const context = load(['normalizeNote'], {NOTE_MAX_CODE_POINTS:48});
  assert.equal(context.normalizeNote('  新   备注\n第二行  '), '新 备注 第二行');
  assert.equal([...context.normalizeNote('好'.repeat(60))].length, 48);
});


test('OAuth device families route Customize to Settings instead of a second login UI', () => {
  const context = load(['renderSettingsAuthJump'], {
    t:key=>key, escapeHtml:value=>String(value), credChipsHtml:()=>'<chips>',
    custNoteField:()=>'', custApplyHtml:()=>'', groupPickerHtml:()=>'',
  });
  for (const family of ['codex', 'grok', 'copilot', 'kiro', 'windsurf', 'trae', 'zed']) {
    const html = context.renderSettingsAuthJump(family);
    assert.match(html, new RegExp(`data-open-keys-page="${family}"`));
    assert.ok(!html.includes('data-oauth-login'));
    assert.ok(!html.includes('data-login-family'));
  }
});


test('one saved key cannot become two tabs through a bare alias or deleted snapshot', () => {
  const context = load(['overviewAccountSnapshots'], {
    accountsCache:new Map([['minimax',[{id:'minimax@live'}]]]),
    lastSnapshots:[{id:'minimax'},{id:'minimax@live'},{id:'minimax@deleted'}],
    providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),
    providerFamily:id=>id.split('@')[0], isCardDisabled:()=>false,isBareHintCard:()=>false,
  });
  assert.deepEqual(Array.from(context.overviewAccountSnapshots('minimax'),row=>row.id),['minimax']);
});


test('an env or CLI backed bare provider remains visible with no saved accounts', () => {
  const context = load(['overviewAccountSnapshots'], {
    accountsCache:new Map([['minimax',[]]]),lastSnapshots:[{id:'minimax',status:'ok'},{id:'minimax@deleted',status:'ok'}],
    providerDefinition:family=>providerCatalog.find(p=>p.familyId===family),providerFamily:id=>id.split('@')[0],
    isCardDisabled:()=>false,isBareHintCard:()=>false,
  });
  assert.deepEqual(Array.from(context.overviewAccountSnapshots('minimax'),row=>row.id),['minimax']);
});


test('deleting a One/New API key removes its live card immediately', () => {
  const accountsCache = new Map([['onenewapi', [{ id: 'onenewapi@api1' }, { id: 'onenewapi@api2' }]]]);
  const lastSpend = [{ id: 'onenewapi@api1' }, { id: 'onenewapi@api2' }];
  const context = load(['forgetOneNewApiCards', 'onaSnapshotId'], {
    ONA_FAMILY: 'onenewapi',
    lastSnapshots: [{ id: 'onenewapi@api1' }, { id: 'onenewapi@api2' }],
    lastSpend, accountsCache, userSelectedAccountFor: new Map([['onenewapi', 'onenewapi@api2']]),
    requestRender: () => {}, customizeOpen: false, renderDrawerBody: () => {},
  });
  context.forgetOneNewApiCards(['api2']);
  assert.deepEqual(context.lastSnapshots.map((row) => row.id), ['onenewapi@api1']);
  assert.deepEqual(context.lastSpend.map((row) => row.id), ['onenewapi@api1']);
  assert.deepEqual(accountsCache.get('onenewapi').map((row) => row.id), ['onenewapi@api1']);
  assert.equal(context.userSelectedAccountFor.has('onenewapi'), false);
});

test('Claude pill right-click resolves an archive target even without a Pane account store', () => {
  const context = load(
    ['discoveredAccountEntry', 'managedAccountForCard', 'cardMenuShownAccount', 'archiveTargetFor', 'canArchiveAccount'],
    {
      providerDefinition: family => providerCatalog.find(p => p.familyId === family),
      isWebSessionFamily: family => providerCatalog.find(p => p.familyId === family)?.webSession === true,
    },
  );
  const snapshot = { id: 'claude@aaw09671', name: 'Claude — aaw09671@example.test' };
  const pill = context.cardMenuShownAccount('claude', 'claude@aaw09671', 'claude', [], snapshot);
  assert.equal(pill?.id, 'claude@aaw09671');
  assert.equal(pill?.label, 'Claude — aaw09671@example.test');
  assert.equal(context.archiveTargetFor(pill)?.id, 'claude@aaw09671');

  const barePill = context.cardMenuShownAccount('claude', 'claude', 'claude', [], { id: 'claude', name: 'Claude' });
  assert.equal(context.archiveTargetFor(barePill)?.id, 'claude');

  // Parent-card right-click keeps the old behaviour: no archive item when the
  // family has nothing in accountsCache.
  const parent = context.cardMenuShownAccount('claude', undefined, 'claude', [], { id: 'claude', name: 'Claude' });
  assert.equal(context.archiveTargetFor(parent), undefined);

  // Other families only get archive through their Pane account store.
  const foreign = context.cardMenuShownAccount('deepseek', 'deepseek@x', 'deepseek', [], { id: 'deepseek@x', name: 'x' });
  assert.equal(foreign, undefined);

  // The bare Codex CLI login stays non-archivable.
  const codex = context.cardMenuShownAccount('codex', 'codex', 'codex', [{ id: 'codex', label: 'CLI' }], { id: 'codex', name: 'Codex' });
  assert.equal(context.archiveTargetFor(codex), undefined);
});

test('card menu wires the archive item and click handler to the resolved sub-account', () => {
  const text = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  assert.ok(text.includes('const archiveAccountId = archiveTargetFor(shownAccount)?.id;'));
  assert.ok(text.includes('${archiveAccountId ? menuButton("archive-account", t("card.menu.archiveAccount"), "archive") : ""}'));
  assert.match(text, /else if \(action === "archive-account" && archiveAccountId\) \{\s*void archiveAccountById\(family, archiveAccountId, archiveAccountLabel\)/);
  assert.ok(text.includes('t("card.menu.archiveAccount")'));
});

test('archiving a Claude sub-account confirms, calls account_archive, and clears the card', async () => {
  const calls = [];
  let confirm = false;
  const context = load(['archiveAccountById'], {
    accountsCache: new Map([['claude', [{ id: 'claude@aaw09671', label: 'Claude — aaw' }]]]),
    t: key => key,
    appConfirm: async (opts) => { calls.push({ confirm: opts.message }); return confirm; },
    invoke: async (command, args) => { calls.push({ command, ...args }); },
    forgetAccountFromBoard: (family, cardId) => calls.push({ forget: `${family}|${cardId}` }),
    afterCredentialMutation: async (family) => calls.push({ after: family }),
    renderSettingsProviderKeys: () => calls.push({ render: true }),
  });
  assert.equal(await context.archiveAccountById('claude', 'claude@aaw09671', 'Claude — aaw'), false);
  assert.equal(calls.filter(call => call.command).length, 0, 'cancel must not archive');
  calls.length = 0;
  confirm = true;
  assert.equal(await context.archiveAccountById('claude', 'claude@aaw09671', 'Claude — aaw'), true);
  const invokeCall = calls.find(call => call.command === 'account_archive');
  assert.equal(invokeCall?.provider, 'claude');
  assert.equal(invokeCall?.cardId, 'claude@aaw09671');
  assert.ok(calls.some(call => call.forget === 'claude|claude@aaw09671'));
  assert.ok(calls.some(call => call.after === 'claude'));
});
