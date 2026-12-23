"use client";

import { useEffect, useState } from "react";

import { MoonIcon, SunIcon } from "@phosphor-icons/react";

export function ThemeToggle() {
  const [dark, setDark] = useState(false);

  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const sync = () => {
      let saved;
      try { saved = localStorage.getItem("pane-theme"); } catch {}
      const next = saved === "dark" || (saved !== "light" && media.matches);
      document.documentElement.classList.toggle("dark",next);
      document.documentElement.style.colorScheme = next ? "dark" : "light";
      setDark(next);
    };
    sync();
    media.addEventListener("change",sync);
    return () => media.removeEventListener("change",sync);
  }, []);

  const toggle = () => {
    const next = !document.documentElement.classList.contains("dark");
    document.documentElement.classList.toggle("dark", next);
    document.documentElement.style.colorScheme = next ? "dark" : "light";
    try {
      localStorage.setItem("pane-theme", next ? "dark" : "light");
    } catch {}
    setDark(next);
  };

  return (
    <button
      type="button"
      onClick={toggle}
      aria-label={dark ? "切换为浅色" : "切换为深色"}
      aria-pressed={dark}
      title={dark ? "Light theme" : "Dark theme"}
      className="text-foreground hover:bg-accent inline-flex size-9 items-center justify-center rounded-lg transition-colors"
    >
      <SunIcon className="absolute scale-50 -rotate-90 opacity-0 motion-safe:transition-all motion-safe:duration-300 dark:scale-100 dark:rotate-0 dark:opacity-100" size={17} aria-hidden="true" />
      <MoonIcon className="absolute motion-safe:transition-all motion-safe:duration-300 dark:scale-50 dark:rotate-90 dark:opacity-0" size={17} aria-hidden="true" />
    </button>
  );
}
