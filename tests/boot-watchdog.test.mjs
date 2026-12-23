import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
const match = html.match(/<script>\s*(\(function \(\) \{[\s\S]*?\}\)\(\);)\s*<\/script>/);
assert.ok(match, "inline boot watchdog script not found in index.html");
const script = match[1];

function loadWatchdog(initialStorage = {}) {
  const timers = new Map();
  let nextTimer = 1;
  const storage = new Map(Object.entries(initialStorage));
  const reports = [];
  const listeners = [];
  let reloads = 0;
  const classes = new Set();
  const window = {
    sessionStorage: {
      getItem: (key) => (storage.has(key) ? storage.get(key) : null),
      setItem: (key, value) => storage.set(key, String(value)),
      removeItem: (key) => storage.delete(key),
    },
    location: { reload: () => { reloads += 1; } },
    setTimeout: (fn, ms) => {
      const id = nextTimer++;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    __TAURI_INTERNALS__: {
      invoke: (command, args) => {
        reports.push({ command, args });
        return Promise.resolve();
      },
    },
    addEventListener: (type, fn) => { listeners.push({ type, fn }); },
  };
  const document = {
    documentElement: {
      classList: {
        add: (name) => classes.add(name),
        contains: (name) => classes.has(name),
      },
    },
  };
  const context = vm.createContext({ window, document, Date });
  vm.runInContext(script, context);
  return {
    window,
    document,
    timers,
    storage,
    reports,
    listeners,
    reloads: () => reloads,
    classes,
    fireTimeout: () => {
      for (const [, timer] of [...timers]) timer.fn();
    },
  };
}

test("boot watchdog reloads once after the ready timeout, then shows recovery", () => {
  const first = loadWatchdog();
  assert.equal(first.timers.size, 1);
  const [timer] = first.timers.values();
  assert.equal(timer.ms, 9000);
  assert.equal(first.window.__paneBoot.timeoutMs, 9000);

  first.fireTimeout();
  assert.equal(first.reloads(), 1);
  assert.equal(first.storage.get("pane.bootReloadAttempted"), "1");
  assert.ok(first.reports.some((r) => r.args.event === "boot_timeout_reload"));
  assert.equal(first.classes.has("boot-timeout"), false);

  // Same sessionStorage after reload: no second reload, recovery is shown.
  const second = loadWatchdog({ "pane.bootReloadAttempted": "1" });
  second.fireTimeout();
  assert.equal(second.reloads(), 0);
  assert.equal(second.classes.has("boot-timeout"), true);
  assert.ok(second.reports.some((r) => r.args.event === "boot_timeout_recovery"));
});

test("boot watchdog cancels on ready and logs the elapsed time", () => {
  const page = loadWatchdog();
  page.window.__paneBoot.ready();
  assert.equal(page.timers.size, 0);
  assert.equal(page.storage.has("pane.bootReloadAttempted"), false);
  const ready = page.reports.find((r) => r.args.event === "ui_ready");
  assert.ok(ready, "ui_ready must be reported");
  assert.match(String(ready.args.detail), /^\d+ms$/);
  page.fireTimeout();
  assert.equal(page.reloads(), 0);
  assert.equal(page.classes.has("boot-timeout"), false);
});

test("boot watchdog reports resource and script load errors", () => {
  const page = loadWatchdog();
  const listener = page.listeners.find((entry) => entry.type === "error");
  assert.ok(listener);
  listener.fn({ target: { tagName: "SCRIPT", src: "http://127.0.0.1:1420/src/main.ts?t=1" } });
  listener.fn({ message: "Uncaught SyntaxError: bad" });
  const events = page.reports.map((r) => r.args.event);
  assert.ok(events.includes("webview_resource_failed"));
  assert.ok(events.includes("webview_script_error"));
  const resource = page.reports.find((r) => r.args.event === "webview_resource_failed");
  assert.equal(resource.args.detail, "script http://127.0.0.1:1420/src/main.ts");
  assert.equal(resource.command, "report_startup_event");
});
