import { invoke } from "@tauri-apps/api/core";
import { localeTag, t } from "../i18n";
import { renderItem } from "./item";
import { escapeSettingText as escape, renderSection } from "./section";
import "./lanShare.css";

type Pool = { accountKey: string; resourceId: string };
type Reading = { resourceId: string; label: string; unit: string; remaining?: number; used?: number; limit?: number; resetsAt?: string; windowSeconds?: number; observedAt?: string; estimated: boolean; unlimited?: boolean };
type Account = { accountKey: string; accountLabel: string; productName: string; plan: string | null; cacheState: string; observedAt?: string; resources: Reading[] };
type Snapshot = { providers: Account[] };
type Grant = { id: string; label: string; alias: string; expiresAt: number; pools: Pool[] };
type Server = { running: false; grants: Grant[]; pending: Grant[] } | { running: true; address: string; fingerprint: string; grants: Grant[]; pending: Grant[] };
type Source = { id: string; label: string; expiresAt: number; lastSuccessfulSync: number | null; snapshot: Snapshot | null; status: string };

const text = (zh: string, en: string) => localeTag().startsWith("zh") ? zh : en;
const formatDate = (value: number | string) => new Intl.DateTimeFormat(localeTag(), { dateStyle: "short", timeStyle: "short" }).format(new Date(value));
const formatNumber = (value: number) => new Intl.NumberFormat(localeTag(), { maximumFractionDigits: 2 }).format(value);

function statusText(status: string): string {
  const known: Record<string, [string, string]> = {
    live: ["在线", "Online"], cached: ["已缓存", "Cached"], stale: ["数据较旧", "Stale reading"],
    unknown: ["采集状态未知", "Observation status unknown"], pending: ["等待首次同步", "Waiting for first sync"],
    empty: ["在线 · 当前无共享读数", "Online · No shared readings"],
    offline: ["离线", "Offline"], retry: ["等待重试", "Waiting to retry"],
    expired: ["授权已过期", "Authorization expired"], revoked: ["授权已撤销", "Authorization revoked"],
    certificate_error: ["证书身份不匹配", "Certificate identity mismatch"],
    incompatible: ["协议不兼容", "Protocol mismatch"], credential_error: ["凭据库不可用", "Credential store unavailable"],
    cache_error: ["缓存写入失败", "Cache write failed"], share_source_cache_corrupt: ["共享来源缓存损坏", "Shared source cache is corrupt"],
    share_invalid_scope: ["请选择 1–32 项额度，并填写有效期", "Select 1–32 quotas and enter a valid duration"],
    invalid_share_label: ["名称须为 1–40 个字母、数字或常用分隔符", "Use 1–40 letters, digits, spaces, dots, hyphens or underscores"],
    share_private_ipv4_required: ["填写本机私有 IPv4 地址和端口，6736 保留给本机接口", "Enter a local private IPv4 address and port other than 6736"],
    share_bind_failed: ["无法监听该地址或端口。请检查地址归属、端口占用与本机网络策略", "Unable to listen. Check the local address, port availability and network policy"],
    share_vault_unavailable: ["系统凭据库不可用", "System credential store unavailable"],
    share_pool_unavailable: ["所选额度已变化，请重新选择", "The selected quotas changed. Select them again"],
    share_invite_invalid: ["邀请过期、格式无效或指纹不匹配", "Invite expired, invalid or fingerprint mismatch"],
    share_invite_rejected: ["邀请已使用、撤销或过期", "Invite already used, revoked or expired"],
    share_pair_connection_failed: ["连接失败。请检查地址、指纹、防火墙和 Wi-Fi 设备隔离", "Connection failed. Check the address, fingerprint, firewall and Wi-Fi client isolation"],
    share_not_running: ["请先启动本机分享", "Start sharing on this PC first"],
    share_already_started: ["分享已在运行，请先停止再修改监听地址", "Sharing is already running. Stop it before changing the address"],
    share_invite_expired: ["邀请已过期，请重新创建", "Invite expired. Create a new one"],
    share_grant_limit: ["授权数量已达上限，请先撤销旧设备", "Authorization limit reached. Revoke an old device first"],
    share_certificate_invalid: ["分享证书已损坏，无法启动", "The share certificate is invalid"],
    share_pair_response_invalid: ["对方返回的配对结果无效", "The sender returned an invalid pairing result"],
    share_sources_unavailable: ["共享来源列表不可用", "Shared sources are unavailable"],
    share_source_write_failed: ["无法写入共享来源缓存", "Unable to write the shared source cache"],
  };
  const entry = known[status];
  return entry ? text(...entry) : text("操作失败，请检查分享状态后重试", "Operation failed. Check sharing status and retry");
}

function button(label: string, attributes = "") {
  return `<button type="button" class="mini-btn" ${attributes}>${escape(label)}</button>`;
}

function field(label: string, name: string, attributes = "") {
  return `<label>${escape(label)}<input name="${name}" class="form-input" ${attributes}></label>`;
}

function renderReadings(snapshot: Snapshot) {
  return snapshot.providers.map((account) => `<div class="lan-share__reading">
    <strong>${escape([account.productName, account.plan, account.accountLabel].filter(Boolean).join(" · "))}</strong>
    <span>${escape([statusText(account.cacheState), account.observedAt ? `${text("采集", "Observed")} ${formatDate(account.observedAt)}` : ""].filter(Boolean).join(" · "))}</span>
    <ul class="lan-share__detail">${account.resources.map((reading) => {
      const amount = reading.remaining !== undefined
        ? `${text("剩余", "Remaining")} ${formatNumber(reading.remaining)}`
        : reading.used !== undefined ? `${text("已用", "Used")} ${formatNumber(reading.used)}` : text("未知", "Unknown");
      return `<li>${escape([
        `${reading.label} · ${reading.unlimited ? text("无限制", "Unlimited") : `${amount} ${reading.unit === "percent" ? "%" : reading.unit.toUpperCase()}`}`,
        reading.limit !== undefined ? `${text("上限", "Limit")} ${formatNumber(reading.limit)}` : "",
        reading.windowSeconds ? `${formatNumber(reading.windowSeconds / 3600)}h` : "",
        reading.resetsAt ? `${text("重置", "Reset")} ${formatDate(reading.resetsAt)}` : "",
        reading.observedAt && reading.observedAt !== account.observedAt ? `${text("采集", "Observed")} ${formatDate(reading.observedAt)}` : "",
        reading.estimated ? text("估算", "Estimated") : "",
      ].filter(Boolean).join(" · "))}</li>`;
    }).join("")}</ul>
  </div>`).join("");
}

let refresh: (() => Promise<void>) | undefined;

export function refreshLanShare() {
  void refresh?.();
}

export function mountLanShare(): HTMLElement {
  const template = document.createElement("template");
  template.innerHTML = renderSection({
    id: "st-lan-share", title: t("settings.tabLanShare"), titleKey: "settings.tabLanShare", className: "lan-share",
    children: [
      renderItem({
        anchor: "lan-share-host", label: text("分享本机额度", "Share local quotas"), stacked: true,
        desc: text("默认关闭。只在指定的局域网地址监听。防火墙规则需自行确认。", "Off by default. Listens on the selected LAN address. Confirm firewall access separately."),
        control: `<div class="lan-share__form" data-share-host>
          <div class="lan-share__fields">
            ${field(text("本机私有 IPv4 和端口", "Local private IPv4 and port"), "address", 'placeholder="192.168.1.20:6740" autocomplete="off"')}
          </div>
          <div class="lan-share__actions">${button(text("开始分享", "Start sharing"), 'data-action="start"')}${button(text("停止分享", "Stop sharing"), 'data-action="stop" hidden')}</div>
          <div data-host-status class="lan-share__reading"></div>
          <div data-share-scope hidden>
            <div class="lan-share__fields">
              ${field(text("接收设备备注", "Recipient note"), "recipient", 'maxlength="40"')}
              ${field(text("对外账号别名", "Shared account alias"), "alias", 'maxlength="40"')}
              ${field(text("授权小时数", "Access hours"), "hours", 'type="number" min="1" max="720" value="24"')}
            </div>
            <fieldset class="lan-share__pools" data-share-pools></fieldset>
            <div class="lan-share__actions">${button(text("预览分享内容", "Preview shared fields"), 'data-action="preview"')}${button(text("创建一次性邀请", "Create one-time invite"), 'data-action="invite" disabled')}</div>
            <div data-share-preview></div>
            <label data-share-invitation hidden>${escape(text("一次性邀请 · 5 分钟有效", "One-time invite · Valid for 5 minutes"))}
              <textarea class="form-input" name="outgoing" rows="3" readonly spellcheck="false"></textarea>
            </label>
          </div>
          <div class="lan-share__grants" data-share-grants></div>
        </div>`,
      }),
      renderItem({
        anchor: "lan-share-receive", label: text("接收共享额度", "Receive shared quotas"), stacked: true,
        desc: text("通过独立渠道核对证书指纹。离线时可查看最后一次快照，授权撤销无法远程收回已导出的副本。", "Verify the certificate fingerprint separately. The last snapshot is available offline. Revocation cannot recall copies already exported."),
        control: `<div class="lan-share__form">
          <div class="lan-share__fields">${field(text("来源名称", "Source label"), "sourceLabel", 'maxlength="40"')}${field(text("SHA-256 证书指纹", "SHA-256 certificate fingerprint"), "fingerprint", 'maxlength="64" autocomplete="off"')}</div>
          <label>${escape(text("一次性邀请", "One-time invite"))}<textarea class="form-input" name="incoming" rows="3" maxlength="12000" spellcheck="false" autocomplete="off"></textarea></label>
          <div class="lan-share__actions">${button(text("添加来源", "Add source"), 'data-action="pair"')}${button(text("查看同步状态", "Check sync status"), 'data-action="reload"')}</div>
          <p class="lan-share__status" data-share-status role="status" hidden></p>
          <div class="lan-share__sources" data-share-sources></div>
        </div>`,
      }),
    ].join(""),
  });
  const section = template.content.firstElementChild as HTMLElement;
  const find = <ElementType extends HTMLElement>(selector: string) => section.querySelector<ElementType>(selector)!;
  const input = (name: string) => find<HTMLInputElement | HTMLTextAreaElement>(`[name="${name}"]`);
  const notice = find("[data-share-status]");
  const notify = (message: string) => { notice.textContent = message; notice.hidden = !message; };
  const pools = find("[data-share-pools]");
  const inviteButton = find<HTMLButtonElement>('[data-action="invite"]');
  const accountRows = () => Array.from(pools.querySelectorAll<HTMLInputElement>("input:checked")).map((item) => ({ accountKey: item.dataset.account!, resourceId: item.value }));
  const grantArgs = () => ({ label: input("recipient").value, alias: input("alias").value, hours: Number(input("hours").value), pools: accountRows() });
  const clearPreview = () => { find("[data-share-preview]").replaceChildren(); inviteButton.disabled = true; };
  let busy = false;
  let refreshing = false;
  let focused = false;
  let inviteExpiresAt = 0;
  let lastPoolMarkup = "";
  const clearInvitation = () => {
    input("outgoing").value = "";
    find("[data-share-invitation]").hidden = true;
  };

  refresh = async () => {
    if (refreshing) return;
    refreshing = true;
    try {
      if (inviteExpiresAt <= Date.now()) clearInvitation();
      const state = await invoke<Server>("share_state");
      find("[data-share-scope]").hidden = !state.running;
      find('[data-action="start"]').hidden = state.running;
      find('[data-action="stop"]').hidden = !state.running;
      const grantsMarkup = [...state.pending, ...state.grants].map((grant) => `<div class="lan-share__list-row">
        <span>${escape(`${grant.label} · ${grant.alias} · ${grant.pools.length} · ${formatDate(grant.expiresAt)}`)}</span>
        ${button(text("撤销", "Revoke"), `data-revoke="${escape(grant.id)}"`)}
      </div>`).join("");
      const grants = find("[data-share-grants]");
      if (grants.dataset.markup !== grantsMarkup) { grants.innerHTML = grantsMarkup; grants.dataset.markup = grantsMarkup; }
      if (state.running) {
        find("[data-host-status]").textContent = `${state.address} · SHA-256 ${state.fingerprint}`;
        if (!input("address").value) input("address").value = state.address;
        const inventory = await invoke<Snapshot>("share_preview", { label: "", alias: "", hours: 0, pools: [] });
        const markupPools = inventory.providers.flatMap((account) => account.resources.map((reading) => `<label class="toggle">
          <input type="checkbox" data-account="${escape(account.accountKey)}" value="${escape(reading.resourceId)}">
          <span>${escape([account.productName, account.accountLabel, reading.label].join(" · "))}</span>
        </label>`)).join("");
        if (lastPoolMarkup !== markupPools || !pools.hasChildNodes()) {
          const selected = new Set(accountRows().map((pool) => `${pool.accountKey}:${pool.resourceId}`));
          pools.innerHTML = markupPools || escape(text("等待 Pane 取得可分享的额度", "Waiting for eligible Pane readings"));
          pools.querySelectorAll<HTMLInputElement>("input").forEach((item) => { item.checked = selected.has(`${item.dataset.account}:${item.value}`); });
          lastPoolMarkup = markupPools;
          clearPreview();
        }
      } else {
        find("[data-host-status]").textContent = "";
        clearInvitation();
      }
      const sources = await invoke<Source[]>("share_sources");
      const list = find("[data-share-sources]");
      const markup = sources.map((source) => `<details data-source="${escape(source.id)}">
        <summary>${escape([source.label, statusText(source.status), source.lastSuccessfulSync ? `${text("同步", "Synced")} ${formatDate(source.lastSuccessfulSync)}` : "", `${text("到期", "Expires")} ${formatDate(source.expiresAt)}`].filter(Boolean).join(" · "))}</summary>
        ${source.snapshot ? renderReadings(source.snapshot) : ""}
        ${button(text("移除来源", "Remove source"), `data-remove="${escape(source.id)}"`)}
      </details>`).join("");
      if (list.dataset.markup !== markup) {
        const open = new Set(Array.from(list.querySelectorAll<HTMLDetailsElement>("details[open]"), (detail) => detail.dataset.source));
        list.innerHTML = markup;
        list.dataset.markup = markup;
        list.querySelectorAll<HTMLDetailsElement>("details").forEach((detail) => { detail.open = open.has(detail.dataset.source); });
      }
    } catch (error) { notify(statusText(String(error))); }
    finally { refreshing = false; }
  };
  section.addEventListener("input", clearPreview);
  section.addEventListener("click", (event) => {
    const target = (event.target as HTMLElement).closest<HTMLButtonElement>("button");
    if (!target || busy) return;
    busy = true;
    target.setAttribute("aria-busy", "true");
    notify("");
    void (async () => {
      switch (target.dataset.action) {
        case "start": await invoke("share_start", { address: input("address").value.trim() }); break;
        case "stop": await invoke("share_stop"); break;
        case "preview": {
          const args = grantArgs();
          if (!args.pools.length) throw "share_invalid_scope";
          const data = await invoke<Snapshot>("share_preview", args);
          if (JSON.stringify(args) === JSON.stringify(grantArgs())) {
            find("[data-share-preview]").innerHTML = renderReadings(data);
            inviteButton.disabled = false;
          }
          break;
        }
        case "invite": {
          const data = await invoke<{ expiresAt: number }>("share_invite", grantArgs());
          inviteExpiresAt = data.expiresAt;
          input("outgoing").value = JSON.stringify(data);
          find("[data-share-invitation]").hidden = false;
          input("outgoing").focus();
          input("outgoing").select();
          break;
        }
        case "pair": {
          const invitation = input("incoming").value;
          input("incoming").value = "";
          await invoke("share_add_source", { label: input("sourceLabel").value, invitation, fingerprint: input("fingerprint").value });
          break;
        }
        default:
          if (target.dataset.revoke) {
            await invoke("share_revoke", { id: target.dataset.revoke });
            clearInvitation();
          }
          if (target.dataset.remove) await invoke("share_remove_source", { id: target.dataset.remove });
      }
      await refresh?.();
    })().catch((error) => notify(statusText(String(error)))).finally(() => {
      busy = false;
      target.removeAttribute("aria-busy");
    });
  });
  section.addEventListener("focusin", () => { focused = true; });
  section.addEventListener("focusout", (event) => { focused = section.contains(event.relatedTarget as Node | null); });
  window.setInterval(() => {
    if (!section.isConnected || section.hidden) { clearInvitation(); return; }
    if (inviteExpiresAt <= Date.now()) clearInvitation();
    if (!busy && !focused && section.offsetParent) refreshLanShare();
  }, 5000);
  return section;
}
