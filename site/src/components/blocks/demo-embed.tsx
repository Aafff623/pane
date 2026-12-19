import { messages, type Lang } from "@/components/i18n";
import { PaneDemoFrame } from "@/components/pane-demo-frame";

export function DemoEmbed({ lang }: { lang: Lang }) {
  const copy = messages[lang].demoPage;
  const src = `/pane-demo/index.html?lang=${lang}`;

  return (
    <div className="border-border bg-card overflow-hidden rounded-xl border">
      <div className="border-border flex flex-wrap items-center justify-between gap-3 border-b px-4 py-3">
        <span className="text-muted-foreground font-mono inline-flex items-center gap-2 text-[11px] tracking-wide uppercase">
          <i className="bg-signal inline-block size-1.5" aria-hidden="true" />
          {copy.note}
        </span>
        <a
          href={src}
          target="_blank"
          rel="noopener noreferrer"
          className="text-foreground hover:text-primary text-xs font-medium underline underline-offset-4 transition-colors"
        >
          {copy.open}
        </a>
      </div>
      <div className="bg-muted/50 flex justify-center px-4 py-8 sm:py-12">
        {/* A fixed height only shows the top of the panel; the frame scrolls
            internally, so give phones nearly the whole viewport and cap it on
            desktop where the panel's own scroll area takes over. */}
        <PaneDemoFrame
          lang={lang}
          title={copy.frameTitle}
          className="h-[min(680px,calc(100dvh-13rem))] min-h-[420px] w-full max-w-[460px] overflow-hidden rounded-lg ring-1 ring-foreground/10"
        />
      </div>
    </div>
  );
}
