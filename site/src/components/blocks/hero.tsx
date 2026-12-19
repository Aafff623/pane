import Link from "next/link";

import { ArrowRightIcon } from "@phosphor-icons/react/ssr";

import styles from "./hero.module.css";

import { messages, type Lang } from "@/components/i18n";
import { SmartDownload } from "@/components/smart-download";


export function Hero({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].hero;
  const demoHref = lang === "zh" ? "/zh/demo/" : "/demo/";
  const shot = lang === "zh" ? "/img/pane-hero-zh.webp" : "/img/pane-hero-en.webp";

  return (
    <section className={styles.hero} aria-labelledby="hero-title">
      <div className="container">
        <div className={styles.grid}>
          <div className={styles.copy}>
            <p className={styles.meta}>{copy.meta}</p>

            <h1 id="hero-title" className={styles.headline}>
              <span>{copy.lead}</span> <span className={styles.accent}>{copy.finish}</span>
            </h1>

            <p className={styles.description}>{copy.description}</p>

            <div className={styles.actions}>
              <SmartDownload label={copy.primary} macLabel={copy.macPrimary} className={styles.primaryCta} />
              <Link href={demoHref} className={styles.secondaryCta}>
                {copy.secondary}
                <ArrowRightIcon size={15} weight="bold" aria-hidden="true" />
              </Link>
            </div>

            <dl className={styles.proof}>
              {copy.proof.map((item) => (
                <div key={item.label}>
                  <dt>{item.label}</dt>
                  <dd>{item.value}</dd>
                </div>
              ))}
            </dl>
          </div>

          <figure className={styles.figure}>
            <div className={styles.screen}>
              {/* A 2x capture of the real demo build; localized per route. */}
              {/* eslint-disable-next-line @next/next/no-img-element */}
              <img src={shot} width={1756} height={1860} alt={copy.previewAlt} fetchPriority="high" decoding="async" />
            </div>
            <figcaption className={styles.caption}>
              <span>{copy.previewCaption}</span>
              <span>{copy.keyHint}</span>
            </figcaption>
          </figure>
        </div>
      </div>
    </section>
  );
}
