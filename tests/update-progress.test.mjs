import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import ts from "typescript";

const source = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
const updateFlow = source.slice(source.indexOf("type UpdateProgress ="), source.indexOf("let checkingUpdate ="));

function harness() {
  const label = {};
  const retry = {};
  const meter = {
    hidden: false,
    value: null,
    setAttribute() {},
    removeAttribute() { this.value = null; },
  };
  const updateButton = { disabled: false };
  const row = {
    dataset: {},
    querySelector(selector) {
      return { progress: meter, ".app-update-text": label, button: retry }[selector];
    },
  };
  const calls = [];
  const pending = [];
  const context = vm.createContext({
    document: { querySelector: (selector) => selector === "#app-update-progress" ? row : updateButton },
    t: (key, values) => ({ key, values }),
    aboutUpdateSync: null,
    renderBuildInfo() {},
    updateErrorText: String,
    invoke(command) {
      calls.push(command);
      return new Promise((resolve, reject) => pending.push({ resolve, reject }));
    },
  });
  vm.runInContext(ts.transpile(updateFlow), context);
  return { apply: context.applyUpdateProgress, start: context.startUpdate, label, retry, meter, updateButton, calls, pending };
}

test("an update click starts one download and renders its byte percentage inline", () => {
  const view = harness();
  view.start();
  view.start();
  assert.deepEqual(view.calls, ["install_update"]);
  assert.equal(view.label.textContent.key, "update.check");
  assert.equal(view.updateButton.disabled, true);
  view.apply({ phase: "downloading", percent: null });
  assert.equal(view.meter.value, null);
  view.apply({ phase: "downloading", percent: 47 });
  assert.equal(view.meter.value, 47);
  assert.equal(view.label.textContent.key, "update.downloadPercent");
  assert.equal(view.label.textContent.values.percent, 47);
  view.apply({ phase: "verifying" });
  assert.equal(view.label.textContent.key, "update.verifying");
  view.apply({ phase: "installing" });
  assert.equal(view.label.textContent.key, "update.installing");
});

test("a failed update restores the action and a stale response cannot overwrite a retry", async () => {
  const view = harness();
  view.start();
  view.apply({ phase: "failed", error: "offline" });
  assert.equal(view.meter.hidden, true);
  assert.equal(view.retry.hidden, false);
  assert.equal(view.updateButton.disabled, false);
  view.start();
  view.pending[0].reject("offline");
  await new Promise(setImmediate);
  assert.equal(view.label.textContent.key, "update.check");
  assert.equal(view.retry.hidden, true);
  assert.deepEqual(view.calls, ["install_update", "install_update"]);
});

test("a second window joins the download already in progress", async () => {
  const view = harness();
  view.start();
  view.pending[0].resolve({ phase: "downloading", percent: 61 });
  await new Promise(setImmediate);
  assert.equal(view.meter.value, 61);
  assert.equal(view.updateButton.disabled, true);
});
