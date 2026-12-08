import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import test from "node:test";

import worker from "../worker.js";

const OUT = fileURLToPath(new URL("../out/", import.meta.url));
const p = (rel) => OUT + rel;

function assetFetch(request) {
  const url = new URL(request.url);
  let path = decodeURIComponent(url.pathname).replace(/^\//, "");
  if (path.endsWith("/") || path === "") path += "index.html";
  try {
    const body = readFileSync(p(path));
    return new Response(body, { status: 200, headers: { "content-type": path.endsWith(".html") ? "text/html" : "application/octet-stream" } });
  } catch {
    return new Response("not found", { status: 404 });
  }
}

const env = { ASSETS: { fetch: assetFetch }, WINDOWS_HOLD: "1" };
const call = (path, init, environment = env) => worker.fetch(new Request(`http://localhost${path}`, init), environment);

test("static export: pages, languages and assets", () => {
  const en = readFileSync(p("index.html"), "utf8");
  assert.match(en, /<html lang="en"/);
  assert.match(en, /id="hero-title"[^>]*><span>Your AI usage\.<\/span>\s*<span[^>]*>One panel\./);
  assert.doesNotMatch(en, /Design Mode|designmode\.app/);

  const zh = readFileSync(p("zh/index.html"), "utf8");
  assert.match(zh, /<html lang="zh-CN"/);
  assert.match(zh, /id="hero-title"[^>]*><span>你的 AI 用量，<\/span>\s*<span[^>]*>一屏看清。/);
  assert.ok(existsSync(p("img/pane-optical-glass.webp")), "landing artwork is exported");

  for (const page of ["demo", "privacy", "terms", "zh/demo", "zh/privacy", "zh/terms"]) {
    assert.ok(existsSync(p(`${page}/index.html`)), `${page} page exists`);
  }
  for (const file of [
    "demo/__next.demo.__PAGE__.txt",
    "zh/__next.zh.__PAGE__.txt",
    "zh/demo/__next.zh.demo.__PAGE__.txt",
  ]) {
    assert.ok(existsSync(p(file)), `missing route prefetch data ${file}`);
  }

  const seen = new Set();
  for (const page of ["index.html", "zh/index.html", "demo/index.html", "privacy/index.html"]) {
    const html = readFileSync(p(page), "utf8");
    for (const match of html.matchAll(/(?:src|href)="(\/[^"#?]+\.(?:js|css|png|svg|webp|woff2|ico))"/g)) seen.add(match[1]);
  }
  for (const href of seen) assert.ok(existsSync(p(href.replace(/^\//, ""))), `missing ${href}`);
  assert.ok(seen.size > 8);
});

test("share metadata: every page states its own locale", () => {
  // The root layout carries a Chinese OpenGraph block. A page that overrides
  // only `title` keeps inheriting it, so an English page could ship a Chinese
  // share card. Each route must state both shapes in its own language.
  const pages = [
    ["index.html", "en"],
    ["zh/index.html", "zh-CN"],
    ["demo/index.html", "en"],
    ["zh/demo/index.html", "zh-CN"],
    ["privacy/index.html", "en"],
    ["zh/privacy/index.html", "zh-CN"],
    ["terms/index.html", "en"],
    ["zh/terms/index.html", "zh-CN"],
  ];
  const cjk = /[㐀-鿿]/;
  for (const [page, lang] of pages) {
    const head = readFileSync(p(page), "utf8").split("</head>")[0];
    assert.match(head, new RegExp(`<html lang="${lang}"`), `${page} declares lang`);
    for (const key of ["og:title", "og:description", "twitter:title", "twitter:description"]) {
      const m = new RegExp(`(?:name|property)="${key}" content="([^"]*)"`).exec(head);
      assert.ok(m, `${page} must set ${key}`);
      const text = m[1];
      assert.ok(text.trim().length > 0, `${page} ${key} must not be empty`);
      if (lang === "en") {
        assert.ok(!cjk.test(text), `${page} ${key} must not be Chinese: ${text}`);
      } else {
        assert.ok(cjk.test(text), `${page} ${key} must be Chinese: ${text}`);
      }
    }
  }
});

test("design: sections share one opening and the accent stays scarce", () => {
  // site/DESIGN.md: every content section opens with eyebrow -> title ->
  // one-line description, and `--primary` is reserved for actions and key
  // numbers. Both are easy to drift per-file, so pin them here.
  // `closing-cta` has no section id of its own, only the heading's.
  const OWNS_OPENING = ["panel-anatomy", "features", "trust", "faq", "download", "closing-cta-heading"];

  for (const page of ["index.html", "zh/index.html"]) {
    const html = readFileSync(p(page), "utf8");

    for (const id of OWNS_OPENING) {
      const at = html.indexOf(`id="${id}"`);
      assert.ok(at >= 0, `${page} has #${id}`);
      // The closing CTA's eyebrow sits just BEFORE its heading id, so widen the
      // window backwards for it.
      const from = Math.max(0, at - 260);
      const head = html.slice(from, at + 900);
      assert.match(head, /tracking-wider/, `#${id} must open with an eyebrow`);
      assert.match(head, /<h2/, `#${id} must open with an h2`);
      assert.match(head, /leading-relaxed/, `#${id} must carry its one-line description`);
    }

    // The eyebrow is a label, not an action: it must not wear the accent.
    const eyebrowPrimary = /tracking-wider[^"]*text-primary|text-primary[^"]*tracking-wider/;
    assert.doesNotMatch(html, eyebrowPrimary, `${page}: eyebrows must not use the accent`);
  }
});

test("worker: framing policy and legacy /en redirects", async () => {
  const home = await call("/");
  assert.equal(home.status, 200);
  assert.equal(home.headers.get("x-frame-options"), "DENY");

  const demo = await call("/pane-demo/index.html");
  assert.equal(demo.status, 200);
  assert.equal(demo.headers.get("x-frame-options"), "SAMEORIGIN");
  assert.match(demo.headers.get("content-security-policy-report-only"), /frame-ancestors 'self'/);

  const legacy = await call("/en/privacy/");
  assert.equal(legacy.status, 301);
  assert.equal(legacy.headers.get("location"), "http://localhost/privacy/");
});

test("worker: download redirect and API fallbacks", async () => {
  const original = globalThis.fetch;
  try {
    globalThis.fetch = async () =>
      new Response(
        JSON.stringify({
          tag_name: "v9.9.9",
          html_url: "https://github.com/Aafff623/pane/releases/tag/v9.9.9",
          published_at: "2026-01-01T00:00:00Z",
          assets: [{ name: "Pane_9.9.9_x64-setup.exe", browser_download_url: "https://example.test/Pane-setup.exe", size: 1 }],
        }),
        { status: 200 },
      );
    const map = await call("/api/latest");
    assert.equal(map.status, 200);
    const latest = await map.json();
    assert.equal(latest.version, "9.9.9");
    assert.equal(latest.windowsHold, true);
    assert.ok(!latest.assets.some((asset) => /-setup\.exe$/i.test(asset.name)));

    const download = await call("/download/windows");
    assert.equal(download.status, 503);
    assert.match(await download.text(), /Windows download paused/);

    const rollback = await call("/download/windows", undefined, { ...env, WINDOWS_HOLD: "0" });
    assert.equal(rollback.status, 302);
    assert.equal(rollback.headers.get("location"), "https://example.test/Pane-setup.exe");

    globalThis.fetch = async () => new Response("nope", { status: 500 });
    const fallback = await call("/download/windows", undefined, { ...env, WINDOWS_HOLD: "0" });
    assert.equal(fallback.status, 302);
    assert.match(fallback.headers.get("location"), /releases\/latest$/);
  } finally {
    globalThis.fetch = original;
  }
});

test("worker: CN updater manifest uses the Gitee mirror when ready", async () => {
  const original = globalThis.fetch;
  try {
    globalThis.fetch = async (url, init) => {
      const target = String(url);
      if (target.includes("latest.json") && (!init || init.method !== "HEAD")) {
        return new Response(JSON.stringify({ version: "0.12.0", platforms: { "windows-x86_64": { url: "https://github.com/x.exe" } } }), { status: 200 });
      }
      return new Response(null, { status: 200 });
    };
    const held = await call("/update/latest.json", { headers: { "CF-IPCountry": "CN" } });
    assert.equal(held.status, 503);
    assert.equal((await held.json()).windowsHold, true);

    const res = await call("/update/latest.json", { headers: { "CF-IPCountry": "CN" } }, { ...env, WINDOWS_HOLD: "0" });
    assert.equal(res.status, 200);
    const doc = await res.json();
    assert.match(doc.platforms["windows-x86_64"].url, /gitee\.com\/fan-tengda\/pane/);
    assert.equal(res.headers.get("x-pane-manifest-via"), "gitee");
  } finally {
    globalThis.fetch = original;
  }
});

test("worker: skins keep CORS and unknown routes 404", async () => {
  const skins = await call("/skins/index.json");
  assert.equal(skins.status, 200);
  assert.equal(skins.headers.get("access-control-allow-origin"), "*");
  const preflight = await call("/skins/index.json", { method: "OPTIONS" });
  assert.equal(preflight.status, 204);
  const missing = await call("/does-not-exist");
  assert.equal(missing.status, 404);
});

test("facts: version and provider count match the app", () => {
  const rootPkg = JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8"));
  const facts = readFileSync(new URL("../src/content/facts.ts", import.meta.url), "utf8");
  assert.ok(facts.includes(`version: "${rootPkg.version}"`));
  const catalog = readFileSync(new URL("../../src/providerCatalog.ts", import.meta.url), "utf8");
  const families = new Set([...catalog.matchAll(/familyId:\s*"([^"]+)"/g)].map((m) => m[1]));
  assert.ok(facts.includes(`providers: ${families.size}`), `facts providers should be ${families.size}`);
  const licence = readFileSync(new URL("../LICENSE", import.meta.url), "utf8");
  assert.match(licence, /Commons Clause/);
  assert.match(licence, /shadcnblocks\.com/);
});

test("demo bundle: provenance hashes match the app sources", async () => {
  const { fileURLToPath } = await import("node:url");
  const { demoSourceHashes } = await import("../scripts/demo-sources.mjs");
  const provenance = JSON.parse(readFileSync(new URL("../public/pane-demo/source.json", import.meta.url), "utf8"));
  const rootPkg = JSON.parse(readFileSync(new URL("../../package.json", import.meta.url), "utf8"));
  assert.equal(provenance.version, rootPkg.version);
  const expected = demoSourceHashes(
    fileURLToPath(new URL("../../", import.meta.url)),
    fileURLToPath(new URL("../", import.meta.url)),
  );
  for (const [file, digest] of Object.entries(expected)) {
    assert.equal(provenance.files[file], digest, `${file} changed; run npm run build:demo`);
  }
  assert.deepEqual(Object.keys(provenance.files), Object.keys(expected), "demo source files were removed; run npm run build:demo");
});
