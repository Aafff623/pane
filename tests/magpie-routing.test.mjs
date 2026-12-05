import test from "node:test";
import assert from "node:assert/strict";
import { mergeRouting, routingGroups } from "../src/magpieRouting.ts";

const route = (id, seq, agent, group, session) => ({ id, seq, agent, group, session, accounts: [], observed: "" });
const group = { id: "group/normal", name: "Normal" };
const update = (routes, ids, reset = false) => ({ status: "ready", cursor: { pid: 1, seq: 3 }, routes, ids, reset, groups: null });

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
