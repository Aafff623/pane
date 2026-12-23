"use client";

import { useEffect, useRef, useState } from "react";

import Image from "next/image";
import Link from "next/link";
import { usePathname } from "next/navigation";

import { ArrowRightIcon, ListIcon, XIcon } from "@phosphor-icons/react";

import styles from "./navbar.module.css";

import { langFromPath, messages } from "@/components/i18n";
import { LangToggle } from "@/components/lang-toggle";
import { SmartDownload } from "@/components/smart-download";
import { ThemeToggle } from "@/components/theme-toggle";


const REPO_URL = "https://github.com/Aafff623/pane";

function GithubMark({ size = 17 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
      <path d="M12 .297c-6.63 0-12 5.373-12 12 0 5.303 3.438 9.8 8.205 11.385.6.113.82-.258.82-.577 0-.285-.01-1.04-.015-2.04-3.338.724-4.042-1.61-4.042-1.61C4.422 18.07 3.633 17.7 3.633 17.7c-1.087-.744.084-.729.084-.729 1.205.084 1.838 1.236 1.838 1.236 1.07 1.835 2.809 1.305 3.495.998.108-.776.417-1.305.76-1.605-2.665-.3-5.466-1.332-5.466-5.93 0-1.31.465-2.38 1.235-3.22-.135-.303-.54-1.523.105-3.176 0 0 1.005-.322 3.3 1.23.96-.267 1.98-.399 3-.405 1.02.006 2.04.138 3 .405 2.28-1.552 3.285-1.23 3.285-1.23.645 1.653.24 2.873.12 3.176.765.84 1.23 1.91 1.23 3.22 0 4.61-2.805 5.625-5.475 5.92.42.36.81 1.096.81 2.22 0 1.606-.015 2.896-.015 3.286 0 .315.21.69.825.57C20.565 22.092 24 17.592 24 12.297c0-6.627-5.373-12-12-12" />
    </svg>
  );
}

export const Navbar = () => {
  const [isMenuOpen, setIsMenuOpen] = useState(false);
  const pathname = usePathname() || "/";
  const lang = langFromPath(pathname);
  const copy = messages[lang].nav;
  const base = lang === "zh" ? "/zh" : "";
  const navHref = (href: string) => (href.startsWith("#") ? `${base || ""}/${href}` : href);
  const menuButton = useRef<HTMLButtonElement>(null);
  const header = useRef<HTMLElement>(null);

  useEffect(() => {
    const node = header.current;
    if (!node) return;
    let frame = 0;
    const update = () => {
      frame = 0;
      const max = document.documentElement.scrollHeight - window.innerHeight;
      const ratio = max > 0 ? Math.min(1, Math.max(0, window.scrollY / max)) : 0;
      node.style.setProperty("--scroll-progress", String(ratio));
    };
    const onScroll = () => {
      if (!frame) frame = requestAnimationFrame(update);
    };
    update();
    window.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
    };
  }, [pathname]);

  useEffect(() => {
    if (!isMenuOpen) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setIsMenuOpen(false);
      menuButton.current?.focus();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [isMenuOpen]);

  useEffect(() => {
    setIsMenuOpen(false);
  }, [pathname]);

  return (
    <header ref={header} className={styles.header}>
      <div className={styles.inner}>
        <Link href={base || "/"} className={styles.brand}>
          <Image src="/pane-logo.png" width={28} height={28} alt="" unoptimized />
          <span className={styles.brandName}>Pane</span>
          <span className={styles.brandMeta}>{copy.brandMeta}</span>
        </Link>

        <nav className={styles.nav} aria-label="Primary">
          {copy.items.map((link) => (
            <Link key={link.label} href={navHref(link.href)} className={styles.navLink}>
              {link.label}
            </Link>
          ))}
        </nav>

        <div className={styles.right}>
          <a href={REPO_URL} target="_blank" rel="noopener noreferrer" aria-label={copy.github} className={styles.iconButton}>
            <GithubMark />
          </a>
          <LangToggle />
          <ThemeToggle />
          <SmartDownload label={copy.download} macLabel={copy.download} className={styles.cta} />
          <button
            ref={menuButton}
            type="button"
            className={styles.menuButton}
            onClick={() => setIsMenuOpen((open) => !open)}
            aria-label={isMenuOpen ? copy.closeMenu : copy.menu}
            aria-expanded={isMenuOpen}
            aria-controls="mobile-navigation"
          >
            <span className={styles.menuIcon} data-open={isMenuOpen} aria-hidden="true">
              <ListIcon size={20} weight="bold" />
              <XIcon size={20} weight="bold" />
            </span>
          </button>
        </div>
      </div>

      <div id="mobile-navigation" className={styles.panel} data-open={isMenuOpen} inert={!isMenuOpen}>
        <nav aria-label="Mobile">
          {copy.items
            .filter((link) => link.href !== "#download")
            .map((link) => (
              <Link key={link.label} href={navHref(link.href)} className={styles.mobileLink} onClick={() => setIsMenuOpen(false)}>
                {link.label}
                <ArrowRightIcon size={18} aria-hidden="true" />
              </Link>
            ))}
          <div className={styles.mobileFooter}>
            <SmartDownload label={copy.download} macLabel={copy.download} />
          </div>
        </nav>
      </div>
      <span className={styles.progress} aria-hidden="true" />
    </header>
  );
};
