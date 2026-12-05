import { invoke } from "@tauri-apps/api/core";
import { t } from "../i18n";
import { providerVisual } from "../providerVisuals";
import { providerCatalog } from "../providerCatalog";
import { uiIcon } from "../uiIcons";
import { mergeRouting, routingGroups, providerRoutingRows, routingConnection, reconciledCatalog, routingAgents, configurationEvidence, type RoutingAccount, type RoutingConfiguration, type RoutingCursor, type RoutingGroup, type RoutingRead, type RoutingTrace } from "../magpieRouting";

const harnessNames = new Map([["codex", "Codex"], ["claude", "Claude Code"], ["opencode", "OpenCode"]]);
const escapeHtml = (text: string) => text.replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[character]!);

function quotaText(account: RoutingAccount): string {
  const quota = account.quota;
  if (!quota) return t("routing.unknown");
  const number = new Intl.NumberFormat(document.documentElement.lang || undefined, { maximumFractionDigits: 2 });
  const unit = quota.unit ? ` ${quota.unit}` : "";
  let value = t("routing.unknown");
  if (quota.balance !== null && quota.unit) value = t("routing.remaining", { amount: number.format(quota.balance) + unit });
  else if (quota.amount !== null && quota.limit !== null && quota.limit > 0 && quota.unit) {
    value = t("routing.used", { amount: `${number.format(quota.amount)} / ${number.format(quota.limit)}${unit}` });
  } else if (quota.used !== null) value = t("routing.used", { amount: `${number.format(quota.used)}%` });
  const reset = Date.parse(quota.reset ?? "");
  const date = new Intl.DateTimeFormat(document.documentElement.lang || undefined, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
  return [quota.window, value, Number.isFinite(reset)
    ? reset <= Date.now() ? t("routing.expired") : t("routing.reset", { time: date.format(reset) })
    : ""].filter(Boolean).join(" · ");
}

function row(account: RoutingAccount, route: RoutingTrace): string {
  const observed = Date.parse(route.observed);
  const reading = Number.isFinite(observed) ? t("routing.quotaAt", { time: new Date(observed).toLocaleString() }) : "";
  const session = route.session_title || (route.session ? t("routing.session", { id: route.session.slice(0, 8) }) : t("routing.unknownSession"));
  const model = [account.model, account.effort].filter(Boolean).join(" · ");
  const served = account.served_model ? t("routing.served", { model: account.served_model }) : "";
  const identity = t("routing.account", { id: account.id.slice(0, 6) });
  return `<li class="mp-route-account">
    <span class="mp-route-model"><strong title="${escapeHtml(identity)}">${escapeHtml(account.plan ? `${account.plan} · ${account.id.slice(0, 6)}` : identity)}</strong>
      <span>${escapeHtml([model, served].filter(Boolean).join(" · "))}</span></span>
    <span class="mp-route-status" data-state="${account.state}">${escapeHtml(t(`routing.${account.state}`))}</span>
    <span class="mp-route-detail"><span title="${escapeHtml(session)}">${escapeHtml(session)}</span>
      <span${account.exhausted ? ' class="mp-route-exhausted"' : ""} title="${escapeHtml(reading)}">${escapeHtml(account.quota ? `${t("routing.snapshot")} · ${quotaText(account)}` : quotaText(account))}</span></span>
  </li>`;
}

function groupCard(group: RoutingGroup | null, routes: RoutingTrace[], expanded: Set<string>): string {
  const providerRows = providerRoutingRows(routes);
  const providers = providerRows.map(({ provider, live, history }) => {
    const visible = live.length ? live : history.slice(0, 1);
    const folded = live.length ? history : history.slice(1);
    const icon = providerVisual(provider)?.iconSvg ?? uiIcon("key");
    const disclosure = JSON.stringify([group?.id, provider]);
    const name = providerCatalog.find((entry) => entry.familyId === provider)?.displayName ?? (provider || t("routing.unknownProvider"));
    return `<div class="mp-route-provider"><div class="mp-route-brand"><span aria-hidden="true">${icon}</span>${escapeHtml(name)}</div>
      ${live.length ? "" : `<div class="mp-route-history-label">${escapeHtml(t("routing.recent"))}</div>`}
      <ul>${visible.map(({account, route}) => row(account, route)).join("")}</ul>
      ${folded.length ? `<details data-mp-disclosure="${escapeHtml(disclosure)}"${expanded.has(disclosure) ? " open" : ""}><summary>${escapeHtml(t("routing.history", { count: folded.length }))}</summary><ul>${folded.map(({account, route}) => row(account, route)).join("")}</ul></details>` : ""}
    </div>`;
  }).join("");
  return `<section class="mp-route-group" data-live="${providerRows.some(({ live }) => live.length > 0)}">
    <h4>${escapeHtml(group?.name ?? t("routing.direct"))}</h4>
    ${providers || `<p class="mp-route-message">${escapeHtml(t("routing.unknown"))}</p>`}
  </section>`;
}

function connectGroups(host: HTMLElement) {
  const svg = host.querySelector<SVGSVGElement>(".mp-route-connections");
  const origin = host.querySelector<HTMLElement>(".mp-route-origin");
  if (!svg || !origin) return;
  const bounds = svg.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return;
  const start = origin.getBoundingClientRect();
  svg.setAttribute("viewBox", `0 0 ${bounds.width} ${bounds.height}`);
  svg.innerHTML = [...host.querySelectorAll<HTMLElement>(".mp-route-group")].map((group) => {
    const end = group.getBoundingClientRect();
    const path = routingConnection({ x: start.right - bounds.left, y: start.top + start.height / 2 - bounds.top },
      { x: end.left - bounds.left, y: end.top + Math.min(17 * start.height / origin.offsetHeight, end.height / 2) - bounds.top });
    return `<path d="${path}" data-live="${group.dataset.live === "true"}" vector-effect="non-scaling-stroke"/>`;
  }).join("");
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
  let configuration: RoutingConfiguration | null = null;
  let harness = "";
  let status: RoutingRead["status"] | "loading" = "loading";
  let pendingPaint = false;
  const expanded = new Set<string>();
  const resize = new ResizeObserver(() => { if (host && !suspended) connectGroups(host); });

  function paint(force = false) {
    if (!host) return;
    for (const detail of host.querySelectorAll<HTMLDetailsElement>("details[data-mp-disclosure]")) {
      const key = detail.dataset.mpDisclosure!;
      if (detail.open) expanded.add(key);
      else expanded.delete(key);
    }
    const focused = document.activeElement;
    if (!force && status === "ready" && host.contains(focused) && focused?.matches("[data-mp-harness]")) {
      pendingPaint = true;
      return;
    }
    pendingPaint = false;
    const focusedDetail = host.contains(focused) && focused instanceof HTMLElement
      ? focused.closest<HTMLDetailsElement>("details")?.dataset.mpDisclosure : undefined;
    const agents = routingAgents(traces.values());
    if (!agents.includes(harness)) harness = agents[0] ?? "";
    const groups = [...routingGroups(traces.values(), harness)];
    const observed = new Set([...traces.values()].map((route) => route.group?.id));
    const configured = configuration?.groups ?? [];
    const configuredById = new Map(configured.map((group) => [group.id, group]));
    const evidence = configurationEvidence(configuration, harness);
    const bindingNames = (groups: string[]) => groups.map((id) => configuredById.get(id)?.name ?? id).join(" · ");
    const unobserved = catalog.filter((group) => !observed.has(group.id) && !configuredById.has(group.id));
    const message = (key: string) => `<p class="mp-route-message" role="status">${escapeHtml(t(key))}</p>`;
    host.innerHTML = status !== "ready" ? message(`routing.${status}`) : `
      <div class="mp-route-toolbar">
        <span class="mp-route-gateway">Magpie</span>
        ${agents.length ? `<select data-mp-harness aria-label="${escapeHtml(t("routing.harness"))}">${agents.map((agent) =>
          `<option value="${escapeHtml(agent)}"${agent === harness ? " selected" : ""}>${escapeHtml(harnessNames.get(agent) ?? agent)}</option>`).join("")}</select>` : ""}
      </div>
      ${groups.length ? `<div class="mp-route-map"><svg class="mp-route-connections" aria-hidden="true"></svg><div class="mp-route-origin">${providerVisual(harness)?.iconSvg ?? uiIcon("terminal")}<span>${escapeHtml(harnessNames.get(harness) ?? harness)}</span></div>
        <div class="mp-route-groups">${groups.map(({group, routes}) => groupCard(group, routes, expanded)).join("")}</div></div>` : message("routing.empty")}
      ${configured.length || evidence.visible.length || evidence.bindings.length ? `<details class="mp-route-catalog" data-mp-disclosure="configured"${expanded.has("configured") ? " open" : ""}><summary>${escapeHtml(t("routing.configured"))}</summary>
        ${evidence.visible.length ? `<p>${escapeHtml(t("routing.visible", { groups: bindingNames(evidence.visible) }))}</p>` : ""}
        ${evidence.bindings.length ? `<p>${escapeHtml(t("routing.bound"))}</p><ul>${evidence.bindings.map((binding) => `<li>${escapeHtml(t("routing.binding", { source: binding.source, groups: bindingNames(binding.groups) }))}</li>`).join("")}</ul>` : ""}
        <ul>${configured.map((group) => `<li><strong>${escapeHtml(group.name)}</strong>${escapeHtml(group.members.length ? ` · ${group.members.join(" · ")}` : "")}${group.dynamic ? ` · ${escapeHtml(t("routing.dynamic"))}` : ""}</li>`).join("")}</ul></details>` : ""}
      ${unobserved.length ? `<details class="mp-route-catalog" data-mp-disclosure="catalog"${expanded.has("catalog") ? " open" : ""}><summary>${escapeHtml(t("routing.unobserved"))}</summary><div>${unobserved.map((group) => `<span class="mp-route-gateway">${escapeHtml(group.name)}</span>`).join("")}</div></details>` : ""}`;
    resize.disconnect();
    const map = host.querySelector(".mp-route-map");
    if (map) {
      resize.observe(map);
      for (const group of map.querySelectorAll(".mp-route-group")) resize.observe(group);
      connectGroups(host);
    }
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
        configuration = update.configuration ?? null;
        if (update.reset || update.routes.length || update.groups !== null || status !== host?.dataset.status) {
          traces = mergeRouting(traces, update);
          catalog = reconciledCatalog(catalog, update.reset, update.groups);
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
    if (reset) {
      status = "loading";
      traces.clear();
      catalog = [];
      configuration = null;
    }
    host = next;
    if (!host) { resize.disconnect(); status = "loading"; traces.clear(); catalog = []; configuration = null; expanded.clear(); return; }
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
