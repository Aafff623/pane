interface Bounds {
  low: number;
  high: number;
  standard?: number;
  high_known?: boolean;
  samples: number;
}

type WindowKey = "five_hour" | "weekly" | "monthly";

export interface ModelDialQuotaReference {
  source?: string;
  source_url?: string;
  published: string;
  retrieved_at?: string;
  demo?: boolean;
  plans: Record<string, { five_hour: Bounds | null; weekly: Bounds | null; monthly?: Bounds | null }>;
}

export interface QuotaAmount {
  unit: string;
  used: number;
  limit?: number | null;
}

export const WORKSPACE_SPENDING_LIMIT = "Workspace spending limit";
const REFERENCE_MAX_AGE_DAYS = 45;

export function modelDialReferenceFresh(
  reference: ModelDialQuotaReference | null,
  now = Date.now(),
): reference is ModelDialQuotaReference {
  if (!reference) return false;
  const published = Date.parse(`${reference.published}T00:00:00Z`);
  if (!Number.isFinite(published) || published > now) return false;
  const date = new Date(now);
  const today = Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate());
  const ageDays = Math.round((today - published) / 86_400_000);
  return ageDays >= 0 && ageDays <= REFERENCE_MAX_AGE_DAYS;
}

export function quotaRange(
  bounds: { low: number; high: number; high_known?: boolean },
  format: (value: number) => string,
): string {
  const low = format(bounds.low);
  const high = format(bounds.high);
  if (bounds.low === 0 && bounds.high === 0) return low;
  if (bounds.high_known === false) return `${low}+`;
  return low === high ? low : `${low}–${high}`;
}

export function modelDialQuotaOutcome(
  result: { status: "fulfilled"; value: ModelDialQuotaReference | null } | { status: "rejected" },
  now = Date.now(),
): { reference: ModelDialQuotaReference | null; clear: boolean } {
  if (result.status === "fulfilled" && modelDialReferenceFresh(result.value, now)) {
    return { reference: result.value, clear: false };
  }
  return { reference: null, clear: true };
}

const catalogPrefixes = new Map([
  ["claude", "Claude · "], ["antigravity", "Antigravity · "], ["zai", "GLM · "],
  ["kimi", "Kimi CN · "], ["minimax", "MiniMax · "], ["mimo", "MiMo · "],
  ["stepfun-plan", "StepFun · "], ["opendesign", "OpenDesign · "],
]);

export function supportsModelDial(family: string): boolean {
  return family === "codex" || catalogPrefixes.has(family);
}

function referenceWindow(period: number | null): WindowKey | null {
  const hour = 3_600_000;
  if (period === 5 * hour) return "five_hour";
  if (period === 168 * hour) return "weekly";
  if (period !== null && period >= 28 * 24 * hour && period <= 31 * 24 * hour) return "monthly";
  return null;
}

function belongsToFamily(plan: string, family: string): boolean {
  if (family === "codex") return /^(?:Plus|Pro (?:100|200|500))$/.test(plan);
  const prefix = catalogPrefixes.get(family);
  return prefix !== undefined && plan.startsWith(prefix);
}

export function modelDialOptions(reference: ModelDialQuotaReference, family: string, period: number | null): string[] {
  const window = referenceWindow(period);
  if (!window) return [];
  return Object.keys(reference.plans).filter((plan) => belongsToFamily(plan, family) && reference.plans[plan][window]);
}

export function modelDialWindowId(label: string, period: number | null): string | null {
  const window = referenceWindow(period);
  return window ? `${window}|${label}` : null;
}

/// Resolve a third-party plan only when the vendor-reported plan name matches
/// exactly one ModelDial option for this window (e.g. OpenDesign's single Go
/// tier). Ambiguous or unknown plans still require an explicit binding.
export function modelDialAutoPlan(
  reference: ModelDialQuotaReference,
  family: string,
  period: number | null,
  plan: string | null | undefined,
): string | undefined {
  const wanted = plan?.trim().toLowerCase();
  if (!wanted) return undefined;
  const matches = modelDialOptions(reference, family, period).filter((option) =>
    option.split(" · ").some((part) => part.trim().toLowerCase() === wanted),
  );
  return matches.length === 1 ? matches[0] : undefined;
}

export function isModelDialQuotaMetric(
  family: string,
  metric: { kind: string; label: string; period_ms: number | null; used_percent: number | null; usage?: { unit: string } | null },
): boolean {
  if (metric.kind !== "progress" || metric.used_percent === null || !referenceWindow(metric.period_ms)) return false;
  if (metric.usage && !["percent", "requests", "credits"].includes(metric.usage.unit)) return false;
  if (family === "antigravity" && /^Claude/i.test(metric.label)) return false;
  return !/\b(spend|budget|balance|search|extra|bonus)\b/i.test(metric.label);
}

export function modelDialRemaining(
  reference: ModelDialQuotaReference | null,
  family: string,
  period: number | null,
  used: number | null,
  selectedReference?: string,
) {
  const key = referenceWindow(period);
  if (!reference || !key || used === null || !Number.isFinite(used) || used < 0 || used > 100) return null;
  if (!selectedReference || !belongsToFamily(selectedReference, family)) return null;
  const referenceBounds = reference.plans[selectedReference]?.[key];
  if (!referenceBounds) return null;
  const remaining = (100 - used) / 100;
  return {
    low: referenceBounds.low * remaining,
    high: referenceBounds.high * remaining,
    ...(referenceBounds.standard !== undefined ? { standard: referenceBounds.standard * remaining } : {}),
    highKnown: referenceBounds.high_known !== false,
    samples: referenceBounds.samples,
    published: reference.published,
    source: reference.source ?? "ModelDial",
    sourceUrl: reference.source_url,
  };
}
