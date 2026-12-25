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

/// Concise account-health line. Maxed/exhausted accounts are counted
/// separately from actual fetch/auth failures: `异常`/failed wording is
/// reserved for real errors, never for a quota that merely hit 100%.
export function overviewHealthSummary(
  counts: { healthy: number; maxed: number; failed: number },
  translate: (key: string, vars?: Record<string, string | number>) => string,
): string {
  const healthy = Math.max(0, Math.floor(counts.healthy));
  const maxed = Math.max(0, Math.floor(counts.maxed));
  const failed = Math.max(0, Math.floor(counts.failed));
  const total = healthy + maxed + failed;
  if (total === 0 || (maxed === 0 && failed === 0)) {
    return translate("overview.healthAllOk", { total });
  }
  const parts: string[] = [];
  if (healthy > 0) parts.push(translate("overview.healthHealthy", { n: healthy }));
  if (maxed > 0) parts.push(translate("overview.healthMaxed", { n: maxed }));
  if (failed > 0) parts.push(translate("overview.healthFailed", { n: failed }));
  return parts.join(" · ");
}
