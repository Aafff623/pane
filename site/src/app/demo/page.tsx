import type { Metadata } from "next";

import { DemoEmbed } from "@/components/blocks/demo-embed";
import { messages } from "@/components/i18n";

const copy = messages.en.demoPage;

const title = "Live demo";
const description = copy.description;

export const metadata: Metadata = {
  title,
  description,
  alternates: { canonical: "https://pane.threetwoa.live/demo/" },
  // The root layout's OpenGraph block is Chinese; a page that overrides only
  // `title` still inherits it. State both shapes so an English page never
  // ships a Chinese share card.
  openGraph: { type: "website", locale: "en_US", url: "https://pane.threetwoa.live/demo/", title, description },
  twitter: { title, description },
};

export default function DemoPage() {
  return (
    <section className="py-14 md:py-20">
      <div className="container max-w-5xl">
        <div className="mx-auto max-w-[760px] text-center">
          <h1 className="font-display text-4xl font-bold tracking-[-0.035em] md:text-5xl">{copy.title}</h1>
          <p className="section-lead mx-auto mt-5 max-w-[640px]">{copy.description}</p>
        </div>
        <div className="mt-12">
          <DemoEmbed lang="en" />
        </div>
      </div>
    </section>
  );
}
