interface Bounds {
  low: number;
  high: number;
  standard?: number;
}

type WindowKey = "five_hour" | "weekly" | "monthly";

export interface ModelDialQuotaReference {
  published: string;
  demo?: boolean;
  enterprise_tokens_per_usd?: Bounds | null;
  plans: Record<string, { five_hour: Bounds | null; weekly: Bounds | null; monthly?: Bounds | null }>;
}

export interface QuotaAmount {
  unit: string;
  used: number;
  limit?: number | null;
}

export const WORKSPACE_SPENDING_LIMIT = "Workspace spending limit";

export function enterpriseWorkspaceUsd(
  family: string,
  plan: string | null | undefined,
  metric: { label: string; quota?: QuotaAmount | null },
): number | null {
  if (family !== "codex" || plan?.toLowerCase() !== "enterprise" || metric.label !== WORKSPACE_SPENDING_LIMIT) return null;
  const quota = metric.quota;
  if (!quota || quota.unit.toLowerCase() !== "usd" || typeof quota.limit !== "number"
    || !Number.isFinite(quota.limit) || quota.limit <= 0 || !Number.isFinite(quota.used) || quota.used < 0) return null;
  return Math.max(0, quota.limit - quota.used);
}

export function modelDialEnterpriseRemaining(reference: ModelDialQuotaReference | null, remainingUsd: number) {
  const rates = reference?.enterprise_tokens_per_usd;
  if (!reference || !rates || !Number.isFinite(remainingUsd) || remainingUsd < 0) return null;
  const low = rates.low * remainingUsd;
  const high = rates.high * remainingUsd;
  const standard = (rates.standard ?? rates.low) * remainingUsd;
  if (!Number.isFinite(low) || !Number.isFinite(high) || rates.low <= 0 || rates.high < rates.low) return null;
  return { low, high, standard, published: reference.published };
}

/// ModelDial's plan-level page publishes one monthly token reference for
/// plans that are sold as a spend/credit cap rather than a token window.
/// Scale that single reference by the remaining budget; never show a range.
const planBudgetRates: Record<string, { unit: string; tokensPerUnit: number; plan: string }> = {
  commandcode: { unit: "usd", tokensPerUnit: 387_000_000, plan: "Command Code · GOAT" },
  opendesign: { unit: "credits", tokensPerUnit: 5_870_000_000 / 150_000, plan: "OpenDesign · Go" },
};

export function modelDialPlanBudgetRemaining(
  family: string,
  quota: QuotaAmount | null | undefined,
  published = "2026-12-07",
) {
  const rate = planBudgetRates[family];
  if (!rate || !quota || quota.unit.toLowerCase() !== rate.unit) return null;
  const limit = quota.limit;
  if (limit === null || limit === undefined || !Number.isFinite(limit) || limit <= 0
    || !Number.isFinite(quota.used) || quota.used < 0) return null;
  const left = Math.max(0, limit - quota.used);
  return {
    tokens: left * rate.tokensPerUnit,
    published,
    plan: rate.plan,
  };
}
const claudeTiers = new Map([["pro", "Pro"], ["max 5x", "Max 5x"], ["max 20x", "Max 20x"], ["ultra", "Ultra"]]);
const antigravityTiers = new Map([["pro", "AI Pro"], ["ultra 5x", "AI Ultra 5×"], ["ultra 20x", "AI Ultra 20×"]]);
const kimiTiers = new Map([["cn plus", "Plus"], ["cn pro", "Pro"], ["cn max", "Max"], ["cn ultra", "Ultra"]]);
const catalogPrefixes = new Map([
  ["claude", "Claude · "], ["antigravity", "Antigravity · "], ["zai", "GLM · "],
  ["kimi", "Kimi CN · "], ["minimax", "MiniMax · "], ["mimo", "MiMo · "],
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

export function isModelDialQuotaMetric(
  family: string,
  metric: { kind: string; label: string; period_ms: number | null; used_percent: number | null; usage?: { unit: string } | null },
): boolean {
  if (metric.kind !== "progress" || metric.used_percent === null || !referenceWindow(metric.period_ms)) return false;
  if (metric.usage && !["percent", "requests", "credits"].includes(metric.usage.unit)) return false;
  if (family === "antigravity" && /^Claude/i.test(metric.label)) return false;
  return !/\b(spend|budget|balance|search|extra|bonus)\b/i.test(metric.label);
}

export function modelDialPlan(family: string, reportedPlan: string | null | undefined) {
  const plan = reportedPlan?.trim().toLowerCase().replace(/×/g, "x");
  if (!plan) return null;
  if (family === "claude") {
    const tier = claudeTiers.get(plan);
    return tier ? { plan: `Claude · ${tier}`, usesPlusProxy: false } : null;
  }
  if (family === "antigravity") {
    const tier = antigravityTiers.get(plan);
    return tier ? { plan: `Antigravity · ${tier}`, usesPlusProxy: false } : null;
  }
  if (family === "kimi") {
    const tier = kimiTiers.get(plan);
    return tier ? { plan: `Kimi CN · ${tier}`, usesPlusProxy: false } : null;
  }
  if (family === "zai") {
    const tier = /^(?:glm(?: coding(?: plan)?)? )?(lite|pro|max)(?: · (china|international))?$/.exec(plan);
    if (!tier) return null;
    return { plan: `GLM · ${tier[1][0].toUpperCase()}${tier[1].slice(1)}`, usesPlusProxy: false, region: tier[2] };
  }
  if (family === "mimo") {
    const tier = /^(?:mimo · )?(?:(cn) )?(lite|standard|pro|max)$/.exec(plan);
    if (!tier) return null;
    return { plan: `MiMo · ${tier[2][0].toUpperCase()}${tier[2].slice(1)}`, usesPlusProxy: false, region: tier[1] ? "china" : undefined };
  }
  if (family !== "codex") return null;
  switch (plan) {
    case "plus": return { plan: "Plus", usesPlusProxy: false } as const;
    case "team":
    case "business":
    case "standard business": return { plan: "Plus", usesPlusProxy: true } as const;
    case "prolite":
    case "pro 100": return { plan: "Pro 100", usesPlusProxy: false } as const;
    case "pro 200": return { plan: "Pro 200", usesPlusProxy: false } as const;
    case "pro 500": return { plan: "Pro 500", usesPlusProxy: false } as const;
    default: return null;
  }
}

export function modelDialRemaining(
  reference: ModelDialQuotaReference | null,
  family: string,
  plan: string | null | undefined,
  label: string,
  period: number | null,
  used: number | null,
  selectedReference?: string,
) {
  const key = referenceWindow(period);
  if (!reference || !key || used === null || !Number.isFinite(used) || used < 0 || used > 100) return null;
  const match = modelDialPlan(family, plan);
  let referenceBounds: Bounds | null | undefined;
  if (selectedReference) {
    if (!belongsToFamily(selectedReference, family)) return null;
    referenceBounds = reference.plans[selectedReference]?.[key];
  } else {
    if (!match) return null;
    const modelPool = key === "weekly" && family === "claude" && /^(Sonnet|Opus|Fable) weekly$/.test(label)
      ? ` · ${label.split(" ")[0]}` : "";
    const allowed = key === "five_hour" && label === "Session"
      || key === "weekly" && (modelPool || (label === "Weekly" && !(family === "antigravity" && match.plan.endsWith("AI Pro"))))
      || key === "monthly" && (family === "kimi" && label === "Monthly" || family === "mimo" && label === "Monthly tokens");
    if (!allowed) return null;
    referenceBounds = reference.plans[match.plan + modelPool]?.[key];
    if (family === "zai" || family === "mimo") {
      const chinaKey = family === "zai" ? `${match.plan} · China` : match.plan.replace(" · ", " · CN ");
      const china = reference.plans[chinaKey]?.[key];
      const internationalKey = family === "zai" ? `${match.plan} · International` : match.plan;
      const international = reference.plans[internationalKey]?.[key];
      const region = "region" in match ? match.region : undefined;
      referenceBounds = region === "china" ? china : region === "international" ? international
        : china && china.low === international?.low && china.high === international.high ? china : null;
    }
  }
  if (!referenceBounds) return null;
  const remaining = (100 - used) / 100;
  return {
    low: referenceBounds.low * remaining,
    high: referenceBounds.high * remaining,
    standard: (referenceBounds.standard ?? referenceBounds.low) * remaining,
    published: reference.published,
    usesPlusProxy: match?.usesPlusProxy ?? false,
  };
}
