"use client";

import Image from "next/image";
import Link from "next/link";
import { useRef, useState, type PointerEvent } from "react";
import { usePathname } from "next/navigation";

import styles from "./footer.module.css";
import { InteractiveFooter } from "./interactive-footer";

import { langFromPath, messages } from "@/components/i18n";


export function Footer() {
  const pathname = usePathname() || "/";
  const lang = langFromPath(pathname);
  const copy = messages[lang].footer;
  const clearBurst = useRef<number | null>(null);
  const [burst, setBurst] = useState<{ id: number; x: number; y: number } | null>(null);
  const groups = [
    { title: copy.product, links: copy.productLinks },
    { title: copy.resources, links: copy.resourceLinks },
    { title: copy.project, links: copy.projectLinks },
  ];

  function burstAt(event: PointerEvent<HTMLElement>) {
    if ((event.target as HTMLElement).closest("button, a")) return;
    const rect = event.currentTarget.getBoundingClientRect();
    setBurst({ id: Date.now(), x: event.clientX - rect.left, y: event.clientY - rect.top });
    if (clearBurst.current) window.clearTimeout(clearBurst.current);
    clearBurst.current = window.setTimeout(() => setBurst(null), 680);
  }

  return (
    <footer className={styles.footer} onPointerDown={burstAt}>
      {burst ? (
        <span key={burst.id} className={styles.burst} style={{ left: burst.x, top: burst.y }} aria-hidden="true">
          <i /><i /><i /><i /><i /><i />
        </span>
      ) : null}
      <div className="container">
        <div className={styles.top}>
          <div className={styles.brandCol}>
            <Link href={lang === "zh" ? "/zh" : "/"} className={styles.brand}>
              <Image src="/pane-logo.png" width={32} height={32} alt="" unoptimized />
              <span>Pane</span>
            </Link>
            <p className={styles.tagline}>{copy.tagline}</p>
          </div>

          <div className={styles.cols}>
            {groups.map((group) => (
              <div key={group.title}>
                <p className={styles.colTitle}>{group.title}</p>
                <ul className={styles.colList}>
                  {group.links.map((link) => {
                    const external = link.href.startsWith("http");
                    return (
                      <li key={link.label}>
                        {external ? (
                          <a href={link.href} target="_blank" rel="noopener noreferrer">
                            {link.label}
                          </a>
                        ) : (
                          <Link href={link.href}>{link.label}</Link>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </div>
            ))}
          </div>
        </div>

        <div className={styles.bottom}>
          <p>{copy.disclaimer}</p>
          <p>{copy.copyright}</p>
        </div>
        <InteractiveFooter lang={lang} />
      </div>
    </footer>
  );
}
