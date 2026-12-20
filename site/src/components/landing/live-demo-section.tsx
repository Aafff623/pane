import { LiveQuotaDemo } from "./live-quota-demo";
import { LandingContainer, LandingEyebrow, LandingSection } from "./landing-primitives";

import { messages, type Lang } from "@/components/i18n";

export function LiveDemoSection({ lang }: { lang: Lang }) {
  const copy = messages[lang].liveDemo;
  return (
    <LandingSection id="product" className="border-t-0 pt-8 lg:pt-10">
      <LandingContainer>
        <div className="max-w-[640px]">
          <LandingEyebrow>{copy.eyebrow}</LandingEyebrow>
          <h2 className="mt-3 font-display text-4xl font-semibold tracking-[-.045em] text-[#17191d] sm:text-5xl">{copy.title}</h2>
          <p className="mt-4 max-w-[560px] text-[16px] leading-7 text-[#646761]">{copy.description}</p>
        </div>
        <div className="mt-10">
          <LiveQuotaDemo />
        </div>
      </LandingContainer>
    </LandingSection>
  );
}
