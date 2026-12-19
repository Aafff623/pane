import { Capabilities } from "@/components/blocks/capabilities";
import { DownloadSection } from "@/components/blocks/download";
import { FAQ } from "@/components/blocks/faq";
import { Hero } from "@/components/blocks/hero";
import { LocalFirst } from "@/components/blocks/local-first";
import { PanelShowcase } from "@/components/blocks/panel-showcase";
import { SourcesLedger } from "@/components/blocks/sources-ledger";
import type { Lang } from "@/components/i18n";

export function HomePage({ lang }: { lang: Lang }) {
  return (
    <>
      <Hero lang={lang} />
      <SourcesLedger lang={lang} />
      <PanelShowcase lang={lang} />
      <Capabilities lang={lang} />
      <LocalFirst lang={lang} />
      <DownloadSection lang={lang} />
      <FAQ lang={lang} />
    </>
  );
}
