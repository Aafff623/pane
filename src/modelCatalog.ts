export interface ModelIdentity {
  key: string;
  name: string;
  matched: boolean;
}

interface CatalogModel {
  key: string;
  name: string;
  aliases?: string[];
}

const CATALOG: readonly CatalogModel[] = [
  {
    key: "deepseek-v4.1-flash-1214",
    name: "DeepSeek V4.1 Flash 1214",
    aliases: ["deepseek-1214", "deepseek-flash", "deepseek-v4.1-flash-1214-fast", "deepseek-v4.1-flash-1214-dedicated"],
  },
  {
    key: "deepseek-v4.1-flash-1017",
    name: "DeepSeek V4.1 Flash 1017",
    aliases: ["deepseek-1017", "deepseek-v4.1-flash-1017-fast"],
  },
  {
    key: "deepseek-v4.1-flash",
    name: "DeepSeek V4.1 Flash",
    aliases: ["deepseek-v4.1-flash-fast", "deepseek-v4.1-flash-dedicated"],
  },
  { key: "deepseek-v4.1-pro", name: "DeepSeek V4.1 Pro" },
  { key: "deepseek-v4-pro", name: "DeepSeek V4 Pro" },
  { key: "deepseek-v4-pro-0813", name: "DeepSeek V4 Pro 0813" },
  { key: "deepseek-v4-flash", name: "DeepSeek V4 Flash" },
  { key: "gpt-6.3-astra", name: "GPT-6.3 Astra" },
  { key: "gpt-6.2-astra", name: "GPT-6.2 Astra" },
  { key: "gpt-6.2-sol", name: "GPT-6.2 Sol" },
  { key: "gpt-6.1-sol", name: "GPT-6.1 Sol" },
  { key: "gpt-6.1-terra", name: "GPT-6.1 Terra" },
  { key: "gpt-6-astra", name: "GPT-6 Astra" },
  { key: "gpt-6-sol", name: "GPT-6 Sol" },
  { key: "gpt-6-luna", name: "GPT-6 Luna" },
  { key: "gpt-5.6-sol", name: "GPT-5.6 Sol" },
  { key: "gpt-5.6-terra", name: "GPT-5.6 Terra" },
  { key: "gpt-5.6-luna", name: "GPT-5.6 Luna" },
  { key: "gpt-5.2", name: "GPT-5.2" },
  { key: "claude-sonnet-5.5", name: "Claude Sonnet 5.5", aliases: ["sonnet-5.5", "claude-5.5-sonnet"] },
  { key: "claude-opus-5.5", name: "Claude Opus 5.5", aliases: ["opus-5.5", "claude-5.5-opus"] },
  { key: "claude-fable-5.2", name: "Claude Fable 5.2", aliases: ["fable-5.2"] },
  { key: "claude-fable-5.1", name: "Claude Fable 5.1", aliases: ["fable-5.1"] },
  { key: "claude-haiku-5.5", name: "Claude Haiku 5.5", aliases: ["haiku-5.5"] },
  { key: "claude-opus-4.7", name: "Claude Opus 4.7", aliases: ["opus-4.7"] },
  { key: "claude-opus-4.6", name: "Claude Opus 4.6", aliases: ["opus-4.6"] },
  { key: "gemini-4-carbon", name: "Gemini 4 Carbon" },
  { key: "gemini-4-hydrogen", name: "Gemini 4 Hydrogen" },
  { key: "gemini-4-neon", name: "Gemini 4 Neon" },
  { key: "gemini-4-helium", name: "Gemini 4 Helium" },
  { key: "gemini-4-argon", name: "Gemini 4 Argon" },
  { key: "glm-5.3", name: "GLM-5.3" },
  { key: "glm-5.3-flash", name: "GLM-5.3 Flash" },
  { key: "glm-5.2", name: "GLM-5.2" },
  { key: "minimax-m3", name: "MiniMax M3" },
  { key: "minimax-m3.1-flash-preview", name: "MiniMax M3.1 Flash Preview" },
  { key: "qwen3.8-max", name: "Qwen 3.8 Max" },
  { key: "qwen3.8", name: "Qwen 3.8" },
  { key: "grok-4.7", name: "Grok 4.7" },
  { key: "grok-4.6", name: "Grok 4.6" },
  { key: "kimi-k3", name: "Kimi K3" },
  { key: "kimi-k2.7-code", name: "Kimi K2.7 Code", aliases: ["kimi-k2p7-code"] },
];

const VENDOR_PREFIX = /^(?:openai|anthropic|google|deepseek|moonshot|moonshotai|zai|zhipu|xai|x-ai|alibaba|qwen|minimax)[/.:\-]+(?=(?:claude|gpt|gemini|deepseek|kimi|glm|grok|qwen|minimax))/i;
const TOKEN_ALIASES: Readonly<Record<string, string>> = { ds: "deepseek", dsk: "deepseek" };

function rawModelName(raw: string): string {
  const trimmed = raw.trim();
  const channel = trimmed.lastIndexOf(" · ");
  const withoutChannel = channel < 0 ? trimmed : trimmed.slice(channel + 3);
  const slash = withoutChannel.lastIndexOf("/");
  const leaf = (slash < 0 ? withoutChannel : withoutChannel.slice(slash + 1)).trim() || withoutChannel.trim();
  return leaf.replace(VENDOR_PREFIX, "");
}

function words(value: string): string[] {
  return value
    .toLowerCase()
    .replace(/([a-z])(\d)/g, "$1 $2")
    .replace(/(\d)([a-z])/g, "$1 $2")
    .split(/[^a-z0-9]+/)
    .filter(Boolean)
    .map((word) => TOKEN_ALIASES[word] ?? word);
}

function compact(value: string): string {
  let key = value.trim().toLowerCase().replace(/[^a-z0-9]+/g, "");
  if (/^(?:ds|dsk)(?=(?:v?\d))/.test(key)) key = `deepseek${key.replace(/^(?:ds|dsk)/, "")}`;
  return key;
}

function distance(left: string, right: string): number {
  let previous = Array.from({ length: right.length + 1 }, (_, index) => index);
  for (let leftIndex = 1; leftIndex <= left.length; leftIndex++) {
    const current = [leftIndex];
    for (let rightIndex = 1; rightIndex <= right.length; rightIndex++) {
      current[rightIndex] = Math.min(
        current[rightIndex - 1] + 1,
        previous[rightIndex] + 1,
        previous[rightIndex - 1] + (left[leftIndex - 1] === right[rightIndex - 1] ? 0 : 1),
      );
    }
    previous = current;
  }
  return previous[right.length];
}

function signature(value: string) {
  const tokens = words(value);
  return {
    alpha: new Set(tokens.filter((token) => !/^\d+$/.test(token))),
    digits: tokens.filter((token) => /^\d+$/.test(token)).join(""),
  };
}

const INDEXED = CATALOG.map((entry) => {
  const values = [...new Set([entry.key, entry.name, ...(entry.aliases ?? [])])];
  return {
    entry,
    keys: [...new Set(values.map(compact))],
    signature: signature(values.join(" ")),
  };
});

export function modelIdentity(raw: string): ModelIdentity {
  const name = rawModelName(raw);
  const key = name.toLowerCase();
  const normalized = compact(name);
  if (!normalized) return { key, name, matched: false };
  const input = signature(name);
  const scored = new Map<CatalogModel, number>();
  const remember = (entry: CatalogModel, score: number) => {
    if (score > (scored.get(entry) ?? -1)) scored.set(entry, score);
  };

  for (const indexed of INDEXED) {
    if (indexed.keys.includes(normalized)) remember(indexed.entry, 100);
    if (normalized.length >= 6) {
      for (const candidateKey of indexed.keys) {
        if (candidateKey.length > normalized.length && candidateKey.endsWith(normalized)) {
          remember(indexed.entry, 78 + normalized.length / candidateKey.length);
        }
      }
    }

    const rawTokens = [...input.alpha];
    if (rawTokens.length >= 1
      && rawTokens.every((token) => indexed.signature.alpha.has(token))
      && (!input.digits || indexed.signature.digits.includes(input.digits))) {
      const coverage = (rawTokens.length + (input.digits ? 1 : 0))
        / (indexed.signature.alpha.size + (indexed.signature.digits ? 1 : 0));
      remember(indexed.entry, 60 + coverage * 10);
    }

    if (normalized.length >= 8) {
      for (const candidateKey of indexed.keys) {
        if (candidateKey.length < 8) continue;
        const edits = distance(normalized, candidateKey);
        const similarity = 1 - edits / Math.max(normalized.length, candidateKey.length);
        if (edits <= 2 && similarity >= 0.86) remember(indexed.entry, 45 + similarity);
      }
    }
  }

  const candidates = [...scored].sort((left, right) => right[1] - left[1]);
  if (candidates.length && (candidates.length === 1 || candidates[0][1] - candidates[1][1] >= 5)) {
    const [entry] = candidates[0];
    return { key: entry.key, name: entry.name, matched: true };
  }
  return { key, name, matched: false };
}

export function displayModelName(raw: string): string {
  return modelIdentity(raw).name;
}
