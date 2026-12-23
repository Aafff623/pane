import type { ComponentProps, ReactNode } from "react";

import { cn } from "@/lib/utils";

export function LandingContainer({ className, ...props }: ComponentProps<"div">) {
  return <div className={cn("mx-auto w-full max-w-[1400px] px-5 sm:px-8 lg:px-14", className)} {...props} />;
}

export function LandingSection({ className, ...props }: ComponentProps<"section">) {
  return <section className={cn("border-border bg-background text-foreground border-t py-20 lg:py-28", className)} {...props} />;
}

export function LandingEyebrow({ children }: { children: ReactNode }) {
  return <p className="font-mono text-[11px] uppercase tracking-[.12em] text-muted-foreground">{children}</p>;
}
