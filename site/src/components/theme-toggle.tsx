"use client";

import { useEffect, useState } from "react";

import { MoonIcon, SunIcon } from "@phosphor-icons/react";

export function ThemeToggle() {
  const [dark, setDark] = useState(false);

  useEffect(() => {
    setDark(document.documentElement.classList.contains("dark"));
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
      {dark ? <SunIcon size={17} aria-hidden="true" /> : <MoonIcon size={17} aria-hidden="true" />}
    </button>
  );
}
