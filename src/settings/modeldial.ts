import { invoke } from "@tauri-apps/api/core";
import { localeTag, t } from "../i18n";
import { modelDialQuotaOutcome, modelDialReferenceFresh, quotaRange, type ModelDialQuotaReference } from "../modeldialQuota";

const links = {
  subscriptions: "https://modeldial.com/subscriptions",
  radar: "https://modeldial.com/radar",
  license: "https://modeldial.com/data-license",
  fingerprint: "https://modeldial.com/model-detector",
  network: "https://modeldial.com/network-detector",
};

interface RadarEntry {
  model: string;
  name: string;
  effort: string;
  route: string;
  scores: Array<number | null>;
  overall: number | null;
  backendMs: number | null;
  backendMsEstimated: boolean;
  backendUsd: number | null;
}

interface RadarData {
  demo?: boolean;
  overview: { published: string; policy: string; axes: Array<[string, number]>; entries: RadarEntry[] } | null;
  changes: {
    current: string;
    baseline: string | null;
    comparable: boolean;
    costComparable: boolean;
    entries: Array<{
      model: string; effort: string; route: string; status: string;
      score: number | null; rank: number | null; elapsedMs: number | null; usd: number | null;
    }>;
  } | null;
}

interface Formatters {
  escape: (text: string) => string;
  tokens: (value: number) => string;
  duration: (value: number) => string;
}

function label(el: HTMLElement, key: string): HTMLElement {
  el.dataset.i18n = key;
  el.textContent = t(key);
  return el;
}

function anchor(url: string, key: string): HTMLAnchorElement {
  const link = document.createElement("a");
  link.href = url;
  link.target = "_blank";
  link.rel = "noopener noreferrer";
  label(link, key);
  link.addEventListener("click", (event) => {
    event.preventDefault();
    void invoke("open_link", { url }).catch(() => {
      window.open(url, "_blank", "noopener,noreferrer");
    });
  });
  return link;
}

export function modelDialDiagnostics(): HTMLElement {
  const area = document.createElement("section");
  area.className = "st-pad modeldial-diagnostics";
  area.append(
    label(document.createElement("h3"), "modeldial.diagnostics"),
    label(document.createElement("p"), "modeldial.diagnosticsHint"),
  );
  const actions = document.createElement("div");
  actions.className = "modeldial-actions";
  for (const kind of ["fingerprint", "network"] as const) {
    const link = anchor(links[kind], `modeldial.${kind}`);
    link.className = "mini-btn";
    actions.append(link);
  }
  area.append(actions);
  return area;
}

function panel(title: string, source: string, sourceLabel: string, load: (force: boolean) => Promise<void>) {
  const detail = document.createElement("details");
  detail.className = "stats-block modeldial-panel";
  detail.append(label(document.createElement("summary"), title));
  const tools = document.createElement("div");
  tools.className = "modeldial-actions";
  const refresh = document.createElement("button");
  refresh.type = "button";
  refresh.className = "mini-btn";
  label(refresh, "stats.refresh");
  tools.append(anchor(source, sourceLabel), refresh);
  const status = document.createElement("p");
  status.className = "modeldial-meta";
  status.setAttribute("role", "status");
  const body = document.createElement("div");
  detail.append(tools, status, body);
  let requested = false;
  const fetchData = async (force = false) => {
    if (refresh.disabled) return;
    requested = true;
    refresh.disabled = true;
    status.textContent = t("stats.loading");
    try {
      await load(force);
      status.textContent = "";
    } catch {
      status.textContent = t("modeldial.unavailable");
    } finally {
      refresh.disabled = false;
    }
  };
  detail.addEventListener("toggle", () => {
    if (detail.open && !requested) void fetchData(false);
  });
  refresh.addEventListener("click", () => void fetchData(true));
  return { detail, body, tools, status };
}

export function mountModelDialStats(
  parent: HTMLElement,
  { escape, tokens, duration }: Formatters,
  localModels: () => readonly string[],
) {
  const fmt = (value: number, digits = 1) =>
    new Intl.NumberFormat(localeTag(), { maximumFractionDigits: digits }).format(value);
  const date = (value: string) => new Intl.DateTimeFormat(localeTag(), {
    dateStyle: "medium", timeStyle: "short",
  }).format(new Date(value));
  const money = (value: number) => new Intl.NumberFormat(localeTag(), {
    style: "currency", currency: "USD", maximumFractionDigits: 4,
  }).format(value);
  const timing = (value: number) => value >= 3_600_000 ? duration(value) : new Intl.NumberFormat(localeTag(), {
    style: "unit", unit: value >= 60_000 ? "minute" : "second", maximumFractionDigits: 1,
  }).format(value / (value >= 60_000 ? 60_000 : 1000));
  const message = (key: string) => `<p class="modeldial-meta">${escape(t(key))}</p>`;
  let reference: ModelDialQuotaReference | null = null;
  let quotaPlan = "";
  const quotas = panel("modeldial.quotas", links.subscriptions, "modeldial.source", async (force) => {
    const result = await invoke<ModelDialQuotaReference | null>("fetch_modeldial_quota", { force }).then(
      (value) => ({ status: "fulfilled" as const, value }),
      () => ({ status: "rejected" as const }),
    );
    const next = modelDialQuotaOutcome(result);
    if (next.clear) {
      reference = null;
      quotas.body.innerHTML = "";
      throw new Error("ModelDial quotas unavailable");
    }
    reference = next.reference;
    renderQuotas();
  });
  function renderQuotas() {
    if (!reference || !modelDialReferenceFresh(reference)) {
      reference = null;
      quotas.body.innerHTML = "";
      return;
    }
    const plans = Object.keys(reference.plans);
    if (!plans.includes(quotaPlan)) quotaPlan = plans[0];
    const current = reference.plans[quotaPlan];
    const readings = [
      ["modeldial.fiveHours", current?.five_hour],
      ["modeldial.weekly", current?.weekly],
      ["modeldial.monthly", current?.monthly],
    ] as const;
    quotas.body.innerHTML = `<label class="modeldial-choice"><span>${escape(t("modeldial.plan"))}</span>
      <select>${plans.map((plan) => `<option${plan === quotaPlan ? " selected" : ""}>${escape(plan)}</option>`).join("")}</select></label>
      <dl class="modeldial-readings">${readings.map(([key, amount]) => `<div><dt>${escape(t(key))}</dt><dd>${amount ? `≈ ${escape(quotaRange(amount, tokens))} Token · ${escape(t("modeldial.samples", { n: amount.samples }))}` : "—"}</dd></div>`).join("")}</dl>
      <p class="modeldial-meta">${escape(reference.demo ? t("modeldial.demo") : t("modeldial.quotaNote", { date: reference.published }))}</p>`;
    const select = quotas.body.querySelector("select")!;
    select.addEventListener("change", () => {
      quotaPlan = select.value;
      renderQuotas();
      quotas.body.querySelector("select")?.focus();
    });
  }
  const quotaFreshness = window.setInterval(() => {
    if (!quotas.detail.isConnected) {
      window.clearInterval(quotaFreshness);
      return;
    }
    if (reference && !modelDialReferenceFresh(reference)) {
      reference = null;
      quotas.body.innerHTML = "";
      quotas.status.textContent = t("modeldial.unavailable");
    }
  }, 60_000);

  let data: RadarData | null = null;
  let model = "";
  const radar = panel("modeldial.compare", links.radar, "modeldial.source", async () => {
    data = await invoke<RadarData>("fetch_modeldial_radar");
    renderRadar();
  });
  radar.tools.insertBefore(anchor(links.license, "modeldial.license"), radar.tools.lastChild);

  function renderRadar() {
    if (!data) return;
    const { overview, changes } = data;
    const models = new Map(overview?.entries.map((entry) => [entry.model, entry.name]) ?? []);
    const modelIds = localModels();
    if (!models.has(model)) model = modelIds.find((candidate) => models.has(candidate)) ?? models.keys().next().value ?? "";
    const used = new Set(modelIds);
    const options = Array.from(models, ([id, name]) => ({ id, name }));
    const preferred = options.filter(({ id }) => used.has(id));
    const other = options.filter(({ id }) => !used.has(id));
    const option = ({ id, name }: (typeof options)[number]) =>
      `<option value="${escape(id)}"${id === model ? " selected" : ""}>${escape(name)}${name !== id ? ` · ${escape(id)}` : ""}</option>`;
    const rows = overview?.entries.filter((entry) => entry.model === model) ?? [];
    const number = (value: number | null) => value === null ? "—" : fmt(value, 2);
    const compare = overview ? `<label class="modeldial-choice"><span>${escape(t("modeldial.model"))}</span><select>
      ${preferred.length ? `<optgroup label="${escape(t("modeldial.localModels"))}">${preferred.map(option).join("")}</optgroup>` : ""}
      ${other.length ? `<optgroup label="${escape(t("modeldial.catalogModels"))}">${other.map(option).join("")}</optgroup>` : ""}
      </select></label>
      <p class="modeldial-meta" title="${escape(overview.policy)}">${escape(t("modeldial.publication", { date: date(overview.published) }))}</p>
      <div class="modeldial-table" tabindex="0" role="region" aria-label="${escape(t("modeldial.compare"))}"><table>
        <thead><tr><th>${escape(t("modeldial.route"))}</th><th>${escape(t("modeldial.effort"))}</th>
        ${overview.axes.map(([axis, weight]) => `<th>${escape(t(`modeldial.axis.${axis}`))} <small>${weight}%</small></th>`).join("")}
        <th>${escape(t("modeldial.overall"))}</th><th>${escape(t("modeldial.backendTime"))}</th><th>${escape(t("modeldial.backendCost"))}</th></tr></thead>
        <tbody>${rows.map((entry) => `<tr><th scope="row">${escape(entry.route)}</th><td>${escape(entry.effort)}</td>
        ${entry.scores.map((value) => `<td>${number(value)}</td>`).join("")}<td>${number(entry.overall)}</td>
        <td>${entry.backendMs === null ? "—" : `${entry.backendMsEstimated ? "≈ " : ""}${escape(timing(entry.backendMs))}`}</td>
        <td>${entry.backendUsd === null ? "—" : escape(money(entry.backendUsd))}</td></tr>`).join("")}</tbody></table></div>`
      : message("modeldial.unavailable");
    const signed = (value: number, format: (amount: number) => string = fmt) => `${value > 0 ? "+" : "−"}${format(Math.abs(value))}`;
    const changed = changes?.entries ?? [];
    const list = !changes ? message("modeldial.unavailable") : !changes.comparable ? message("modeldial.incomparable")
      : `<p class="modeldial-meta">${escape(t("modeldial.changeDates", {
        from: changes.baseline ? date(changes.baseline) : "—", to: date(changes.current),
      }))}</p>${!changes.costComparable ? message("modeldial.costIncomparable") : ""}
      ${changed.length ? `<ul class="modeldial-changes">${changed.map((entry) => {
        const metrics = [
          entry.score === null ? "" : `${t("modeldial.axis.backend")} ${signed(entry.score)}`,
          entry.rank === null ? "" : `${t("modeldial.rank")} ${signed(entry.rank)}`,
          entry.elapsedMs === null ? "" : `${t("modeldial.backendTime")} ${signed(entry.elapsedMs, timing)}`,
          entry.usd === null ? "" : `${t("modeldial.backendCost")} ${signed(entry.usd, money)}`,
        ].filter(Boolean);
        if (entry.status !== "continued") metrics.unshift(t(`modeldial.${entry.status}`));
        return `<li><strong>${escape(entry.model)}</strong> <span>${escape(`${entry.route} · ${entry.effort}`)}</span><span>${escape(metrics.join(" · "))}</span></li>`;
      }).join("")}</ul>` : message("modeldial.noChanges")}`;
    radar.body.innerHTML = `${data.demo ? message("modeldial.demo") : ""}${compare}<h3>${escape(t("modeldial.changes"))}</h3>${list}`;
    const select = radar.body.querySelector("select");
    select?.addEventListener("change", () => {
      model = select.value;
      renderRadar();
      radar.body.querySelector("select")?.focus();
    });
  }
  parent.append(quotas.detail, radar.detail);
  return {
    openRadar: () => {
      radar.detail.open = true;
      radar.detail.querySelector("summary")?.focus();
      radar.detail.scrollIntoView({ block: "nearest" });
    },
    refreshLocale: () => {
      renderQuotas();
      renderRadar();
    },
  };
}
