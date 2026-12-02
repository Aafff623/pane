export interface OverviewQuotaPool {
  id: string;
  labelKey: string;
  metrics: readonly string[];
}

// Each entry is an independently usable allowance. Different time windows
// for one allowance belong to the same pool. IDs are saved in user settings.
export const overviewQuotaPools: Readonly<Record<string, readonly OverviewQuotaPool[]>> = {
  shandianshuo: [
    { id: "speech", labelKey: "overview.pool.speech", metrics: ["直接说"] },
    { id: "agent", labelKey: "overview.pool.agent", metrics: ["Agent 执行积分"] },
  ],
  antigravity: [
    { id: "gemini", labelKey: "overview.pool.gemini", metrics: ["Session", "Weekly"] },
    { id: "claude", labelKey: "overview.pool.claude", metrics: ["Claude", "Claude Weekly"] },
  ],
  cursor: [
    { id: "auto", labelKey: "overview.pool.cursorAuto", metrics: ["Cursor Models"] },
    { id: "api", labelKey: "overview.pool.cursorApi", metrics: ["Other Models"] },
  ],
  sensenova: [
    { id: "general", labelKey: "overview.pool.generalCredits", metrics: ["Credits", "Credits Weekly"] },
    { id: "flash-lite", labelKey: "overview.pool.flashLite", metrics: ["Flash-Lite", "Flash-Lite Weekly"] },
  ],
  copilot: [
    { id: "premium", labelKey: "overview.pool.premium", metrics: ["Premium requests", "Credits"] },
    { id: "chat", labelKey: "overview.pool.chat", metrics: ["Chat"] },
    { id: "completions", labelKey: "overview.pool.completions", metrics: ["Completions"] },
  ],
  zai: [
    { id: "tokens", labelKey: "overview.pool.zaiTokens", metrics: ["Session", "Weekly", "Monthly"] },
    { id: "search", labelKey: "overview.pool.webSearch", metrics: ["Web Searches"] },
  ],
};

export function enabledOverviewQuotaPools(family: string, hidden: readonly string[] | undefined): readonly OverviewQuotaPool[] {
  const pools = overviewQuotaPools[family] ?? [];
  if (!Array.isArray(hidden)) return pools;
  const enabled = pools.filter(pool => !hidden.includes(pool.id));
  // An invalid or older config must still leave one pool visible.
  return enabled.length ? enabled : pools.slice(0, 1);
}

export function hiddenOverviewPoolsAfterChange(
  family: string, hidden: readonly string[] | undefined, poolId: string, show: boolean,
): string[] | undefined {
  const pools = overviewQuotaPools[family];
  if (!pools?.some(pool => pool.id === poolId)) return undefined;
  const visible = new Set(enabledOverviewQuotaPools(family, hidden).map(pool => pool.id));
  if (show) visible.add(poolId);
  else visible.delete(poolId);
  if (!visible.size) return undefined;
  return pools.filter(pool => !visible.has(pool.id)).map(pool => pool.id);
}
