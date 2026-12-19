export interface HarnessIdentity {
  id: string;
  name: string;
  matched: boolean;
}

export interface HarnessDefinition {
  id: string;
  name: string;
  aliases: string[];
}

const HARNESSES: readonly HarnessDefinition[] = [
  { id: "codex", name: "Codex", aliases: ["codex", "codex-cli", "codex cli", "openai-codex", "openai codex", "openai", "cx", "gpt-codex", "chatgpt"] },
  { id: "claude", name: "Claude Code", aliases: ["claude", "claude-code", "claude code", "claudecode", "cc", "anthropic", "claude-cli", "claude cli", "claude-desktop"] },
  { id: "opencode", name: "OpenCode", aliases: ["opencode", "open-code", "open code", "oc", "opencode-cli", "opencode2"] },
  { id: "gemini", name: "Gemini CLI", aliases: ["gemini", "gemini-cli", "gemini cli", "geminicli", "gcli", "google-gemini"] },
  { id: "copilot", name: "Copilot CLI", aliases: ["copilot", "copilot-cli", "copilot cli", "github-copilot", "github copilot", "gh-copilot", "gh copilot", "gh"] },
  { id: "cursor", name: "Cursor CLI", aliases: ["cursor", "cursor-cli", "cursor cli", "cursor-agent", "cursor agent"] },
  { id: "windsurf", name: "Windsurf", aliases: ["windsurf", "codeium", "windsurf-cli"] },
  { id: "antigravity", name: "Antigravity", aliases: ["antigravity", "agy", "google-antigravity", "antigravity-cli"] },
  { id: "cline", name: "Cline", aliases: ["cline", "cline-cli"] },
  { id: "roo", name: "Roo Code", aliases: ["roo", "roo-code", "roo code", "roocode"] },
  { id: "kilo", name: "Kilo Code", aliases: ["kilo", "kilo-code", "kilo code", "kilocode"] },
  { id: "goose", name: "Goose", aliases: ["goose", "goose-cli", "block-goose"] },
  { id: "amp", name: "Amp", aliases: ["amp", "amp-cli", "sourcegraph-amp"] },
  { id: "factory", name: "Factory Droid", aliases: ["factory", "factory-droid", "factory droid", "droid", "factory-cli"] },
  { id: "qwen", name: "Qwen Code", aliases: ["qwen", "qwen-code", "qwen code", "qwen-cli", "qwencode", "qwen3"] },
  { id: "kimi", name: "Kimi Code", aliases: ["kimi", "kimi-code", "kimi code", "kimi-cli", "kimi-code-desktop", "kimi desktop"] },
  { id: "dsh", name: "DeepSeek Harness", aliases: ["dsh", "deepseek-harness", "deepseek harness", "deepseek-harness-cli", "deepseek", "deepseek-cli", "ds"] },
  { id: "pi", name: "Pi", aliases: ["pi", "pi-cli", "pi-coding-agent", "pi coding agent"] },
  { id: "omp", name: "Oh My Pi", aliases: ["omp", "oh-my-pi", "oh my pi", "ohmy pi"] },
  { id: "hermes", name: "Hermes Agent", aliases: ["hermes", "hermes-agent", "hermes agent", "nous-hermes"] },
  { id: "zed", name: "Zed Agent", aliases: ["zed", "zed-agent", "zed agent", "zed-cli"] },
  { id: "warp", name: "Warp", aliases: ["warp", "warp-agent", "warp-cli"] },
  { id: "crush", name: "Crush", aliases: ["crush", "crush-cli", "charm-crush"] },
  { id: "trae", name: "Trae", aliases: ["trae", "trae-cli", "trae-cn", "traecn"] },
  { id: "qoder", name: "Qoder", aliases: ["qoder", "qoder-cli", "qoder-cn", "qodercn"] },
  { id: "zcode", name: "ZCode", aliases: ["zcode", "z-code", "z code", "zcode-cli"] },
  { id: "devin", name: "Devin", aliases: ["devin", "devin-cli", "devin-cli", "devin ai"] },
  { id: "grok", name: "Grok CLI", aliases: ["grok", "grok-cli", "grok-build", "grok-code"] },
  { id: "codebuddy", name: "CodeBuddy", aliases: ["codebuddy", "code-buddy", "code buddy", "codebuddy-cli"] },
  { id: "workbuddy", name: "WorkBuddy", aliases: ["workbuddy", "work-buddy", "work buddy", "workbuddy-ai"] },
  { id: "openchamber", name: "OpenChamber", aliases: ["openchamber", "open-chamber", "open chamber"] },
  { id: "aionui", name: "AionUi", aliases: ["aionui", "aion-ui", "aion ui"] },
  { id: "cherry-studio", name: "Cherry Studio", aliases: ["cherry-studio", "cherrystudio", "cherry studio", "cherry"] },
  { id: "lobehub", name: "LobeHub", aliases: ["lobehub", "lobe-chat", "lobe chat", "lobe"] },
  { id: "openclaw", name: "OpenClaw", aliases: ["openclaw", "open-claw", "open claw", "clawdbot"] },
  { id: "magpie", name: "Magpie", aliases: ["magpie", "magpie-gateway", "magpie gateway"] },
  { id: "curl", name: "curl", aliases: ["curl", "curl-cli"] },
];

const DISPLAY_NAMES: Readonly<Record<string, string>> = { productx: "ProductX" };
const BENIGN_WORDS = new Set(["ai", "app", "cli", "desktop", "harness", "tool"]);
const TOKEN_ALIASES: Readonly<Record<string, string>> = {
  cc: "claude",
  ds: "deepseek",
  dsk: "deepseek",
  gh: "copilot",
};

function compact(value: string): string {
  return value.trim().toLowerCase().replace(/[^a-z0-9]+/g, "");
}

function words(value: string): string[] {
  return value
    .trim()
    .toLowerCase()
    .replace(/([a-z])(\d)/g, "$1 $2")
    .replace(/(\d)([a-z])/g, "$1 $2")
    .split(/[^a-z0-9]+/)
    .filter(Boolean)
    .map((word) => TOKEN_ALIASES[word] ?? word);
}

function humanize(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return "—";
  const known = DISPLAY_NAMES[compact(trimmed)];
  if (known) return known;
  return trimmed
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[-_\s]+/)
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join(" ") || "—";
}

const INDEXED = HARNESSES.map((entry) => ({
  entry,
  keys: [...new Set([entry.id, entry.name, ...entry.aliases].map(compact).filter(Boolean))],
  words: new Set([entry.id, entry.name, ...entry.aliases].flatMap(words)),
}));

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

export function resolveHarness(raw: string): HarnessIdentity {
  const normalized = compact(raw);
  if (!normalized) return { id: "", name: "—", matched: false };
  const scored = new Map<HarnessDefinition, number>();
  const remember = (entry: HarnessDefinition, score: number) => {
    if (score > (scored.get(entry) ?? -1)) scored.set(entry, score);
  };

  for (const indexed of INDEXED) {
    if (indexed.keys.includes(normalized)) remember(indexed.entry, 100);
    if (normalized.length >= 4) {
      for (const key of indexed.keys) {
        if (key.length >= 4 && (normalized.startsWith(key) || key.startsWith(normalized))) {
          remember(indexed.entry, 78 + Math.min(key.length, normalized.length) / 100);
        }
      }
    }

    const rawWords = words(raw).filter((word) => !BENIGN_WORDS.has(word));
    if (rawWords.length >= 2 && rawWords.every((word) => indexed.words.has(word))) {
      remember(indexed.entry, 64 + rawWords.length);
    }

    if (normalized.length >= 5) {
      for (const key of indexed.keys) {
        if (key.length < 5) continue;
        const edits = distance(normalized, key);
        const similarity = 1 - edits / Math.max(normalized.length, key.length);
        if (edits <= 2 && similarity >= 0.82) remember(indexed.entry, 45 + similarity);
      }
    }
  }

  const candidates = [...scored].sort((left, right) => right[1] - left[1]);
  if (candidates.length && (candidates.length === 1 || candidates[0][1] - candidates[1][1] >= 5)) {
    const [entry] = candidates[0];
    return { id: entry.id, name: entry.name, matched: true };
  }
  return { id: raw.trim().toLowerCase(), name: humanize(raw), matched: false };
}

export function harnessName(raw: string): string {
  return resolveHarness(raw).name;
}

export function harnessVisualAlias(raw: string): string {
  return resolveHarness(raw).id;
}

export function allHarnesses(): readonly HarnessDefinition[] {
  return HARNESSES;
}
