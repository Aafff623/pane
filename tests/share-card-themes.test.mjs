// node --test tests/share-card-themes.test.mjs — #106 seven share-card themes.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, statSync } from "node:fs";
import { buildUsageReport } from "../src/usageReport.ts";
import { SHARE_THEMES, renderShareCardHtml } from "../src/shareCardThemes.ts";

const t = (key, vars) => (vars ? `${key}(${Object.values(vars).join(",")})` : key);
const main = readFileSync(new URL("../src/main.ts", import.meta.url), "utf8");
const styles = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");
const i18n = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");

function sampleReport(overrides = {}) {
  return buildUsageReport({
    range: "d7",
    today: "2026-12-21",
    ready: true,
    providers: [
      {
        id: "claude@abc123",
        name: "work@example.com",
        cost: 12.5,
        tokens: 1_200_000,
        models: [{ model: "claude-sonnet-5.5", cost: 12.5, tokens: 1_200_000 }],
      },
      {
        id: "zcode",
        name: "ZCode",
        cost: 3.75,
        tokens: 202_600_000,
        models: [
          { model: "Commandcode · deepseek/deepseek-v4.1-flash-fast", cost: 3, tokens: 165_700_000 },
          { model: "OpenDesign · deepseek-v4.1-flash", cost: 0.75, tokens: 36_900_000 },
        ],
      },
      {
        id: "qodercn",
        name: "Qoder CN",
        cost: 0,
        tokens: 500_000,
        models: [{ model: "qwen3.8", cost: 0, tokens: 500_000 }],
        estimated: true,
      },
    ],
    credits: [
      { id: "qodercn-local", name: "Qoder CN local", value: 42, unit: "credits" },
      { id: "shandianshuo", name: "闪电说", value: 12, unit: "minutes" },
    ],
    daily: [
      { day: "2026-12-19", id: "claude", cost: 2.5, tokens: 200_000 },
      { day: "2026-12-20", id: "zcode", cost: 3.75, tokens: 202_600_000 },
      { day: "2026-12-21", id: "claude", cost: 10, tokens: 1_000_000 },
    ],
    ...overrides,
  });
}

const ctx = {
  t,
  localeTag: "en-US",
  visual: (id) =>
    id === "claude"
      ? { svg: '<svg data-test="claude-mark"></svg>', color: "#de7356" }
      : undefined,
};

test("seven themes are registered with localized labels in all three languages", () => {
  assert.deepEqual(
    SHARE_THEMES.map((item) => item.id),
    ["cream", "wrapped", "neon", "receipt", "activity", "minimax", "editorial"],
  );
  for (const theme of SHARE_THEMES) {
    const hits = i18n.match(new RegExp(`"${theme.labelKey.replace(/\./g, "\\.")}"`, "g"))?.length ?? 0;
    assert.equal(hits, 3, `${theme.labelKey} must exist in en/zh/ru`);
    assert.ok(styles.includes(`.sc-theme-${theme.id}`), `missing CSS for ${theme.id}`);
  }
});

test("every theme renders the same report data and section labels", () => {
  const report = sampleReport();
  for (const theme of SHARE_THEMES) {
    const html = renderShareCardHtml(theme.id, report, ctx);
    assert.ok(html.includes(`sc-theme-${theme.id}`), `${theme.id} root class`);
    assert.ok(html.includes("share.reportTitle"), `${theme.id} title`);
    assert.ok(html.includes("spend.days7"), `${theme.id} range`);
    assert.ok(html.includes("$16.25"), `${theme.id} total cost`);
    assert.ok(html.includes("204.3M"), `${theme.id} total tokens`);
    assert.ok(html.includes("ZCode"), `${theme.id} provider`);
    assert.ok(html.includes("Claude"), `${theme.id} provider`);
    assert.ok(html.includes("DeepSeek V4.1 Flash"), `${theme.id} model vendor`);
    assert.ok(html.includes("Command Code"), `${theme.id} channel`);
    assert.ok(html.includes("Qoder CN local"), `${theme.id} credits`);
    assert.ok(html.includes("share.activeDays"), `${theme.id} active days label`);
    assert.ok(
      html.includes("share.requestsUnavailable") || html.includes("share.unavailableShort"),
      `${theme.id} requests unavailable`,
    );
    assert.ok(html.includes("share.estimatedNote(500.0K)"), `${theme.id} estimated tokens note`);
    assert.ok(html.includes("share.providers"), `${theme.id} providers section`);
    assert.ok(html.includes("share.models"), `${theme.id} models section`);
    assert.ok(html.includes("share.channels"), `${theme.id} channels section`);
    assert.ok(html.includes("share.credits"), `${theme.id} credits section`);
    assert.ok(!html.includes("work@example.com"), `${theme.id} must not leak account labels`);
    assert.ok(!html.includes("claude@abc123"), `${theme.id} must not leak account ids`);
  }
});

test("real brand SVG is reused and missing marks fall back to a text initial", () => {
  const report = sampleReport();
  const html = renderShareCardHtml("cream", report, ctx);
  assert.ok(html.includes('data-test="claude-mark"'));
  assert.ok(html.includes("sc-ico-fallback"));
  assert.ok(!html.includes("undefined"));
  // A provider with no catalog entry gets a readable text fallback, never a fake logo.
  const unknown = buildUsageReport({
    range: "today",
    today: "2026-12-21",
    ready: true,
    providers: [
      { id: "mystery", name: "Mystery Relay", cost: 1, tokens: 10, models: [{ model: "claude-sonnet-5.5", cost: 1, tokens: 10 }] },
    ],
    credits: [],
  });
  const unknownHtml = renderShareCardHtml("wrapped", unknown, ctx);
  assert.ok(unknownHtml.includes("Mystery Relay"));
  assert.ok(unknownHtml.includes(">M</span>"));
});

test("long names wrap intact and markup is escaped", () => {
  const longName = "Extremely-Long-Model-Vendor-Name-Without-Any-Useful-Breakpoints-0123456789-ABCDEFGHIJKLMNOPQRSTUVWXYZ";
  const report = buildUsageReport({
    range: "today",
    today: "2026-12-21",
    ready: true,
    providers: [
      {
        id: "mystery",
        name: "<script>alert(1)</script>",
        cost: 1,
        tokens: 10,
        models: [{ model: longName, cost: 1, tokens: 10 }],
      },
    ],
    credits: [],
  });
  for (const theme of SHARE_THEMES) {
    const html = renderShareCardHtml(theme.id, report, ctx);
    assert.ok(html.includes("&lt;script&gt;alert(1)&lt;/script&gt;"), `${theme.id} escapes names`);
    assert.ok(!html.includes("<script>alert(1)</script>"), `${theme.id} must not inject markup`);
    assert.ok(html.includes(longName), `${theme.id} keeps the full long model name`);
  }
  const themeCss = styles.slice(styles.indexOf("Usage report share cards (#106)"));
  assert.ok(!/text-overflow\s*:\s*ellipsis/.test(themeCss), "share cards must not clip names with ellipsis");
  assert.ok(themeCss.includes("overflow-wrap: anywhere"));
});

test("empty and unavailable states are explicit, never $0.00", () => {
  const empty = buildUsageReport({ range: "today", today: "2026-12-21", ready: true, providers: [], credits: [], daily: [] });
  const unavailable = buildUsageReport({ range: "today", today: "2026-12-21", ready: false, providers: [], credits: [], daily: [] });
  for (const theme of SHARE_THEMES) {
    const emptyHtml = renderShareCardHtml(theme.id, empty, ctx);
    assert.ok(emptyHtml.includes("share.noUsageRange"), `${theme.id} empty message`);
    assert.ok(!emptyHtml.includes("$0.00"), `${theme.id} empty must not render a fake zero`);
    const unavailableHtml = renderShareCardHtml(theme.id, unavailable, ctx);
    assert.ok(unavailableHtml.includes("share.unavailable"), `${theme.id} unavailable message`);
    assert.ok(!unavailableHtml.includes("$0.00"), `${theme.id} unavailable must not render a fake zero`);
  }
});

test("pixel receipt carries its licensed CJK font, pixel bars, texture and serrated edges", () => {
  const html = renderShareCardHtml("receipt", sampleReport(), ctx);
  assert.ok(html.includes("sc-receipt-edge-top"));
  assert.ok(html.includes("sc-receipt-edge-bottom"));
  assert.ok(html.includes("sc-px-bar"));
  assert.ok(html.includes("sc-receipt-barcode"));
  assert.ok(html.includes("share.receiptFooter"));
  assert.ok(styles.includes('"Pane Pixel CJK"'));
  assert.ok(styles.includes("radial-gradient(rgba(60, 50, 30, 0.08)"));
  assert.ok(styles.includes("repeating-linear-gradient(0deg, rgba(0, 0, 0, 0.02)"));
  assert.ok(main.includes('pixelFontDataUrl from "./assets/fonts/fusion-pixel-12px-zh_hans.woff2?inline"'));
  assert.ok(main.includes("ensurePixelFontLoaded(pixelFontDataUrl)"));
  assert.ok(main.includes("pixelFontFaceCss(pixelFontDataUrl)"));

  const fontPath = new URL("../src/assets/fonts/fusion-pixel-12px-zh_hans.woff2", import.meta.url);
  const licensePath = new URL("../src/assets/fonts/Fusion-Pixel-OFL.txt", import.meta.url);
  assert.ok(existsSync(fontPath) && statSync(fontPath).size > 100_000, "pixel font asset is bundled");
  assert.ok(existsSync(licensePath));
  const license = readFileSync(licensePath, "utf8");
  assert.match(license, /SIL Open Font License, Version 1\.1/);
  assert.match(license, /TakWolf/);
});

test("share studio wires range/theme controls, copy fallback and the shared snapshot pipeline", () => {
  assert.match(main, /data-share-range-pick/);
  assert.match(main, /data-share-theme-pick/);
  assert.match(main, /function shareStudioControlsHtml\(/);
  assert.match(main, /share\.copyFallback/);
  assert.match(main, /share\.rangeLabel/);
  assert.match(main, /share\.styleLabel/);
  assert.match(main, /renderThemedSnapshot\(/);
  assert.match(main, /buildUsageReport\(shareReportInput\(/);
  assert.match(main, /renderSnapshot\(el, W, \{/);
  assert.match(main, /function openShareRangeMenu\(anchor: HTMLElement\)/);
  assert.match(main, /async function shareSpendEnvelope\(range: ShareRange/);
  // Provider-card immediate preview stays on the original path.
  assert.match(main, /openSharePreview\(clone, W, \{ title, fileName: shareFileName\(title\), trigger \}\)/);
});
