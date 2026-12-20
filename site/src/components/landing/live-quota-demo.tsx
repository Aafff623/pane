"use client";

import { useEffect, useMemo, useState } from "react";

import { ArrowsClockwiseIcon, ChartLineUpIcon, ClockIcon, DatabaseIcon, LightningIcon } from "@phosphor-icons/react";

import styles from "./live-quota-demo.module.css";

const PROVIDERS = [
  { name: "Codex", detail: "Team · 7d", used: 45, reset: "4d 10h", tone: "blue" },
  { name: "Claude Code", detail: "Max · 5h", used: 18, reset: "2h 46m", tone: "violet" },
  { name: "Firecrawl", detail: "4 keys · credits", used: 9, reset: "8d 19h", tone: "orange" },
  { name: "Tavily", detail: "3 keys · monthly", used: 1, reset: "12d 7h", tone: "green" },
  { name: "OpenDesign", detail: "Go · weekly", used: 60, reset: "16h 25m", tone: "rose" },
] as const;

const MODELS = [
  ["DeepSeek V4.1 Flash 1214", "1.2B tokens", "28%"],
  ["GPT-6.3 Astra", "842M tokens", "21%"],
  ["MiniMax M3.1 Flash", "516M tokens", "13%"],
] as const;

export function LiveQuotaDemo() {
  const [step, setStep] = useState(0);
  const [period, setPeriod] = useState<"5h" | "7d" | "month">("7d");
  const [selected, setSelected] = useState(0);

  useEffect(() => {
    const timer = window.setInterval(() => setStep((value) => (value + 1) % 4), 2600);
    return () => window.clearInterval(timer);
  }, []);

  const pulse = useMemo(() => PROVIDERS.map((provider, index) => ({
    ...provider,
    used: Math.min(100, provider.used + ((step + index) % 3)),
  })), [step]);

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
          <span>{step === 2 ? "Refreshing" : "Updated just now"}</span>
          <button type="button" onClick={() => setStep((value) => (value + 1) % 4)} aria-label="Refresh sample data">
            <ArrowsClockwiseIcon size={15} weight="bold" />
          </button>
        </div>
      </div>

      <div className={styles.summary}>
        <div>
          <span className={styles.label}>ALL PROVIDERS</span>
          <strong>38% used</strong>
          <span className={styles.muted}>5 sources · 12 account readings</span>
        </div>
        <div className={styles.summaryStats}>
          <div><span className={styles.label}>LEFT</span><b>62%</b></div>
          <div><span className={styles.label}>NEXT RESET</span><b>16h 25m</b></div>
        </div>
      </div>

      <div className={styles.body}>
        <section className={styles.quotaPanel} aria-label="Quota providers">
          <div className={styles.sectionHead}>
            <span>Quota pulse</span>
            <div className={styles.periods} role="tablist" aria-label="Quota period">
              {(["5h", "7d", "month"] as const).map((item) => (
                <button key={item} type="button" role="tab" aria-selected={period === item} className={period === item ? styles.activeTab : ""} onClick={() => setPeriod(item)}>
                  {item}
                </button>
              ))}
            </div>
          </div>
          <div className={styles.providerList}>
            {pulse.map((provider, index) => (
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
            <span className={`${styles.providerIcon} ${styles[pulse[selected].tone]}`}>{pulse[selected].name.slice(0, 1)}</span>
            <div><b>{pulse[selected].name}</b><small>{pulse[selected].detail}</small></div>
            <span className={styles.healthy}>healthy</span>
          </div>
          <div className={styles.detailMetric}><ClockIcon size={15} /><span>Reset in</span><b>{pulse[selected].reset}</b></div>
          <div className={styles.detailMetric}><DatabaseIcon size={15} /><span>Account pool</span><b>{selected === 2 ? "4 / 4" : "3 / 3"}</b></div>
          <div className={styles.detailMetric}><LightningIcon size={15} /><span>Freshness</span><b>{step === 2 ? "refreshing" : "just now"}</b></div>
          <div className={styles.detailChart}><div className={styles.chartLine} /><span>last 30 days</span></div>
        </aside>
      </div>

      <div className={styles.bottom}>
        <div className={styles.spend}><ChartLineUpIcon size={16} /><span>Local spend</span><b>7.6B tokens</b><small>by model</small></div>
        <div className={styles.models}>{MODELS.map(([name, tokens, share]) => <span key={name}><i />{name}<b>{share}</b><small>{tokens}</small></span>)}</div>
      </div>
    </div>
  );
}
