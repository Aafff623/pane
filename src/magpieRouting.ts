import { resolveHarness } from "./harnessNames.ts";

export { harnessName, harnessVisualAlias } from "./harnessNames.ts";

export interface RoutingCursor { pid: number; seq: number; metadata_rev?: string; catalog_at?: number; active?: boolean; activity_pending?: boolean }
export interface RoutingGroup { id: string; name: string }
export interface RoutingConfiguration {
  groups: (RoutingGroup & { members: string[]; dynamic: boolean })[];
  visible: Record<string, string[]>;
  bindings: { harness: string; groups: string[]; source: number }[];
}
export interface RoutingQuota {
  used: number | null;
  amount: number | null;
  limit: number | null;
  balance: number | null;
  unit: string | null;
  window: string | null;
  reset: string | null;
}
export const routeStates = ["responding", "waiting", "fallback", "cooldown", "failed", "responded", "canceled", "unknownState", "idle"] as const;
export interface RoutingAccount {
  id: string;
  key: string;
  bindable?: boolean;
  label: string | null;
  provider: string;
  plan: string | null;
  model: string;
  served_model?: string | null;
  effort: string | null;
  state: typeof routeStates[number];
  exhausted: boolean;
  quota: RoutingQuota | null;
}
export interface RoutingTrace {
  id: number;
  seq: number;
  observed: string;
  agent: string;
  session: string | null;
  session_title?: string | null;
  group: RoutingGroup | null;
  accounts: RoutingAccount[];
}
export type RoutingRead =
  | { status: "ready"; cursor: RoutingCursor; reset: boolean; ids: number[] | null; routes: RoutingTrace[]; groups: RoutingGroup[] | null; configuration?: RoutingConfiguration | null }
  | { status: "missing" | "stopped" | "unreachable" | "unsupported" | "hidden" };

export function mergeRouting(
  previous: Map<number, RoutingTrace>,
  update: Extract<RoutingRead, { status: "ready" }>,
): Map<number, RoutingTrace> {
  const next = update.reset ? new Map<number, RoutingTrace>() : new Map(previous);
  for (const route of update.routes) {
    if ((next.get(route.id)?.seq ?? -1) <= route.seq) next.set(route.id, route);
  }
  const retained = update.ids ? new Set(update.ids) : null;
  if (retained) for (const id of next.keys()) if (!retained.has(id)) next.delete(id);
  return next;
}

export function routingGroups(routes: Iterable<RoutingTrace>, harness: string) {
  const groups = new Map<string | null, { group: RoutingGroup | null; routes: RoutingTrace[] }>();
  const target = resolveHarness(harness).id;
  for (const route of [...routes].sort((left, right) => right.seq - left.seq)) {
    if (resolveHarness(route.agent).id !== target) continue;
    const id = route.group?.id ?? null;
    if (!groups.has(id)) groups.set(id, { group: route.group, routes: [] });
    groups.get(id)!.routes.push(route);
  }
  return groups.values();
}

export type RoutingRow = { account: RoutingAccount; route: RoutingTrace };

export function linkedRoutingAccount(
  account: Pick<RoutingAccount, "key" | "bindable">,
  accounts: { id?: string; magpieRouteKey?: string }[],
  links: Record<string, string> | undefined,
): string | undefined {
  if (!account.bindable) return undefined;
  const linkedId = links?.[account.key];
  if (linkedId !== undefined) {
    return accounts.some(({ id }) => id === linkedId) ? linkedId : undefined;
  }
  const matches = accounts.filter(({ id, magpieRouteKey }) => id && magpieRouteKey === account.key);
  return matches.length === 1 ? matches[0].id : undefined;
}

export function activeRoute(account: RoutingAccount): boolean {
  return account.state === "waiting" || account.state === "responding";
}

export function providerRoutingRows(routes: RoutingTrace[]) {
  const providers = new Map<string, { live: RoutingRow[]; history: Map<string, RoutingRow> }>();
  for (const route of [...routes].sort((left, right) => right.seq - left.seq)) {
    const visited = new Set<string>();
    for (const account of route.accounts) {
      const key = JSON.stringify([account.provider, account.id, account.model]);
      if (visited.has(key)) continue;
      visited.add(key);
      if (!providers.has(account.provider)) providers.set(account.provider, { live: [], history: new Map() });
      const rows = providers.get(account.provider)!;
      if (activeRoute(account)) rows.live.push({ account, route });
      else {
        const row = rows.history.get(key);
        if (!row || row.account.state === "idle" && account.state !== "idle") rows.history.set(key, { account, route });
      }
    }
  }
  return [...providers].map(([provider, rows]) => {
    const liveKeys = new Set(rows.live.map(({ account }) => JSON.stringify([provider, account.id, account.model])));
    const history = [...rows.history].filter(([key]) => !liveKeys.has(key)).map(([, row]) => row);
    return { provider, live: rows.live, history };
  });
}

export function routingAccountRows(routes: RoutingTrace[]) {
  const latest = routes.reduce((seq, route) => Math.max(seq, route.seq), -1);
  const activeRequests = new Set(routes.filter((route) => route.accounts.some(activeRoute)).map((route) => route.id));
  const accounts = new Map<string, { rows: RoutingRow[]; live: RoutingRow[]; paths: RoutingRow[] }>();
  for (const provider of providerRoutingRows(routes)) {
    for (const reading of [...provider.live, ...provider.history]) {
      const { account, route } = reading;
      const key = JSON.stringify([account.provider, account.id]);
      const entry = accounts.get(key) ?? { rows: [], live: [], paths: [] };
      accounts.set(key, entry);
      entry.rows.push(reading);
      if (activeRoute(account)) entry.live.push(reading);
      if (activeRoute(account) || activeRequests.has(route.id) || route.seq === latest) entry.paths.push(reading);
    }
  }
  return [...accounts].map(([key, entry]) => ({ key, ...entry }));
}

export function routingSessions(rows: RoutingRow[]) {
  const sessions = new Map<string, RoutingRow[]>();
  for (const row of rows) {
    const key = row.route.session ? `session:${row.route.session}` : `request:${row.route.id}`;
    const requests = sessions.get(key) ?? [];
    sessions.set(key, requests);
    requests.push(row);
  }
  return sessions.values();
}

export function routingConnection(from: { x: number; y: number }, to: { x: number; y: number }): string {
  const middle = from.x + (to.x - from.x) / 2;
  return `M ${from.x} ${from.y} C ${middle} ${from.y}, ${middle} ${to.y}, ${to.x} ${to.y}`;
}

export function reconciledCatalog(previous: RoutingGroup[], reset: boolean, groups: RoutingGroup[] | null): RoutingGroup[] {
  return groups ?? (reset ? [] : previous);
}

export function routingAgents(routes: Iterable<RoutingTrace>): string[] {
  return [...new Set([...routes].sort((left, right) => right.seq - left.seq)
    .map((route) => route.agent).filter(Boolean))];
}

export function configurationEvidence(configuration: RoutingConfiguration | null, harness: string) {
  const target = resolveHarness(harness).id;
  const visible = Object.entries(configuration?.visible ?? {})
    .filter(([key]) => resolveHarness(key).id === target)
    .flatMap(([, groups]) => groups);
  return {
    visible,
    bindings: configuration?.bindings ?? [],
  };
}
