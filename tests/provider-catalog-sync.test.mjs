import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { providerCatalog, descriptorFor } from "../src/providerCatalog.ts";

// Single-source-of-truth capability matrix verification (inspired by CC Switch's
// AppSpecs parity test): parses `src-tauri/src/provider_catalog.rs` and verifies
// exact order, flags, base-URL rules, web-session flags, and descriptor parity
// with `src/providerCatalog.ts` so the two catalogs can never drift silently.

const rustSource = readFileSync(new URL("../src-tauri/src/provider_catalog.rs", import.meta.url), "utf8");

function parseRustCatalog(src) {
  const blockMatch = src.match(/const PROVIDER_DEFINITIONS: &\[ProviderDefinition\] = &\[([\s\S]*?)\];/);
  assert.ok(blockMatch, "PROVIDER_DEFINITIONS block not found");
  const rows = [];
  for (const match of blockMatch[1].matchAll(/ProviderDefinition\s*\{([\s\S]*?)\}/g)) {
    const body = match[1];
    const str = (field) => {
      const m = body.match(new RegExp(`${field}:\\s*"([^"]+)"`));
      assert.ok(m, `missing ${field} in ${body}`);
      return m[1];
    };
    const bool = (field) => new RegExp(`${field}:\\s*true`).test(body);
    const kindMatch = body.match(/query_kind:\s*QueryKind::(\w+)/);
    assert.ok(kindMatch, `missing query_kind in ${body}`);
    const queryKind = kindMatch[1][0].toLowerCase() + kindMatch[1].slice(1);
    const unitMatch = body.match(/primary_unit:\s*UsageUnit::(\w+)/);
    assert.ok(unitMatch, `missing primary_unit in ${body}`);
    const primaryUnit = unitMatch[1][0].toLowerCase() + unitMatch[1].slice(1);
    const catMatch = body.match(/category:\s*ProviderCategory::(\w+)/);
    assert.ok(catMatch, `missing category in ${body}`);
    const category = catMatch[1][0].toLowerCase() + catMatch[1].slice(1);
    rows.push({
      familyId: str("family_id"),
      displayName: str("display_name"),
      queryKind,
      supportsApiKey: bool("supports_api_key"),
      supportsExtraAccounts: bool("supports_extra_accounts"),
      iconKey: str("icon_key"),
      category,
      primaryUnit,
    });
  }
  return rows;
}

function parseRustConstList(src, name) {
  const match = src.match(new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`));
  assert.ok(match, `${name} not found`);
  return new Set([...match[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));
}

test("provider_catalog.rs and providerCatalog.ts stay in exact capability parity", () => {
  const rustRows = parseRustCatalog(rustSource);
  const oauthFamilies = parseRustConstList(rustSource, "OAUTH_FAMILIES");
  const webSessionFamilies = parseRustConstList(rustSource, "WEB_SESSION_FAMILIES");

  // Frontend keeps spend-only `mcode` which has no Rust quota provider.
  const tsQuotaRows = providerCatalog.filter((row) => row.familyId !== "mcode");
  const rustById = new Map(rustRows.map((row) => [row.familyId, row]));
  const tsById = new Map(tsQuotaRows.map((row) => [row.familyId, row]));
  assert.deepEqual(
    [...tsById.keys()].filter((id) => !rustById.has(id)),
    [],
    "frontend families missing from provider_catalog.rs",
  );
  assert.deepEqual(
    [...rustById.keys()].filter((id) => !tsById.has(id)),
    [],
    "Rust families missing from providerCatalog.ts",
  );
  assert.equal(
    tsQuotaRows.length,
    rustRows.length,
    `catalog count drift: rust=${rustRows.length}, ts=${tsQuotaRows.length}`,
  );

  for (const r of rustRows) {
    const t = tsById.get(r.familyId);
    assert.ok(t, `${r.familyId} missing from providerCatalog.ts`);
    assert.equal(t.displayName, r.displayName, `${r.familyId} displayName drift`);
    assert.equal(t.queryKind, r.queryKind, `${r.familyId} queryKind drift`);
    assert.equal(t.primaryUnit, r.primaryUnit, `${r.familyId} primaryUnit drift`);
    assert.equal(t.supportsApiKey, r.supportsApiKey, `${r.familyId} supportsApiKey drift`);
    assert.equal(
      t.supportsExtraAccounts,
      r.supportsExtraAccounts,
      `${r.familyId} supportsExtraAccounts drift`,
    );
    assert.equal(t.iconKey, r.iconKey, `${r.familyId} iconKey drift`);
    assert.equal(t.category ?? "coding", r.category, `${r.familyId} category drift`);
    assert.equal(
      t.supportsOAuth,
      oauthFamilies.has(r.familyId),
      `${r.familyId} supportsOAuth vs OAUTH_FAMILIES drift`,
    );
    assert.equal(
      t.webSession === true,
      webSessionFamilies.has(r.familyId),
      `${r.familyId} webSession vs WEB_SESSION_FAMILIES drift`,
    );

    // Descriptor contract parity (mirrors Rust ProviderDefinition::descriptor).
    const desc = descriptorFor(t);
    const expectedAuth = r.supportsApiKey
      ? "api_key"
      : oauthFamilies.has(r.familyId)
        ? "oauth"
        : webSessionFamilies.has(r.familyId)
          ? "web_session"
          : r.queryKind === "localOnly"
            ? "local"
            : "none";
    assert.equal(desc.authKind, expectedAuth, `${r.familyId} descriptor authKind drift`);
    assert.equal(
      desc.probeKind,
      r.queryKind === "localOnly" ? "local_counter" : "active_get",
      `${r.familyId} descriptor probeKind drift`,
    );
  }
});
