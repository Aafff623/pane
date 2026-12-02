const quantity = String.raw`[+-]?\d[\d,]*(?:\.\d+)?[KMBT]?`;
const plainNumber = new RegExp(`^${quantity}$`, "i");
const currency = new RegExp(
  `^([¥￥$€£]${quantity})(?=$|[（(]|\\s+(?:[·—–(]|(?:credits? )?left\\b))`, "i",
);
const unitAmount = new RegExp(
  `^(?:剩余 )?(${quantity} (?:credits?|points?|tokens?|requests?|calls?|minutes?))(?=$|[（(]|\\s+(?:[·—–(]|left\\b))`, "i",
);

// Only take amounts we can read without changing their meaning. Plan
// names, multi-pool counters and free-form provider notes belong in details.
export function overviewTextReading(value: string | null): string | null {
  const text = value?.trim() ?? "";
  return currency.exec(text)?.[1] ?? unitAmount.exec(text)?.[1] ?? (plainNumber.test(text) ? text : null);
}

export function overviewResetAt(timestamp: number | null): number | null {
  // Some upstreams use the last supported calendar year to mean no expiry.
  return timestamp !== null && timestamp < Date.UTC(9999, 0, 1) ? timestamp : null;
}
