import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import ts from 'typescript';
import { providerCatalog } from '../src/providerCatalog.ts';
import { archiveBlockReason, archiveBlockReasonText, cardMenuArchiveTarget, menuAccountContext, resolveMenuAccount } from '../src/accountMenu.ts';

const source = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
function loadMainFunctions(names, bindings) {
  const functions = source.statements.filter(node => ts.isFunctionDeclaration(node) && names.includes(node.name?.text));
  assert.equal(functions.length, names.length);
  const context = vm.createContext({ ...bindings });
  vm.runInContext(ts.transpile(functions.map(node => node.getText(source)).join('\n'), { target: ts.ScriptTarget.ES2020 }), context);
  return context;
}

function pillTarget(family, accountId) {
  const pill = { dataset: { cardAccount: `${family}|${accountId}` } };
  return { closest: (selector) => selector === '[data-card-account], [data-card-pin]' ? pill : null };
}

function pinTarget(family, accountId) {
  const pin = { dataset: { cardPin: `${family}|${accountId}` } };
  return { closest: (selector) => selector === '[data-card-account], [data-card-pin]' ? pin : null };
}

test('OpenDesign pill right-click targets each pill account including the bare-id default', () => {
  const accounts = [
    { id: 'opendesign@laiyi', label: 'laiyif68@' },
    { id: 'opendesign@junfen', label: 'junfennie162' },
    { id: 'opendesign@aaw', label: 'aaw09671' },
  ];
  const snapshots = {
    opendesign: { id: 'opendesign', account_card_id: 'opendesign@laiyi', name: 'OpenDesign — laiyif68@' },
    'opendesign@junfen': { id: 'opendesign@junfen', account_card_id: 'opendesign@junfen', name: 'OpenDesign — junfennie162' },
    'opendesign@aaw': { id: 'opendesign@aaw', account_card_id: 'opendesign@aaw', name: 'OpenDesign — aaw09671' },
  };
  const expected = {
    opendesign: 'opendesign@laiyi',
    'opendesign@junfen': 'opendesign@junfen',
    'opendesign@aaw': 'opendesign@aaw',
  };
  for (const [pillId, archiveId] of Object.entries(expected)) {
    const contextAccount = menuAccountContext('opendesign', pillTarget('opendesign', pillId));
    assert.equal(contextAccount, pillId);
    const target = cardMenuArchiveTarget('opendesign', contextAccount, contextAccount, accounts, snapshots[pillId]);
    assert.equal(target?.id, archiveId, `pill ${pillId} must archive its own account`);
    assert.equal(archiveBlockReason('opendesign', target?.id), undefined);
  }
  // The snapshot's stable account id wins over list order for the bare pill.
  const shuffled = [accounts[1], accounts[0], accounts[2]];
  assert.equal(cardMenuArchiveTarget('opendesign', 'opendesign', 'opendesign', shuffled, snapshots.opendesign)?.id, 'opendesign@laiyi');
});

test('OpenDesign pill resolution survives an empty account cache through the snapshot account link', () => {
  const snapshot = { id: 'opendesign', account_card_id: 'opendesign@laiyi', name: 'OpenDesign — laiyif68@' };
  const target = cardMenuArchiveTarget('opendesign', 'opendesign', 'opendesign', [], snapshot);
  assert.equal(target?.id, 'opendesign@laiyi');
  assert.equal(target?.label, 'OpenDesign — laiyif68@');
  const extra = cardMenuArchiveTarget('opendesign', 'opendesign@aaw', 'opendesign@aaw', [], {
    id: 'opendesign@aaw', account_card_id: 'opendesign@aaw', name: 'OpenDesign — aaw09671',
  });
  assert.equal(extra?.id, 'opendesign@aaw');
});

test('the head pin right-click resolves the shown account too', () => {
  const accounts = [{ id: 'opendesign@a', label: 'A' }, { id: 'opendesign@b', label: 'B' }];
  assert.equal(menuAccountContext('opendesign', pinTarget('opendesign', 'opendesign@b')), 'opendesign@b');
  const target = cardMenuArchiveTarget('opendesign', 'opendesign@b', 'opendesign@b', accounts, { id: 'opendesign@b', account_card_id: 'opendesign@b' });
  assert.equal(target?.id, 'opendesign@b');
});

test('folded-default families map their bare first pill to the first account row', () => {
  for (const family of ['opendesign', 'tokenrhythm', 'deepseek', 'minimax']) {
    const accounts = [{ id: `${family}@first`, label: 'First' }, { id: `${family}@second`, label: 'Second' }];
    const contextAccount = menuAccountContext(family, pillTarget(family, family));
    assert.equal(contextAccount, family);
    const target = cardMenuArchiveTarget(family, contextAccount, contextAccount, accounts, { id: family, name: family });
    assert.equal(target?.id, `${family}@first`, family);
    const second = cardMenuArchiveTarget(family, `${family}@second`, `${family}@second`, accounts, { id: `${family}@second` });
    assert.equal(second?.id, `${family}@second`, family);
  }
});

test('Codex managed logins archive while the bare official CLI login is blocked with a reason', () => {
  const accounts = [{ id: 'codex', label: 'CLI' }, { id: 'codex@extra', label: 'Extra' }];
  assert.equal(cardMenuArchiveTarget('codex', 'codex', 'codex', accounts, { id: 'codex', name: 'Codex' }), undefined);
  assert.equal(archiveBlockReason('codex', 'codex'), 'codex-cli');
  assert.ok(archiveBlockReasonText('codex-cli').length > 8);
  assert.equal(cardMenuArchiveTarget('codex', 'codex@extra', 'codex@extra', accounts, { id: 'codex@extra', name: 'Codex — extra' })?.id, 'codex@extra');
});

test('discovered Claude cards resolve from the snapshot without a Pane account store', () => {
  assert.equal(cardMenuArchiveTarget('claude', 'claude@aaw09671', 'claude@aaw09671', [], { id: 'claude@aaw09671', name: 'Claude — aaw09671@example.test' })?.id, 'claude@aaw09671');
  const bare = cardMenuArchiveTarget('claude', 'claude', 'claude', [], { id: 'claude', name: 'Claude — local@example.test' });
  assert.equal(bare?.id, 'claude');
  assert.equal(bare?.label, 'Claude — local@example.test');
});

test('custom-store relay keys and every multi-account pill family resolve archive targets', () => {
  const onenew = [{ id: 'onenewapi@key1', label: 'Relay' }];
  assert.equal(cardMenuArchiveTarget('onenewapi', 'onenewapi@key1', 'onenewapi@key1', onenew, { id: 'onenewapi@key1' })?.id, 'onenewapi@key1');
  assert.equal(archiveBlockReason('onenewapi', 'onenewapi@key1'), undefined);
  assert.equal(archiveBlockReason('deepseek', 'opendesign@a'), 'unresolved');
  assert.equal(menuAccountContext('deepseek', pillTarget('opendesign', 'opendesign@a')), undefined);
  assert.equal(menuAccountContext('deepseek', { closest: () => null }), undefined);
  const singleLocal = cardMenuArchiveTarget('copilot', 'copilot', 'copilot', [{ id: 'copilot@x', label: 'X' }], { id: 'copilot' });
  assert.equal(singleLocal, undefined, 'bare non-folded local card has no resolvable account id');
  assert.equal(cardMenuArchiveTarget('copilot', 'copilot@x', 'copilot@x', [{ id: 'copilot@x', label: 'X' }], { id: 'copilot@x' })?.id, 'copilot@x');
  assert.equal(resolveMenuAccount('deepseek', 'deepseek@x', [], { id: 'deepseek@x', name: 'x' })?.id, 'deepseek@x');
  assert.equal(cardMenuArchiveTarget('codex', 'codex@x', 'codex@x', [], { id: 'codex@x', name: 'Codex — x' })?.id, 'codex@x');
});

test('OpenDesign rendered pill ids from the merged card align with each account archive target', () => {
  const accounts = [
    { id: 'opendesign@laiyi', label: 'laiyif68@' },
    { id: 'opendesign@junfen', label: 'junfennie162' },
    { id: 'opendesign@aaw', label: 'aaw09671' },
  ];
  const snapshots = [
    { id: 'opendesign', account_card_id: 'opendesign@laiyi', name: 'OpenDesign — laiyif68@' },
    { id: 'opendesign@junfen', account_card_id: 'opendesign@junfen', name: 'OpenDesign — junfennie162' },
    { id: 'opendesign@aaw', account_card_id: 'opendesign@aaw', name: 'OpenDesign — aaw09671' },
  ];
  const context = loadMainFunctions(['overviewAccountSnapshots'], {
    accountsCache: new Map([['opendesign', accounts]]),
    lastSnapshots: snapshots,
    providerDefinition: family => providerCatalog.find(p => p.familyId === family),
    providerFamily: id => id.split('@')[0],
    isWebSessionFamily: family => providerCatalog.find(p => p.familyId === family)?.webSession === true,
    isCardDisabled: () => false,
    isBareHintCard: () => false,
  });
  const ids = context.overviewAccountSnapshots('opendesign').map(snapshot => snapshot.id);
  assert.deepEqual(ids, ['opendesign', 'opendesign@junfen', 'opendesign@aaw']);
  const expected = ['opendesign@laiyi', 'opendesign@junfen', 'opendesign@aaw'];
  ids.forEach((pillId, index) => {
    const target = cardMenuArchiveTarget(
      'opendesign',
      menuAccountContext('opendesign', pillTarget('opendesign', pillId)),
      pillId,
      accounts,
      snapshots.find(snapshot => snapshot.id === pillId),
    );
    assert.equal(target?.id, expected[index], `rendered pill ${pillId}`);
  });
});

test('archiving the OpenDesign default pill removes only that account from the board', () => {
  const accountsCache = new Map([['opendesign', [
    { id: 'opendesign@laiyi', label: 'laiyif68@' },
    { id: 'opendesign@junfen', label: 'junfennie162' },
    { id: 'opendesign@aaw', label: 'aaw09671' },
  ]]]);
  const context = loadMainFunctions(['forgetAccountFromBoard'], {
    config: {},
    patchConfig: async () => {},
    providerDefinition: family => providerCatalog.find(p => p.familyId === family),
    isWebSessionFamily: family => providerCatalog.find(p => p.familyId === family)?.webSession === true,
    accountsCache,
    archivedAccountsCache: new Map(),
    lastSnapshots: [
      { id: 'opendesign' }, { id: 'opendesign@junfen' }, { id: 'opendesign@aaw' },
    ],
    lastSpend: [{ id: 'opendesign' }, { id: 'opendesign@junfen' }],
    accountProbeSnapshots: new Map(),
    userSelectedAccountFor: new Map([['opendesign', 'opendesign']]),
    reconcileAccountLayout: () => {},
    requestRender: () => {},
    customizeOpen: false,
  });
  context.forgetAccountFromBoard('opendesign', 'opendesign@laiyi', 0, false);
  assert.deepEqual(context.accountsCache.get('opendesign').map(entry => entry.id), ['opendesign@junfen', 'opendesign@aaw']);
  assert.deepEqual(context.lastSnapshots.map(snapshot => snapshot.id), ['opendesign@junfen', 'opendesign@aaw']);
  assert.deepEqual(context.lastSpend.map(spend => spend.id), ['opendesign@junfen']);
  assert.equal(context.userSelectedAccountFor.has('opendesign'), false);
});

test('the card menu wires the archive item and handler to the resolved pill account', () => {
  const text = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  assert.ok(text.includes('const contextAccount = menuAccountContext(family, contextPoint?.target);'));
  assert.ok(text.includes('const archiveTarget = cardMenuArchiveTarget(family, contextAccount, shownId, familyAccounts, shownSnapshot);'));
  assert.ok(text.includes('const archiveAccountId = archiveTarget?.id;'));
  assert.ok(text.includes('${archiveAccountId ? menuButton("archive-account", t("card.menu.archiveAccount"), "archive") : ""}'));
  assert.match(text, /else if \(action === "archive-account" && archiveAccountId\) \{\s*void archiveAccountById\(family, archiveAccountId, archiveAccountLabel\)/);
});
