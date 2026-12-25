// Shared model helpers for the generic multi-account ring tile in the quota
// overview. Kept pure so the collapsed/expanded summary and selected-account
// window bars follow one color and health vocabulary across every family.

export type OverviewUsageTone = "cool" | "warm" | "hot";

/// Owner's usage color rule: 0–60% blue, 60–75% yellow, 75–100% red.
export function overviewUsageTone(usedPercent: number | null): OverviewUsageTone {
  if (usedPercent === null || !Number.isFinite(usedPercent) || usedPercent < 60) return "cool";
  if (usedPercent < 75) return "warm";
  return "hot";
}

export interface OverviewWindowBar {
  label: string;
  usedPercent: number;
  shownPercent: number;
  tone: OverviewUsageTone;
}

export interface OverviewWindowBarInput {
  label: string;
  usedPercent: number | null;
}

const clampPercent = (value: number): number => Math.max(0, Math.min(100, value));

/// Builds the compact 2–3 real window bars shown for a selected account or
/// key. Missing windows are never fabricated: callers pass only windows the
/// snapshot actually reports, and null ratios drop out.
export function overviewWindowBars(
  inputs: readonly OverviewWindowBarInput[],
  showsUsed: boolean,
  max = 3,
): OverviewWindowBar[] {
  const bars: OverviewWindowBar[] = [];
  for (const input of inputs) {
    if (input.usedPercent === null || !Number.isFinite(input.usedPercent)) continue;
    const used = clampPercent(input.usedPercent);
    const rounded = Math.round(used);
    const shownPercent = showsUsed ? rounded : 100 - rounded;
    bars.push({
      label: input.label,
      usedPercent: used,
      shownPercent: clampPercent(shownPercent),
      tone: overviewUsageTone(used),
    });
    if (bars.length >= max) break;
  }
  return bars;
}

/// Concise account-health line: all healthy collapses to "N healthy", a mix
/// reads "N healthy · M issues".
export function overviewHealthSummary(
  available: number,
  total: number,
  translate: (key: string, vars?: Record<string, string | number>) => string,
): string {
  const safeTotal = Math.max(0, Math.floor(total));
  const ok = Math.min(safeTotal, Math.max(0, Math.floor(available)));
  const bad = Math.max(0, safeTotal - ok);
  if (safeTotal > 0 && bad === 0) {
    return translate("overview.healthAllOk", { total: safeTotal });
  }
  return translate("overview.healthSummary", { ok, bad });
}
