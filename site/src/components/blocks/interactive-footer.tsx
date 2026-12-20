"use client";

import { useState } from "react";

import styles from "./interactive-footer.module.css";

import type { Lang } from "@/components/i18n";

export function InteractiveFooter({ lang }: { lang: Lang }) {
  const [turns, setTurns] = useState(730285);
  const [spinning, setSpinning] = useState(false);

  function spin() {
    setTurns((value) => value + 1);
    setSpinning(true);
    window.setTimeout(() => setSpinning(false), 700);
  }

  return (
    <div className={styles.interaction} aria-label={lang === "zh" ? "Pane 互动标志" : "Pane interactive mark"}>
      <button type="button" className={`${styles.mark} ${spinning ? styles.spinning : ""}`} onClick={spin} aria-label={lang === "zh" ? "让 Pane 标志旋转" : "Spin the Pane mark"}>
        <span className={styles.letter}>p</span><span className={styles.blade} />
      </button>
      <span className={styles.turns}>
        {lang === "zh" ? `大家已经把这个 pane 吹了 ${turns.toLocaleString("en-US")} 圈` : `Pane has turned ${turns.toLocaleString("en-US")} times`}
      </span>
      <span className={styles.particles} aria-hidden="true"><i /><i /><i /><i /><i /></span>
    </div>
  );
}
