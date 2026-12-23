import { DownloadSection } from "@/components/blocks/download";
import { FAQ } from "@/components/blocks/faq";
import { LocalFirst } from "@/components/blocks/local-first";
import { HeroShowcase } from "@/components/landing/hero-showcase";
import { LandingContainer, LandingEyebrow, LandingSection } from "@/components/landing/landing-primitives";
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
      <section id="product" className="bg-background text-foreground pb-16 pt-12 sm:pt-16 lg:pb-24 lg:pt-20">
        <LandingContainer>
          <div className="mx-auto max-w-[760px] text-center">
            <LandingEyebrow>{copy.hero.meta}</LandingEyebrow>
            <h1 className="text-foreground mt-5 font-display text-[clamp(2.35rem,4.4vw,3.5rem)] font-normal leading-[1.08] tracking-[-.035em]">
              <span className="inline-block whitespace-nowrap">{copy.hero.lead}</span>{lang === "zh" ? "" : " "}<span className="text-muted-foreground inline-block whitespace-nowrap">{copy.hero.finish}</span>
            </h1>
            <p className="text-muted-foreground mx-auto mt-5 max-w-[560px] text-[16px] leading-7">{copy.hero.description}</p>
            <div className="mt-7 flex flex-wrap items-center justify-center gap-3">
              <SmartDownload label={copy.hero.primary} macLabel={copy.hero.macPrimary} className="bg-primary text-primary-foreground rounded-full px-6 py-3 text-sm font-normal transition-colors hover:opacity-85" />
              <Link href={demoHref} className="border-border bg-card text-foreground rounded-full border px-6 py-3 text-sm font-normal transition-colors hover:bg-accent">
                {copy.hero.secondary}
              </Link>
            </div>
            <p className="text-muted-foreground mt-3 font-mono text-[11px] tracking-[0.02em]">
              {lang === "zh" ? "Windows 正式版 · macOS Beta · MIT 开源" : "Windows release · macOS Beta · MIT licensed"}
            </p>
          </div>
          <HeroShowcase lang={lang} />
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
              <h2 className="text-foreground mt-3 max-w-[620px] font-display text-[clamp(2rem,2.8vw,2.5rem)] font-normal leading-[1.05] tracking-[-.03em]">
                {lang === "zh" ? "这不是截图，是真正会响应的 Pane。" : "Not a screenshot. The real Pane front end."}
              </h2>
              <p className="text-muted-foreground mt-4 max-w-[560px] text-[16px] leading-7">
                {lang === "zh" ? "直接操作真实前端：切换标签、周期、账号、设置和外观。数据为固定样本，不会连接你的账号。" : "Open tabs, periods, accounts, settings and themes in the real front end. It runs on fixed sample data and never connects to your accounts."}
              </p>
              <Link href={demoHref} className="text-foreground mt-6 inline-flex items-center gap-2 text-sm font-normal underline decoration-border underline-offset-4 hover:decoration-foreground">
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
