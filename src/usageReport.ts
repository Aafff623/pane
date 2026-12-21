// Read-only usage report adapter (#106). One snapshot per range feeds the
// preview, clipboard copy, and PNG save, so the three can never disagree.
//
// Units stay apart on purpose: USD cost, tokens, and each credit/meter unit
// are separate fields and are never summed across units. A missing source is
// `unavailable` (null), not 0; a loaded ledger with nothing in the window is
// an explicit `empty` state.
import { providerCatalog, providerDefinition, providerFamily } from "./providerCatalog.ts";
import { groupSpendModels } from "./spendModels.ts";
import type { UsageUnit } from "./usageUnits.ts";

export type UsageRange = "today" | "yesterday" | "d7" | "d30" | "all";

export const USAGE_RANGES: readonly UsageRange[] = ["today", "yesterday", "d7", "d30", "all"];

export type UsageMeasureStatus = "measured" | "estimated" | "unavailable";

export interface UsageReportModelInput {
  model: string;
  cost: number;
  tokens: number;
  estimated?: boolean;
}

export interface UsageReportProviderInput {
  /// Provider/account id. Account ids (`family@hash`) are folded to the family
  /// and never copied into the report.
  id: string;
  name?: string;
  cost: number;
  tokens: number;
  models: readonly UsageReportModelInput[];
  /// True when this row's tokens are derived/estimated (e.g. Qoder CN).
  estimated?: boolean;
  /// Days in the window whose cost came from a backfilled estimate.
  estimatedDays?: number;
  unpriced?: number;
}

export interface UsageReportCreditInput {
  id: string;
  name?: string;
  value: number;
  unit: UsageUnit;
  note?: string;
  estimated?: boolean;
}

export interface UsageReportDailyInput {
  /// Local calendar day, YYYY-MM-DD.
  day: string;
  id: string;
  cost: number;
  tokens: number;
  estimated?: boolean;
}

export interface UsageReportInput {
  range: UsageRange;
  /// Local calendar day for "today", YYYY-MM-DD.
  today: string;
  /// Whether the local spend ledger has loaded. False means unavailable,
  /// not zero.
  ready: boolean;
  providers: readonly UsageReportProviderInput[];
  credits: readonly UsageReportCreditInput[];
  /// Per-day ledger rows (provider grain). Used for active days and charts.
  /// Omit it when the daily ledger is not loaded so active days reads null.
  daily?: readonly UsageReportDailyInput[];
}

export interface UsageReportAmount {
  /// null when the source is unavailable. 0 only for a loaded, empty window.
  value: number | null;
  /// Portion of `value` that is derived/estimated.
  estimated: number;
  status: UsageMeasureStatus;
}

export interface UsageReportRow {
  id: string;
  name: string;
  /// Provider family for icon lookup; empty for model/channel rows.
  iconId: string;
  cost: number;
  tokens: number;
  estTokens: number;
  estimatedDays: number;
  unpriced: number;
  /// Share of the window total (0..1).
  share: number;
  costShare: number;
}

export interface UsageReportCreditRow {
  id: string;
  name: string;
  unit: UsageUnit;
  value: number;
  estimated: boolean;
  note: string | null;
}

export interface UsageReportDay {
  day: string;
  tokens: number;
  cost: number;
}

export interface UsageReport {
  range: UsageRange;
  today: string;
  state: "ready" | "empty" | "unavailable";
  totals: {
    cost: UsageReportAmount;
    tokens: UsageReportAmount;
    /// No per-range request ledger exists today; always unavailable.
    requests: UsageReportAmount;
    activeDays: number | null;
    credits: UsageReportCreditRow[];
  };
  providers: UsageReportRow[];
  channels: UsageReportRow[];
  models: UsageReportRow[];
  credits: UsageReportCreditRow[];
  daily: UsageReportDay[];
  estimatedDays: number;
  unpriced: number;
  /// Coverage of `totals.activeDays`: the requested window, the retained
  /// 365-day daily ledger (all-time ranges), or no daily ledger at all.
  activeDaysCoverage: "range" | "daily-365" | "unavailable";
  /// Explicit gaps, so callers never render a missing figure as 0.
  unavailable: {
    requests: boolean;
    activeDays: boolean;
  };
}

const EMAIL_RE = /[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g;
const SECRET_RE = /\b(?:sk|pk|rk|ak|ghp|gho|ghu|ghs|xox[baprs])[-_][A-Za-z0-9_-]{12,}\b/gi;
const CONTROL_RE = /[\u0000-\u001f\u007f]/g;

/// Labels that leave the app are whitelisted fields, scrubbed of e-mail
/// addresses and credential-shaped strings, and never empty.
export function sanitizeReportLabel(raw: string, fallback: string): string {
  const cleaned = String(raw ?? "")
    .replace(CONTROL_RE, " ")
    .replace(EMAIL_RE, " ")
    .replace(SECRET_RE, " ")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned || fallback;
}

export function parseDayKey(day: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const date = Number(match[3]);
  const stamp = Date.UTC(year, month - 1, date);
  const check = new Date(stamp);
  if (
    check.getUTCFullYear() !== year ||
    check.getUTCMonth() !== month - 1 ||
    check.getUTCDate() !== date
  ) {
    return null;
  }
  return stamp;
}

export function shiftDayKey(day: string, delta: number): string {
  const stamp = parseDayKey(day);
  if (stamp === null) return day;
  const date = new Date(stamp + delta * 86_400_000);
  return `${date.getUTCFullYear()}-${String(date.getUTCMonth() + 1).padStart(2, "0")}-${String(date.getUTCDate()).padStart(2, "0")}`;
}

/// The panel's local-day windows: today, yesterday, today+6 prior days,
/// today+29 prior days, or everything retained. Future-dated rows (clock
/// skew) are excluded from every window.
export function dayInRange(today: string, day: string, range: UsageRange): boolean {
  const now = parseDayKey(today);
  const stamp = parseDayKey(day);
  if (now === null || stamp === null) return false;
  const offset = Math.round((now - stamp) / 86_400_000);
  if (offset < 0) return false;
  if (range === "today") return offset === 0;
  if (range === "yesterday") return offset === 1;
  if (range === "d7") return offset < 7;
  if (range === "d30") return offset < 30;
  return true;
}

/// Calendar-day buckets for a window, oldest first. "all" has no fixed
/// bucket count and returns [].
export function rangeDayKeys(today: string, range: UsageRange): string[] {
  if (range === "all") return [];
  const count = range === "today" ? 1 : range === "yesterday" ? 1 : range === "d7" ? 7 : 30;
  const endOffset = range === "yesterday" ? 1 : 0;
  return Array.from({ length: count }, (_, index) =>
    shiftDayKey(today, -(endOffset + (count - 1 - index))),
  );
}

interface MutableRow {
  id: string;
  name: string;
  iconId: string;
  cost: number;
  tokens: number;
  estTokens: number;
  estimatedDays: number;
  unpriced: number;
}

function addRow(
  map: Map<string, MutableRow>,
  key: string,
  init: () => MutableRow,
  patch: Partial<MutableRow>,
): void {
  const row = map.get(key) ?? init();
  row.cost += patch.cost ?? 0;
  row.tokens += patch.tokens ?? 0;
  row.estTokens += patch.estTokens ?? 0;
  row.estimatedDays += patch.estimatedDays ?? 0;
  row.unpriced += patch.unpriced ?? 0;
  map.set(key, row);
}

function finishRows(rows: MutableRow[], totalTokens: number, totalCost: number): UsageReportRow[] {
  return rows
    .filter((row) => row.tokens > 0 || row.cost > 0)
    .map((row) => ({
      ...row,
      share: totalTokens > 0 ? row.tokens / totalTokens : 0,
      costShare: totalCost > 0 ? row.cost / totalCost : 0,
    }))
    .sort((a, b) => b.tokens - a.tokens || b.cost - a.cost || a.name.localeCompare(b.name));
}

function providerLabel(id: string, fallback: string): { key: string; name: string; iconId: string } {
  const family = providerFamily(id);
  const known = providerDefinition(family);
  const key = known ? family : sanitizeReportLabel(family, "provider");
  const name = known
    ? known.displayName
    : sanitizeReportLabel(fallback, "Provider");
  return { key, name, iconId: known ? family : "" };
}

function creditLabel(id: string, fallback: string): { key: string; name: string } {
  const family = providerFamily(id);
  const known = providerDefinition(family);
  return {
    key: sanitizeReportLabel(id, "credit"),
    name: known ? known.displayName : sanitizeReportLabel(fallback, "Credit"),
  };
}

function amount(value: number, estimated: number, estimatedFlag: boolean): UsageReportAmount {
  return {
    value,
    estimated,
    status: estimatedFlag ? "estimated" : "measured",
  };
}

export function buildUsageReport(input: UsageReportInput): UsageReport {
  const unavailableAmount = (): UsageReportAmount => ({ value: null, estimated: 0, status: "unavailable" });
  const credits: UsageReportCreditRow[] = input.credits
    .filter((credit) => credit.value > 0)
    .map((credit) => {
      const label = creditLabel(credit.id, credit.name ?? providerFamily(credit.id));
      return {
        id: label.key,
        name: label.name,
        unit: credit.unit,
        value: credit.value,
        estimated: credit.estimated === true,
        note: credit.note ? sanitizeReportLabel(credit.note, "") || null : null,
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name) || a.unit.localeCompare(b.unit));

  if (!input.ready) {
    return {
      range: input.range,
      today: input.today,
      state: "unavailable",
      totals: {
        cost: unavailableAmount(),
        tokens: unavailableAmount(),
        requests: unavailableAmount(),
        activeDays: null,
        credits: [],
      },
      providers: [],
      channels: [],
      models: [],
      credits: [],
      daily: [],
      estimatedDays: 0,
      unpriced: 0,
      activeDaysCoverage: "unavailable",
      unavailable: { requests: true, activeDays: true },
    };
  }

  const providerMap = new Map<string, MutableRow>();
  for (const provider of input.providers) {
    const label = providerLabel(provider.id, provider.name ?? provider.id);
    addRow(
      providerMap,
      label.key,
      () => ({
        id: label.key,
        name: label.name,
        iconId: label.iconId,
        cost: 0,
        tokens: 0,
        estTokens: 0,
        estimatedDays: 0,
        unpriced: 0,
      }),
      {
        cost: provider.cost,
        tokens: provider.tokens,
        estTokens: provider.estimated ? provider.tokens : 0,
        estimatedDays: provider.estimatedDays ?? 0,
        unpriced: provider.unpriced ?? 0,
      },
    );
  }

  const totalCostRaw = [...providerMap.values()].reduce((sum, row) => sum + row.cost, 0);
  const totalTokensRaw = [...providerMap.values()].reduce((sum, row) => sum + row.tokens, 0);
  const providers = finishRows([...providerMap.values()], totalTokensRaw, totalCostRaw);

  // Model vendors come from the shared grouping rules (channel · model routes
  // split before catalog identity matching); channels come from the same
  // groups' parts, so the two views add up to the same totals.
  const sources = input.providers.map((provider) => {
    const label = providerLabel(provider.id, provider.name ?? provider.id);
    return {
      id: label.key,
      name: label.name,
      models: provider.models,
      estimated: provider.estimated === true,
    };
  });
  const groups = groupSpendModels(sources, providerCatalog);

  const modelRows: MutableRow[] = [];
  const channelMap = new Map<string, MutableRow>();
  for (const group of groups) {
    modelRows.push({
      id: `model:${group.key}`,
      name: sanitizeReportLabel(group.name, "Unknown model"),
      iconId: "",
      cost: group.w.cost,
      tokens: group.w.tokens,
      estTokens: group.estTokens,
      estimatedDays: 0,
      unpriced: 0,
    });
    for (const part of group.parts) {
      const name = sanitizeReportLabel(part.name, "Channel");
      const key = sanitizeReportLabel(part.id.replace(/^route:/, ""), name);
      addRow(
        channelMap,
        key,
        () => ({
          id: `channel:${key}`,
          name,
          iconId: "",
          cost: 0,
          tokens: 0,
          estTokens: 0,
          estimatedDays: 0,
          unpriced: 0,
        }),
        {
          cost: part.w.cost,
          tokens: part.w.tokens,
          estTokens: part.estTokens ?? (part.estimated ? part.w.tokens : 0),
        },
      );
    }
  }
  const models = finishRows(modelRows, totalTokensRaw, totalCostRaw);
  const channels = finishRows([...channelMap.values()], totalTokensRaw, totalCostRaw);

  // Active days and the day series always come from the per-day ledger, using
  // the same local-day windows as the panel.
  let activeDays: number | null = null;
  let daily: UsageReportDay[] = [];
  if (input.daily) {
    const byDay = new Map<string, { tokens: number; cost: number }>();
    for (const row of input.daily) {
      if (!dayInRange(input.today, row.day, input.range)) continue;
      if (!(row.tokens > 0 || row.cost > 0.004)) continue;
      const cell = byDay.get(row.day) ?? { tokens: 0, cost: 0 };
      cell.tokens += row.tokens;
      cell.cost += row.cost;
      byDay.set(row.day, cell);
    }
    if (input.range === "all") {
      daily = [...byDay.entries()]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([day, cell]) => ({ day, ...cell }));
      activeDays = daily.length;
    } else {
      daily = rangeDayKeys(input.today, input.range).map((day) => ({
        day,
        ...(byDay.get(day) ?? { tokens: 0, cost: 0 }),
      }));
      activeDays = daily.filter((day) => day.tokens > 0 || day.cost > 0.004).length;
    }
  }

  const totalEstTokens = providers.reduce((sum, row) => sum + row.estTokens, 0);
  const totalEstimatedDays = providers.reduce((sum, row) => sum + row.estimatedDays, 0);
  const totalUnpriced = providers.reduce((sum, row) => sum + row.unpriced, 0);
  const hasUsage =
    providers.length > 0 || credits.length > 0 || totalCostRaw > 0 || totalTokensRaw > 0;
  const state = hasUsage ? "ready" : "empty";

  return {
    range: input.range,
    today: input.today,
    state,
    totals: {
      cost: amount(totalCostRaw, 0, totalEstimatedDays > 0),
      tokens: amount(totalTokensRaw, totalEstTokens, totalEstTokens > 0),
      requests: unavailableAmount(),
      activeDays,
      credits,
    },
    providers,
    channels,
    models,
    credits,
    daily,
    estimatedDays: totalEstimatedDays,
    unpriced: totalUnpriced,
    activeDaysCoverage: activeDays === null ? "unavailable" : input.range === "all" ? "daily-365" : "range",
    unavailable: { requests: true, activeDays: activeDays === null },
  };
}
