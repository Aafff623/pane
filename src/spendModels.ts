import { modelIdentity } from "./modelCatalog.ts";

export interface ModelSpend {
  model: string;
  displayModel?: string;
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
  models: readonly ModelSpend[];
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
  /// Derived tokens inside this channel (subset of w.tokens).
  estTokens?: number;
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
        group = {
          key: identity.key,
          name: identity.name,
          w: { cost: 0, tokens: 0, models: [] },
          estTokens: 0,
          parts: [],
        };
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
      if (row.estimated) {
        part.estimated = true;
        part.estTokens = (part.estTokens ?? 0) + spend.tokens;
      }
      part.w.models.push({ ...spend, model, displayModel: identity.name });
    }
  }
  return [...groups.values()];
}

/** Top-level legend items shown before the "show all" fold (2 columns × 2 rows). */
export const SPEND_LEGEND_FOLD_LIMIT = 4;

export interface FoldedSpendLegend<T> {
  visible: T[];
  total: number;
  hidden: number;
  expanded: boolean;
  foldable: boolean;
}

/** Fold a legend list to its first four top-level entries. Channel rows live
 * inside their parent model entry, so they follow it automatically and never
 * count toward the threshold. */
export function foldSpendLegend<T>(entries: readonly T[], expanded: boolean): FoldedSpendLegend<T> {
  const total = entries.length;
  const foldable = total > SPEND_LEGEND_FOLD_LIMIT;
  if (!foldable || expanded) {
    return { visible: [...entries], total, hidden: 0, expanded: foldable && expanded, foldable };
  }
  return {
    visible: entries.slice(0, SPEND_LEGEND_FOLD_LIMIT),
    total,
    hidden: total - SPEND_LEGEND_FOLD_LIMIT,
    expanded: false,
    foldable: true,
  };
}
