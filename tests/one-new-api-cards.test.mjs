import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { oneNewApiCards } from "../src/oneNewApiCards.ts";

const tokenSite = {
  id: "site",
  name: "Panel",
  base_url: "https://panel.example",
  has_access_token: true,
  user_id: "42",
  keys: [],
};

test("a dashboard token and user id supply a named card without any API keys", () => {
  assert.deepEqual(oneNewApiCards(tokenSite), [{ id: "site", name: "Panel" }]);
  assert.deepEqual(oneNewApiCards({ ...tokenSite, name: "Renamed" }), [{ id: "site", name: "Renamed" }]);
  assert.deepEqual(oneNewApiCards({ ...tokenSite, user_id: "" }), []);
  assert.deepEqual(oneNewApiCards({ ...tokenSite, has_access_token: false }), []);
});

test("configured keys replace the token-only card and missing secrets do not create cards", () => {
  const empty = { id: "empty", label: "Missing", has_api_key: false };
  const live = { id: "key", label: "Primary", has_api_key: true };
  assert.deepEqual(oneNewApiCards({ ...tokenSite, keys: [empty] }), oneNewApiCards(tokenSite));
  assert.deepEqual(oneNewApiCards({ ...tokenSite, keys: [empty, live] }), [{ id: "key", name: "Panel · Primary" }]);
});

test("both create-key flows use the store's first-key result", () => {
  const source = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
  const enableCalls = [...source.matchAll(/await enableNewOneNewApiKey\((keyResult|created)\)/g)];
  assert.equal(enableCalls.length, 2);
  assert.match(source, /function enableNewOneNewApiKey\(\{ key_id: keyId, first_key: wasZeroKeys, site \}/);
});
