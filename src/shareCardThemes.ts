// Seven share-card layouts for the Pane usage report (#106). Pure HTML string
// rendering so the same output can be tested without a DOM, rasterized by the
// snapshot pipeline, and shown in the preview. All dynamic text is escaped;
// the only trusted markup is the provider SVG passed in by the caller.
import type {
  UsageRange,
  UsageReport,
  UsageReportCreditRow,
  UsageReportRow,
} from "./usageReport.ts";

export type ShareTheme =
  | "cream"
  | "wrapped"
  | "neon"
  | "receipt"
  | "activity"
  | "minimax"
  | "editorial";

export const SHARE_THEMES: readonly { id: ShareTheme; labelKey: string }[] = [
  { id: "cream", labelKey: "share.theme.cream" },
  { id: "wrapped", labelKey: "share.theme.wrapped" },
  { id: "neon", labelKey: "share.theme.neon" },
  { id: "receipt", labelKey: "share.theme.receipt" },
  { id: "activity", labelKey: "share.theme.activity" },
  { id: "minimax", labelKey: "share.theme.minimax" },
  { id: "editorial", labelKey: "share.theme.editorial" },
];

export interface ShareCardVisual {
  svg?: string;
  color?: string;
}

export interface ShareCardContext {
  t: (key: string, vars?: Record<string, string | number>) => string;
  visual?: (id: string) => ShareCardVisual | undefined;
  localeTag?: string;
}

const RANGE_LABEL_KEYS: Record<UsageRange, string> = {
  today: "spend.today",
  yesterday: "spend.yesterday",
  d7: "spend.days7",
  d30: "spend.days30",
  all: "spend.rangeAll",
};

function esc(value: string): string {
  return String(value).replace(/[&<>"']/g, (char) => {
    const map: Record<string, string> = {
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    };
    return map[char];
  });
}

function fmtCost(value: number): string {
  if (value >= 1000) return `$${(value / 1000).toFixed(1)}K`;
  if (value > 0 && value < 0.01) return `$${value.toFixed(4)}`;
  return `$${value.toFixed(2)}`;
}

function fmtTokens(value: number): string {
  if (value >= 1e9) return `${(value / 1e9).toFixed(1)}B`;
  if (value >= 1e6) return `${(value / 1e6).toFixed(1)}M`;
  if (value >= 1e3) return `${(value / 1e3).toFixed(1)}K`;
  return String(Math.round(value));
}

function fmtCount(value: number, locale: string): string {
  return value.toLocaleString(locale, { maximumFractionDigits: 2 });
}

function hashColor(key: string): string {
  let hash = 0;
  for (const char of key) hash = (hash * 31 + char.charCodeAt(0)) >>> 0;
  return `hsl(${hash % 360} 68% 54%)`;
}

function rowColor(row: UsageReportRow, ctx: ShareCardContext): string {
  const visual = row.iconId ? ctx.visual?.(row.iconId) : undefined;
  return visual?.color || hashColor(row.id || row.name);
}

function iconHtml(row: UsageReportRow, ctx: ShareCardContext, extra = ""): string {
  const visual = row.iconId ? ctx.visual?.(row.iconId) : undefined;
  const cls = `sc-ico ${extra}`.trim();
  if (visual?.svg) return `<span class="${cls}">${visual.svg}</span>`;
  const initial = Array.from(row.name.trim())[0] ?? "?";
  return `<span class="${cls} sc-ico-fallback" style="background:${rowColor(row, ctx)}">${esc(initial)}</span>`;
}

function rangeLabel(report: UsageReport, ctx: ShareCardContext): string {
  return ctx.t(RANGE_LABEL_KEYS[report.range]);
}

function estimateNote(report: UsageReport, ctx: ShareCardContext): string {
  const parts: string[] = [];
  const estimatedTokens = report.totals.tokens.estimated;
  if (estimatedTokens > 0) {
    parts.push(ctx.t("share.estimatedNote", { n: fmtTokens(estimatedTokens) }));
  }
  if (report.estimatedDays > 0) {
    parts.push(ctx.t("share.estimatedDays", { n: report.estimatedDays }));
  }
  if (report.unpriced > 0) {
    parts.push(ctx.t("share.unpricedNote", { n: report.unpriced }));
  }
  return parts.join(" · ");
}

function estChip(ctx: ShareCardContext): string {
  return `<em class="sc-est">${esc(ctx.t("spend.estimate"))}</em>`;
}

function unitLabel(unit: UsageReportCreditRow["unit"], ctx: ShareCardContext): string {
  if (unit === "tokens") return "tokens";
  if (unit === "credits") return ctx.t("spend.creditsUnit");
  if (unit === "minutes") return ctx.t("usage.minutes");
  if (unit === "requests") return ctx.t("usage.requests");
  if (unit === "characters") return ctx.t("usage.characters");
  if (unit === "pages") return ctx.t("usage.pages");
  return "%";
}

function formatCredit(credit: UsageReportCreditRow, ctx: ShareCardContext): string {
  const locale = ctx.localeTag ?? "en-US";
  return `${fmtCount(credit.value, locale)} ${unitLabel(credit.unit, ctx)}`;
}

function useCostBars(report: UsageReport): boolean {
  return (report.totals.tokens.value ?? 0) <= 0 && (report.totals.cost.value ?? 0) > 0;
}

function maxBarValue(rows: readonly UsageReportRow[], report: UsageReport): number {
  const cost = useCostBars(report);
  return Math.max(0, ...rows.map((row) => (cost ? row.cost : row.tokens)));
}

function barPct(row: UsageReportRow, max: number, report: UsageReport): number {
  if (max <= 0) return 0;
  const value = useCostBars(report) ? row.cost : row.tokens;
  if (value <= 0) return 0;
  return Math.max(2, Math.min(100, Math.round((value / max) * 100)));
}

function topProviders(report: UsageReport): { shown: UsageReportRow[]; more: number } {
  const shown = report.providers.slice(0, 5);
  return { shown, more: report.providers.length - shown.length };
}

function stateMessage(report: UsageReport, ctx: ShareCardContext): string {
  return report.state === "unavailable"
    ? ctx.t("share.unavailable")
    : ctx.t("share.noUsageRange");
}

function activeDaysText(report: UsageReport): string {
  return report.totals.activeDays === null ? "—" : String(report.totals.activeDays);
}

function activeDaysLabel(report: UsageReport, ctx: ShareCardContext): string {
  return ctx.t(report.activeDaysCoverage === "daily-365" ? "share.activeDays365" : "share.activeDays");
}

function creditsBlock(report: UsageReport, ctx: ShareCardContext, prefix: string): string {
  if (!report.credits.length) return "";
  const rows = report.credits
    .slice(0, 5)
    .map(
      (credit) =>
        `<div class="${prefix}-credit-row"><span class="${prefix}-credit-name">${esc(credit.name)}${credit.estimated ? ` ${estChip(ctx)}` : ""}</span><span class="${prefix}-credit-val">${esc(formatCredit(credit, ctx))}</span>${credit.note ? `<span class="${prefix}-credit-note">${esc(credit.note)}</span>` : ""}</div>`,
    )
    .join("");
  const more = report.credits.length > 5 ? `<div class="${prefix}-more">${esc(ctx.t("share.moreItems", { n: report.credits.length - 5 }))}</div>` : "";
  return `<section class="${prefix}-credits"><h2>${esc(ctx.t("share.credits"))}</h2>${rows}${more}</section>`;
}

function modelsBlock(report: UsageReport, ctx: ShareCardContext, prefix: string): string {
  if (!report.models.length) return "";
  const rows = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="${prefix}-item"><span class="${prefix}-item-name">${esc(model.name)}${model.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span><span class="${prefix}-item-val">${esc(fmtTokens(model.tokens))} · ${esc(fmtCost(model.cost))}</span></div>`,
    )
    .join("");
  const more = report.models.length > 4 ? `<div class="${prefix}-more">${esc(ctx.t("share.moreItems", { n: report.models.length - 4 }))}</div>` : "";
  return `<section class="${prefix}-models"><h2>${esc(ctx.t("share.models"))}</h2>${rows}${more}</section>`;
}

function channelsBlock(report: UsageReport, ctx: ShareCardContext, prefix: string): string {
  if (!report.channels.length) return "";
  const rows = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="${prefix}-item"><span class="${prefix}-item-name">${esc(channel.name)}</span><span class="${prefix}-item-val">${esc(fmtTokens(channel.tokens))} · ${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  const more = report.channels.length > 3 ? `<div class="${prefix}-more">${esc(ctx.t("share.moreItems", { n: report.channels.length - 3 }))}</div>` : "";
  return `<section class="${prefix}-channels"><h2>${esc(ctx.t("share.channels"))}</h2>${rows}${more}</section>`;
}

function pixelBar(share: number): string {
  const cells = 16;
  const on = share > 0 ? Math.max(1, Math.round(share * cells)) : 0;
  return `<span class="sc-px-bar">${Array.from({ length: cells }, (_, index) => `<i class="${index < on ? "on" : ""}"></i>`).join("")}</span>`;
}

function activityRing(report: UsageReport, ctx: ShareCardContext): string {
  const cost = useCostBars(report);
  const slices = report.providers.slice(0, 5).map((row) => ({
    color: rowColor(row, ctx),
    value: cost ? row.cost : row.tokens,
  }));
  const total = report.providers.reduce((sum, row) => sum + (cost ? row.cost : row.tokens), 0);
  const radius = 62;
  const circumference = 2 * Math.PI * radius;
  let offset = 0;
  let arcs = `<circle cx="84" cy="84" r="${radius}" fill="none" stroke="#e3ebf2" stroke-width="16"/>`;
  for (const slice of slices) {
    if (total <= 0 || slice.value <= 0) continue;
    const length = (slice.value / total) * circumference;
    arcs += `<circle cx="84" cy="84" r="${radius}" fill="none" stroke="${slice.color}" stroke-width="16" stroke-dasharray="${length.toFixed(2)} ${(circumference - length).toFixed(2)}" stroke-dashoffset="${(-offset).toFixed(2)}" transform="rotate(-90 84 84)"/>`;
    offset += length;
  }
  return `<svg class="sc-activity-ring-svg" viewBox="0 0 168 168" width="168" height="168" aria-hidden="true">${arcs}</svg>`;
}

function activityBars(report: UsageReport): string {
  let days = report.daily;
  if (report.range === "all" && days.length > 30) days = days.slice(-30);
  if (!days.length) return "";
  const cost = days.every((day) => day.tokens === 0) && days.some((day) => day.cost > 0);
  const max = Math.max(0, ...days.map((day) => (cost ? day.cost : day.tokens)));
  return days
    .map((day) => {
      const value = cost ? day.cost : day.tokens;
      const height = max > 0 && value > 0 ? Math.max(5, Math.round((value / max) * 100)) : 0;
      return `<span class="sc-activity-bar" title="${esc(day.day)}"><i style="height:${height}%"></i></span>`;
    })
    .join("");
}

function minimaxWave(report: UsageReport): string {
  const days = report.daily.slice(-24);
  const values = days.length ? days.map((day) => (day.tokens > 0 ? day.tokens : day.cost)) : [0];
  const max = Math.max(0, ...values);
  const width = 360;
  const height = 46;
  const points = values
    .map((value, index) => {
      const x = values.length === 1 ? width / 2 : (index / (values.length - 1)) * width;
      const y = max > 0 ? height - 4 - (value / max) * (height - 8) : height - 4;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  return `<svg class="sc-minimax-wave-svg" viewBox="0 0 ${width} ${height}" width="100%" height="${height}" preserveAspectRatio="none" aria-hidden="true"><polyline points="${points}" fill="none" stroke="#ff5a1f" stroke-width="2.5" stroke-linejoin="round" stroke-linecap="round"/></svg>`;
}

// ---------------------------------------------------------------------------
// 1. Cream — warm paper, serif display, terracotta accents.
// ---------------------------------------------------------------------------
function renderCream(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `
    <header class="sc-cream-head">
      <div class="sc-cream-heading">
        <div class="sc-cream-kicker">PANE · USAGE REPORT</div>
        <h1>${esc(title)}</h1>
      </div>
      <span class="sc-cream-chip">${esc(range)}</span>
    </header>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-cream">${head}<div class="sc-cream-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const providerRows = shown
    .map(
      (row) => `
      <div class="sc-cream-row">
        ${iconHtml(row, ctx, "sc-cream-ico")}
        <div class="sc-cream-row-main">
          <div class="sc-cream-row-top">
            <span class="sc-cream-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
            <span class="sc-cream-val">${esc(fmtCost(row.cost))}</span>
          </div>
          <div class="sc-cream-bar"><i style="width:${barPct(row, max, report)}%;background:${rowColor(row, ctx)}"></i></div>
          <div class="sc-cream-sub">${esc(fmtTokens(row.tokens))} tokens</div>
        </div>
      </div>`,
    )
    .join("");
  return `<div class="sc-inner sc-cream">
    ${head}
    <section class="sc-cream-hero">
      <div class="sc-cream-cost">${esc(fmtCost(report.totals.cost.value ?? 0))}</div>
      <div class="sc-cream-tokens">${esc(fmtTokens(report.totals.tokens.value ?? 0))} tokens</div>
      ${est ? `<div class="sc-cream-est">${esc(est)}</div>` : ""}
      <div class="sc-cream-meta"><span>${esc(activeDaysLabel(report, ctx))}: ${esc(activeDaysText(report))}</span><span>${esc(ctx.t("share.requestsUnavailable"))}</span></div>
    </section>
    <section class="sc-cream-panel">
      <h2>${esc(ctx.t("share.providers"))}</h2>
      ${providerRows}
      ${more > 0 ? `<div class="sc-cream-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
    </section>
    <div class="sc-cream-cols">
      ${modelsBlock(report, ctx, "sc-cream")}
      ${channelsBlock(report, ctx, "sc-cream")}
    </div>
    ${creditsBlock(report, ctx, "sc-cream")}
  </div>`;
}

// ---------------------------------------------------------------------------
// 2. Wrapped — flat color blocks, oversized numerals, no gradients.
// ---------------------------------------------------------------------------
function renderWrapped(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `<header class="sc-wrapped-top"><span class="sc-wrapped-kicker">${esc(title)}</span><span class="sc-wrapped-range">${esc(range)}</span></header>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-wrapped">${head}<div class="sc-wrapped-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const providerRows = shown
    .map(
      (row, index) => `
      <div class="sc-wrapped-row">
        <span class="sc-wrapped-rank">${String(index + 1).padStart(2, "0")}</span>
        ${iconHtml(row, ctx, "sc-wrapped-ico")}
        <div class="sc-wrapped-row-main">
          <div class="sc-wrapped-row-top">
            <span class="sc-wrapped-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
            <span class="sc-wrapped-val">${esc(fmtCost(row.cost))}</span>
          </div>
          <div class="sc-wrapped-bar"><i style="width:${barPct(row, max, report)}%;background:${rowColor(row, ctx)}"></i></div>
          <div class="sc-wrapped-sub">${esc(fmtTokens(row.tokens))} tokens</div>
        </div>
      </div>`,
    )
    .join("");
  return `<div class="sc-inner sc-wrapped">
    ${head}
    <div class="sc-wrapped-hero">
      <span class="sc-wrapped-label">${esc(ctx.t("share.totalSpend"))}</span>
      <strong class="sc-wrapped-cost">${esc(fmtCost(report.totals.cost.value ?? 0))}</strong>
      <span class="sc-wrapped-tokens">${esc(fmtTokens(report.totals.tokens.value ?? 0))} tokens</span>
      ${est ? `<span class="sc-wrapped-est">${esc(est)}</span>` : ""}
    </div>
    <div class="sc-wrapped-tiles">
      <div class="sc-wrapped-tile sc-wrapped-tile-y">
        <span>${esc(activeDaysLabel(report, ctx))}</span>
        <strong>${esc(activeDaysText(report))}</strong>
      </div>
      <div class="sc-wrapped-tile sc-wrapped-tile-p">
        <span>${esc(ctx.t("share.requests"))}</span>
        <strong>—</strong>
        <small>${esc(ctx.t("share.requestsUnavailable"))}</small>
      </div>
    </div>
    <section class="sc-wrapped-section">
      <h2>${esc(ctx.t("share.providers"))}</h2>
      ${providerRows}
      ${more > 0 ? `<div class="sc-wrapped-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
    </section>
    <div class="sc-wrapped-cols">
      ${modelsBlock(report, ctx, "sc-wrapped")}
      ${channelsBlock(report, ctx, "sc-wrapped")}
    </div>
    ${creditsBlock(report, ctx, "sc-wrapped")}
  </div>`;
}

// ---------------------------------------------------------------------------
// 3. Neon — black grid, fluorescent violet/lime, monospace terminal readouts.
// ---------------------------------------------------------------------------
function renderNeon(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `
    <header class="sc-neon-top">
      <span class="sc-neon-tag">PANE://USAGE</span>
      <span class="sc-neon-range">[ ${esc(range)} ]</span>
    </header>
    <h1 class="sc-neon-title">${esc(title)}</h1>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-neon">${head}<div class="sc-neon-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const providerRows = shown
    .map(
      (row) => `
      <div class="sc-neon-row">
        ${iconHtml(row, ctx, "sc-neon-ico")}
        <div class="sc-neon-row-main">
          <div class="sc-neon-row-top">
            <span class="sc-neon-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
            <span class="sc-neon-val">${esc(fmtCost(row.cost))}</span>
          </div>
          <div class="sc-neon-bar"><i style="width:${barPct(row, max, report)}%;background:${rowColor(row, ctx)}"></i></div>
          <div class="sc-neon-sub">${esc(fmtTokens(row.tokens))} tok</div>
        </div>
      </div>`,
    )
    .join("");
  const modelLines = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="sc-neon-line"><span class="sc-neon-line-name">&gt; ${esc(model.name)}</span><span class="sc-neon-line-val">${esc(fmtTokens(model.tokens))} · ${esc(fmtCost(model.cost))}</span></div>`,
    )
    .join("");
  const channelLines = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="sc-neon-line"><span class="sc-neon-line-name"># ${esc(channel.name)}</span><span class="sc-neon-line-val">${esc(fmtTokens(channel.tokens))} · ${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  return `<div class="sc-inner sc-neon">
    ${head}
    <section class="sc-neon-hero">
      <div class="sc-neon-cost">${esc(fmtCost(report.totals.cost.value ?? 0))}</div>
      <div class="sc-neon-tokens">${esc(fmtTokens(report.totals.tokens.value ?? 0))} TOKENS</div>
      ${est ? `<div class="sc-neon-est">${esc(est)}</div>` : ""}
    </section>
    <div class="sc-neon-meta"><span>${esc(activeDaysLabel(report, ctx))}: ${esc(activeDaysText(report))}</span><span>${esc(ctx.t("share.requestsUnavailable"))}</span></div>
    <section class="sc-neon-block">
      <h2>${esc(ctx.t("share.providers"))}</h2>
      ${providerRows}
      ${more > 0 ? `<div class="sc-neon-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
    </section>
    ${modelLines ? `<section class="sc-neon-block"><h2>${esc(ctx.t("share.models"))}</h2>${modelLines}</section>` : ""}
    ${channelLines ? `<section class="sc-neon-block"><h2>${esc(ctx.t("share.channels"))}</h2>${channelLines}</section>` : ""}
    ${creditsBlock(report, ctx, "sc-neon")}
  </div>`;
}

// ---------------------------------------------------------------------------
// 4. Pixel receipt — thermal paper, pixel CJK font, pixel bars, serrated edge.
// ---------------------------------------------------------------------------
function renderReceipt(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `
    <header class="sc-receipt-head">
      <div class="sc-receipt-brand">*** PANE ***</div>
      <div class="sc-receipt-title">${esc(title)}</div>
      <div class="sc-receipt-sub">${esc(range)} · ${esc(report.today)}</div>
    </header>
    <div class="sc-receipt-rule"></div>`;
  const edgeTop = `<div class="sc-receipt-edge sc-receipt-edge-top" aria-hidden="true"></div>`;
  const edgeBottom = `<div class="sc-receipt-edge sc-receipt-edge-bottom" aria-hidden="true"></div>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-receipt">${edgeTop}<div class="sc-receipt-paper">${head}<div class="sc-receipt-empty">${esc(stateMessage(report, ctx))}</div></div>${edgeBottom}</div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const providerRows = shown
    .map(
      (row) => `
      <div class="sc-receipt-row">
        <div class="sc-receipt-row-top">
          <span class="sc-receipt-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
          <span class="sc-receipt-val">${esc(fmtCost(row.cost))}</span>
        </div>
        <div class="sc-receipt-row-mid">${pixelBar(barPct(row, max, report) / 100)}<span>${esc(fmtTokens(row.tokens))} tok</span></div>
      </div>`,
    )
    .join("");
  const modelLines = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="sc-receipt-item"><span class="sc-receipt-item-name">${esc(model.name)}</span><span class="sc-receipt-dots" aria-hidden="true"></span><span class="sc-receipt-item-val">${esc(fmtTokens(model.tokens))}</span></div>`,
    )
    .join("");
  const channelLines = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="sc-receipt-item"><span class="sc-receipt-item-name">${esc(channel.name)}</span><span class="sc-receipt-dots" aria-hidden="true"></span><span class="sc-receipt-item-val">${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  const barcode = Array.from({ length: 34 }, (_, index) => `<i class="${index % 3 === 0 || index % 7 === 0 ? "wide" : ""}"></i>`).join("");
  return `<div class="sc-inner sc-receipt">
    ${edgeTop}
    <div class="sc-receipt-paper">
      ${head}
      <div class="sc-receipt-total"><span>${esc(ctx.t("share.totalSpend"))}</span><strong>${esc(fmtCost(report.totals.cost.value ?? 0))}</strong></div>
      <div class="sc-receipt-line"><span>TOKENS</span><span>${esc(fmtTokens(report.totals.tokens.value ?? 0))}</span></div>
      <div class="sc-receipt-line"><span>${esc(activeDaysLabel(report, ctx))}</span><span>${esc(activeDaysText(report))}</span></div>
      <div class="sc-receipt-line"><span>${esc(ctx.t("share.requests"))}</span><span>${esc(ctx.t("share.unavailableShort"))}</span></div>
      ${est ? `<div class="sc-receipt-est">${esc(est)}</div>` : ""}
      <div class="sc-receipt-rule sc-receipt-rule-dash"></div>
      <section class="sc-receipt-section">
        <div class="sc-receipt-section-title">${esc(ctx.t("share.providers"))}</div>
        ${providerRows}
        ${more > 0 ? `<div class="sc-receipt-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
      </section>
      ${modelLines ? `<div class="sc-receipt-rule sc-receipt-rule-dash"></div><section class="sc-receipt-section"><div class="sc-receipt-section-title">${esc(ctx.t("share.models"))}</div>${modelLines}</section>` : ""}
      ${channelLines ? `<div class="sc-receipt-rule sc-receipt-rule-dash"></div><section class="sc-receipt-section"><div class="sc-receipt-section-title">${esc(ctx.t("share.channels"))}</div>${channelLines}</section>` : ""}
      ${report.credits.length ? `<div class="sc-receipt-rule sc-receipt-rule-dash"></div>${creditsBlock(report, ctx, "sc-receipt")}` : ""}
      <div class="sc-receipt-barcode" aria-hidden="true">${barcode}</div>
      <div class="sc-receipt-thanks">${esc(ctx.t("share.receiptFooter"))}</div>
    </div>
    ${edgeBottom}
  </div>`;
}

// ---------------------------------------------------------------------------
// 5. Activity — concentric ring, day bars, clean light dashboard.
// ---------------------------------------------------------------------------
function renderActivity(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `<header class="sc-activity-top"><h1>${esc(title)}</h1><span class="sc-activity-chip">${esc(range)}</span></header>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-activity">${head}<div class="sc-activity-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const est = estimateNote(report, ctx);
  const legend = report.providers
    .slice(0, 5)
    .map(
      (row) => `
      <div class="sc-activity-legend-row">
        <span class="sc-activity-dot" style="background:${rowColor(row, ctx)}"></span>
        <span class="sc-activity-legend-name">${esc(row.name)}</span>
        <span class="sc-activity-legend-val">${esc(fmtTokens(row.tokens))} · ${esc(fmtCost(row.cost))}</span>
      </div>`,
    )
    .join("");
  const modelRows = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="sc-activity-item"><span class="sc-activity-item-name">${esc(model.name)}</span><span class="sc-activity-item-val">${esc(fmtTokens(model.tokens))}</span></div>`,
    )
    .join("");
  const channelRows = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="sc-activity-item"><span class="sc-activity-item-name">${esc(channel.name)}</span><span class="sc-activity-item-val">${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  const bars = activityBars(report);
  return `<div class="sc-inner sc-activity">
    ${head}
    <div class="sc-activity-main">
      <div class="sc-activity-ring">
        ${activityRing(report, ctx)}
        <div class="sc-activity-center">
          <strong>${esc(fmtCost(report.totals.cost.value ?? 0))}</strong>
          <span>${esc(fmtTokens(report.totals.tokens.value ?? 0))} tokens</span>
        </div>
      </div>
      <div class="sc-activity-legend"><h2>${esc(ctx.t("share.providers"))}</h2>${legend}</div>
    </div>
    ${est ? `<div class="sc-activity-est">${esc(est)}</div>` : ""}
    <div class="sc-activity-stats">
      <div><span>${esc(activeDaysLabel(report, ctx))}</span><strong>${esc(activeDaysText(report))}</strong></div>
      <div><span>${esc(ctx.t("share.requests"))}</span><strong>—</strong><small>${esc(ctx.t("share.requestsUnavailable"))}</small></div>
    </div>
    ${bars ? `<section class="sc-activity-days"><h2>${esc(ctx.t("share.activity"))}</h2><div class="sc-activity-bars">${bars}</div></section>` : ""}
    <div class="sc-activity-cols">
      ${modelRows ? `<section class="sc-activity-block"><h2>${esc(ctx.t("share.models"))}</h2>${modelRows}</section>` : ""}
      ${channelRows ? `<section class="sc-activity-block"><h2>${esc(ctx.t("share.channels"))}</h2>${channelRows}</section>` : ""}
    </div>
    ${creditsBlock(report, ctx, "sc-activity")}
  </div>`;
}

// ---------------------------------------------------------------------------
// 6. MiniMax — black canvas, orange energy, bold condensed type.
// ---------------------------------------------------------------------------
function renderMinimax(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `<header class="sc-minimax-top"><span class="sc-minimax-brand">PANE / USAGE</span><span class="sc-minimax-range">${esc(range)}</span></header><h1 class="sc-minimax-title">${esc(title)}</h1>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-minimax"><div class="sc-minimax-stripe" aria-hidden="true"></div>${head}<div class="sc-minimax-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const providerRows = shown
    .map(
      (row) => `
      <div class="sc-minimax-row">
        ${iconHtml(row, ctx, "sc-minimax-ico")}
        <div class="sc-minimax-row-main">
          <div class="sc-minimax-row-top">
            <span class="sc-minimax-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
            <span class="sc-minimax-val">${esc(fmtCost(row.cost))}</span>
          </div>
          <div class="sc-minimax-bar"><i style="width:${barPct(row, max, report)}%;background:${rowColor(row, ctx)}"></i></div>
          <div class="sc-minimax-sub">${esc(fmtTokens(row.tokens))} tokens</div>
        </div>
      </div>`,
    )
    .join("");
  const modelRows = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="sc-minimax-item"><span class="sc-minimax-item-name">${esc(model.name)}</span><span class="sc-minimax-item-val">${esc(fmtTokens(model.tokens))}</span></div>`,
    )
    .join("");
  const channelRows = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="sc-minimax-item"><span class="sc-minimax-item-name">${esc(channel.name)}</span><span class="sc-minimax-item-val">${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  return `<div class="sc-inner sc-minimax">
    <div class="sc-minimax-stripe" aria-hidden="true"></div>
    ${head}
    <div class="sc-minimax-hero">
      <div class="sc-minimax-cost">${esc(fmtCost(report.totals.cost.value ?? 0))}</div>
      <div class="sc-minimax-tokens">${esc(fmtTokens(report.totals.tokens.value ?? 0))} <small>tokens</small></div>
    </div>
    ${est ? `<div class="sc-minimax-est">${esc(est)}</div>` : ""}
    <div class="sc-minimax-wave">${minimaxWave(report)}</div>
    <div class="sc-minimax-meta"><span>${esc(activeDaysLabel(report, ctx))}: ${esc(activeDaysText(report))}</span><span>${esc(ctx.t("share.requestsUnavailable"))}</span></div>
    <section class="sc-minimax-panel">
      <h2>${esc(ctx.t("share.providers"))}</h2>
      ${providerRows}
      ${more > 0 ? `<div class="sc-minimax-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
    </section>
    <div class="sc-minimax-cols">
      ${modelRows ? `<section class="sc-minimax-block"><h2>${esc(ctx.t("share.models"))}</h2>${modelRows}</section>` : ""}
      ${channelRows ? `<section class="sc-minimax-block"><h2>${esc(ctx.t("share.channels"))}</h2>${channelRows}</section>` : ""}
    </div>
    ${creditsBlock(report, ctx, "sc-minimax")}
  </div>`;
}

// ---------------------------------------------------------------------------
// 7. Editorial — newsprint serif, numbered sections, color accents.
// ---------------------------------------------------------------------------
function renderEditorial(report: UsageReport, ctx: ShareCardContext): string {
  const title = ctx.t("share.reportTitle");
  const range = rangeLabel(report, ctx);
  const head = `
    <header class="sc-editorial-mast">
      <div class="sc-editorial-kicker">PANE · ${esc(ctx.t("share.totalSpend").toUpperCase())}</div>
      <h1>${esc(title)}</h1>
      <div class="sc-editorial-issue">${esc(range)} · ${esc(report.today)}</div>
    </header>
    <div class="sc-editorial-rule"></div>`;
  if (report.state !== "ready") {
    return `<div class="sc-inner sc-editorial">${head}<div class="sc-editorial-empty">${esc(stateMessage(report, ctx))}</div></div>`;
  }
  const { shown, more } = topProviders(report);
  const max = maxBarValue(shown, report);
  const est = estimateNote(report, ctx);
  const accents = ["#d7263d", "#1d4ed8", "#15803d", "#b45309", "#7c3aed"];
  const providerRows = shown
    .map(
      (row, index) => `
      <div class="sc-editorial-row">
        <span class="sc-editorial-index" style="color:${accents[index % accents.length]}">${String(index + 1).padStart(2, "0")}</span>
        ${iconHtml(row, ctx, "sc-editorial-ico")}
        <div class="sc-editorial-row-main">
          <div class="sc-editorial-row-top">
            <span class="sc-editorial-name">${esc(row.name)}${row.estTokens > 0 ? ` ${estChip(ctx)}` : ""}</span>
            <span class="sc-editorial-val">${esc(fmtCost(row.cost))}</span>
          </div>
          <div class="sc-editorial-bar"><i style="width:${barPct(row, max, report)}%;background:${accents[index % accents.length]}"></i></div>
          <div class="sc-editorial-sub">${esc(fmtTokens(row.tokens))} tokens</div>
        </div>
      </div>`,
    )
    .join("");
  const modelRows = report.models
    .slice(0, 4)
    .map(
      (model) =>
        `<div class="sc-editorial-item"><span class="sc-editorial-item-name">${esc(model.name)}</span><span class="sc-editorial-item-val">${esc(fmtTokens(model.tokens))}</span></div>`,
    )
    .join("");
  const channelRows = report.channels
    .slice(0, 3)
    .map(
      (channel) =>
        `<div class="sc-editorial-item"><span class="sc-editorial-item-name">${esc(channel.name)}</span><span class="sc-editorial-item-val">${esc(fmtCost(channel.cost))}</span></div>`,
    )
    .join("");
  return `<div class="sc-inner sc-editorial">
    ${head}
    <section class="sc-editorial-lead">
      <div class="sc-editorial-lede-label">${esc(ctx.t("share.totalSpend"))}</div>
      <div class="sc-editorial-cost">${esc(fmtCost(report.totals.cost.value ?? 0))}</div>
      <div class="sc-editorial-tokens">${esc(fmtTokens(report.totals.tokens.value ?? 0))} tokens</div>
      ${est ? `<div class="sc-editorial-est">${esc(est)}</div>` : ""}
      <div class="sc-editorial-meta"><span>${esc(activeDaysLabel(report, ctx))}: ${esc(activeDaysText(report))}</span><span>${esc(ctx.t("share.requestsUnavailable"))}</span></div>
    </section>
    <div class="sc-editorial-rule sc-editorial-rule-thin"></div>
    <section class="sc-editorial-providers">
      <h2><span class="sc-editorial-num">01</span>${esc(ctx.t("share.providers"))}</h2>
      ${providerRows}
      ${more > 0 ? `<div class="sc-editorial-more">${esc(ctx.t("share.moreItems", { n: more }))}</div>` : ""}
    </section>
    <div class="sc-editorial-cols">
      ${modelRows ? `<section class="sc-editorial-block"><h2><span class="sc-editorial-num">02</span>${esc(ctx.t("share.models"))}</h2>${modelRows}</section>` : ""}
      ${channelRows ? `<section class="sc-editorial-block"><h2><span class="sc-editorial-num">03</span>${esc(ctx.t("share.channels"))}</h2>${channelRows}</section>` : ""}
    </div>
    ${report.credits.length ? `<div class="sc-editorial-rule sc-editorial-rule-thin"></div>${creditsBlock(report, ctx, "sc-editorial")}` : ""}
  </div>`;
}

export function renderShareCardHtml(
  theme: ShareTheme,
  report: UsageReport,
  ctx: ShareCardContext,
): string {
  const render = {
    cream: renderCream,
    wrapped: renderWrapped,
    neon: renderNeon,
    receipt: renderReceipt,
    activity: renderActivity,
    minimax: renderMinimax,
    editorial: renderEditorial,
  }[theme];
  return `<div class="share-card sc-theme-${theme}" data-theme="${theme}">${render(report, ctx)}</div>`;
}
