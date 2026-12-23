import Link from "next/link";
import type { CSSProperties } from "react";

import { ArrowUpRightIcon } from "@phosphor-icons/react/ssr";

import styles from "./landing-sections.module.css";
import refinements from "./landing-refinements.module.css";

import type { Lang } from "@/components/i18n";
import { SmartDownload } from "@/components/smart-download";

const PROVIDERS = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["cursor", "Cursor"],
  ["windsurf", "Windsurf"],
  ["copilot", "GitHub Copilot"],
  ["antigravity", "Antigravity"],
  ["qodercn", "Qoder CN"],
  ["zed", "Zed"],
  ["opencode", "OpenCode"],
  ["codebuddy", "CodeBuddy"],
  ["workbuddy", "WorkBuddy"],
  ["trae", "Trae"],
  ["kimi", "Kimi"],
  ["zai", "Z.ai"],
  ["minimax", "MiniMax"],
  ["deepseek", "DeepSeek"],
  ["grok", "Grok"],
  ["firecrawl", "Firecrawl"],
  ["tavily", "Tavily"],
] as const;

const COPY = {
  en: {
    sourcesEyebrow: "01 / Sources",
    sourcesTitle: "One panel for the tools you already use.",
    sourcesBody: "Pane reads local sign-ins, CLI logs and the provider APIs you enable. No re-login, no browser extension, no Pane account.",
    featuresEyebrow: "02 / Product",
    featuresTitle: "Usage is not one number.",
    featuresBody: "Quotas, accounts, model spend and routing all change at different rhythms. Pane keeps them in one calm surface.",
    agentsEyebrow: "03 / Harness",
    agentsTitleMuted: "No new agent to learn.",
    agentsTitle: "Built around the ones you use.",
    agentsBody: "See which Harnesses are active, which route they use and which account serves each request.",
    updatesEyebrow: "CHANGELOG",
    updatesTitle: "Recently shipped.",
    ctaTitle: "See every quota before it disappears.",
    ctaBody: "Install Pane, press Alt + 2 — the default shortcut, customizable in Settings — and keep your AI capacity in one quiet place.",
  },
  zh: {
    sourcesEyebrow: "01 / 来源",
    sourcesTitle: "一块面板，接住你已经在用的工具。",
    sourcesBody: "Pane 读取本机登录态、CLI 日志和你启用的服务商 API。不用重新登录，不装浏览器插件，也不需要 Pane 账号。",
    featuresEyebrow: "02 / 产品",
    featuresTitle: "用量从来不是一个数字。",
    featuresBody: "额度、账号、模型花费和路由各自变化。Pane 把它们收进一个安静、可持续更新的界面。",
    agentsEyebrow: "03 / HARNESS",
    agentsTitleMuted: "无需更换工具。",
    agentsTitle: "围绕你已经在用的 Agent 构建。",
    agentsBody: "看清哪些 Harness 正在工作、走哪条路由、由哪个账号承接请求。",
    updatesEyebrow: "更新日志",
    updatesTitle: "近期更新。",
    ctaTitle: "在额度消失前，先看见它。",
    ctaBody: "安装 Pane，按 Alt + 2（默认快捷键，可在设置中自定义），把 AI 容量放进一个安静的地方。",
  },
} as const;

type FeatureItem = {
  id: string;
  title: string;
  label: string;
  body: string;
  categories?: readonly string[];
  unitNote?: string;
};

const FEATURES: Record<Lang, readonly FeatureItem[]> = {
  en: [
    {
      id: "quota",
      title: "Quota overview",
      label: "Model & subscription quotas",
      body: "Track Claude, Codex and Antigravity over 5 hours, 7 days or a month. Check search credits for Firecrawl, Tavily, Brave Search and Bocha alongside tool and MCP quotas.",
      categories: ["Models & subscriptions", "Tools", "Search", "MCP"],
      unitNote: "Grouped by real units. Never mixed.",
    },
    { id: "spend", title: "Spend attribution", label: "", body: "Read local CLI logs and break usage down by model, provider, tokens and dollars." },
    { id: "accounts", title: "Account pools", label: "", body: "See every account behind a provider, which ones are healthy, and when capacity returns." },
    { id: "routing", title: "Routing activity", label: "", body: "Follow live Harness requests through models, routes and the account that served them." },
    { id: "reference", title: "Local credential vault", label: "", body: "Manage provider API keys and local sign-ins in one encrypted store. Keys never leave your machine." },
  ],
  zh: [
    {
      id: "quota",
      title: "额度总览",
      label: "模型与订阅额度",
      body: "按 5 小时、7 天或月查看 Claude、Codex、Antigravity 的订阅用量。工具和 MCP 服务单独列出，搜索额度涵盖 Firecrawl、Tavily、Brave Search 和 Bocha。",
      categories: ["模型与订阅", "工具额度", "搜索额度", "MCP 服务"],
      unitNote: "按真实计量单位分组，不混算。",
    },
    { id: "spend", title: "花费归因", label: "", body: "读取本地 CLI 日志，按模型、服务商、Token 和美元拆分使用量。" },
    { id: "accounts", title: "账号池", label: "", body: "看到服务商背后的每个账号、哪些可用，以及何时恢复容量。" },
    { id: "routing", title: "路由活动", label: "", body: "追踪 Harness 请求经过模型、路由和实际承接账号的过程。" },
    { id: "reference", title: "本地凭据与密钥库", label: "", body: "在同一份本地加密存储中管理各家密钥与登录态，凭据始终不出本机。" },
  ],
};

const VISUALS: Record<string, { src: string; width: number; height: number }> = {
  quota: { src: "/img/pane-real/quota-overview.png", width: 1440, height: 840 },
  spend: { src: "/img/pane-real/spend-attribution.png", width: 1440, height: 1280 },
  accounts: { src: "/img/pane-real/account-settings.png", width: 1416, height: 858 },
  routing: { src: "/img/pane-real/routing-status.png", width: 1440, height: 840 },
  reference: { src: "/img/pane-real/reference-settings.png", width: 1950, height: 1140 },
};

export function ProviderMarquee({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  return (
    <section id="sources" className={`${styles.sourcesSection} ${refinements.marketing}`} aria-labelledby="sources-title">
      <div className={styles.sourcesHead}>
        <p className={styles.eyebrow}>{copy.sourcesEyebrow}</p>
        <h2 id="sources-title">{copy.sourcesTitle}</h2>
        <p>{copy.sourcesBody}</p>
      </div>
      <div className={styles.marquee}>
        {[0, 1].map((copyIndex) => (
          <ul key={copyIndex} aria-hidden={copyIndex === 1 || undefined} className={styles.marqueeTrack}>
            {PROVIDERS.map(([slug, name]) => (
              <li key={`${copyIndex}-${slug}`}><img src={`/logos/providers/${slug}.svg`} alt="" width={20} height={20} /><span>{name}</span></li>
            ))}
          </ul>
        ))}
      </div>
      <a className={styles.allSources} href="https://github.com/Aafff623/pane/blob/main/docs/providers.md" target="_blank" rel="noopener noreferrer">{lang === "zh" ? "查看全部 80 个来源" : "Browse all 80 sources"} <ArrowUpRightIcon size={14} /></a>
    </section>
  );
}

export function FeatureGrid({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  const items = FEATURES[lang];
  return (
    <section className={`${styles.featureSection} ${refinements.marketing}`} id="features" aria-labelledby="features-title">
      <div className={styles.sectionHead}><p className={styles.eyebrow}>{copy.featuresEyebrow}</p><h2 id="features-title">{copy.featuresTitle}</h2><p>{copy.featuresBody}</p></div>
      <div className={styles.featureGrid}>
        {items.map((item, index) => {
          const image = VISUALS[item.id]!;
          return (
            <article key={item.id} className={`${styles.featureCard} ${index < 2 ? styles.featureLarge : ""}`}>
              <div className={styles.visualWrap}>
                <figure
                  className={styles.appWindow}
                  style={{ "--shot-ratio": `${image.width} / ${image.height}` } as CSSProperties}
                >
                  <img
                    src={image.src}
                    alt={`${item.title} — Pane`}
                    width={image.width}
                    height={image.height}
                    loading="lazy"
                    decoding="async"
                  />
                </figure>
              </div>
              <div className={styles.featureCopy}>
                <span>0{index + 1}</span>
                <h3>{item.title}</h3>
                <p>{item.body}</p>
                {item.categories ? (
                  <div className={styles.quotaCategories}>
                    {item.categories.map((category) => (
                      <span key={category}>{category}</span>
                    ))}
                    <small>{item.unitNote}</small>
                  </div>
                ) : null}
              </div>
            </article>
          );
        })}
      </div>
    </section>
  );
}

const AGENTS = [
  ["Claude Code", "claude", "#D97757"],
  ["Codex", "codex", "#10A37F"],
  ["Cursor", "cursor", "#111111"],
  ["GitHub Copilot", "copilot", "#8957E5"],
  ["OpenCode", "opencode", "#5A67D8"],
  ["Antigravity", "antigravity", "#4285F4"],
  ["Qwen Code", "qwen", "#615CED"],
  ["Kimi Code", "kimi", "#027AFF"],
] as const;

export function HarnessGrid({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  return (
    <section id="harnesses" className={`${styles.harnessSection} ${refinements.marketing}`} aria-labelledby="harness-title">
      <div className={styles.sectionHead}>
        <p className={styles.eyebrow}>{copy.agentsEyebrow}</p>
        <h2 id="harness-title">
          <span className="text-muted-foreground block">{copy.agentsTitleMuted}</span>
          <span className="text-foreground block">{copy.agentsTitle}</span>
        </h2>
        <p>{copy.agentsBody}</p>
      </div>
      <ul className={`${styles.harnessGrid} ${refinements.harnessGrid}`}>
        {AGENTS.map(([name, slug, color], index) => (
          <li key={name} style={{ "--agent-color": color } as CSSProperties}>
            <span className={styles.agentMark}>
              <img src={`/logos/providers/${slug}.svg`} alt="" width={24} height={24} />
            </span>
            <span>{name}</span>
            <small>{lang === "zh" ? (index < 4 ? "支持路由" : "已支持") : (index < 4 ? "route aware" : "supported")}</small>
          </li>
        ))}
      </ul>
    </section>
  );
}

const UPDATES = {
  en: [
    ["0.13.8", "Dec 21", "LAN read-only quota sharing, provider evidence audit, opt-in WSL spend and share cards."],
    ["0.13.7", "Dec 7", "Routing view, OpenDesign key binding and Firecrawl key detail."],
    ["0.13.6", "Dec 5", "ModelDial references and remaining-token estimates across more subscriptions."],
    ["0.13.5", "Dec 4", "Palettes, spend overview, update progress and enterprise allowance."],
  ],
  zh: [
    ["0.13.8", "12 月 21 日", "局域网只读额度共享、Provider 真实性审计、WSL 默认关闭与分享卡。"],
    ["0.13.7", "12 月 7 日", "路由可视化、OpenDesign Key 关联和 Firecrawl 逐 Key 明细。"],
    ["0.13.6", "12 月 5 日", "ModelDial 参考与更多订阅的剩余 Token 估算。"],
    ["0.13.5", "12 月 4 日", "配色、用量总览、更新进度和企业额度。"],
  ],
} as const;

export function UpdatesSection({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  const rows = UPDATES[lang];
  const latest = rows[0];
  return (
    <section className={`${styles.updatesSection} ${refinements.updatesSection} ${refinements.marketing}`} id="updates" aria-labelledby="updates-title">
      <div className={refinements.updatesLayout}>
        <div className={refinements.updatesIntro}>
          <p className={styles.eyebrow}>{copy.updatesEyebrow}</p>
          <h2 id="updates-title">{copy.updatesTitle}</h2>
          <div className={refinements.latestCard}>
            <span>{lang === "zh" ? `最新 · ${latest[1]}` : `Latest · ${latest[1]}`}</span>
            <strong>v{latest[0]}</strong>
            <p>{latest[2]}</p>
          </div>
        </div>
        <div className={refinements.updatesList}>
          {rows.map(([version, date, text]) => (
            <a href="https://github.com/Aafff623/pane/releases" target="_blank" rel="noopener noreferrer" key={version}>
              <time>{date}</time><span>{text}</span><b>v{version}</b><i aria-hidden="true">›</i>
            </a>
          ))}
          <a className={styles.allSources} href="https://github.com/Aafff623/pane/releases" target="_blank" rel="noopener noreferrer">{lang === "zh" ? "查看全部版本" : "All releases"} <ArrowUpRightIcon size={14} /></a>
        </div>
      </div>
    </section>
  );
}

export function CtaBand({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  return (
    <section className={`${styles.ctaBand} ${refinements.marketing} ${refinements.ctaBand}`}>
      <div><p className={styles.eyebrow}>09 / Install</p><h2>{copy.ctaTitle}</h2><p>{copy.ctaBody}</p></div>
      <div className={`${styles.ctaActions} ${refinements.ctaActions}`}><SmartDownload label={lang === "zh" ? "下载 Windows 版" : "Download for Windows"} macLabel={lang === "zh" ? "下载 macOS 版（Beta）" : "Download for macOS (Beta)"} className={`${styles.primaryButton} ${refinements.ctaPrimary}`} /><Link href={lang === "zh" ? "/zh/demo/" : "/demo/"} className={`${styles.secondaryButton} ${refinements.ctaSecondary}`}>{lang === "zh" ? "打开真实 Demo" : "Open live demo"}</Link></div>
    </section>
  );
}
