import styles from "./capabilities.module.css";

import { messages, type Lang } from "@/components/i18n";
import { Reveal } from "@/components/site/reveal";


export function Capabilities({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].capabilities;

  return (
    <section id="features" className={styles.section} aria-labelledby="capabilities-title">
      <div className="container">
        <div className={styles.grid}>
          <Reveal className={styles.intro}>
            <p className="folio">{copy.folio}</p>
            <h2 id="capabilities-title" className="section-title">
              {copy.title}
            </h2>
            <p className={`section-lead ${styles.lead}`}>{copy.description}</p>
          </Reveal>

          <Reveal>
            <ul className={styles.list}>
              {copy.items.map((item, index) => (
                <li key={item.title} className={styles.item}>
                  <div className={styles.term}>
                    <span className={styles.tag} aria-hidden="true">
                      {String(index + 1).padStart(2, "0")}
                    </span>
                    <h3>{item.title}</h3>
                  </div>
                  <p>{item.body}</p>
                </li>
              ))}
            </ul>
          </Reveal>
        </div>
      </div>
    </section>
  );
}
