import { invoke } from "@tauri-apps/api/core";
import { t } from "../i18n";
import { providerVisual } from "../providerVisuals";
import { providerCatalog } from "../providerCatalog";
import { uiIcon } from "../uiIcons";
import { mergeRouting, routingGroups, routeStates, type RoutingAccount, type RoutingCursor, type RoutingGroup, type RoutingRead, type RoutingTrace } from "../magpieRouting";

const harnessNames = new Map([["codex", "Codex"], ["claude", "Claude Code"], ["opencode", "OpenCode"]]);
const active = (account: RoutingAccount) => account.state === "waiting" || account.state === "responding";
const escapeHtml = (text: string) => text.replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[character]!);

function quotaText(account: RoutingAccount): string {
  const quota = account.quota;
  if (!quota) return t("routing.unknown");
  const number = new Intl.NumberFormat(document.documentElement.lang || undefined, { maximumFractionDigits: 2 });
  const unit = quota.unit ? ` ${quota.unit}` : "";
  let value = t("routing.unknown");
  if (quota.balance !== null && quota.unit) value = number.format(quota.balance) + unit;
  else if (quota.amount !== null && quota.limit !== null && quota.limit > 0 && quota.unit) {
    value = `${number.format(quota.amount)} / ${number.format(quota.limit)}${unit}`;
  } else if (quota.used !== null) value = `${number.format(quota.used)}%`;
  const reset = Date.parse(quota.reset ?? "");
  const date = new Intl.DateTimeFormat(document.documentElement.lang || undefined, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
  return [quota.window, value, Number.isFinite(reset) ? t("routing.reset", { time: date.format(reset) }) : ""].filter(Boolean).join(" · ");
}

function row(account: RoutingAccount, route: RoutingTrace): string {
  const observed = Date.parse(route.observed);
  const reading = Number.isFinite(observed) ? t("routing.quotaAt", { time: new Date(observed).toLocaleString() }) : "";
  const session = route.session ? t("routing.session", { id: route.session.slice(0, 8) }) : t("routing.unknownSession");
  return `<li class="mp-route-account">
    <span class="mp-route-model"><strong>${escapeHtml(account.plan || t("routing.account", { id: account.id.slice(0, 6) }))}</strong>
      <span>${escapeHtml([account.model, account.effort].filter(Boolean).join(" · "))}</span></span>
    <span class="mp-route-status" data-state="${account.state}">${escapeHtml(t(`routing.${account.state}`))}</span>
    <span class="mp-route-detail"><span>${escapeHtml(session)}</span>
      <span${account.exhausted ? ' class="mp-route-exhausted"' : ""} title="${escapeHtml(reading)}">${escapeHtml(quotaText(account))}</span></span>
  </li>`;
}

function groupCard(group: RoutingGroup | null, routes: RoutingTrace[], expanded: Set<string>): string {
  const providerRows = new Map<string, Map<string, { account: RoutingAccount; route: RoutingTrace }>>();
  for (const route of routes) for (const account of route.accounts) {
    if (!providerRows.has(account.provider)) providerRows.set(account.provider, new Map());
    const items = providerRows.get(account.provider)!;
    const key = JSON.stringify([account.id, active(account) ? route.id : route.session ?? route.id, account.model]);
    if (!items.has(key)) items.set(key, { account, route });
  }
  const providers = [...providerRows].map(([provider, entries]) => {
    const items = [...entries.values()].sort((left, right) => routeStates.indexOf(left.account.state) - routeStates.indexOf(right.account.state));
    const visible = Math.max(1, items.filter(({ account }) => account.state !== "idle").slice(0, 4).length);
    const icon = providerVisual(provider)?.iconSvg ?? uiIcon("key");
    const disclosure = JSON.stringify([group?.id, provider]);
    const name = providerCatalog.find((entry) => entry.familyId === provider)?.displayName ?? provider;
    return `<div class="mp-route-provider"><div class="mp-route-brand"><span aria-hidden="true">${icon}</span>${escapeHtml(name)}</div>
      <ul>${items.slice(0, visible).map(({account, route}) => row(account, route)).join("")}</ul>
      ${items.length > visible ? `<details data-mp-disclosure="${escapeHtml(disclosure)}"${expanded.has(disclosure) ? " open" : ""}><summary>${escapeHtml(t("routing.more", { count: items.length - visible }))}</summary><ul>${items.slice(visible).map(({account, route}) => row(account, route)).join("")}</ul></details>` : ""}
    </div>`;
  }).join("");
  return `<section class="mp-route-group" data-live="${routes.some((route) => route.accounts.some(active))}">
    <span class="mp-route-link" aria-hidden="true"></span>
    <h4>${escapeHtml(group?.name ?? t("routing.direct"))}</h4>
    ${providers || `<p class="mp-route-message">${escapeHtml(t("routing.unknown"))}</p>`}
  </section>`;
}

export function createMagpieRoutingPanel() {
  let host: HTMLElement | null = null;
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let running = false;
  let suspended = false;
  let generation = 0;
  let cursor: RoutingCursor | null = null;
  let traces = new Map<number, RoutingTrace>();
  let catalog: RoutingGroup[] = [];
  let harness = "";
  let status: RoutingRead["status"] | "loading" = "loading";
  let pendingPaint = false;
  const expanded = new Set<string>();

  function paint(force = false) {
    if (!host) return;
    for (const detail of host.querySelectorAll<HTMLDetailsElement>("details[data-mp-disclosure]")) {
      const key = detail.dataset.mpDisclosure!;
      if (detail.open) expanded.add(key);
      else expanded.delete(key);
    }
    const focused = document.activeElement;
    if (!force && host.contains(focused) && focused?.matches("[data-mp-harness]")) {
      pendingPaint = true;
      return;
    }
    pendingPaint = false;
    const focusedDetail = host.contains(focused) && focused instanceof HTMLElement
      ? focused.closest<HTMLDetailsElement>("details")?.dataset.mpDisclosure : undefined;
    const agents = [...new Set([...traces.values()].sort((left, right) => right.seq - left.seq)
      .map((route) => route.agent).filter(Boolean))];
    if (!agents.includes(harness)) harness = agents[0] ?? "";
    const groups = [...routingGroups(traces.values(), harness)];
    const observed = new Set([...traces.values()].map((route) => route.group?.id));
    const unobserved = catalog.filter((group) => !observed.has(group.id));
    const message = (key: string) => `<p class="mp-route-message" role="status">${escapeHtml(t(key))}</p>`;
    host.innerHTML = status !== "ready" ? message(`routing.${status}`) : `
      <div class="mp-route-toolbar">
        <span class="mp-route-gateway">Magpie</span>
        ${agents.length ? `<select data-mp-harness aria-label="${escapeHtml(t("routing.harness"))}">${agents.map((agent) =>
          `<option value="${escapeHtml(agent)}"${agent === harness ? " selected" : ""}>${escapeHtml(harnessNames.get(agent) ?? agent)}</option>`).join("")}</select>` : ""}
      </div>
      ${harness ? `<div class="mp-route-map"><div class="mp-route-origin">${uiIcon("terminal")}<span>${escapeHtml(harnessNames.get(harness) ?? harness)}</span></div>
        <div class="mp-route-groups">${groups.map(({group, routes}) => groupCard(group, routes, expanded)).join("")}</div></div>` : message("routing.empty")}
      ${unobserved.length ? `<details class="mp-route-catalog" data-mp-disclosure="catalog"${expanded.has("catalog") ? " open" : ""}><summary>${escapeHtml(t("routing.unobserved"))}</summary><div>${unobserved.map((group) => `<span class="mp-route-gateway">${escapeHtml(group.name)}</span>`).join("")}</div></details>` : ""}`;
    if (focusedDetail) {
      [...host.querySelectorAll<HTMLDetailsElement>("details[data-mp-disclosure]")]
        .find((detail) => detail.dataset.mpDisclosure === focusedDetail)
        ?.querySelector("summary")?.focus({ preventScroll: true });
    }
  }

  async function poll() {
    if (!host || suspended || document.hidden || running) return;
    running = true;
    const owner = generation;
    try {
      const update = await invoke<RoutingRead>("read_magpie_routing", { cursor });
      if (owner !== generation) return;
      if (update.status === "hidden") {
        cursor = null;
        suspended = true;
        return;
      }
      status = update.status;
      if (update.status === "ready") {
        if (update.reset || update.routes.length || status !== host?.dataset.status) {
          traces = mergeRouting(traces, update);
          catalog = update.groups ?? catalog;
          paint();
        } else if (update.ids && (update.ids.length !== traces.size || update.ids.some((id) => !traces.has(id)))) {
          traces = mergeRouting(traces, update);
          paint();
        }
        cursor = update.cursor;
      } else {
        cursor = null;
        paint();
      }
      if (host) host.dataset.status = status;
    } catch {
      if (owner === generation) {
        cursor = null;
        status = "unreachable";
        paint();
      }
    } finally {
      running = false;
      if (host && !suspended && !document.hidden) timeout = setTimeout(poll, cursor ? 1200 : 4000);
    }
  }

  function sync(next: HTMLElement | null, reset = false) {
    if (!reset && next === host) return;
    const newHost = next !== host;
    clearTimeout(timeout);
    generation++;
    if (!next || document.hidden || reset) cursor = null;
    host = next;
    if (!host) { status = "loading"; traces.clear(); catalog = []; expanded.clear(); return; }
    if (newHost) host.addEventListener("change", (event) => {
      const select = event.target;
      if (!(select instanceof HTMLSelectElement) || !select.matches("[data-mp-harness]")) return;
      harness = select.value;
      paint(true);
      host?.querySelector<HTMLElement>("[data-mp-harness]")?.focus();
    });
    if (newHost) host.addEventListener("focusout", () => queueMicrotask(() => {
      if (pendingPaint && !host?.querySelector("[data-mp-harness]")?.matches(":focus")) paint();
    }));
    paint();
    void poll();
  }

  function visibility(hidden: boolean) {
    suspended = hidden;
    host?.toggleAttribute("data-routing-hidden", hidden);
    sync(host, true);
  }

  return { sync, visibility };
}
