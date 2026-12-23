"use client";

import { useEffect, useRef, useState } from "react";

import type { Lang } from "@/components/i18n";
import { SITE_FACTS } from "@/content/facts";

import styles from "./hero-motion-stage.module.css";

type ActId = "quota" | "spend" | "routing";

const ACT_ORDER: readonly ActId[] = ["quota", "spend", "routing"];
const ACT_DURATION = 7.2;

const TABS: readonly { id: ActId; label: Record<Lang, string> }[] = [
  { id: "quota", label: { en: "Quota overview", zh: "额度总览" } },
  { id: "spend", label: { en: "Local spend", zh: "本地花费" } },
  { id: "routing", label: { en: "Routing", zh: "路由状态" } },
];

type QuotaItem = {
  id: string;
  name: string;
  logo: string;
  pct5h: number;
  pct7d: number;
  reset5h: { en: string; zh: string };
  reset7d: { en: string; zh: string };
  sub: { en: string; zh: string };
  pool?: { active: number; total: number };
};

const QUOTA_ITEMS: readonly QuotaItem[] = [
  {
    id: "claude",
    name: "Claude Code",
    logo: "/logos/providers/claude.svg",
    pct5h: 24,
    pct7d: 46,
    reset5h: { en: "Resets in 3h 18m", zh: "3h 18m 后重置" },
    reset7d: { en: "Resets in 4d 11h", zh: "4d 11h 后重置" },
    sub: { en: "Max · OAuth", zh: "Max · 本机登录" },
  },
  {
    id: "codex",
    name: "Codex",
    logo: "/logos/providers/codex.svg",
    pct5h: 48,
    pct7d: 64,
    reset5h: { en: "Resets in 2h 05m", zh: "2h 05m 后重置" },
    reset7d: { en: "Resets in 3d 19h", zh: "3d 19h 后重置" },
    sub: { en: "Team · 3/3 pool", zh: "Team · 账号池 3/3" },
  },
  {
    id: "firecrawl",
    name: "Firecrawl",
    logo: "/logos/providers/firecrawl.svg",
    pct5h: 68,
    pct7d: 68,
    reset5h: { en: "Resets in 14d", zh: "14 天后重置" },
    reset7d: { en: "Resets in 14d", zh: "14 天后重置" },
    sub: { en: "Credits · Key vault", zh: "Credits · 密钥库" },
  },
  {
    id: "qodercn",
    name: "Qoder CN",
    logo: "/logos/providers/qodercn.svg",
    pct5h: 92,
    pct7d: 92,
    reset5h: { en: "Resets in 1d 2h", zh: "1d 2h 后重置" },
    reset7d: { en: "Resets in 1d 2h", zh: "1d 2h 后重置" },
    sub: { en: "Coding Plan", zh: "Coding Plan" },
  },
  {
    id: "tavily",
    name: "Tavily",
    logo: "/logos/providers/tavily.svg",
    pct5h: 14,
    pct7d: 14,
    reset5h: { en: "Resets in 24d", zh: "24 天后重置" },
    reset7d: { en: "Resets in 24d", zh: "24 天后重置" },
    sub: { en: "Search · Monthly", zh: "搜索额度 · 按月" },
  },
  {
    id: "clinepass",
    name: "ClinePass",
    logo: "/logos/providers/clinepass.svg",
    pct5h: 18,
    pct7d: 35,
    reset5h: { en: "Resets in 2d 21h", zh: "2d 21h 后重置" },
    reset7d: { en: "Resets in 25d 21h", zh: "25d 21h 后重置" },
    sub: { en: "Pro · Account pool", zh: "Pro · 多账号池" },
    pool: { active: 4, total: 5 },
  },
];

const POOL_ACCOUNTS: readonly { id: string; en: string; zh: string; ok: boolean }[] = [
  { id: "a1", en: "Account 1", zh: "账号一", ok: true },
  { id: "a2", en: "Account 2", zh: "账号二", ok: true },
  { id: "a3", en: "Account 3", zh: "账号三", ok: true },
  { id: "a4", en: "Account 4", zh: "账号四", ok: true },
  { id: "a5", en: "Account 5", zh: "账号五", ok: false },
];

type SpendSlice = {
  id: string;
  model: string;
  tool: string;
  logo: string;
  color: string;
  shareToday: number;
  share7d: number;
  tokensTodayM: number;
  tokens7dB: number;
  costToday: number;
  cost7d: number;
};

const SPEND_SLICES: readonly SpendSlice[] = [
  {
    id: "deepseek",
    model: "DeepSeek V4.1 Flash",
    tool: "Claude Code · OpenCode",
    logo: "/logos/providers/deepseek.svg",
    color: "#3b82f6",
    shareToday: 0.44,
    share7d: 0.39,
    tokensTodayM: 548,
    tokens7dB: 3.12,
    costToday: 14.2,
    cost7d: 81.4,
  },
  {
    id: "gemini",
    model: "Gemini 3.8 Pro",
    tool: "Antigravity · Codex",
    logo: "/logos/providers/antigravity.svg",
    color: "#60a5fa",
    shareToday: 0.24,
    share7d: 0.27,
    tokensTodayM: 298,
    tokens7dB: 2.16,
    costToday: 18.4,
    cost7d: 132.1,
  },
  {
    id: "claude",
    model: "Claude Sonnet 4.6",
    tool: "Claude Code",
    logo: "/logos/providers/claude.svg",
    color: "#eab308",
    shareToday: 0.19,
    share7d: 0.21,
    tokensTodayM: 236,
    tokens7dB: 1.68,
    costToday: 11.8,
    cost7d: 84.0,
  },
  {
    id: "minimax",
    model: "MiniMax M3.1",
    tool: "ZCode · Cursor",
    logo: "/logos/providers/minimax.svg",
    color: "#22c55e",
    shareToday: 0.13,
    share7d: 0.13,
    tokensTodayM: 162,
    tokens7dB: 1.04,
    costToday: 4.2,
    cost7d: 26.9,
  },
];

function toneForPct(pct: number): { text: string; fill: string } {
  if (pct >= 75) return { text: styles.toneRed, fill: styles.fillRed };
  if (pct >= 60) return { text: styles.toneYellow, fill: styles.fillYellow };
  return { text: styles.toneBlue, fill: styles.fillBlue };
}

function easeInOut(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return x < 0.5 ? 2 * x * x : 1 - Math.pow(-2 * x + 2, 2) / 2;
}

function easeOutCubic(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return 1 - Math.pow(1 - x, 3);
}

// Evaluate cubic Bezier point at t in [0, 1]
function cubicAt(
  p0: [number, number],
  p1: [number, number],
  p2: [number, number],
  p3: [number, number],
  t: number,
): [number, number] {
  const u = 1 - t;
  const x =
    u * u * u * p0[0] +
    3 * u * u * t * p1[0] +
    3 * u * t * t * p2[0] +
    t * t * t * p3[0];
  const y =
    u * u * u * p0[1] +
    3 * u * u * t * p1[1] +
    3 * u * t * t * p2[1] +
    t * t * t * p3[1];
  return [x, y];
}

function trackPoint(keys: readonly (readonly [number, readonly [number, number]])[], t: number): [number, number] {
  if (t <= keys[0][0]) return [keys[0][1][0], keys[0][1][1]];
  for (let i = 1; i < keys.length; i++) {
    const [t1, v1] = keys[i];
    const [t0, v0] = keys[i - 1];
    if (t <= t1) {
      const k = easeInOut((t - t0) / (t1 - t0 || 1));
      return [v0[0] + (v1[0] - v0[0]) * k, v0[1] + (v1[1] - v0[1]) * k];
    }
  }
  const last = keys[keys.length - 1][1];
  return [last[0], last[1]];
}

export function HeroShowcase({ lang }: { lang: Lang }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const [activeId, setActiveId] = useState<ActId>("quota");
  const [entered, setEntered] = useState(false);
  const [inView, setInView] = useState(false);
  const [paused, setPaused] = useState(false);
  const [reducedMotion, setReducedMotion] = useState(false);
  const [actTime, setActTime] = useState(0);

  const elapsedRef = useRef(0);
  const actIdRef = useRef<ActId>("quota");
  actIdRef.current = activeId;

  // Respect prefers-reduced-motion
  useEffect(() => {
    const mq = window.matchMedia("(prefers-reduced-motion: reduce)");
    const sync = () => {
      setReducedMotion(mq.matches);
      if (mq.matches) setEntered(true);
    };
    sync();
    mq.addEventListener("change", sync);
    return () => mq.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    const el = rootRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setEntered(true);
      setInView(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries[0];
        if (!entry) return;
        const visible = entry.isIntersecting;
        setInView(visible);
        if (visible) setEntered(true);
      },
      { threshold: [0, 0.3] },
    );
    observer.observe(el.querySelector("figure") ?? el);
    return () => observer.disconnect();
  }, []);

  const stageIn = entered || reducedMotion;
  const sceneOpacity = 1 - easeInOut((actTime - ACT_DURATION + .4) / .4);

  // Single deterministic JS clock driving stories, wipes, pulses, and auto-advance
  useEffect(() => {
    if (reducedMotion || !entered || !inView || paused) return;
    let raf = 0;
    let last = performance.now();

    const tick = (now: number) => {
      const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
      last = now;
      elapsedRef.current += dt;
      if (elapsedRef.current >= ACT_DURATION) {
        elapsedRef.current -= ACT_DURATION;
        const idx = ACT_ORDER.indexOf(actIdRef.current);
        const next = ACT_ORDER[(idx + 1) % ACT_ORDER.length];
        actIdRef.current = next;
        setActiveId(next);
        setActTime(0);
      } else {
        setActTime(elapsedRef.current);
      }
      raf = requestAnimationFrame(tick);
    };

    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [reducedMotion, entered, inView, paused]);

  const selectAct = (id: ActId) => {
    setEntered(true);
    elapsedRef.current = paused ? 1.8 : 0.1;
    actIdRef.current = id;
    setActiveId(id);
    setActTime(elapsedRef.current);
  };

  // Effective clock time for static/reduced-motion rest state
  const t = reducedMotion ? 1.8 : actTime;
  const tabFill = reducedMotion ? 1 : Math.min(1, t / ACT_DURATION);

  // Act 1 (Quota) story state:
  // 0..1.3s: build in; 2.1..5.7s: switch 5h -> 7d; 3.8..6.0s: open ClinePass Account 1-5 pool; 5.65..6.4s: refresh spin & back to rest
  const quotaWindow: "5h" | "7d" = t >= 2.1 && t < 5.7 ? "7d" : "5h";
  const quotaPoolOpen = reducedMotion || (t >= 3.8 && t < 6.0);
  const quotaFocusId =
    t >= 3.7 && t < 6.0 ? "clinepass" : t >= 2.0 && t < 3.6 ? "firecrawl" : null;
  const quotaRefreshing = t >= 5.65 && t < 6.4;
  const weekly = easeInOut((t - 2.1) / 0.85) - easeInOut((t - 5.7) / 0.85);
  const poolAlpha = reducedMotion
    ? 1
    : easeOutCubic((t - 3.75) / 0.35) * (1 - easeInOut((t - 5.7) / 0.35));
  // Percentage coordinates inside appFrame so cursor lands accurately across widths
  const quotaCursorPos = trackPoint(
    [
      [0.0, [82, 74]],
      [1.5, [89.5, 16]], // glide to 7d button
      [2.1, [89.5, 16]], // click 7d
      [3.1, [31, 56]], // inspect Firecrawl
      [3.8, [72, 76]], // inspect ClinePass pool
      [5.2, [72, 76]],
      [5.75, [95.5, 5.5]], // click refresh icon
      [6.4, [95.5, 5.5]],
    ],
    t,
  );
  const showQuotaCursor = !reducedMotion && activeId === "quota" && t >= 1.2 && t <= 6.5;

  // Act 2 (Local spend) story state:
  // 0..1.1s: donut sweeps clockwise & KPI counts up; 1.35..6.1s: slices highlight one by one; 3.5..6.0s: morph Today -> 7 Days
  const spendRange: "today" | "7d" = t >= 3.5 && t < 6.0 ? "7d" : "today";
  const spendMix = reducedMotion
    ? 0
    : easeInOut((t - 3.5) / 0.75) - easeInOut((t - 6.0) / 0.75);
  const donutSweep = reducedMotion ? 1 : easeInOut((t - 0.15) / 1.05);
  const kpiScale = reducedMotion ? 1 : easeOutCubic((t - 0.15) / 0.95);
  const activeSliceIdx =
    reducedMotion || t < 1.35 || t > 6.1
      ? 0
      : Math.min(SPEND_SLICES.length - 1, Math.floor((t - 1.35) / 1.15) % SPEND_SLICES.length);
  const totalTokensB = (1.24 + spendMix * (8.0 - 1.24)) * kpiScale;
  const totalUsdVal = (48.6 + spendMix * (324.4 - 48.6)) * kpiScale;
  const headlineTokens = `${totalTokensB.toFixed(2)}B`;
  const headlineUsd = `$${totalUsdVal.toFixed(2)}`;

  // Act 3 (Routing) story state:
  // 0..0.95s: connectors draw on; 1.0..3.2s: Codex blue pulses -> Primary Account 1;
  // 3.2..5.2s: Codex rate-limit failover -> amber reroute to Backup Account 3;
  // 5.2..6.8s: switch cleanly to Claude Code -> slate/blue pulse -> Account 2
  const routeDraw = reducedMotion ? 1 : easeInOut((t - 0.15) / 0.85);
  const routeSource: "codex" | "claude" = !reducedMotion && t >= 5.2 ? "claude" : "codex";
  const routeFailover = !reducedMotion && t >= 3.25 && t < 5.2;
  const pulse1T = (t * 0.68) % 1;
  const pulse2T = ((t * 0.68) + 0.45) % 1;
  const backup = easeInOut((t - 3.2) / 0.45) - easeInOut((t - 5.15) / 0.45);
  const claudeFocus = easeInOut((t - 5.15) / 0.4);

  // SVG routing curve coordinates (viewBox 0 0 960 368: left col 0..220, open channel 220..320, right card 320..960)
  const pathPrimary: [
    [number, number],
    [number, number],
    [number, number],
    [number, number],
  ] = [
    [220, 110],
    [270, 110],
    [270, 118],
    [320, 118],
  ];
  const pathSecondary: [
    [number, number],
    [number, number],
    [number, number],
    [number, number],
  ] = [
    [220, 192],
    [270, 192],
    [270, 212],
    [320, 212],
  ];
  const pathBackup: [
    [number, number],
    [number, number],
    [number, number],
    [number, number],
  ] = [
    [220, 110],
    [275, 110],
    [265, 304],
    [320, 304],
  ];
  const dotA = cubicAt(...pathPrimary, pulse1T);
  const rerouted = cubicAt(...pathBackup, pulse1T);
  const dotB = cubicAt(...pathSecondary, pulse2T);
  const pulses = [
    {
      point: dotA,
      color: "#60a5fa",
      opacity: (1 - backup) * (1 - claudeFocus * 0.85),
    },
    {
      point: rerouted,
      color: "#facc15",
      opacity: backup,
    },
    {
      point: dotB,
      color: claudeFocus > 0.3 ? "#60a5fa" : "#cbd5e1",
      opacity: 0.48 + claudeFocus * 0.52,
    },
  ];

  // Donut SVG math (radius 70, circumference ~439.82)
  const donutR = 70;
  const donutC = 2 * Math.PI * donutR;
  let donutAcc = 0;

  return (
    <div ref={rootRef} className={`${styles.root} mt-12`} data-hero-showcase data-frozen={!inView} data-paused={paused}>
      <div className="flex justify-center">
        <div
          className={styles.tabTrack}
          role="tablist"
          aria-label={lang === "zh" ? "产品界面切换" : "Product views"}
        >
          <span className={styles.slider} aria-hidden="true" style={{ transform: `translateX(${ACT_ORDER.indexOf(activeId) * 100}%)` }}>
            <span className={styles.sliderProgress} style={{ transform: `scaleX(${tabFill})` }} />
          </span>
          {TABS.map((tab) => {
            const selected = tab.id === activeId;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                data-hero-tab={tab.id}
                aria-selected={selected}
                onClick={() => selectAct(tab.id)}
                className={`${styles.tabBtn} ${selected ? styles.tabBtnActive : ""}`}
              >
                {tab.label[lang]}
              </button>
            );
          })}
        </div>
      </div>

      <figure className={styles.frameOuter}>
        <div
          className={`${styles.appFrame} ${stageIn ? styles.stageIn : ""}`}
          data-hero-motion={activeId}
          aria-label={
            lang === "zh"
              ? "Pane 真实产品界面动画演示（脱敏样本数据）"
              : "Pane live product motion walkthrough with sanitized sample data"
          }
        >
          {/* ================= ACT 1: QUOTA OVERVIEW ================= */}
          {activeId === "quota" ? (
            <div key="quota" className={styles.scene} style={{opacity: reducedMotion ? 1 : sceneOpacity}}>
              <div className={styles.winBar}>
                <div className={styles.winTitleGroup}>
                  <span className={`${styles.winTitle} ${styles.uDown}`} style={{ ["--d" as string]: "40ms" }}>
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" className={styles.winTitleIcon} aria-hidden="true">
                      <path d="M12 4a8 8 0 1 0 8 8" strokeLinecap="round" />
                      <path d="M12 12l5-5" strokeLinecap="round" />
                    </svg>
                    {lang === "zh" ? "额度总览" : "Quota Overview"}
                  </span>
                  <span className={`${styles.pill} ${styles.pillGreen} ${styles.uPop}`} style={{ ["--d" as string]: "110ms" }}>
                    <span className={styles.dotWrap}>
                      <span className={styles.dot} />
                      {!reducedMotion ? (
                        <span
                          className={styles.dotPulse}
                          style={{
                            transform: `scale(${1 + ((t * 0.5) % 1) * 1.5})`,
                            opacity: Math.max(0, 0.55 * (1 - ((t * 0.5) % 1))),
                          }}
                        />
                      ) : null}
                    </span>
                    {lang === "zh" ? "19 可用" : "19 available"}
                  </span>
                  <span className={`${styles.pill} ${styles.pillRed} ${styles.uPop}`} style={{ ["--d" as string]: "160ms" }}>
                    <span className={styles.dot} />
                    {lang === "zh" ? "2 耗尽" : "2 maxed"}
                  </span>
                  <span className={`${styles.pill} ${styles.pillAmber} ${styles.uPop}`} style={{ ["--d" as string]: "210ms" }}>
                    <span className={styles.dot} />
                    {lang === "zh" ? "2 高峰" : "2 peak"}
                  </span>
                </div>

                <div className={`${styles.winActions} ${styles.uDown}`} style={{ ["--d" as string]: "130ms" }}>
                  <span className={`${styles.iconBtn} ${quotaRefreshing ? styles.iconBtnActive : ""}`} aria-hidden="true">
                    <svg
                      width="14"
                      height="14"
                      viewBox="0 0 24 24"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="2"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      style={{
                        transform: quotaRefreshing ? `rotate(${((t - 5.65) / 0.75) * 360}deg)` : "rotate(0deg)",
                      }}
                    >
                      <path d="M21 12a9 9 0 1 1-2.64-6.36" />
                      <path d="M21 3v6h-6" />
                    </svg>
                  </span>
                </div>
              </div>

              <div className={styles.subBar}>
                <div className={`${styles.segGroup} ${styles.uLeft}`} style={{ ["--d" as string]: "170ms" }}>
                  <span className={`${styles.segItem} ${styles.segItemActive}`}>{lang === "zh" ? "全部" : "All"}</span>
                  <span className={styles.segItem}>{lang === "zh" ? "默认分组" : "Default group"}</span>
                  <span className={styles.segItem}>{lang === "zh" ? "主力分组" : "Primary"}</span>
                  <span className={styles.segItem}>{lang === "zh" ? "工作分组" : "Work"}</span>
                </div>
                <div className={`${styles.segTrack} ${styles.segTrack3} ${styles.uUp}`} style={{ ["--d" as string]: "200ms" }}>
                  <span
                    className={styles.segSlider}
                    aria-hidden="true"
                    style={{ transform: `translateX(${quotaWindow === "7d" ? 100 : 0}%)` }}
                  />
                  <span className={`${styles.segItem} ${quotaWindow === "5h" ? styles.segItemOn : ""}`}>5h</span>
                  <span className={`${styles.segItem} ${quotaWindow === "7d" ? styles.segItemOn : ""}`}>7d</span>
                  <span className={styles.segItem}>{lang === "zh" ? "按月" : "Month"}</span>
                </div>
              </div>

              <div className={styles.quotaGrid}>
                {QUOTA_ITEMS.map((item, idx) => {
                  const reveal = reducedMotion ? 1 : easeInOut((t - 0.32 - idx * 0.085) / 1.05);
                  const rawPct = Math.max(
                    0,
                    Math.min(100, (item.pct5h + weekly * (item.pct7d - item.pct5h)) * reveal),
                  );
                  const pct = Math.round(rawPct);
                  const tone = toneForPct(rawPct);
                  const focused = quotaFocusId === item.id;
                  return (
                    <div
                      key={item.id}
                      className={`${styles.providerCard} ${focused ? styles.providerCardFocus : ""} ${styles.uUp}`}
                      style={{ ["--d" as string]: `${220 + idx * 65}ms` }}
                    >
                      <div className={styles.cardHead}>
                        <div className={styles.cardBrand}>
                          <img
                            src={item.logo}
                            alt=""
                            width={20}
                            height={20}
                            className={styles.providerLogo}
                          />
                          <span className={styles.providerName}>{item.name}</span>
                          {item.pool ? (
                            <span className={styles.poolBadge}>
                              {item.pool.active}/{item.pool.total}
                            </span>
                          ) : null}
                        </div>
                        <span className={`${styles.cardPct} ${tone.text}`}>
                          <span className={styles.dot} />
                          {pct}% {lang === "zh" ? "已用" : "used"}
                        </span>
                      </div>

                      <div className={styles.barTrack}>
                        <div
                          className={`${styles.barFill} ${tone.fill}`}
                          style={{
                            clipPath: `inset(0 ${100 - rawPct}% 0 0 round 4px)`,
                          }}
                        />
                      </div>

                      <div className={styles.cardFoot}>
                        <span>{item.sub[lang]}</span>
                        <span key={item.pct5h === item.pct7d ? item.id : quotaWindow} className={styles.reset}>{quotaWindow === "7d" ? item.reset7d[lang] : item.reset5h[lang]}</span>
                      </div>

                      {item.pool ? (
                        <div
                          className={styles.poolDrawer}
                          aria-hidden={!quotaPoolOpen}
                          style={{ opacity: poolAlpha, borderTopColor: `rgba(255,255,255,${0.09 * poolAlpha})` }}
                        >
                          {POOL_ACCOUNTS.map((acct, aIdx) => (
                            <span
                              key={acct.id}
                              style={{
                                opacity: reducedMotion
                                  ? 1
                                  : easeOutCubic((t - 3.8 - aIdx * 0.075) / 0.45) *
                                    (1 - easeInOut((t - 5.65) / 0.35)),
                                transform: `translateY(${reducedMotion ? 0 : 8 * (1 - easeOutCubic((t - 3.8 - aIdx * 0.075) / 0.6))}px)`,
                              }}
                              className={`${styles.acctPill} ${aIdx === 0 ? styles.acctPillActive : ""}`}
                            >
                              <span
                                className={styles.dot}
                                style={{
                                  width: 5,
                                  height: 5,
                                  color: acct.ok ? "#4ade80" : "#6b7280",
                                }}
                              />
                              {acct[lang]}
                            </span>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>

              {showQuotaCursor ? (
                <div className={styles.pointerLayer} style={{transform:`translate(${quotaCursorPos[0]}%,${quotaCursorPos[1]}%)`}}><svg
                  width="20"
                  height="22"
                  viewBox="0 0 20 22"
                  className={styles.storyCursor}
                  style={{
                    opacity: .92 * easeInOut((t-1.2)/.35) * (1-easeInOut((t-6.1)/.4)),
                    transform: `scale(${1-.22*Math.max(0,1-Math.abs(t-2.1)/.16)})`,
                  }}
                  aria-hidden="true"
                >
                  <path
                    d="M3 2.5L16.5 11.4L10.4 12.6L7.6 18.5L3 2.5Z"
                    fill="#ffffff"
                    stroke="#111214"
                    strokeWidth="1.5"
                    strokeLinejoin="round"
                  />
                </svg></div>
              ) : null}
            </div>
          ) : null}

          {/* ================= ACT 2: LOCAL SPEND ================= */}
          {activeId === "spend" ? (
            <div key="spend" className={styles.scene} style={{opacity: reducedMotion ? 1 : sceneOpacity}}>
              <div className={styles.winBar}>
                <div className={styles.winTitleGroup}>
                  <span className={`${styles.winTitle} ${styles.uDown}`} style={{ ["--d" as string]: "40ms" }}>
                    {lang === "zh" ? "本地花费" : "Total Spend"}
                  </span>
                  <span className={`${styles.pill} ${styles.pillBlue} ${styles.uPop}`} style={{ ["--d" as string]: "110ms" }}>
                    {headlineTokens} · {headlineUsd}
                  </span>
                </div>
                <div className={`${styles.segGroup} ${styles.uDown}`} style={{ ["--d" as string]: "140ms" }}>
                  <span className={styles.segItem}>{lang === "zh" ? "按工具" : "By tool"}</span>
                  <span className={`${styles.segItem} ${styles.segItemActive}`}>{lang === "zh" ? "按模型" : "By model"}</span>
                </div>
              </div>

              <div className={styles.subBar}>
                <div className={`${styles.segGroup} ${styles.uLeft}`} style={{ ["--d" as string]: "170ms" }}>
                  <span className={`${styles.segItem} ${spendRange === "today" ? styles.segItemActive : ""}`}>
                    {lang === "zh" ? "今天" : "Today"}
                  </span>
                  <span className={styles.segItem}>{lang === "zh" ? "昨天" : "Yesterday"}</span>
                  <span className={`${styles.segItem} ${spendRange === "7d" ? styles.segItemActive : ""}`}>
                    {lang === "zh" ? "7 天" : "7 Days"}
                  </span>
                  <span className={styles.segItem}>{lang === "zh" ? "30 天" : "30 Days"}</span>
                </div>
                <div className={`${styles.segGroup} ${styles.uUp}`} style={{ ["--d" as string]: "200ms" }}>
                  <span className={`${styles.segItem} ${styles.segItemActive}`}>tokens</span>
                  <span className={styles.segItem}>{lang === "zh" ? "美元" : "dollars"}</span>
                  <span className={styles.segItem}>RTK</span>
                </div>
              </div>

              <div className={styles.spendBody}>
                <div className={`${styles.donutPanel} ${styles.uUp}`} style={{ ["--d" as string]: "210ms" }}>
                  <svg viewBox="0 0 180 180" className={styles.donutSvg} aria-hidden="true">
                    <circle
                      cx="90"
                      cy="90"
                      r={donutR}
                      fill="none"
                      stroke="rgba(255,255,255,0.06)"
                      strokeWidth="16"
                    />
                    {SPEND_SLICES.map((slice, idx) => {
                      const share = slice.shareToday + spendMix * (slice.share7d - slice.shareToday);
                      const segLen = Math.max(0, share * donutC - 4);
                      const offset = -donutAcc * donutC;
                      donutAcc += share;
                      const isActive = idx === activeSliceIdx;
                      return (
                        <circle
                          key={slice.id}
                          cx="90"
                          cy="90"
                          r={donutR}
                          fill="none"
                          stroke={slice.color}
                          strokeWidth="16"
                          strokeLinecap="butt"
                          strokeDasharray={`${segLen} ${donutC}`}
                          strokeDashoffset={offset}
                          style={{
                            transformOrigin: "90px 90px",
                            transform: `rotate(-90deg) scale(${isActive ? 1.055 : 1})`,
                            transition: reducedMotion ? "none" : "transform .65s var(--e), opacity .4s var(--e2)",
                            opacity: (isActive ? 1 : .7) * easeOutCubic(donutSweep*2-idx*.3),
                          }}
                        />
                      );
                    })}
                    <text
                      x="90"
                      y="86"
                      textAnchor="middle"
                      fill="#f9fafb"
                      fontSize="20"
                      fontWeight="600"
                      style={{ fontVariantNumeric: "tabular-nums" }}
                    >
                      {headlineTokens}
                    </text>
                    <text x="90" y="106" textAnchor="middle" fill="#8b929e" fontSize="11.5">
                      {lang === "zh" ? "本地 CLI 消耗" : "local CLI tokens"}
                    </text>
                  </svg>
                </div>

                <div className={styles.spendList}>
                  {SPEND_SLICES.map((slice, idx) => {
                    const isActive = idx === activeSliceIdx;
                    const rowTokensB =
                      (slice.tokensTodayM / 1000 +
                        spendMix * (slice.tokens7dB - slice.tokensTodayM / 1000)) *
                      kpiScale;
                    const rowCost =
                      (slice.costToday + spendMix * (slice.cost7d - slice.costToday)) * kpiScale;
                    const rowTokenText =
                      rowTokensB >= 1
                        ? `${rowTokensB.toFixed(2)}B`
                        : `${Math.round(rowTokensB * 1000)}M`;
                    return (
                      <div
                        key={slice.id}
                        className={`${styles.spendRow} ${isActive ? styles.spendRowActive : ""} ${styles.uUp}`}
                        style={{ ["--d" as string]: `${240 + idx * 70}ms` }}
                      >
                        <div className={styles.spendRowLeft}>
                          <span className={styles.spendColorDot} style={{ background: slice.color }} />
                          <img src={slice.logo} alt="" width={20} height={20} className={styles.providerLogo} />
                          <div>
                            <div className={styles.spendModel}>{slice.model}</div>
                            <div className={styles.spendTool}>{slice.tool}</div>
                          </div>
                        </div>
                        <div className={styles.spendVal}>
                          <div className={styles.spendTokens}>{rowTokenText}</div>
                          <div className={styles.spendCost}>${rowCost.toFixed(2)}</div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            </div>
          ) : null}

          {/* ================= ACT 3: LIVE ROUTING ================= */}
          {activeId === "routing" ? (
            <div key="routing" className={styles.scene} style={{opacity: reducedMotion ? 1 : sceneOpacity}}>
              <div className={styles.winBar}>
                <div className={styles.winTitleGroup}>
                  <span className={`${styles.winTitle} ${styles.uDown}`} style={{ ["--d" as string]: "40ms" }}>
                    {lang === "zh" ? "实时路由活动" : "Live Routing"}
                  </span>
                  <span className={`${styles.pill} ${styles.pillBlue} ${styles.uPop}`} style={{ ["--d" as string]: "110ms" }}>
                    Magpie · {lang === "zh" ? "只读观测" : "read-only"}
                  </span>
                  <span
                    className={`${styles.pill} ${
                      routeFailover ? styles.pillAmber : routeSource === "claude" ? styles.pillBlue : styles.pillGreen
                    } ${styles.uPop}`}
                    style={{ ["--d" as string]: "160ms" }}
                  >
                    <span className={styles.dot} />
                    {routeFailover
                      ? lang === "zh"
                        ? "已自动切流至账号三"
                        : "Rerouted to Account 3"
                      : routeSource === "claude"
                        ? lang === "zh"
                          ? "Claude Code · 账号二审查中"
                          : "Claude Code · Account 2 reviewing"
                        : lang === "zh"
                          ? "主力链路响应中"
                          : "Primary responding"}
                  </span>
                </div>
                <div className={`${styles.segTrack} ${styles.segTrack2} ${styles.uDown}`} style={{ ["--d" as string]: "140ms" }}>
                  <span
                    className={styles.segSlider}
                    aria-hidden="true"
                    style={{ transform: `translateX(${routeSource === "claude" ? 100 : 0}%)` }}
                  />
                  <span className={`${styles.segItem} ${routeSource === "codex" ? styles.segItemOn : ""}`}>Codex</span>
                  <span className={`${styles.segItem} ${routeSource === "claude" ? styles.segItemOn : ""}`}>Claude Code</span>
                </div>
              </div>

              <div className={styles.routingCanvas}>
                <div className={styles.routingGrid}>
                  <svg viewBox="0 0 960 368" preserveAspectRatio="none" className={styles.routingSvg} aria-hidden="true">
                    <g style={{clipPath:`inset(-4px ${(1-routeDraw)*100}% -4px -4px) fill-box`}}>
                    <path
                      d="M 220 110 C 270 110, 270 118, 320 118"
                      fill="none"
                      stroke="#60a5fa"
                      strokeWidth="2.2"
                      opacity={Math.max(0.16, 1 - backup * 0.8 - claudeFocus * 0.72)}
                    />
                    <path
                      d="M 220 192 C 270 192, 270 212, 320 212"
                      fill="none"
                      stroke={claudeFocus > 0.3 ? "#60a5fa" : "rgba(148,163,184,0.45)"}
                      strokeWidth={claudeFocus > 0.3 ? "2.2" : "1.6"}
                      strokeDasharray={claudeFocus > 0.3 ? undefined : "5 5"}
                      opacity={routeDraw}
                    />
                    <path
                      d="M 220 110 C 275 110, 265 304, 320 304"
                      fill="none"
                      stroke="#facc15"
                      strokeWidth="2.2"
                      opacity={0.12 + backup * 0.88}
                    />
                    </g>
                  </svg>

                  {/* Non-distorted circular pulse dots moving along the exact Bezier coordinates */}
                  {!reducedMotion && routeDraw > 0.7 ? (
                    <div className={styles.pulseLayer} aria-hidden="true">
                      {pulses.map((pulse, index) => (
                        <div
                          key={index}
                          className={styles.pulseSlot}
                          style={{
                            transform: `translate(${(pulse.point[0] / 960) * 100}%, ${(pulse.point[1] / 368) * 100}%)`,
                            opacity: pulse.opacity,
                          }}
                        >
                          <span className={styles.pulseHalo} style={{ background: pulse.color }} />
                          <span className={styles.pulseDot} style={{ background: pulse.color }} />
                        </div>
                      ))}
                    </div>
                  ) : null}

                  <div className={styles.routeSources}>
                    <div
                      className={`${styles.sourceNode} ${routeSource === "codex" ? styles.sourceNodeActive : ""} ${styles.uLeft}`}
                      style={{ ["--d" as string]: "160ms" }}
                    >
                      <img src="/logos/providers/codex.svg" alt="" width={20} height={20} className={styles.providerLogo} />
                      <div>
                        <div className={styles.providerName}>Codex CLI</div>
                        <div className={styles.spendTool}>{lang === "zh" ? "工作区 · 主会话" : "Workspace · primary"}</div>
                      </div>
                    </div>
                    <div
                      className={`${styles.sourceNode} ${routeSource === "claude" ? styles.sourceNodeActive : ""} ${styles.uLeft}`}
                      style={{ ["--d" as string]: "230ms" }}
                    >
                      <img src="/logos/providers/claude.svg" alt="" width={20} height={20} className={styles.providerLogo} />
                      <div>
                        <div className={styles.providerName}>Claude Code</div>
                        <div className={styles.spendTool}>{lang === "zh" ? "代码审查任务" : "Review session"}</div>
                      </div>
                    </div>
                    <div className={`${styles.sourceNode} ${styles.uLeft}`} style={{ ["--d" as string]: "300ms" }}>
                      <img src="/logos/providers/opencode.svg" alt="" width={20} height={20} className={styles.providerLogo} />
                      <div>
                        <div className={styles.providerName}>OpenCode</div>
                        <div className={styles.spendTool}>{lang === "zh" ? "待命" : "Idle"}</div>
                      </div>
                    </div>
                  </div>

                  <div className={`${styles.routeTargets} ${styles.uUp}`} style={{ ["--d" as string]: "210ms" }}>
                    <div className={styles.routeGroupHead}>
                      <span>{lang === "zh" ? "示例开发分组 · Magpie" : "Sample workspace · Magpie"}</span>
                      <span className={styles.poolBadge}>3/3</span>
                    </div>

                    <div className={`${styles.targetCard} ${routeSource === "codex" && !routeFailover ? styles.targetResponding : ""}`}>
                      <div className={styles.targetTop}>
                        <span className={styles.targetName}>
                          {lang === "zh" ? "账号一 · 主力" : "Account 1 · Primary"}
                        </span>
                        <span
                          className={`${styles.cardPct} ${
                            routeFailover ? styles.toneYellow : routeSource === "claude" ? "" : styles.toneBlue
                          }`}
                          style={routeSource === "claude" && !routeFailover ? { color: "#9ca3af" } : undefined}
                        >
                          {routeFailover
                            ? lang === "zh"
                              ? "触顶切流"
                              : "Rate limited"
                            : routeSource === "claude"
                              ? lang === "zh"
                                ? "已恢复待命"
                                : "Cooling down"
                              : lang === "zh"
                                ? "响应中"
                                : "Responding"}
                        </span>
                      </div>
                      <div className={styles.targetMeta}>
                        <span>demo...0001 · high</span>
                        <span>{lang === "zh" ? "5H 剩 90% · 7D 剩 60%" : "5H 90% left · 7D 60% left"}</span>
                      </div>
                    </div>

                    <div className={`${styles.targetCard} ${routeSource === "claude" ? styles.targetResponding : ""}`}>
                      <div className={styles.targetTop}>
                        <span className={styles.targetName}>
                          {lang === "zh" ? "账号二 · 均衡" : "Account 2 · Balanced"}
                        </span>
                        <span
                          className={`${styles.cardPct} ${routeSource === "claude" ? styles.toneBlue : ""}`}
                          style={routeSource === "claude" ? undefined : { color: "#9ca3af" }}
                        >
                          {routeSource === "claude"
                            ? lang === "zh"
                              ? "承接审查"
                              : "Serving review"
                            : lang === "zh"
                              ? "审查待命"
                              : "Reviewing"}
                        </span>
                      </div>
                      <div className={styles.targetMeta}>
                        <span>demo...0002 · medium</span>
                        <span>{lang === "zh" ? "5H 剩 84% · 7D 剩 72%" : "5H 84% left · 7D 72% left"}</span>
                      </div>
                    </div>

                    <div className={`${styles.targetCard} ${routeFailover ? styles.targetRerouted : ""}`}>
                      <div className={styles.targetTop}>
                        <span className={styles.targetName}>
                          {lang === "zh" ? "账号三 · 备用" : "Account 3 · Backup"}
                        </span>
                        <span className={`${styles.cardPct} ${routeFailover ? styles.toneYellow : styles.toneBlue}`}>
                          {routeFailover
                            ? lang === "zh"
                              ? "接管响应中"
                              : "Taking over"
                            : lang === "zh"
                              ? "热备待命"
                              : "Standby"}
                        </span>
                      </div>
                      <div className={styles.targetMeta}>
                        <span>demo...0003 · high</span>
                        <span>{lang === "zh" ? "5H 剩 96% · 7D 剩 81%" : "5H 96% left · 7D 81% left"}</span>
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          ) : null}

          <div className={styles.winFooter}>
            <span>
              {lang === "zh"
                ? "本地直连各厂商端点 · 凭据不出本机"
                : "Direct to vendor endpoints · credentials stay local"}
            </span>
            <span>v{SITE_FACTS.version} · Alt + 2</span>
          </div>
        </div>
      </figure>

      <div className={styles.captionRow}>
        <span>
          {lang === "zh"
            ? "真实 Pane 前端 · 脱敏示例数据 · Alt + 2 唤出"
            : "Real Pane front end · sanitized sample data · Alt + 2 to summon"}
        </span>
        {!reducedMotion ? (
          <button
            type="button"
            className={styles.playBtn}
            onClick={() => setPaused((p) => !p)}
            data-hero-motion-toggle
          >
            {paused ? (lang === "zh" ? "继续演示" : "Resume") : lang === "zh" ? "暂停演示" : "Pause"}
          </button>
        ) : null}
      </div>
    </div>
  );
}
