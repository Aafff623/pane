"use client";

import { useEffect, useState } from "react";

import { DownloadSimpleIcon } from "@phosphor-icons/react";

import { SITE_FACTS } from "@/content/facts";
import { cn } from "@/lib/utils";

type Props = {
  label: string;
  macLabel?: string;
  className?: string;
};

type Target = { label: string; href: string; external: boolean };

function detectOS() {
  const ua = navigator.userAgent;
  if (/Windows/i.test(ua)) return "windows";
  if (/Mac OS X|Macintosh/i.test(ua)) return "macos";
  if (/Linux|X11/i.test(ua)) return "linux";
  return "other";
}

export function SmartDownload({ label, macLabel, className }: Props) {
  const [target, setTarget] = useState<Target>({ label, href: "/download/windows", external: false });

  useEffect(() => {
    let alive = true;
    (async () => {
      const os = detectOS();
      if (os === "windows") {
        try {
          const res = await fetch("/api/latest", { headers: { Accept: "application/json" } });
          if (res.ok) {
            const data = await res.json();
            if (data?.windowsHold) {
              const zh = /^zh/i.test(document.documentElement.lang);
              if (alive) {
                setTarget({
                  label: zh ? "Windows 下载暂停" : "Windows download paused",
                  href: data.url ?? SITE_FACTS.releases,
                  external: true,
                });
              }
            }
          }
        } catch {}
        return;
      }
      if (os === "macos") {
        let href = SITE_FACTS.releases;
        if (alive) setTarget({ label: macLabel ?? label, href, external: true });
        try {
          const res = await fetch("/api/latest", { headers: { Accept: "application/json" } });
          if (res.ok) {
            const data = await res.json();
            const dmgs = (data?.assets ?? []).filter((a: { name?: string }) => /\.dmg$/i.test(a.name ?? ""));
            const pick = dmgs.find((a: { name: string }) => /arm64|aarch64/i.test(a.name)) ?? dmgs[0];
            if (pick?.url) href = pick.url;
          }
        } catch {}
        if (alive) setTarget({ label: macLabel ?? label, href, external: true });
        return;
      }
      if (os === "linux") {
        if (alive) setTarget({ label: "Linux", href: SITE_FACTS.releases, external: true });
      }
    })();
    return () => {
      alive = false;
    };
  }, [label, macLabel]);

  return (
    <a
      href={target.href}
      {...(target.external ? { target: "_blank", rel: "noopener noreferrer" } : {})}
      data-slot="button"
      className={cn(
        "inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-full text-[15px] leading-6 font-semibold transition-[background-color,color,box-shadow,transform] duration-200 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background focus-visible:outline-none [&_svg]:size-[18px] [&_svg]:shrink-0",
        className,
      )}
    >
      <span data-button-content className="inline-flex items-center justify-center gap-2">
        <DownloadSimpleIcon weight="bold" aria-hidden="true" />
        {target.label}
      </span>
    </a>
  );
}
