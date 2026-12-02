export interface ModelSpend {
  model: string;
  cost: number;
  tokens: number;
  stored_cost?: number | null;
  missing_pricing?: boolean;
}

export interface SpendWindow {
  cost: number;
  tokens: number;
  models: ModelSpend[];
}

interface ModelSource {
  id: string;
  name: string;
  models: ModelSpend[];
  estimated?: boolean;
}

interface ChannelDefinition {
  familyId: string;
  displayName: string;
}

export interface SpendModelChannel {
  id: string;
  name: string;
  w: SpendWindow;
  estimated?: boolean;
}

interface SpendModelGroup {
  key: string;
  name: string;
  w: SpendWindow;
  estTokens: number;
  parts: SpendModelChannel[];
}

function channelAlias(name: string): string {
  return name.trim().toLowerCase().replace(/[\s_-]+/g, "");
}

function modelIdentity(model: string): { key: string; name: string } {
  const name = model.slice(model.lastIndexOf("/") + 1).trim() || model.trim();
  const key = name.toLowerCase();
  // These ledger labels are variants of the same Flash model. Other
  // suffixes can name a genuinely different model, so keep them distinct.
  if (/^deepseek-v4\.1-flash(?:-(?:fast|\d{4}|\d{8}))?$/.test(key)) {
    return { key: "deepseek-v4.1-flash", name: "DeepSeek V4.1 Flash" };
  }
  return { key, name };
}

export function groupSpendModels(
  rows: readonly ModelSource[],
  catalog: readonly ChannelDefinition[],
): SpendModelGroup[] {
  const aliases = new Map<string, ChannelDefinition>();
  for (const channel of catalog) {
    aliases.set(channelAlias(channel.familyId), channel);
    aliases.set(channelAlias(channel.displayName), channel);
  }

  const groups = new Map<string, SpendModelGroup>();
  for (const row of rows) {
    for (const spend of row.models) {
      if (spend.cost <= 0 && spend.tokens <= 0) continue;
      // ZCode stores unresolved routes as “channel · model”, even when
      // their ledger rows stay under ZCode. Read the channel first so
      // removing the model namespace cannot discard it.
      const separator = spend.model.lastIndexOf(" · ");
      const route = separator < 0 ? "" : spend.model.slice(0, separator).trim();
      const model = separator < 0 ? spend.model : spend.model.slice(separator + 3);
      const identity = modelIdentity(model);
      const channel = aliases.get(channelAlias(route));
      const channelId = channel?.familyId ?? (route ? `route:${route.toLowerCase()}` : row.id);
      const channelName = channel?.displayName ?? (route || row.name);

      let group = groups.get(identity.key);
      if (!group) {
        group = { ...identity, w: { cost: 0, tokens: 0, models: [] }, estTokens: 0, parts: [] };
        groups.set(identity.key, group);
      }
      group.w.cost += spend.cost;
      group.w.tokens += spend.tokens;
      if (row.estimated) group.estTokens += spend.tokens;

      let part = group.parts.find((item) => item.id === channelId);
      if (!part) {
        part = { id: channelId, name: channelName, w: { cost: 0, tokens: 0, models: [] } };
        group.parts.push(part);
      }
      part.w.cost += spend.cost;
      part.w.tokens += spend.tokens;
      if (row.estimated) part.estimated = true;
      part.w.models.push({ ...spend, model });
    }
  }
  return [...groups.values()];
}
