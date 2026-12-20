"use client";

import { useEffect, useMemo, useState } from "react";

import { ArrowsClockwiseIcon, ChartLineUpIcon, ClockIcon, DatabaseIcon, LightningIcon } from "@phosphor-icons/react";

import styles from "./live-quota-demo.module.css";

const PROVIDERS = [
  { name: "Codex", detail: "Team · 7d", reset: "4d 10h", tone: "blue" },
  { name: "Claude Code", detail: "Max · 5h", reset: "2h 46m", tone: "violet" },
  { name: "Firecrawl", detail: "4 keys · credits", reset: "8d 19h", tone: "orange" },
  { name: "Tavily", detail: "3 keys · monthly", reset: "12d 7h", tone: "green" },
  { name: "OpenDesign", detail: "Go · weekly", reset: "16h 25m", tone: "rose" },
] as const;

const PERIOD_USED = {
  "5h": [35, 18, 4, 0, 22],
  "7d": [45, 52, 9, 1, 60],
  month: [62, 78, 31, 18, 83],
} as const;

const MODELS = [
  ["DeepSeek V4.1 Flash 1214", "1.2B tokens", "28%"],
  ["GPT-6.3 Astra", "842M tokens", "21%"],
  ["MiniMax M3.1 Flash", "516M tokens", "13%"],
] as const;

const COPY = {
  en: {
    allProviders: "ALL PROVIDERS",
    sources: "5 sources · 12 account readings",
    left: "LEFT",
    nextReset: "NEXT RESET",
    interactive: "Interactive sample",
    refreshing: "Refreshing sample",
    refresh: "Refresh sample data",
    quotaPulse: "Quota pulse",
    period: "Quota period",
    localSpend: "Local spend",
    byModel: "by model",
    resetIn: "Reset in",
    accountPool: "Account pool",
    freshness: "Freshness",
    healthy: "healthy",
    justNow: "just now",
    last30: "last 30 days",
  },
  zh: {
    allProviders: "全部服务商",
    sources: "5 个来源 · 12 条账号读数",
    left: "剩余",
    nextReset: "最近重置",
    interactive: "交互示例",
    refreshing: "正在刷新示例",
    refresh: "刷新示例数据",
    quotaPulse: "额度脉搏",
    period: "额度周期",
    localSpend: "本地花费",
    byModel: "按模型",
    resetIn: "距离重置",
    accountPool: "账号池",
    freshness: "数据状态",
    healthy: "正常",
    justNow: "刚刚",
    last30: "最近 30 天",
  },
} as const;

export function LiveQuotaDemo({ lang = "en" }: { lang?: "en" | "zh" }) {
  const copy = COPY[lang];
  const [step, setStep] = useState(0);
  const [period, setPeriod] = useState<"5h" | "7d" | "month">("7d");
  const [selected, setSelected] = useState(0);

  useEffect(() => {
    const timer = window.setInterval(() => setStep((value) => (value + 1) % 4), 2600);
    return () => window.clearInterval(timer);
  }, []);

  const readings = useMemo(() => PROVIDERS.map((provider, index) => ({
    ...provider,
    used: Math.min(100, PERIOD_USED[period][index] + (step === 2 ? 1 : 0)),
  })), [period, step]);
  const average = Math.round(readings.reduce((sum, provider) => sum + provider.used, 0) / readings.length);
  const active = readings[selected];

  return (
    <div className={styles.shell} data-live-demo>
      <div className={styles.topbar}>
        <div className={styles.brand}>
          <span className={styles.logoMark}>P</span>
          <span>Pane</span>
          <span className={styles.mono}>USAGE SNAPSHOT</span>
        </div>
        <div className={styles.topMeta}>
          <span className={styles.liveDot} />
          <span>{step === 2 ? copy.refreshing : copy.interactive}</span>
          <button type="button" onClick={() => setStep((value) => (value + 1) % 4)} aria-label={copy.refresh}>
            <ArrowsClockwiseIcon size={15} weight="bold" />
          </button>
        </div>
      </div>

      <div className={styles.summary}>
        <div>
          <span className={styles.label}>{copy.allProviders}</span>
          <strong>{average}% used</strong>
          <span className={styles.muted}>{copy.sources}</span>
        </div>
        <div className={styles.summaryStats}>
          <div><span className={styles.label}>{copy.left}</span><b>{100 - average}%</b></div>
          <div><span className={styles.label}>{copy.nextReset}</span><b>{readings[4].reset}</b></div>
        </div>
      </div>

      <div className={styles.body}>
        <section className={styles.quotaPanel} aria-label="Quota providers">
          <div className={styles.sectionHead}>
            <span>{copy.quotaPulse}</span>
            <div className={styles.periods} role="tablist" aria-label={copy.period}>
              {(["5h", "7d", "month"] as const).map((item) => (
                <button key={item} type="button" role="tab" aria-selected={period === item} className={period === item ? styles.activeTab : ""} onClick={() => setPeriod(item)}>
                  {item}
                </button>
              ))}
            </div>
          </div>
          <div className={styles.providerList}>
            {readings.map((provider, index) => (
              <button key={provider.name} type="button" className={`${styles.providerRow} ${selected === index ? styles.selected : ""}`} onClick={() => setSelected(index)}>
                <span className={`${styles.providerIcon} ${styles[provider.tone]}`}>{provider.name.slice(0, 1)}</span>
                <span className={styles.providerInfo}><b>{provider.name}</b><small>{provider.detail}</small></span>
                <span className={styles.meter}><span style={{ width: `${provider.used}%` }} /></span>
                <span className={styles.providerValue}><b>{100 - provider.used}%</b><small>{provider.reset}</small></span>
              </button>
            ))}
          </div>
        </section>

        <aside className={styles.detailPanel}>
          <div className={styles.detailTop}>
            <span className={`${styles.providerIcon} ${styles[active.tone]}`}>{active.name.slice(0, 1)}</span>
            <div><b>{active.name}</b><small>{active.detail}</small></div>
            <span className={styles.healthy}>{copy.healthy}</span>
          </div>
          <div className={styles.detailMetric}><ClockIcon size={15} /><span>{copy.resetIn}</span><b>{active.reset}</b></div>
          <div className={styles.detailMetric}><DatabaseIcon size={15} /><span>{copy.accountPool}</span><b>{selected === 2 ? "4 / 4" : "3 / 3"}</b></div>
          <div className={styles.detailMetric}><LightningIcon size={15} /><span>{copy.freshness}</span><b>{step === 2 ? copy.refreshing : copy.justNow}</b></div>
          <div className={styles.detailChart}><div className={styles.chartLine} /><span>{copy.last30}</span></div>
        </aside>
      </div>

      <div className={styles.bottom}>
        <div className={styles.spend}><ChartLineUpIcon size={16} /><span>{copy.localSpend}</span><b>7.6B tokens</b><small>{copy.byModel}</small></div>
        <div className={styles.models}>{MODELS.map(([name, tokens, share]) => <span key={name}><i />{name}<b>{share}</b><small>{tokens}</small></span>)}</div>
      </div>
    </div>
  );
}
