import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import ts from "typescript";
import { allHarnesses, resolveHarness } from "../src/harnessNames.ts";
import { mergeRouting, routingGroups, providerRoutingRows, routingAccountRows, routingSessions, reconciledCatalog, routingConnection, routingAgents, configurationEvidence, linkedRoutingAccount, harnessName, harnessVisualAlias } from "../src/magpieRouting.ts";

const route = (id, seq, agent, group, session) => ({ id, seq, agent, group, session, accounts: [], observed: "" });
const group = { id: "group/normal", name: "Normal" };
const update = (routes, ids, reset = false) => ({ status: "ready", cursor: { pid: 1, seq: 3 }, routes, ids, reset, groups: null });

test("OpenDesign matches exact route identities and keeps explicit links and unlink choices", () => {
  const accounts = [
    { id: "opendesign@third", magpieRouteKey: "route-c" },
    { id: "opendesign@first", magpieRouteKey: "route-a" },
    { id: "opendesign@second" },
  ];
  const match = (key, links, list = accounts, bindable = true) =>
    linkedRoutingAccount({ key, bindable }, list, links);
  assert.equal(match("route-a"), "opendesign@first");
  assert.equal(match("route-b"), undefined);
  assert.equal(match("route-b", { "route-b": "opendesign@second" }), "opendesign@second");
  assert.equal(match("route-c"), "opendesign@third");
  assert.equal(match("route-a", { "route-a": "unlinked" }), undefined);
  assert.equal(match("route-a", { "route-a": "opendesign@deleted" }), undefined);
  assert.equal(match("route-a", undefined, accounts, false), undefined);
  assert.equal(match("route-a", undefined, [...accounts, { id: "opendesign@collision", magpieRouteKey: "route-a" }]), undefined);
});

test("OpenDesign routing quota follows its verified account id regardless of the default card", () => {
  const main = ts.createSourceFile("main.ts", readFileSync(new URL("../src/main.ts", import.meta.url), "utf8"), ts.ScriptTarget.Latest, true);
  const functions = main.statements.filter((node) => ts.isFunctionDeclaration(node)
    && ["paneRoutingAccountId", "routingSnapshot", "routingAccountLabel", "maskRoutingAccountLabel"].includes(node.name?.text))
    .map((node) => node.getText(main)).join("\n");
  const accounts = [
    { id: "opendesign@new-default", label: "Build account" },
    { id: "opendesign@old-default", label: "Design account", magpieRouteKey: "route" },
  ];
  const staleDefault = { id: "opendesign", account_card_id: "opendesign@new-default", status: "ok" };
  const matched = { id: "opendesign@old-default", account_card_id: "opendesign@old-default", status: "ok" };
  const context = vm.createContext({
    linkedRoutingAccount, accountsCache: new Map([["opendesign", accounts]]), config: {},
    providerFamily: (id) => id.split("@")[0], isCardDisabled: () => false,
    lastSnapshots: [staleDefault, matched], labelForAccount: (id) => accounts.find((account) => account.id === id).label,
  });
  vm.runInContext(ts.transpile(functions), context);
  const route = { provider: "opendesign", key: "route", bindable: true, label: "sk-example" };
  assert.equal(context.routingSnapshot(route), matched);
  assert.equal(context.routingAccountLabel(route), "Design account");
  accounts[1].label = "Renamed design account";
  assert.equal(context.routingAccountLabel(route), "Renamed design account");
  accounts[1].label = "designer@example.invalid";
  assert.equal(context.routingAccountLabel(route), "des***@e***");
  assert.equal(context.routingSnapshot({ ...route, key: "unknown" }), undefined);
  matched.stale = true;
  assert.equal(context.routingSnapshot(route), undefined);
});

test("incremental trace replaces by sequence and removes evicted identities", () => {
  const recent = route(1, 4, "codex", group, "first");
  const stale = route(1, 2, "codex", group, "first");
  const old = new Map([[1, recent], [2, route(2, 3, "codex", group, "second")]]);
  assert.deepEqual([...mergeRouting(old, update([stale], [1])).values()], [recent]);
  assert.equal(old.size, 2);
  assert.equal(mergeRouting(old, update([], [], true)).size, 0);
  const replacement = route(1, 1, "claude", null, null);
  assert.deepEqual([...mergeRouting(old, update([replacement], [1], true)).values()], [replacement]);
});

test("same group groups concurrent sibling sessions while independent harnesses and scoped groups stay distinct", () => {
  const rows = [
    route(1, 1, "codex", group, "first"),
    route(2, 2, "codex", group, "second"),
    route(3, 3, "claude", group, "third"),
    route(4, 4, "codex", { ...group, id: "remote/group/normal" }, "fourth"),
    route(5, 5, "codex", null, "fifth"),
  ];
  const codex = [...routingGroups(rows, "codex")];
  assert.deepEqual(codex.map((entry) => entry.routes.map((item) => item.id)), [[5], [4], [2, 1]]);
  assert.deepEqual([...routingGroups(rows, "claude")].flatMap((entry) => entry.routes.map((item) => item.id)), [3]);
});

test("live requests stay separate while idle and historical sessions collapse by account and model", () => {
  const account = (id, state, model = "m") => ({ id, state, model, provider: "codex", plan: "Team" });
  const history = { ...route(1, 1, "codex", group, "first"), accounts: [account("a", "responded"), account("b", "idle")] };
  const recent = { ...route(2, 2, "codex", group, "second"), accounts: [account("a", "idle"), account("b", "failed"), account("b", "responded", "m2")] };
  const firstLive = { ...route(3, 3, "codex", group, "same"), accounts: [account("a", "waiting")] };
  const secondLive = { ...route(4, 4, "codex", group, "same"), accounts: [account("a", "responding")] };
  const [provider] = providerRoutingRows([history, recent, firstLive, secondLive]);
  assert.deepEqual(provider.live.map(({ route }) => route.id), [4, 3]);
  assert.deepEqual(provider.history.map(({ account }) => [account.id, account.model, account.state]), [["b", "m", "failed"], ["b", "m2", "responded"]]);
});

test("account rows group by provider and account while keeping concurrent request states and session identity", () => {
  const account = (provider, state) => ({ id: "shared", provider, state, model: "model" });
  const request = (id, session, ...accounts) => ({
    ...route(id, id, "codex", group, session), accounts, session_title: "Same title",
  });
  const rows = routingAccountRows([
    request(1, "older", account("other", "failed")),
    request(2, "first", account("codex", "waiting")),
    request(3, "first", account("codex", "responding"), account("claude", "fallback")),
    request(4, "second", account("codex", "waiting")),
    request(5, null, account("codex", "waiting")),
    request(6, null, account("codex", "responding")),
  ]);
  const codex = rows.find(({ rows: readings }) => readings[0].account.provider === "codex");
  assert.equal(rows.length, 3);
  assert.deepEqual([...routingSessions(codex.live)].map((requests) => requests.map(({ route }) => route.id)), [[6], [5], [4], [3, 2]]);
  assert.deepEqual(rows.find((entry) => entry.rows[0].account.provider === "claude").paths.map(({ account }) => account.state), ["fallback"]);
  assert.deepEqual(rows.find((entry) => entry.rows[0].account.provider === "other").paths, []);
});

test("catalog retains unchanged results, clears empty or invalid updates and discards previous process on reset", () => {
  assert.deepEqual(reconciledCatalog([group], false, null), [group]);
  assert.deepEqual(reconciledCatalog([group], false, []), []);
  assert.deepEqual(reconciledCatalog([group], true, null), []);
  const next = { id: "group/new", name: "New" };
  assert.deepEqual(reconciledCatalog([group], true, [next]), [next]);
});

test("connections converge from the same Harness and end at each measured group", () => {
  assert.equal(routingConnection({ x: 90, y: 15 }, { x: 120, y: 25 }), "M 90 15 C 105 15, 105 25, 120 25");
  assert.equal(routingConnection({ x: 90, y: 15 }, { x: 120, y: 400 }), "M 90 15 C 105 15, 105 400, 120 400");
});

test("harness labels and product icons cover known tools and keep custom names readable", () => {
  assert.equal(harnessName("codex"), "Codex");
  assert.equal(harnessName("claude"), "Claude Code");
  assert.equal(harnessName("opencode"), "OpenCode");
  assert.equal(harnessName("dsh"), "DeepSeek Harness");
  assert.equal(harnessName("omp"), "Oh My Pi");
  assert.equal(harnessName("pi"), "Pi");
  assert.equal(harnessName("productx"), "ProductX");
  assert.equal(harnessName("my_custom_tool"), "My Custom Tool");
  assert.equal(harnessVisualAlias("claude-code"), "claude");
  assert.equal(harnessVisualAlias("deepseek-harness"), "dsh");
  assert.equal(harnessVisualAlias("dsh"), "dsh");
});

test("Harness aliases and fuzzy names resolve to canonical products", () => {
  const cases = [
    ["Claude Code v2.1.3", "claude", "Claude Code"],
    ["claudecode", "claude", "Claude Code"],
    ["cc", "claude", "Claude Code"],
    ["claud code", "claude", "Claude Code"],
    ["deepseek-harness", "dsh", "DeepSeek Harness"],
    ["ds", "dsh", "DeepSeek Harness"],
    ["Open Code CLI", "opencode", "OpenCode"],
    ["gh copilot", "copilot", "Copilot CLI"],
    ["gmini cli", "gemini", "Gemini CLI"],
    ["openai codex", "codex", "Codex"],
    ["codex-cli/0.55", "codex", "Codex"],
    ["factory droid", "factory", "Factory Droid"],
    ["CherryStudio", "cherry-studio", "Cherry Studio"],
    ["roo code", "roo", "Roo Code"],
  ];
  for (const [raw, id, name] of cases) {
    assert.deepEqual(resolveHarness(raw), { id, name, matched: true }, raw);
  }
});

test("Harness catalog covers the common desktop and CLI tools with unique identities", () => {
  const catalog = allHarnesses();
  assert.ok(catalog.length >= 35);
  assert.equal(new Set(catalog.map(({ id }) => id)).size, catalog.length);
  for (const entry of catalog) {
    assert.deepEqual(resolveHarness(entry.name), { id: entry.id, name: entry.name, matched: true }, entry.name);
    assert.deepEqual(resolveHarness(entry.id), { id: entry.id, name: entry.name, matched: true }, entry.id);
  }
});

test("ambiguous or unrelated Harness names stay custom instead of guessing", () => {
  for (const raw of ["open", "co", "normal", "unknown-agent", "ProductX"]) {
    assert.equal(resolveHarness(raw).matched, false, raw);
  }
  assert.deepEqual(resolveHarness("ProductX"), { id: "productx", name: "ProductX", matched: false });
});

test("Harness filters compare canonical identities rather than raw trace aliases", () => {
  const rows = [
    route(1, 1, "claude-code", group, "first"),
    route(2, 2, "dsh", group, "second"),
    route(3, 3, "deepseek-harness", group, "third"),
    route(4, 4, "codex", group, "fourth"),
  ];
  assert.deepEqual([...routingGroups(rows, "claude")].flatMap(({ routes }) => routes.map((item) => item.id)), [1]);
  assert.deepEqual([...routingGroups(rows, "dsh")].flatMap(({ routes }) => routes.map((item) => item.id)), [3, 2]);
});

test("Harness menu markup and handlers share one option key and toggle in place", () => {
  const source = readFileSync(new URL("../src/ui/magpieRoutingPanel.ts", import.meta.url), "utf8");
  assert.match(source, /data-mp-harness-option=/);
  assert.match(source, /dataset\.mpHarnessOption/);
  assert.doesNotMatch(source, /mpHarnesOption/);
  assert.match(source, /function setHarnessMenu/);
  const paint = source.slice(source.indexOf("function paint("), source.indexOf("function setHarnessMenu"));
  assert.ok(paint.indexOf("const focusedOption") >= 0, "paint must capture the focused option before rebuilding");
  assert.ok(paint.indexOf("const focusedOption") < paint.indexOf("host.innerHTML"));
  assert.ok(paint.indexOf("dataset.mpHarnessOption === focusedOption") > paint.indexOf("host.innerHTML"));
});

test("catalog visibility never creates a Harness and separate local bindings stay distinct", () => {
  const traces = [route(1, 1, "claude", group, "one")];
  assert.deepEqual(routingAgents(traces), ["claude"]);
  const configuration = {
    groups: [], visible: { codex: ["group/visible"] },
    bindings: [
      { harness: "codex", groups: ["group/one"], source: 1 },
      { harness: "codex", groups: ["group/two"], source: 2 },
    ],
  };
  assert.deepEqual(configurationEvidence(configuration, "codex"), {
    visible: ["group/visible"],
    bindings: configuration.bindings,
  });
  assert.deepEqual(routingAgents(traces), ["claude"]);
});

test("hiding keeps low-frequency polling without clearing the cache, and detaching keeps background sync warm", async () => {
  const source = readFileSync(new URL("../src/ui/magpieRoutingPanel.ts", import.meta.url), "utf8")
    .replace(/^import .*;\r?\n/gm, "").replace(/\bexport\s+/g, "");
  const timers = new Map();
  const inflight = [];
  const document = { hidden: false, activeElement: null };
  const context = vm.createContext({
    document, ResizeObserver: class { disconnect() {} },
    t: (key) => key, routingGroups, mergeRouting, reconciledCatalog, routingAgents, configurationEvidence,
    invoke: (_command, { cursor }) => new Promise((resolve) => inflight.push({ cursor, resolve })),
    setTimeout: (callback) => { const token = Symbol(); timers.set(token, callback); return token; },
    clearTimeout: (token) => timers.delete(token),
  });
  const panel = vm.runInContext(`${ts.transpile(source)}\ncreateMagpieRoutingPanel()`, context);
  const host = {
    dataset: {}, innerHTML: "", contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener() {}, toggleAttribute() {},
  };
  const tick = () => new Promise(setImmediate);
  panel.sync(host);
  assert.equal(inflight.length, 1);
  panel.visibility(true);
  inflight.shift().resolve({ status: "missing" });
  await tick();
  assert.equal(timers.size, 1);
  assert.match(host.innerHTML, /routing.missing/);
  panel.visibility(false);
  assert.equal(inflight[0].cursor, null);
  inflight.shift().resolve(update([], [], true));
  await tick();
  assert.equal(timers.size, 1);
  assert.match(host.innerHTML, /routing.empty/);
  panel.sync(null);
  assert.equal(inflight.length, 1);
  inflight.shift().resolve(update([], [], true));
  await tick();
  panel.sync(host);
  assert.match(host.innerHTML, /routing.empty/);
  assert.equal(inflight.length, 1);
});

test("a hidden gateway pauses polling and visibility(false) resumes it", async () => {
  const source = readFileSync(new URL("../src/ui/magpieRoutingPanel.ts", import.meta.url), "utf8")
    .replace(/^import .*;\r?\n/gm, "").replace(/\bexport\s+/g, "");
  const timers = new Map();
  const inflight = [];
  const document = { hidden: false, activeElement: null };
  const context = vm.createContext({
    document, ResizeObserver: class { disconnect() {} },
    t: (key) => key, routingGroups, mergeRouting, reconciledCatalog, routingAgents, configurationEvidence,
    invoke: (_command, { cursor }) => new Promise((resolve) => inflight.push({ cursor, resolve })),
    setTimeout: (callback) => { const token = Symbol(); timers.set(token, callback); return token; },
    clearTimeout: (token) => timers.delete(token),
  });
  const panel = vm.runInContext(`${ts.transpile(source)}\ncreateMagpieRoutingPanel()`, context);
  const host = {
    dataset: {}, innerHTML: "", contains: () => false, querySelector: () => null, querySelectorAll: () => [],
    addEventListener() {}, toggleAttribute() {},
  };
  const tick = () => new Promise(setImmediate);
  panel.sync(host);
  inflight.shift().resolve({ status: "hidden" });
  await tick();
  assert.equal(timers.size, 0);
  panel.visibility(false);
  assert.equal(inflight.length, 1);
  inflight.shift().resolve(update([], [], true));
  await tick();
  assert.match(host.innerHTML, /routing.empty/);
});
