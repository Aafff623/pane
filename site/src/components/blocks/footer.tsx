"use client";

import Image from "next/image";
import Link from "next/link";
import { usePathname } from "next/navigation";

import styles from "./footer.module.css";
import { InteractiveFooter } from "./interactive-footer";

import { langFromPath, messages } from "@/components/i18n";


export function Footer() {
  const pathname = usePathname() || "/";
  const lang = langFromPath(pathname);
  const copy = messages[lang].footer;
  const groups = [
    { title: copy.product, links: copy.productLinks },
    { title: copy.resources, links: copy.resourceLinks },
    { title: copy.project, links: copy.projectLinks },
  ];

  return (
    <footer className={styles.footer}>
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
