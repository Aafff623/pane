export interface RtkTotals {
  savedTokens: number;
  outputTokens: number;
  commands: number;
  compressionPct: number | null;
}

export interface RtkDay extends RtkTotals {
  date: string;
}

export const RTK_RANGES = [30, 90, 0] as const;
export type RtkRange = (typeof RTK_RANGES)[number];

const DAY_MS = 86_400_000;

export function rtkDailySeries(rows: RtkDay[], range: RtkRange, today: string) {
  const end = Date.parse(today);
  const dates = rows
    .map((row) => ({ row, timestamp: Date.parse(row.date) }))
    .filter(({ timestamp }) => Number.isFinite(timestamp) && timestamp <= end);
  const start = range ? end - (range - 1) * DAY_MS
    : dates.reduce((first, { timestamp }) => Math.min(first, timestamp), end);
  const count = (end - start) / DAY_MS + 1;
  const step = count > 92 ? 7 : 1;
  const buckets = Array.from({ length: Math.ceil(count / step) }, (_, index) => ({
    date: new Date(start + index * step * DAY_MS).toISOString().slice(0, 10),
    savedTokens: 0,
    outputTokens: 0,
    commands: 0,
  }));
  const total = { savedTokens: 0, outputTokens: 0, commands: 0 };
  for (const { row, timestamp } of dates) {
    if (timestamp < start) continue;
    const bucket = buckets[Math.floor((timestamp - start) / (step * DAY_MS))];
    bucket.savedTokens += row.savedTokens;
    bucket.outputTokens += row.outputTokens;
    bucket.commands += row.commands;
    total.savedTokens += row.savedTokens;
    total.outputTokens += row.outputTokens;
    total.commands += row.commands;
  }
  const peak = buckets.reduce((max, bucket) => Math.max(max, bucket.savedTokens + bucket.outputTokens), 0);
  return { buckets, total, peak, weekly: step === 7 };
}
