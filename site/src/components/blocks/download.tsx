import Link from "next/link";

import styles from "./download.module.css";

import { messages, type Lang } from "@/components/i18n";
import { Reveal } from "@/components/site/reveal";
import { SmartDownload } from "@/components/smart-download";
import { SITE_FACTS } from "@/content/facts";
import { AppleLogoIcon, LinuxLogoIcon, WindowsLogoIcon } from "@phosphor-icons/react/ssr";


const WINGET_SUBMISSION = "https://github.com/microsoft/winget-pkgs/pull/463652";

export function DownloadSection({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].download;

  return (
    <section id="download" className={styles.section} aria-labelledby="download-heading">
      <div className="container">
        <Reveal className={styles.grid}>
          <div className={styles.copy}>
            <p className="folio">{copy.folio}</p>
            <h2 id="download-heading" className="section-title">
              <span className={styles.titleWide}>{copy.title}</span>
              <span className={styles.titleNarrow}>{copy.titleShort}</span>
            </h2>
            <p className={`section-lead ${styles.lead}`}>{copy.description}</p>

            <div className={styles.actions}>
              <SmartDownload label={copy.windows} macLabel={copy.macos} className={styles.primaryBtn} />
              <Link href={SITE_FACTS.releases} target="_blank" rel="noopener noreferrer" className={styles.secondaryBtn}>
                {copy.allReleases}
                <span aria-hidden="true">↗</span>
              </Link>
            </div>

            <p className={`meta-mono ${styles.keysNote}`}>{copy.keysNote}</p>

            <div className={styles.meta}>
              <span>
                {copy.versionLabel} <b className="tabular-nums">v{SITE_FACTS.version}</b>
              </span>
              <a href={SITE_FACTS.mirror} target="_blank" rel="noopener noreferrer">
                {copy.mirror}
              </a>
              <a href={SITE_FACTS.repo} target="_blank" rel="noopener noreferrer">
                {copy.source}
              </a>
              <a href={SITE_FACTS.license} target="_blank" rel="noopener noreferrer">
                {copy.license}
              </a>
              <a href={WINGET_SUBMISSION} target="_blank" rel="noopener noreferrer">
                {copy.wingetReview}
              </a>
            </div>
          </div>

          <div className={styles.side}>
            <div className={styles.keys} aria-hidden="true">
              <kbd className={styles.key}>Alt</kbd>
              <span className={styles.plus}>+</span>
              <kbd className={styles.key}>2</kbd>
            </div>
            <ul className={styles.platforms}>
              {copy.platforms.map((item) => (
                <li key={item.name} className={styles.platform}>
                  <div>
                    {item.name.toLowerCase().includes("windows") ? <WindowsLogoIcon size={20} aria-hidden /> : item.name.toLowerCase().includes("mac") ? <AppleLogoIcon size={20} aria-hidden /> : <LinuxLogoIcon size={20} aria-hidden />}
                    <b>{item.name}</b>
                    <span>{item.note}</span>
                  </div>
                  <span className={styles.pkg}>{item.pkg}</span>
                </li>
              ))}
            </ul>
          </div>
        </Reveal>
      </div>
    </section>
  );
}
