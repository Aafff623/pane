import Link from "next/link";

import styles from "./local-first.module.css";

import { messages, type Lang } from "@/components/i18n";
import { Reveal } from "@/components/site/reveal";


export function LocalFirst({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].trust;
  const privacyHref = lang === "zh" ? "/zh/privacy/" : "/privacy/";

  return (
    <section id="trust" className={styles.band} aria-labelledby="trust-heading">
      <div className="container">
        <div className={styles.grid}>
          <Reveal className={styles.copy}>
            <p className="folio">{copy.folio}</p>
            <h2 id="trust-heading" className={styles.title}>
              {copy.title}
            </h2>
            <p className={styles.lead}>{copy.description}</p>

            <ul className={styles.cards}>
              {copy.cards.map((card) => (
                <li key={card.title} className={styles.card}>
                  <span className={styles.tick} aria-hidden="true" />
                  <div>
                    <h3>{card.title}</h3>
                    <p>{card.body}</p>
                  </div>
                </li>
              ))}
            </ul>
          </Reveal>

          <Reveal className={styles.side}>
            <div className={styles.boundary}>
              <div className={styles.boundaryHead}>
                <span>{copy.boundaryTitle}</span>
                <span>{copy.boundaryBadge}</span>
              </div>
              {copy.boundary.map((row) => (
                <div key={row.key} className={styles.row}>
                  <span className={styles.key}>{row.key}</span>
                  <p>{row.body}</p>
                </div>
              ))}
            </div>

            <dl className={styles.zero}>
              {copy.zero.map((item) => (
                <div key={item.label}>
                  <dt>{item.label}</dt>
                  <dd>{item.value}</dd>
                </div>
              ))}
            </dl>

            <p className={styles.note}>
              {copy.note}{" "}
              <Link href={privacyHref}>
                {copy.privacyLink} ↗
              </Link>
            </p>
          </Reveal>
        </div>
      </div>
    </section>
  );
}
