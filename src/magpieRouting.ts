export interface RoutingCursor { pid: number; seq: number }
export interface RoutingGroup { id: string; name: string }
export interface RoutingQuota {
  used: number | null;
  amount: number | null;
  limit: number | null;
  balance: number | null;
  unit: string | null;
  window: string | null;
  reset: string | null;
}
export const routeStates = ["responding", "waiting", "fallback", "cooldown", "failed", "responded", "idle"] as const;
export interface RoutingAccount {
  id: string;
  provider: string;
  plan: string | null;
  model: string;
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
  group: RoutingGroup | null;
  accounts: RoutingAccount[];
}
export type RoutingRead =
  | { status: "ready"; cursor: RoutingCursor; reset: boolean; ids: number[] | null; routes: RoutingTrace[]; groups: RoutingGroup[] | null }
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
  for (const route of [...routes].sort((left, right) => right.seq - left.seq)) {
    if (route.agent !== harness) continue;
    const id = route.group?.id ?? null;
    if (!groups.has(id)) groups.set(id, { group: route.group, routes: [] });
    groups.get(id)!.routes.push(route);
  }
  return groups.values();
}
