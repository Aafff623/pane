import Link from "next/link";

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
    agentsTitle: "Built around your actual agents.",
    agentsBody: "See which Harnesses are active, which route they use and which account serves each request.",
    updatesEyebrow: "07 / Updates",
    updatesTitle: "A local tool that keeps moving.",
    ctaTitle: "See every quota before it disappears.",
    ctaBody: "Install Pane, press Alt + 2 and keep your AI capacity in one quiet place.",
  },
  zh: {
    sourcesEyebrow: "01 / 来源",
    sourcesTitle: "一块面板，接住你已经在用的工具。",
    sourcesBody: "Pane 读取本机登录态、CLI 日志和你启用的服务商 API。不用重新登录，不装浏览器插件，也不需要 Pane 账号。",
    featuresEyebrow: "02 / 产品",
    featuresTitle: "用量从来不是一个数字。",
    featuresBody: "额度、账号、模型花费和路由各自变化。Pane 把它们收进一个安静、可持续更新的界面。",
    agentsEyebrow: "03 / HARNESS",
    agentsTitle: "围绕你真正使用的 Agent 构建。",
    agentsBody: "看清哪些 Harness 正在工作、走哪条路由、由哪个账号承接请求。",
    updatesEyebrow: "07 / 更新",
    updatesTitle: "一个持续演进的本地工具。",
    ctaTitle: "在额度消失前，先看见它。",
    ctaBody: "安装 Pane，按 Alt + 2，把 AI 容量放进一个安静的地方。",
  },
} as const;

const FEATURES = {
  en: [
    { id: "quota", title: "Quota pulse", body: "5-hour, weekly and monthly windows with reset timers, stale state and per-key detail." },
    { id: "spend", title: "Spend attribution", body: "Read local CLI logs and break usage down by model, provider, tokens and dollars." },
    { id: "accounts", title: "Account pools", body: "See every account behind a provider, which ones are healthy, and when capacity returns." },
    { id: "routing", title: "Routing activity", body: "Follow live Harness requests through models, routes and the account that served them." },
    { id: "reference", title: "Honest estimates", body: "Keep measured readings, local estimates and third-party ModelDial references visibly separate." },
  ],
  zh: [
    { id: "quota", title: "额度脉搏", body: "5 小时、每周和每月窗口，带重置时间、过期状态和逐 Key 明细。" },
    { id: "spend", title: "花费归因", body: "读取本地 CLI 日志，按模型、服务商、Token 和美元拆分使用量。" },
    { id: "accounts", title: "账号池", body: "看到服务商背后的每个账号、哪些可用，以及何时恢复容量。" },
    { id: "routing", title: "路由活动", body: "追踪 Harness 请求经过模型、路由和实际承接账号的过程。" },
    { id: "reference", title: "诚实的估算", body: "实测读数、本地估算和 ModelDial 第三方参考始终清晰分开。" },
  ],
} as const;

const VISUALS: Record<string, string> = {
  quota: "/img/pane-real/quota-overview.png",
  spend: "/img/pane-real/spend-attribution.png",
  accounts: "/img/pane-real/account-settings.png",
  routing: "/img/pane-real/routing-status.png",
  reference: "/img/pane-real/reference-settings.png",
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
      <a className={styles.allSources} href="https://github.com/Aafff623/pane/blob/main/docs/providers.md" target="_blank" rel="noopener noreferrer">Browse all 80 sources <ArrowUpRightIcon size={14} /></a>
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
          return <article key={item.id} className={`${styles.featureCard} ${index < 2 ? styles.featureLarge : ""}`}><div className={styles.visualWrap}><img src={image} alt={item.title} loading="lazy" /></div><div className={styles.featureCopy}><span>0{index + 1}</span><h3>{item.title}</h3><p>{item.body}</p></div></article>;
        })}
      </div>
    </section>
  );
}

const AGENTS = ["Claude Code", "Codex", "Cursor", "GitHub Copilot", "OpenCode", "Antigravity", "Qwen Code", "Kimi Code"] as const;
const AGENT_LOGOS = ["claude", "codex", "cursor", "copilot", "opencode", "antigravity", "qwen", "kimi"] as const;

export function HarnessGrid({ lang }: { lang: Lang }) {
  const copy = COPY[lang];
  return (
    <section id="harnesses" className={`${styles.harnessSection} ${refinements.marketing}`} aria-labelledby="harness-title">
      <div className={styles.sectionHead}><p className={styles.eyebrow}>{copy.agentsEyebrow}</p><h2 id="harness-title">{copy.agentsTitle}</h2><p>{copy.agentsBody}</p></div>
      <ul className={`${styles.harnessGrid} ${refinements.harnessGrid}`}>
        {AGENTS.map((name, index) => <li key={name}><img src={`/logos/providers/${AGENT_LOGOS[index]}.svg`} alt="" width={24} height={24} /><span>{name}</span><small>{index < 4 ? "route aware" : "supported"}</small></li>)}
      </ul>
    </section>
  );
}

const UPDATES = {
  en: [
    ["0.13.7", "Dec 7", "Routing view, OpenDesign key binding and Firecrawl key detail."],
    ["0.13.6", "Dec 5", "ModelDial references and remaining-token estimates across more subscriptions."],
    ["0.13.5", "Dec 4", "Palettes, spend overview, update progress and enterprise allowance."],
    ["0.13.4", "Dec 4", "Custom wallpapers, OpenDesign accounts and a cleaner settings surface."],
  ],
  zh: [
    ["0.13.7", "12 月 7 日", "路由可视化、OpenDesign Key 关联和 Firecrawl 逐 Key 明细。"],
    ["0.13.6", "12 月 5 日", "ModelDial 参考与更多订阅的剩余 Token 估算。"],
    ["0.13.5", "12 月 4 日", "配色、用量总览、更新进度和企业额度。"],
    ["0.13.4", "12 月 4 日", "自定义壁纸、OpenDesign 多账号和更干净的设置界面。"],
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
