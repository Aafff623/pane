import { DownloadSection } from "@/components/blocks/download";
import { FAQ } from "@/components/blocks/faq";
import { LocalFirst } from "@/components/blocks/local-first";
import { LandingContainer, LandingEyebrow, LandingSection } from "@/components/landing/landing-primitives";
import { LiveDemoSection } from "@/components/landing/live-demo-section";
import { CtaBand, FeatureGrid, HarnessGrid, ProviderMarquee, UpdatesSection } from "@/components/landing/landing-sections";
import { messages, type Lang } from "@/components/i18n";
import { SmartDownload } from "@/components/smart-download";
import Link from "next/link";

export function HomePage({ lang }: { lang: Lang }) {
  const copy = messages[lang];
  const demoHref = lang === "zh" ? "/zh/demo/" : "/demo/";
  return (
    <>
      <section className="bg-[#f7f7f5] pb-20 pt-14 sm:pt-20 lg:pb-28 lg:pt-24">
        <LandingContainer>
          <LandingEyebrow>{copy.hero.meta}</LandingEyebrow>
          <h1 className="mt-5 max-w-[980px] font-display text-[clamp(3.2rem,8vw,7.4rem)] font-semibold leading-[.92] tracking-[-.07em] text-[#17191d]">
            {copy.hero.lead} <span className="text-[#69706c]">{copy.hero.finish}</span>
          </h1>
          <div className="mt-7 flex max-w-[720px] flex-wrap items-end justify-between gap-7">
            <p className="max-w-[570px] text-[17px] leading-7 text-[#646761]">{copy.hero.description}</p>
            <div className="flex flex-wrap gap-2.5">
              <SmartDownload label={copy.hero.primary} macLabel={copy.hero.macPrimary} className="rounded-full bg-[#17191d] px-5 py-3 text-sm font-medium text-white transition-colors hover:bg-[#353734]" />
              <Link href={demoHref} className="rounded-full border border-[#c9cac4] px-5 py-3 text-sm font-medium text-[#17191d] transition-colors hover:bg-white">
                {copy.hero.secondary}
              </Link>
            </div>
          </div>
        </LandingContainer>
      </section>
      <LiveDemoSection lang={lang} />
      <ProviderMarquee lang={lang} />
      <FeatureGrid lang={lang} />
      <HarnessGrid lang={lang} />
      <LandingSection>
        <LandingContainer>
          <LandingEyebrow>03 / Product</LandingEyebrow>
          <h2 className="mt-3 max-w-[700px] font-display text-4xl font-semibold tracking-[-.045em] text-[#17191d] sm:text-5xl">
            {lang === "zh" ? "不是一张总览图，而是一套持续更新的读数。" : "Not a screenshot. A reading that keeps changing."}
          </h2>
          <p className="mt-4 max-w-[560px] text-[16px] leading-7 text-[#646761]">
            {lang === "zh" ? "额度、账户池、模型花费和路由状态来自同一套 Pane 产品界面。打开完整 Demo，直接操作真实前端。" : "Quotas, account pools, model spend and routing activity come from the same Pane product surface. Open the full demo and interact with the real front end."}
          </p>
          <div className="mt-10 overflow-hidden rounded-2xl border border-[#d8d8d2] bg-[#ecece8] p-2 sm:p-4">
            <iframe className="h-[680px] w-full rounded-xl border border-[#d1d2cc] bg-[#f7f7f5]" src={`/pane-demo/index.html?theme=light&lang=${lang}`} title={lang === "zh" ? "Pane 完整产品演示" : "Pane full product demo"} loading="lazy" />
          </div>
        </LandingContainer>
      </LandingSection>
      <LocalFirst lang={lang} />
      <DownloadSection lang={lang} />
      <UpdatesSection lang={lang} />
      <FAQ lang={lang} />
      <CtaBand lang={lang} />
    </>
  );
}
