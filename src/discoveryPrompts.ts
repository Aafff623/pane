/** Discovery prompt whitelist + display helpers.
 *
 * The same list lives in `src-tauri/src/discovery_prompts.rs` (backend owns
 * the gating/scan); tests keep both in lockstep. Niche third-party relays are
 * deliberately absent: detection alone must never advertise them.
 */
export const DISCOVERY_WHITELIST = [
  // AI coding / subscriptions
  "claude", "codex", "antigravity", "cursor", "copilot", "windsurf", "trae", "traecn",
  "qoder", "kiro", "opencode", "clinepass", "warp", "factory", "amp",
  // API / model vendors
  "openrouter", "openai-api", "deepseek", "moonshot", "kimi", "zai", "minimax", "qwen",
  "stepfun", "siliconflow", "volcengine", "groq", "mistral", "perplexity", "huggingface",
  "elevenlabs",
] as const;

export interface DiscoveryCandidate {
  family: string;
  name: string;
  plan?: string | null;
  source: string;
}

export function isDiscoveryWhitelisted(family: string): boolean {
  return (DISCOVERY_WHITELIST as readonly string[]).includes(family);
}

/** Backend already gates candidates; this is the frontend's own guard and
 * dedupe so a stale/malformed payload can never advertise a niche family or
 * render the same row twice. */
export function visibleDiscoveryCandidates(candidates: readonly DiscoveryCandidate[] | null | undefined): DiscoveryCandidate[] {
  const seen = new Set<string>();
  const out: DiscoveryCandidate[] = [];
  for (const candidate of candidates ?? []) {
    if (!candidate || typeof candidate.family !== "string") continue;
    const family = candidate.family.trim();
    if (!family || seen.has(family) || !isDiscoveryWhitelisted(family)) continue;
    seen.add(family);
    out.push({
      family,
      name: typeof candidate.name === "string" && candidate.name.trim() ? candidate.name.trim() : family,
      plan: typeof candidate.plan === "string" && candidate.plan.trim() ? candidate.plan.trim() : null,
      source: typeof candidate.source === "string" ? candidate.source.trim() : "",
    });
  }
  return out;
}

/** Short explanation shown beside a candidate: recognized plan/subscription
 * when the read returned one, otherwise the local credential clue. */
export function discoveryCandidateDetail(candidate: DiscoveryCandidate): string {
  const plan = candidate.plan?.trim();
  if (plan) return plan;
  const source = candidate.source?.trim();
  return source || "";
}
