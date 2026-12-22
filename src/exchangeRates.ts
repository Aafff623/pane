/**
 * Reference exchange rates for optional display conversion (ADR 0003).
 *
 * Stored costs remain in their original currency (USD). Converted figures are
 * always labelled with the reference source and update timestamp so users
 * never mistake an indicative FX rate for a vendor's billed charge.
 */

export const DISPLAY_CURRENCIES = ["USD", "CNY", "EUR", "JPY", "TWD", "TRY", "KRW", "THB"] as const;
export type DisplayCurrency = (typeof DISPLAY_CURRENCIES)[number];

export interface ExchangeRatesSnapshot {
  rates: Record<string, number>;
  fetchedAt: number;
  source: string;
  stale?: boolean;
}

const SYMBOLS: Readonly<Record<DisplayCurrency, string>> = {
  USD: "$",
  CNY: "¥",
  EUR: "€",
  JPY: "¥",
  TWD: "NT$",
  TRY: "₺",
  KRW: "₩",
  THB: "฿",
};

const DECIMALS: Readonly<Record<DisplayCurrency, number>> = {
  USD: 2,
  CNY: 2,
  EUR: 2,
  JPY: 0,
  TWD: 1,
  TRY: 2,
  KRW: 0,
  THB: 2,
};

export function normalizeDisplayCurrency(raw: unknown): DisplayCurrency {
  const upper = String(raw ?? "USD").trim().toUpperCase();
  return (DISPLAY_CURRENCIES as readonly string[]).includes(upper)
    ? (upper as DisplayCurrency)
    : "USD";
}

export function resolveEffectiveRate(
  currency: DisplayCurrency,
  fetched: ExchangeRatesSnapshot | null | undefined,
  manualRates: Record<string, unknown> | null | undefined,
): { rate: number; source: string; fetchedAt: number; stale: boolean } | null {
  if (currency === "USD") {
    return { rate: 1, source: "USD", fetchedAt: 0, stale: false };
  }
  const manual = Number(manualRates?.[currency]);
  if (Number.isFinite(manual) && manual > 0) {
    return { rate: manual, source: "manual", fetchedAt: 0, stale: false };
  }
  const remote = Number(fetched?.rates?.[currency]);
  if (Number.isFinite(remote) && remote > 0 && fetched) {
    return {
      rate: remote,
      source: fetched.source || "cache",
      fetchedAt: Number(fetched.fetchedAt) || 0,
      stale: fetched.stale === true,
    };
  }
  return null;
}

/**
 * Formats a USD figure as an indicative reference conversion when a non-USD
 * display currency and valid rate are configured. Returns `null` when no rate
 * is available (never invents a fallback rate).
 */
export function formatUsdReference(
  usd: number,
  currencyRaw: unknown,
  fetched: ExchangeRatesSnapshot | null | undefined,
  manualRates: Record<string, unknown> | null | undefined,
): { text: string; note: string } | null {
  if (!Number.isFinite(usd)) return null;
  const currency = normalizeDisplayCurrency(currencyRaw);
  if (currency === "USD") return null;
  const resolved = resolveEffectiveRate(currency, fetched, manualRates);
  if (!resolved) return null;
  const amount = usd * resolved.rate;
  const decimals = DECIMALS[currency];
  const symbol = SYMBOLS[currency];
  const stamp = resolved.fetchedAt > 0
    ? new Date(resolved.fetchedAt).toISOString().slice(0, 16).replace("T", " ") + " UTC"
    : "";
  const sourceText = resolved.source === "manual"
    ? "手动参考汇率"
    : `${resolved.source}${resolved.stale ? " · 缓存" : ""}${stamp ? ` · ${stamp}` : ""}`;
  return {
    text: `≈ ${symbol}${amount.toFixed(decimals)}`,
    note: `参考汇率 (${currency}, 1 USD = ${resolved.rate.toFixed(4)} · ${sourceText})`,
  };
}
