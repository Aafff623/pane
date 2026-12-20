import { DownloadSection } from "@/components/blocks/download";
import { FAQ } from "@/components/blocks/faq";
import { LocalFirst } from "@/components/blocks/local-first";
import { LandingContainer, LandingEyebrow, LandingSection } from "@/components/landing/landing-primitives";
import { LiveQuotaDemo } from "@/components/landing/live-quota-demo";
import { CtaBand, FeatureGrid, HarnessGrid, ProviderMarquee, UpdatesSection } from "@/components/landing/landing-sections";
import { messages, type Lang } from "@/components/i18n";
import { PaneDemoFrame } from "@/components/pane-demo-frame";
import { SmartDownload } from "@/components/smart-download";
import Link from "next/link";

export function HomePage({ lang }: { lang: Lang }) {
  const copy = messages[lang];
  const demoHref = lang === "zh" ? "/zh/demo/" : "/demo/";
  return (
    <>
      <section className="bg-[#f7f7f5] pb-16 pt-10 sm:pt-14 lg:pb-24 lg:pt-16">
        <LandingContainer>
          <LandingEyebrow>{copy.hero.meta}</LandingEyebrow>
          <h1 className="mt-4 max-w-[820px] font-display text-[clamp(2.25rem,3.2vw,2.5rem)] font-normal leading-[1.05] tracking-[-.03em] text-[#17191d]">
            {copy.hero.lead}{lang === "zh" ? "" : " "}<span className="text-[#69706c]">{copy.hero.finish}</span>
          </h1>
          <div className="mt-5 flex max-w-[900px] flex-wrap items-end justify-between gap-7">
            <p className="max-w-[560px] text-[16px] leading-7 text-[#646761]">{copy.hero.description}</p>
            <div className="flex flex-wrap gap-2.5">
              <SmartDownload label={copy.hero.primary} macLabel={copy.hero.macPrimary} className="rounded-full bg-[#17191d] px-5 py-3 text-sm font-normal text-white transition-colors hover:bg-[#353734]" />
              <Link href={demoHref} className="rounded-full border border-[#c9cac4] px-5 py-3 text-sm font-normal text-[#17191d] transition-colors hover:bg-white">
                {copy.hero.secondary}
              </Link>
            </div>
          </div>
          <div className="mt-10"><LiveQuotaDemo lang={lang} /></div>
        </LandingContainer>
      </section>
      <ProviderMarquee lang={lang} />
      <FeatureGrid lang={lang} />
      <HarnessGrid lang={lang} />
      <LandingSection id="demo" className="py-16 lg:py-20">
        <LandingContainer>
          <div className="grid items-start gap-10 lg:grid-cols-[minmax(0,1fr)_460px] lg:gap-16">
            <div>
              <LandingEyebrow>04 / Live front end</LandingEyebrow>
              <h2 className="mt-3 max-w-[620px] font-display text-[clamp(2rem,2.8vw,2.5rem)] font-normal leading-[1.05] tracking-[-.03em] text-[#17191d]">
                {lang === "zh" ? "这不是截图，是真正会响应的 Pane。" : "Not a screenshot. The real Pane front end."}
              </h2>
              <p className="mt-4 max-w-[560px] text-[16px] leading-7 text-[#646761]">
                {lang === "zh" ? "直接操作真实前端：切换标签、周期、账号、设置和外观。数据为固定样本，不会连接你的账号。" : "Open tabs, periods, accounts, settings and themes in the real front end. It runs on fixed sample data and never connects to your accounts."}
              </p>
              <Link href={demoHref} className="mt-6 inline-flex items-center gap-2 text-sm font-normal text-[#17191d] underline decoration-[#b7b9b2] underline-offset-4 hover:decoration-[#17191d]">
                {lang === "zh" ? "打开完整页面" : "Open the full demo"} ↗
              </Link>
            </div>
            <div className="overflow-hidden rounded-2xl border border-[#d5d6d0] bg-[#111214] p-2 shadow-[0_20px_50px_rgb(0_0_0_/_0.12)]">
              <PaneDemoFrame lang={lang} theme="dark" title={lang === "zh" ? "Pane 真实前端演示" : "Pane live front end demo"} className="h-[640px] w-full rounded-xl border-0 bg-[#111214]" />
            </div>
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
