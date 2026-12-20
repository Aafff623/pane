import type { ReactNode } from "react";

import Link from "next/link";

export function LegalPage({
  title,
  updated,
  authoritativeLabel,
  authoritativeHref,
  alternate,
  children,
}: {
  title: string;
  updated: string;
  authoritativeLabel: string;
  authoritativeHref: string;
  alternate: { href: string; label: string };
  children: ReactNode;
}) {
  return (
    <article className="container max-w-3xl py-16 md:py-24">
      <p className="folio">Pane / Legal</p>
      <h1 className="mt-4 font-display text-4xl font-normal tracking-[-0.035em] md:text-5xl">{title}</h1>
      <p className="text-muted-foreground mt-3 text-sm">
        {updated} · {authoritativeLabel}{" "}
        <a className="underline underline-offset-4" href={authoritativeHref} target="_blank" rel="noopener noreferrer">
          {authoritativeHref.split("/").pop()}
        </a>{" "}
        ·{" "}
        <Link className="underline underline-offset-4" href={alternate.href}>
          {alternate.label}
        </Link>
      </p>
      <div className="prose mt-10">{children}</div>
    </article>
  );
}
