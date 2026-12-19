import { invoke } from "@tauri-apps/api/core";
import { t } from "../i18n";
import { providerVisual } from "../providerVisuals";
import { providerCatalog } from "../providerCatalog";
import { uiIcon } from "../uiIcons";
import { displayModelName } from "../modelCatalog";
import { harnessChoices, harnessIconHtml } from "../harnessCatalog";
import { resolveHarness } from "../harnessNames";
import { mergeRouting, routingGroups, routingAccountRows, routingSessions, routingConnection, reconciledCatalog, routingAgents, configurationEvidence, harnessName, type RoutingAccount, type RoutingConfiguration, type RoutingCursor, type RoutingGroup, type RoutingRead, type RoutingRow, type RoutingTrace } from "../magpieRouting";

const NOTE_MAX_CODE_POINTS = 48;
const escapeHtml = (text: string) => text.replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[character]!);

const stateOrder = ["responding", "waiting", "fallback", "cooldown", "failed", "responded", "canceled", "unknownState", "idle"] as const;
const stateLabel = (state: RoutingAccount["state"]) => t(`routing.${state}`);
const accountModel = (account: RoutingAccount) => {
  const model = account.model ? displayModelName(account.model) : "";
  return [model, account.effort].filter(Boolean).join(" · ") || "—";
};
const sessionName = (route: RoutingTrace) => route.session_title || (route.session
  ? t("routing.session", { id: route.session.slice(0, 8) }) : t("routing.unknownSession"));
const noteKey = (account: RoutingAccount) => account.key;
const normalizeNote = (note: string) => [...note.replace(/\s+/g, " ").trim()].slice(0, NOTE_MAX_CODE_POINTS).join("");

export interface RoutingQuotaPresentation {
  text: string;
  detail?: string;
  tone?: "red" | "blue" | "green";
}

export interface RoutingPresentation {
  label?: (account: RoutingAccount) => string;
  quota?: (account: RoutingAccount) => RoutingQuotaPresentation | null;
  linkedAccount?: (account: RoutingAccount) => string | undefined;
}

function quotaText(account: RoutingAccount): { compact: string; detail: string } {
  const quota = account.quota;
  if (!quota) return { compact: "—", detail: t("routing.unknown") };
  const number = new Intl.NumberFormat(document.documentElement.lang || undefined, { maximumFractionDigits: 2 });
  const unit = quota.unit ? ` ${quota.unit}` : "";
  let value = "—";
  if (quota.balance !== null && quota.unit) value = t("routing.remaining", { amount: number.format(quota.balance) + unit });
  else if (quota.amount !== null && quota.limit !== null && quota.limit > 0 && quota.unit) {
    value = t("routing.used", { amount: `${number.format(quota.amount)} / ${number.format(quota.limit)}${unit}` });
  } else if (quota.used !== null) value = t("routing.used", { amount: `${number.format(quota.used)}%` });
  const reset = Date.parse(quota.reset ?? "");
  const date = new Intl.DateTimeFormat(document.documentElement.lang || undefined, {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit",
  });
  const compact = [quota.window, value].filter(Boolean).join(" · ");
  return { compact, detail: [t("routing.snapshot"), compact, Number.isFinite(reset)
    ? reset <= Date.now() ? t("routing.expired") : t("routing.reset", { time: date.format(reset) })
    : ""].filter(Boolean).join(" · ") };
}

function readingDetail({ account, route }: RoutingRow): string {
  const observed = Date.parse(route.observed);
  return [sessionName(route), stateLabel(account.state), accountModel(account),
    account.served_model ? t("routing.served", { model: displayModelName(account.served_model) }) : "",
    quotaText(account).detail,
    Number.isFinite(observed) ? t("routing.quotaAt", { time: new Date(observed).toLocaleString() }) : "",
  ].filter(Boolean).join(" · ");
}

function groupCard(group: RoutingGroup | null, routes: RoutingTrace[], expanded: Set<string>, notes: Record<string, string>, presentation: RoutingPresentation): string {
  const accounts = routingAccountRows(routes);
  const groupState = stateOrder.find((state) => accounts.some(({ paths }) => paths.some(({ account }) => account.state === state))) ?? "idle";
  const providers = new Map<string, { name: string; icon: string; rows: string[] }>();
  for (const { key, rows, live, paths } of accounts) {
    const state = stateOrder.find((state) => paths.some(({ account }) => account.state === state));
    const primary = paths.find(({ account }) => account.state === state) ?? rows[0];
    const { account } = primary;
    const { provider } = account;
    const providerKey = provider || key;
    let section = providers.get(providerKey);
    if (!section) {
      const icon = providerVisual(provider)?.iconSvg ?? uiIcon("key");
      const name = providerCatalog.find((entry) => entry.familyId === provider)?.displayName ?? (provider || t("routing.unknownProvider"));
      section = { name, icon, rows: [] };
      providers.set(providerKey, section);
    }
    const shortId = account.id.slice(0, 6);
    const keyForNote = noteKey(account);
    const note = normalizeNote(notes[keyForNote] ?? "");
    const linkedId = presentation.linkedAccount?.(account);
    const identity = (linkedId ? presentation.label?.(account) : note || presentation.label?.(account))
      || account.label || (account.plan ? `${account.plan} · ${shortId}` : t("routing.account", { id: shortId }));
    const fallbackQuota = quotaText(account);
    const quota = presentation.quota?.(account) ?? { text: fallbackQuota.compact, detail: fallbackQuota.detail };
    const alias = identity !== account.label ? account.label : "";
    const description = [alias, accountModel(account)].filter(Boolean).join(" · ");
    const disclosure = JSON.stringify([primary.route.agent, group?.id, key]);
    const connections = [...new Set(paths.map(({ account, route }) => `${route.agent}\0${account.state}`))]
      .map((entry) => entry.split("\0"));
    section.rows.push(`<li class="mp-route-account" data-state="${state ?? "idle"}">
      <div class="mp-route-account-line">
      <details class="mp-route-reading" data-mp-disclosure="${escapeHtml(disclosure)}"${expanded.has(disclosure) ? " open" : ""}>
        <summary class="mp-route-account-head" data-mp-paths="${escapeHtml(JSON.stringify(connections))}">
          <strong class="mp-route-cut" title="${escapeHtml(identity)}">${escapeHtml(identity)}</strong>
          <span class="mp-route-status" data-state="${account.state}">${escapeHtml(stateLabel(account.state))}</span>
          <span class="mp-route-model mp-route-cut" title="${escapeHtml(description)}">${escapeHtml(description)}</span>
          <span class="mp-route-chevron" aria-hidden="true">${uiIcon("caretDown")}</span>
          <span class="mp-route-quota mp-route-cut${account.exhausted ? " mp-route-exhausted" : ""}${quota.tone ? ` is-${quota.tone}` : ""}" title="${escapeHtml(quota.detail ?? quota.text)}">${escapeHtml(quota.text)}</span>
        </summary>
        <ul class="mp-route-history">${rows.map((reading) => `<li>${escapeHtml(readingDetail(reading))}</li>`).join("")}</ul>
      </details>
      <button class="mp-route-note" type="button" data-mp-note="${escapeHtml(keyForNote)}"${account.bindable ? ` data-mp-bind="${escapeHtml(account.label ?? identity)}"` : ""} aria-label="${escapeHtml(t(account.bindable ? "routing.editAccountLink" : "customize.noteAccountMenu"))}" title="${escapeHtml(t(account.bindable ? "routing.editAccountLink" : "customize.noteAccountMenu"))}">${account.bindable ? uiIcon("key") + `<span class="mp-route-bind-text">${escapeHtml(t("routing.accountLinkAction"))}</span>` : uiIcon("pencil")}</button>
      </div>
      ${live.length ? `<ul class="mp-route-sessions">${[...routingSessions(live)].map((requests) => {
        const caption = sessionName(requests[0].route);
        const requestLabels = requests.map(({ account: current }) => `${accountModel(current)} · ${stateLabel(current.state)}`);
        const title = [caption, ...requestLabels].join(" · ");
        return `<li><span class="mp-route-cut" title="${escapeHtml(title)}">${escapeHtml(caption)}</span><span class="mp-route-session-states" role="img" aria-label="${escapeHtml(requestLabels.join(" · "))}">${requests.map(({ account: current }) => `<span class="mp-route-session-dot" data-state="${current.state}"></span>`).join("")}</span></li>`;
      }).join("")}</ul>` : ""}
    </li>`);
  }
  const sections = [...providers.values()].map(({ name, icon, rows }) => `
    <li class="mp-route-provider">
      <h5 class="mp-route-provider-head"><span class="mp-route-brand" aria-hidden="true">${icon}</span><span class="mp-route-cut" title="${escapeHtml(name)}">${escapeHtml(name)}</span></h5>
      <ul class="mp-route-accounts">${rows.join("")}</ul>
    </li>`).join("");
  const name = group?.name ? displayModelName(group.name) : t("routing.direct");
  return `<section class="mp-route-group" data-state="${groupState}" data-mp-agents="${escapeHtml(JSON.stringify([...new Set(routes.map((route) => route.agent))]))}">
    <h4 class="mp-route-cut" title="${escapeHtml(name)}">${escapeHtml(name)}</h4>
    ${sections ? `<ul class="mp-route-providers">${sections}</ul>` : `<p class="mp-route-message">${escapeHtml(t("routing.unknown"))}</p>`}
  </section>`;
}

function connectGroups(host: HTMLElement) {
  const svg = host.querySelector<SVGSVGElement>(".mp-route-connections");
  if (!svg) return;
  const bounds = svg.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return;
  const origins = new Map([...host.querySelectorAll<HTMLElement>("[data-mp-origin]")]
    .map((origin) => [origin.dataset.mpOrigin, origin.getBoundingClientRect()]));
  const segments: { path: string; state: string }[] = [];
  const connect = (agent: string, state: string, end: DOMRect, offset = 0) => {
    const start = origins.get(agent);
    const target = end.top + end.height / 2 + offset;
    if (!start || target < bounds.top || target > bounds.bottom) return;
    segments.push({
      path: routingConnection({ x: start.right - bounds.left, y: start.top + start.height / 2 - bounds.top },
        { x: end.left - bounds.left, y: target - bounds.top }),
      state,
    });
  };
  const viewBox = `0 0 ${bounds.width} ${bounds.height}`;
  if (svg.getAttribute("viewBox") !== viewBox) svg.setAttribute("viewBox", viewBox);
  for (const group of host.querySelectorAll<HTMLElement>(".mp-route-group")) {
    const heading = group.querySelector("h4")!.getBoundingClientRect();
    heading.x = group.getBoundingClientRect().left;
    for (const agent of JSON.parse(group.dataset.mpAgents!) as string[]) connect(agent, "idle", heading);
    for (const account of group.querySelectorAll<HTMLElement>("[data-mp-paths]")) {
      const end = account.getBoundingClientRect();
      const paths = (JSON.parse(account.dataset.mpPaths!) as [string, string][])
        .filter(([, state]) => state !== "idle" && state !== "unknownState" && state !== "canceled");
      paths.forEach(([agent, state], index) => connect(agent, state, end, (index - (paths.length - 1) / 2) * 5));
    }
  }
  const markup = segments.sort((left, right) => Number(left.state !== "idle") - Number(right.state !== "idle"))
    .map(({ path, state }) => `<path d="${path}" data-state="${state}" vector-effect="non-scaling-stroke"/>`).join("");
  if (svg.innerHTML !== markup) svg.innerHTML = markup;
}

export function createMagpieRoutingPanel(presentation: RoutingPresentation = {}) {
  let host: HTMLElement | null = null;
  let notes: Record<string, string> = {};
  let timeout: ReturnType<typeof setTimeout> | undefined;
  let running = false;
  let suspended = false;
  let popoverHidden = false;
  let generation = 0;
  let cursor: RoutingCursor | null = null;
  let traces = new Map<number, RoutingTrace>();
  let catalog: RoutingGroup[] = [];
  let configuration: RoutingConfiguration | null = null;
  let harness = "";
  let harnessMenuOpen = false;
  let presentationStamp = "";
  let started = false;
  let status: RoutingRead["status"] | "loading" = "loading";
  let pendingPaint = false;
  const expanded = new Set<string>();
  const scrollPositions = new Map<string, number>();
  let frame: number | undefined;
  const resize = new ResizeObserver(scheduleConnections);
  if (typeof window !== "undefined") window.addEventListener("click", (event) => {
    if (!harnessMenuOpen || !host) return;
    const target = event.target as Element | null;
    if (target && host.contains(target) && target.closest(".mp-harness")) return;
    harnessMenuOpen = false;
    paint(true);
  });

  function scheduleConnections() {
    if (!host || suspended || frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      if (host && !suspended) connectGroups(host);
    });
  }

  function paint(force = false) {
    if (!host) return;
    for (const detail of host.querySelectorAll<HTMLDetailsElement>("details[data-mp-disclosure]")) {
      const key = detail.dataset.mpDisclosure!;
      if (detail.open) expanded.add(key);
      else expanded.delete(key);
    }
    const focused = document.activeElement;
    if (!force && status === "ready" && (harnessMenuOpen
      || (focused && host.contains(focused) && focused.closest(".mp-harness")))) {
      pendingPaint = true;
      return;
    }
    pendingPaint = false;
    const oldViewport = host.querySelector<HTMLElement>("[data-mp-scroll]");
    if (oldViewport) scrollPositions.set(oldViewport.dataset.mpScroll!, oldViewport.scrollTop);
    const focusedDetail = host.contains(focused) && focused instanceof HTMLElement
      ? focused.closest<HTMLDetailsElement>("details")?.dataset.mpDisclosure : undefined;
    const agents = routingAgents(traces.values());
    let choices: ReturnType<typeof harnessChoices> = [];
    let harnessLabel = "";
    if (agents.length) {
      choices = harnessChoices(agents);
      const currentHarness = resolveHarness(harness).id;
      if (harness && choices.some((choice) => choice.id === currentHarness)) {
        harness = currentHarness;
      } else {
        harness = resolveHarness(agents[0]).id;
      }
      harnessLabel = choices.find((choice) => choice.id === harness)?.name ?? harnessName(harness);
    } else {
      harness = "";
    }
    const groups = agents.length ? [...routingGroups(traces.values(), harness)] : [];
    const origins = routingAgents(groups.flatMap(({ routes }) => routes));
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
        ${choices.length ? `<div class="mp-harness">
          <button type="button" class="mp-harness-trigger" data-mp-harness-toggle aria-haspopup="listbox" aria-expanded="${harnessMenuOpen}" aria-label="${escapeHtml(t("routing.harness"))}: ${escapeHtml(harnessLabel)}">
            ${harnessIconHtml(harness)}
            <span class="mp-harness-label">${escapeHtml(harnessLabel)}</span>
            <span class="mp-harness-caret" aria-hidden="true">${uiIcon("caretDown")}</span>
          </button>
          <div class="mp-harness-menu" role="listbox" aria-label="${escapeHtml(t("routing.harness"))}"${harnessMenuOpen ? "" : " hidden"}>
            ${choices.map((choice) => `<button type="button" role="option" class="mp-harness-option${choice.id === harness ? " is-active" : ""}" data-mp-harness-option="${escapeHtml(choice.id)}" aria-selected="${choice.id === harness}">
              ${harnessIconHtml(choice.id)}
              <span class="mp-harness-label">${escapeHtml(choice.name)}</span>
              ${choice.id === harness ? `<span class="mp-harness-check" aria-hidden="true">${uiIcon("checkCircle")}</span>` : ""}
            </button>`).join("")}
          </div>
        </div>` : ""}
      </div>
      ${groups.length ? `<div class="mp-route-map"><svg class="mp-route-connections" aria-hidden="true"></svg>
        <div class="mp-route-origins">${origins.map((origin) => {
          const name = harnessName(origin);
          return `<div class="mp-route-origin" data-mp-origin="${escapeHtml(origin)}">${harnessIconHtml(origin)}<span class="mp-route-cut" title="${escapeHtml(name)}">${escapeHtml(name)}</span></div>`;
        }).join("")}</div>
        <div class="mp-route-scroll" data-mp-scroll="${escapeHtml(harness)}" tabindex="0" role="region" aria-label="${escapeHtml(t("routing.toggle"))}">
        <div class="mp-route-groups">${groups.map(({group, routes}) => groupCard(group, routes, expanded, notes, presentation)).join("")}</div>
        </div></div>` : message("routing.empty")}
      ${configured.length || evidence.visible.length || evidence.bindings.length ? `<details class="mp-route-catalog" data-mp-disclosure="configured"${expanded.has("configured") ? " open" : ""}><summary>${escapeHtml(t("routing.configured"))}</summary>
        ${evidence.visible.length ? `<p>${escapeHtml(t("routing.visible", { groups: bindingNames(evidence.visible) }))}</p>` : ""}
        ${evidence.bindings.length ? `<p>${escapeHtml(t("routing.bound"))}</p><ul>${evidence.bindings.map((binding) => `<li>${escapeHtml(t("routing.binding", { source: binding.source, groups: bindingNames(binding.groups) }))}</li>`).join("")}</ul>` : ""}
        <ul>${configured.map((group) => `<li><strong>${escapeHtml(group.name)}</strong>${escapeHtml(group.members.length ? ` · ${group.members.join(" · ")}` : "")}${group.dynamic ? ` · ${escapeHtml(t("routing.dynamic"))}` : ""}</li>`).join("")}</ul></details>` : ""}
      ${unobserved.length ? `<details class="mp-route-catalog" data-mp-disclosure="catalog"${expanded.has("catalog") ? " open" : ""}><summary>${escapeHtml(t("routing.unobserved"))}</summary><div>${unobserved.map((group) => `<span class="mp-route-gateway">${escapeHtml(group.name)}</span>`).join("")}</div></details>` : ""}`;
    resize.disconnect();
    const map = host.querySelector(".mp-route-map");
    if (map) {
      const viewport = map.querySelector<HTMLElement>("[data-mp-scroll]")!;
      viewport.scrollTop = scrollPositions.get(harness) ?? 0;
      viewport.addEventListener("scroll", scheduleConnections, { passive: true });
      resize.observe(map);
      for (const element of map.querySelectorAll(".mp-route-group, .mp-route-origin")) resize.observe(element);
      scheduleConnections();
    }
    if (focusedDetail) {
      [...host.querySelectorAll<HTMLDetailsElement>("details[data-mp-disclosure]")]
        .find((detail) => detail.dataset.mpDisclosure === focusedDetail)
        ?.querySelector("summary")?.focus({ preventScroll: true });
    }
  }

  function setHarnessMenu(open: boolean, focus = false) {
    harnessMenuOpen = open;
    if (!host) return;
    const trigger = host.querySelector<HTMLButtonElement>("[data-mp-harness-toggle]");
    const menu = host.querySelector<HTMLElement>(".mp-harness-menu");
    trigger?.setAttribute("aria-expanded", String(open));
    if (menu) menu.hidden = !open;
    if (!focus) return;
    if (open) {
      const options = [...host.querySelectorAll<HTMLButtonElement>("[data-mp-harness-option]")];
      (options.find((option) => option.dataset.mpHarnessOption === harness) ?? options[0])
        ?.focus({ preventScroll: true });
    } else {
      trigger?.focus({ preventScroll: true });
    }
  }

  async function poll() {
    if (suspended || document.hidden || running) return;
    running = true;
    const owner = generation;
    try {
      const update = await invoke<RoutingRead>("read_magpie_routing", { cursor, background: popoverHidden || !host });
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
      if (!suspended && !document.hidden) {
        clearTimeout(timeout);
        timeout = setTimeout(
          poll,
          popoverHidden ? 4000 : host ? (cursor ? 1200 : 4000) : 2500,
        );
      }
    }
  }

  function sync(next: HTMLElement | null, reset = false, nextNotes: Record<string, string> = notes, nextStamp = presentationStamp) {
    const notesChanged = reset || JSON.stringify(nextNotes) !== JSON.stringify(notes);
    const presentationChanged = nextStamp !== presentationStamp;
    if (started && !reset && next === host && !notesChanged && !presentationChanged) return;
    notes = nextNotes;
    presentationStamp = nextStamp;
    const newHost = next !== host;
    clearTimeout(timeout);
    generation++;
    if (document.hidden || reset) cursor = null;
    if (reset) {
      status = "loading";
      traces.clear();
      catalog = [];
      configuration = null;
      harnessMenuOpen = false;
    }
    host = next;
    started = true;
    if (!host) {
      harnessMenuOpen = false;
      resize.disconnect();
      void poll();
      return;
    }
    if (newHost) host.addEventListener("click", (event) => {
      const target = event.target as Element | null;
      const toggle = target?.closest<HTMLButtonElement>("[data-mp-harness-toggle]");
      if (toggle) {
        event.preventDefault();
        event.stopPropagation();
        setHarnessMenu(!harnessMenuOpen, true);
        return;
      }
      const option = target?.closest<HTMLButtonElement>("[data-mp-harness-option]");
      if (option) {
        event.preventDefault();
        const nextHarness = option.dataset.mpHarnessOption ?? "";
        if (nextHarness) harness = nextHarness;
        harnessMenuOpen = false;
        paint(true);
        host?.querySelector<HTMLElement>("[data-mp-harness-toggle]")?.focus();
        return;
      }
      if (harnessMenuOpen && !target?.closest(".mp-harness")) {
        harnessMenuOpen = false;
        paint(true);
      }
      const button = target?.closest<HTMLButtonElement>("[data-mp-note]");
      if (!button) return;
      event.preventDefault();
      event.stopPropagation();
      const key = button.dataset.mpNote!;
      const current = normalizeNote(notes[key] ?? "");
      host?.dispatchEvent(new CustomEvent("mp-note-edit", {
        bubbles: true,
        detail: { key, current, bindingLabel: button.dataset.mpBind },
      }));
    });
    if (newHost) host.addEventListener("keydown", (event) => {
      const target = event.target as HTMLElement | null;
      if (!target?.closest(".mp-harness")) return;
      const options = [...host!.querySelectorAll<HTMLButtonElement>("[data-mp-harness-option]")];
      if (target.matches("[data-mp-harness-toggle]")) {
        if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          if (!harnessMenuOpen) {
            setHarnessMenu(true, true);
            return;
          }
          const current = [...host!.querySelectorAll<HTMLButtonElement>("[data-mp-harness-option]")];
          (current.find((option) => option.dataset.mpHarnessOption === harness) ?? current[0])?.focus();
        }
        if (event.key === "Escape" && harnessMenuOpen) {
          event.preventDefault();
          setHarnessMenu(false, true);
        }
        if (event.key === "Tab" && harnessMenuOpen) {
          harnessMenuOpen = false;
          queueMicrotask(() => paint(true));
        }
        return;
      }
      if (!target.matches("[data-mp-harness-option]")) return;
      if (event.key === "Escape") {
        event.preventDefault();
        setHarnessMenu(false, true);
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const index = options.indexOf(target as HTMLButtonElement);
        const delta = event.key === "ArrowDown" ? 1 : -1;
        options[(index + delta + options.length) % options.length]?.focus();
        return;
      }
      if (event.key === "Home" || event.key === "End") {
        event.preventDefault();
        (event.key === "Home" ? options[0] : options[options.length - 1])?.focus();
        return;
      }
      if (event.key === "Tab") {
        harnessMenuOpen = false;
        queueMicrotask(() => paint(true));
      }
    });
    if (newHost) host.addEventListener("focusout", () => setTimeout(() => {
      const active = document.activeElement;
      const insideHarness = Boolean(active && host?.contains(active) && active.closest(".mp-harness"));
      if (pendingPaint && !insideHarness) paint();
    }, 0));
    paint();
    void poll();
  }

  function visibility(hidden: boolean) {
    popoverHidden = hidden;
    host?.toggleAttribute("data-routing-hidden", hidden);
    clearTimeout(timeout);
    if (!hidden) suspended = false;
    if (document.hidden || suspended) return;
    if (!hidden) {
      paint();
      void poll();
      return;
    }
    timeout = setTimeout(poll, 4000);
  }

  return { sync, visibility };
}
