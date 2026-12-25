import { providerCatalog } from "./providerCatalog.ts";

export type SmartGroupingCategory = "subscription" | "api" | "tool";

export const SMART_GROUP_CATEGORIES: readonly SmartGroupingCategory[] = ["subscription", "api", "tool"];

export const SMART_CATEGORY_TITLE_KEYS: Readonly<Record<SmartGroupingCategory, string>> = {
  subscription: "smartGrouping.category.subscription",
  api: "smartGrouping.category.api",
  tool: "smartGrouping.category.tool",
};

/// Built-in group name choices, first entry is the offline default.
export const SMART_CATEGORY_NAME_KEYS: Readonly<Record<SmartGroupingCategory, readonly string[]>> = {
  subscription: [
    "smartGrouping.name.subscription.1",
    "smartGrouping.name.subscription.2",
    "smartGrouping.name.subscription.3",
  ],
  api: [
    "smartGrouping.name.api.1",
    "smartGrouping.name.api.2",
    "smartGrouping.name.api.3",
  ],
  tool: [
    "smartGrouping.name.tool.1",
    "smartGrouping.name.tool.2",
    "smartGrouping.name.tool.3",
  ],
};

/// Stable hints sent to an online model instead of localized labels.
export const SMART_CATEGORY_HINTS: Readonly<Record<SmartGroupingCategory, string>> = {
  subscription: "ai_subscription",
  api: "api_platform",
  tool: "utility_tool",
};

/// Single source of truth for offline grouping: every Pane catalog family
/// belongs to exactly one of the three built-in categories.
export const FAMILY_CATEGORIES: Readonly<Record<string, SmartGroupingCategory>> = {
  claude: "subscription",
  codex: "subscription",
  codebuddy: "subscription",
  codebuddycn: "subscription",
  workbuddy: "subscription",
  workbuddyai: "subscription",
  cursor: "subscription",
  opencode: "subscription",
  copilot: "subscription",
  grok: "subscription",
  devin: "subscription",
  antigravity: "subscription",
  codebuff: "subscription",
  kilo: "subscription",
  hermes: "subscription",
  kimi: "subscription",
  qodercn: "subscription",
  traecn: "subscription",
  commandcode: "subscription",
  doubao: "subscription",
  clinepass: "subscription",
  opendesign: "subscription",
  mcode: "subscription",
  amp: "subscription",
  kiro: "subscription",
  zcode: "subscription",
  warp: "subscription",
  windsurf: "subscription",
  trae: "subscription",
  qoder: "subscription",
  zed: "subscription",
  factory: "subscription",
  jetbrains: "subscription",
  sensenova: "subscription",
  minimax: "api",
  openrouter: "api",
  zai: "api",
  deepseek: "api",
  moonshot: "api",
  elevenlabs: "api",
  aihubmix: "api",
  onenewapi: "api",
  qwen: "api",
  stepfun: "api",
  "stepfun-plan": "api",
  siliconflow: "api",
  novita: "api",
  relaybalance: "api",
  clawsgo: "api",
  apigoto: "api",
  bedrock: "api",
  chutes: "api",
  deepgram: "api",
  "openai-api": "api",
  poe: "api",
  tokenrhythm: "api",
  venice: "api",
  vertexai: "api",
  mimo: "api",
  groq: "api",
  huggingface: "api",
  longcat: "api",
  sub2api: "api",
  mistral: "api",
  perplexity: "api",
  volcengine: "api",
  openkodo: "api",
  api88: "api",
  zenmux: "api",
  ollama: "tool",
  bibigpt: "tool",
  shandianshuo: "tool",
  orcaterm: "tool",
  bocha: "tool",
  tavily: "tool",
  firecrawl: "tool",
  brave: "tool",
  giphy: "tool",
  deepl: "tool",
  serpapi: "tool",
  stability: "tool",
  xfyun: "tool",
  "xfyun-speech": "tool",
};

export const SMART_GROUPING_FAMILY_IDS: ReadonlySet<string> = new Set(Object.keys(FAMILY_CATEGORIES));

export function catalogDisplayName(family: string): string {
  return providerCatalog.find((entry) => entry.familyId === family)?.displayName ?? family;
}

export function smartGroupingCategory(family: string): SmartGroupingCategory | undefined {
  return FAMILY_CATEGORIES[family];
}

export interface SmartGroupingBoardFamily {
  family: string;
  accountCount?: number;
}

export interface SmartGroupingCard {
  family: string;
  name: string;
  category: SmartGroupingCategory;
  accountCount?: number;
  grouped: boolean;
  groupId?: string;
  groupName?: string;
}

export interface SmartLayoutGroupsView {
  providers?: Record<string, { group?: string } | undefined>;
  groups?: readonly { id: string; name: string }[];
}

export function buildSmartGroupingCards(
  families: readonly SmartGroupingBoardFamily[],
  layout: SmartLayoutGroupsView | null | undefined,
): SmartGroupingCard[] {
  const groupNames = new Map((layout?.groups ?? []).map((group) => [group.id, group.name]));
  const cards: SmartGroupingCard[] = [];
  const seen = new Set<string>();
  for (const entry of families) {
    const family = entry.family;
    if (seen.has(family)) continue;
    const category = smartGroupingCategory(family);
    if (!category) continue;
    seen.add(family);
    const groupId = layout?.providers?.[family]?.group?.trim() ?? "";
    const card: SmartGroupingCard = {
      family,
      name: catalogDisplayName(family),
      category,
      grouped: Boolean(groupId),
      groupId: groupId || undefined,
      groupName: groupId ? (groupNames.get(groupId) ?? groupId) : undefined,
    };
    if (typeof entry.accountCount === "number" && Number.isFinite(entry.accountCount) && entry.accountCount > 1) {
      card.accountCount = entry.accountCount;
    }
    cards.push(card);
  }
  return cards;
}

export interface SmartGroupingPreviewGroup {
  key: string;
  name: string;
  nameOptions: string[];
  families: string[];
  cards: SmartGroupingCard[];
  source: "offline" | "ai";
}

export interface SmartGroupingPreview {
  source: "offline" | "ai";
  groups: SmartGroupingPreviewGroup[];
  preserved: SmartGroupingCard[];
  unassigned: SmartGroupingCard[];
}

export function buildOfflineSmartGroupingPreview(
  cards: readonly SmartGroupingCard[],
  translate: (key: string) => string,
): SmartGroupingPreview {
  const preserved = cards.filter((card) => card.grouped);
  const pending = cards.filter((card) => !card.grouped);
  const groups: SmartGroupingPreviewGroup[] = [];
  for (const category of SMART_GROUP_CATEGORIES) {
    const members = pending.filter((card) => card.category === category);
    if (!members.length) continue;
    const nameOptions = SMART_CATEGORY_NAME_KEYS[category].map((key) => translate(key));
    groups.push({
      key: `offline:${category}`,
      name: nameOptions[0],
      nameOptions,
      families: members.map((card) => card.family),
      cards: members,
      source: "offline",
    });
  }
  return { source: "offline", groups, preserved, unassigned: [] };
}

export interface ValidatedAiGroup {
  name: string;
  families: string[];
}

export type AiGroupingErrorCode =
  | "invalidJson"
  | "invalidShape"
  | "groupCount"
  | "emptyName"
  | "nameTooLong"
  | "duplicateName"
  | "emptyFamilies"
  | "unknownFamily"
  | "duplicateFamily";

export type SmartGroupingErrorCode = AiGroupingErrorCode | "emptyResult" | "request";

export type AiGroupingValidation =
  | { ok: true; groups: ValidatedAiGroup[] }
  | { ok: false; code: AiGroupingErrorCode };

export const SMART_GROUP_NAME_MAX_CODE_POINTS = 24;

export function validateAiGroupingResponse(
  raw: string,
  allowedFamilies: ReadonlySet<string>,
): AiGroupingValidation {
  let doc: unknown;
  try {
    doc = JSON.parse(raw.trim());
  } catch {
    return { ok: false, code: "invalidJson" };
  }
  if (!doc || typeof doc !== "object" || Array.isArray(doc)) {
    return { ok: false, code: "invalidShape" };
  }
  const groupsRaw = (doc as { groups?: unknown }).groups;
  if (!Array.isArray(groupsRaw)) return { ok: false, code: "invalidShape" };
  if (groupsRaw.length < 2 || groupsRaw.length > 6) return { ok: false, code: "groupCount" };
  const names = new Set<string>();
  const seenFamilies = new Set<string>();
  const groups: ValidatedAiGroup[] = [];
  for (const item of groupsRaw) {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      return { ok: false, code: "invalidShape" };
    }
    const nameRaw = (item as { name?: unknown }).name;
    if (typeof nameRaw !== "string") return { ok: false, code: "emptyName" };
    const name = nameRaw.trim();
    if (!name) return { ok: false, code: "emptyName" };
    if ([...name].length > SMART_GROUP_NAME_MAX_CODE_POINTS) return { ok: false, code: "nameTooLong" };
    const nameKey = name.toLowerCase();
    if (names.has(nameKey)) return { ok: false, code: "duplicateName" };
    names.add(nameKey);
    const familiesRaw = (item as { families?: unknown }).families;
    if (!Array.isArray(familiesRaw) || familiesRaw.length === 0) {
      return { ok: false, code: "emptyFamilies" };
    }
    const families: string[] = [];
    for (const value of familiesRaw) {
      if (typeof value !== "string") return { ok: false, code: "unknownFamily" };
      const family = value.trim();
      if (!allowedFamilies.has(family)) return { ok: false, code: "unknownFamily" };
      if (seenFamilies.has(family)) return { ok: false, code: "duplicateFamily" };
      seenFamilies.add(family);
      families.push(family);
    }
    groups.push({ name, families });
  }
  return { ok: true, groups };
}

export function buildAiSmartGroupingPreview(
  groups: readonly ValidatedAiGroup[],
  cards: readonly SmartGroupingCard[],
): SmartGroupingPreview {
  const preserved = cards.filter((card) => card.grouped);
  const pending = cards.filter((card) => !card.grouped);
  const byFamily = new Map(pending.map((card) => [card.family, card]));
  const assigned = new Set<string>();
  const previewGroups: SmartGroupingPreviewGroup[] = [];
  groups.forEach((group, index) => {
    const members = group.families
      .map((family) => byFamily.get(family))
      .filter((card): card is SmartGroupingCard => Boolean(card));
    members.forEach((card) => assigned.add(card.family));
    if (!members.length) return;
    previewGroups.push({
      key: `ai:${index}`,
      name: group.name,
      nameOptions: [],
      families: members.map((card) => card.family),
      cards: members,
      source: "ai",
    });
  });
  return {
    source: "ai",
    groups: previewGroups,
    preserved,
    unassigned: pending.filter((card) => !assigned.has(card.family)),
  };
}

export interface SmartGroupingDraftGroup {
  name: string;
  families: string[];
}

export interface SmartGroupingProviderLayout {
  metricOrder: string[];
  onDemand: string[];
  hidden: string[];
  starred: string[];
  expanded: boolean;
  group?: string;
}

export interface SmartGroupingLayout {
  providerOrder: string[];
  providers: Record<string, SmartGroupingProviderLayout>;
  groups?: { id: string; name: string; collapsed?: boolean }[];
}

export interface SmartGroupingApplyResult {
  layout: SmartGroupingLayout;
  createdGroups: string[];
  reusedGroups: string[];
  assignedFamilies: string[];
  skippedFamilies: string[];
}

/// Applies the previewed groups to a cloned layout. Existing manual groups
/// (any card whose family already carries a group id) are never moved,
/// renamed or deleted. Group names matching an existing group reuse that
/// group instead of creating a duplicate.
export function applySmartGroupingLayout(
  layout: SmartGroupingLayout | null | undefined,
  drafts: readonly SmartGroupingDraftGroup[],
): SmartGroupingApplyResult {
  const next: SmartGroupingLayout = layout
    ? (JSON.parse(JSON.stringify(layout)) as SmartGroupingLayout)
    : { providerOrder: [], providers: {} };
  next.providerOrder ??= [];
  next.providers ??= {};
  next.groups ??= [];
  const createdGroups: string[] = [];
  const reusedGroups: string[] = [];
  const assignedFamilies: string[] = [];
  const skippedFamilies: string[] = [];
  for (const draft of drafts) {
    const name = draft.name.trim();
    if (!name) continue;
    const families: string[] = [];
    for (const rawFamily of draft.families) {
      const family = rawFamily.trim();
      if (!family) continue;
      if (next.providers[family]?.group) {
        if (!skippedFamilies.includes(family)) skippedFamilies.push(family);
        continue;
      }
      if (families.includes(family)) continue;
      families.push(family);
    }
    if (!families.length) continue;
    let group = next.groups.find((entry) => entry.name.trim() === name);
    if (!group) {
      let ordinal = next.groups.length + 1;
      while (next.groups.some((entry) => entry.id === `g${ordinal}`)) ordinal += 1;
      group = { id: `g${ordinal}`, name };
      next.groups.push(group);
      createdGroups.push(group.id);
    } else if (!reusedGroups.includes(group.id)) {
      reusedGroups.push(group.id);
    }
    for (const family of families) {
      const entry = next.providers[family] ?? (next.providers[family] = {
        metricOrder: [], onDemand: [], hidden: [], starred: [], expanded: false,
      });
      entry.group = group.id;
      assignedFamilies.push(family);
    }
  }
  return { layout: next, createdGroups, reusedGroups, assignedFamilies, skippedFamilies };
}

export interface SmartGroupingConfig {
  baseUrl: string;
  model: string;
}

export const SMART_GROUPING_CONFIG_DEFAULT: SmartGroupingConfig = { baseUrl: "", model: "" };

export function normalizeSmartGroupingConfig(raw: unknown): SmartGroupingConfig {
  const source = raw && typeof raw === "object" && !Array.isArray(raw) ? raw as Record<string, unknown> : {};
  return {
    baseUrl: typeof source.baseUrl === "string" ? source.baseUrl.trim().slice(0, 500) : "",
    model: typeof source.model === "string" ? source.model.trim().slice(0, 120) : "",
  };
}

/// OpenAI-compatible base URL: https for remote hosts, plain http only for
/// loopback (local test / local servers). Returns the normalized URL without
/// a trailing slash, or null when unusable.
export function normalizeSmartGroupingBaseUrl(raw: string): string | null {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed || trimmed.length > 500) return null;
  let url: URL;
  try {
    url = new URL(trimmed);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  if (url.username || url.password) return null;
  if (url.search || url.hash) return null;
  const host = url.hostname.replace(/^\[|\]$/g, "").toLowerCase();
  if (!host) return null;
  const loopback = host === "localhost" || host === "127.0.0.1" || host === "::1";
  if (url.protocol === "http:" && !loopback) return null;
  return trimmed;
}

export function normalizeSmartGroupingModel(raw: string): string | null {
  const model = raw.trim();
  if (!model || model.length > 120 || /[\u0000-\u001f\u007f]/.test(model)) return null;
  return model;
}

export function smartGroupingConfigReady(config: SmartGroupingConfig | null | undefined): boolean {
  return Boolean(
    normalizeSmartGroupingBaseUrl(config?.baseUrl ?? "")
    && normalizeSmartGroupingModel(config?.model ?? ""),
  );
}

export interface SmartGroupingRequestCard {
  family: string;
  name: string;
  hint: string;
  accountCount?: number;
}

/// Minimal payload sent to a third-party model: only the catalog display
/// name, familyId, category hint, and an optional account count. Emails,
/// account labels, keys, quota values, usage, paths and notes never enter it.
export function smartGroupingRequestCards(
  cards: readonly SmartGroupingCard[],
): SmartGroupingRequestCard[] {
  return cards
    .filter((card) => !card.grouped)
    .map((card) => {
      const request: SmartGroupingRequestCard = {
        family: card.family,
        name: catalogDisplayName(card.family),
        hint: SMART_CATEGORY_HINTS[card.category],
      };
      if (typeof card.accountCount === "number" && Number.isFinite(card.accountCount) && card.accountCount > 1) {
        request.accountCount = card.accountCount;
      }
      return request;
    });
}

export type SmartGroupingMode = "offline" | "ai";
export type SmartGroupingStage = "preview" | "loading" | "error";

export interface SmartGroupingSession {
  mode: SmartGroupingMode;
  stage: SmartGroupingStage;
  cards: SmartGroupingCard[];
  offlinePreview: SmartGroupingPreview;
  preview: SmartGroupingPreview;
  selectedNames: Record<string, string>;
  error?: { code: SmartGroupingErrorCode; detail?: string };
}

export function openSmartGroupingSession(
  cards: readonly SmartGroupingCard[],
  translate: (key: string) => string,
): SmartGroupingSession {
  const offlinePreview = buildOfflineSmartGroupingPreview(cards, translate);
  const selectedNames: Record<string, string> = {};
  for (const group of offlinePreview.groups) selectedNames[group.key] = group.name;
  return {
    mode: "offline",
    stage: "preview",
    cards: [...cards],
    offlinePreview,
    preview: offlinePreview,
    selectedNames,
  };
}

export function smartGroupingSessionSetOfflineName(
  session: SmartGroupingSession,
  key: string,
  name: string,
): SmartGroupingSession {
  const selectedNames = { ...session.selectedNames, [key]: name };
  const rename = (preview: SmartGroupingPreview): SmartGroupingPreview => ({
    ...preview,
    groups: preview.groups.map((group) => group.key === key ? { ...group, name } : group),
  });
  return {
    ...session,
    selectedNames,
    preview: session.mode === "offline" ? rename(session.preview) : session.preview,
    offlinePreview: rename(session.offlinePreview),
  };
}

export function smartGroupingSessionShowOffline(session: SmartGroupingSession): SmartGroupingSession {
  return { ...session, mode: "offline", stage: "preview", preview: session.offlinePreview, error: undefined };
}

export function smartGroupingSessionAiLoading(session: SmartGroupingSession): SmartGroupingSession {
  return { ...session, stage: "loading", error: undefined };
}

export function smartGroupingSessionAiFailure(
  session: SmartGroupingSession,
  detail?: string,
): SmartGroupingSession {
  return {
    ...session,
    mode: "offline",
    stage: "error",
    preview: session.offlinePreview,
    error: { code: "request", detail },
  };
}

export function smartGroupingSessionAiResult(
  session: SmartGroupingSession,
  raw: string,
  allowedFamilies: ReadonlySet<string>,
): SmartGroupingSession {
  const validated = validateAiGroupingResponse(raw, allowedFamilies);
  if (!validated.ok) {
    return {
      ...session,
      mode: "offline",
      stage: "error",
      preview: session.offlinePreview,
      error: { code: validated.code },
    };
  }
  const preview = buildAiSmartGroupingPreview(validated.groups, session.cards);
  if (!preview.groups.length) {
    return {
      ...session,
      mode: "offline",
      stage: "error",
      preview: session.offlinePreview,
      error: { code: "emptyResult" },
    };
  }
  return { ...session, mode: "ai", stage: "preview", preview, error: undefined };
}

export function smartGroupingSessionDrafts(session: SmartGroupingSession): SmartGroupingDraftGroup[] {
  return session.preview.groups.map((group) => ({
    name: session.mode === "offline" ? (session.selectedNames[group.key] ?? group.name) : group.name,
    families: [...group.families],
  }));
}

export function smartGroupingSessionApply(
  session: SmartGroupingSession,
  layout: SmartGroupingLayout | null | undefined,
): SmartGroupingApplyResult | null {
  if (session.stage === "loading" || !session.preview.groups.length) return null;
  return applySmartGroupingLayout(layout, smartGroupingSessionDrafts(session));
}
