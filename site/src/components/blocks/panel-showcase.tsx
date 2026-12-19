"use client";

import { useRef, useState } from "react";

import Link from "next/link";

import styles from "./panel-showcase.module.css";

import { messages, type Lang } from "@/components/i18n";
import { PaneDemoFrame } from "@/components/pane-demo-frame";
import { DEMO_GUIDE, type DemoGuide } from "@/content/demo-guide";


export function PanelShowcase({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].panel;
  const [active, setActive] = useState(0);
  const stage = useRef<HTMLDivElement>(null);
  const demoHref = lang === "zh" ? "/zh/demo/" : "/demo/";

  function select(index: number) {
    setActive(index);
    if (typeof window !== "undefined" && window.matchMedia("(max-width: 959px)").matches) {
      const node = stage.current;
      if (node && node.getBoundingClientRect().top > window.innerHeight * 0.66) {
        node.scrollIntoView({
          block: "start",
          behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
        });
      }
    }
  }

  return (
    <section id="panel-anatomy" className={styles.section} aria-labelledby="panel-anatomy-title">
      <div className="container">
        <div className={styles.head}>
          <div>
            <p className="folio">{copy.folio}</p>
            <h2 id="panel-anatomy-title" className="section-title">
              {copy.title}
            </h2>
          </div>
          <p className={`section-lead ${styles.lead}`}>{copy.description}</p>
        </div>

        <div className={styles.layout}>
          <div className={styles.list} role="tablist" aria-label={copy.title}>
            {copy.items.map((item, index) => {
              const open = index === active;
              return (
                <button
                  key={item.title}
                  type="button"
                  role="tab"
                  id={`panel-tab-${index}`}
                  aria-selected={open}
                  aria-controls="panel-preview"
                  className={styles.tab}
                  data-active={open}
                  onClick={() => select(index)}
                >
                  <span className={styles.num} aria-hidden="true">
                    0{index + 1}
                  </span>
                  <span className={styles.body}>
                    <span className={styles.title}>{item.title}</span>
                    <span className={styles.descWrap}>
                      <span className={styles.desc}>
                        {item.lines.map((line) => (
                          <span key={line} style={{ display: "block", marginTop: 6 }}>
                            {line}
                          </span>
                        ))}
                      </span>
                    </span>
                  </span>
                </button>
              );
            })}
          </div>

          <div
            className={styles.stage}
            ref={stage}
            id="panel-preview"
            role="tabpanel"
            aria-labelledby={`panel-tab-${active}`}
            data-live-surface
          >
            <div className={styles.bar}>
              <span className={styles.barLabel} key={active}>
                {copy.frameLabel} / 0{active + 1}
              </span>
              <Link href={demoHref} className={styles.openLink}>
                {copy.open} ↗
              </Link>
            </div>
            <div className={styles.frameWrap}>
              <PaneDemoFrame
                lang={lang}
                theme="dark"
                className={styles.frame}
                title={copy.hint}
                guide={{ step: DEMO_GUIDE[active] as DemoGuide }}
              />
              {active === 6 ? (
                <div className={styles.shortcutOverlay}>
                  {copy.shortcutKeys.map((row) => (
                    <span key={row.label} className={styles.shortcutRow}>
                      <span className={styles.shortcutKeys}>
                        {row.keys.map((key, index) => (
                          <span key={key} style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
                            {index > 0 ? <span className={styles.plus}>+</span> : null}
                            <kbd className={styles.kbd}>{key}</kbd>
                          </span>
                        ))}
                      </span>
                      <span>{row.label}</span>
                    </span>
                  ))}
                </div>
              ) : null}
            </div>
            <p className={styles.hint}>{copy.hint}</p>
          </div>
        </div>
      </div>
    </section>
  );
}
