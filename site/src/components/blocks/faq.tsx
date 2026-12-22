import Link from "next/link";

import styles from "./faq.module.css";

import { messages, type Lang } from "@/components/i18n";
import { Reveal } from "@/components/site/reveal";
import { Accordion, AccordionContent, AccordionItem, AccordionTrigger } from "@/components/ui/accordion";


export function FAQ({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].faq;

  return (
    <section id="faq" className={styles.section} aria-labelledby="faq-heading">
      <div className="container">
        <div className={styles.layout}>
          <Reveal className={styles.intro}>
            <p className="folio">{copy.folio}</p>
            <h2 id="faq-heading" className="section-title">
              {copy.title}
            </h2>
            <p className={`section-lead ${styles.lead}`}>{copy.description}</p>
            <p className={styles.more}>
              {copy.more}{" "}
              <Link href="https://github.com/Aafff623/pane/issues" target="_blank" rel="noopener noreferrer">
                {copy.moreLink} ↗
              </Link>
            </p>
          </Reveal>

          <Reveal className={styles.list}>
            <Accordion type="single" collapsible>
              {copy.items.map((item, index) => (
                <AccordionItem key={item.q} value={`faq-${index}`} className={styles.item}>
                  <AccordionTrigger>{item.q}</AccordionTrigger>
                  <AccordionContent>{item.a}</AccordionContent>
                </AccordionItem>
              ))}
            </Accordion>
          </Reveal>
        </div>
      </div>
    </section>
  );
}
