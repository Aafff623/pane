import type { Metadata } from "next";

import { DemoEmbed } from "@/components/blocks/demo-embed";
import { DocumentLang } from "@/components/document-lang";
import { messages } from "@/components/i18n";

const copy = messages.zh.demoPage;

const title = "在线演示";
const description = copy.description;

export const metadata: Metadata = {
  title,
  description,
  alternates: { canonical: "https://pane.threetwoa.live/zh/demo/" },
  openGraph: { type: "website", locale: "zh_CN", url: "https://pane.threetwoa.live/zh/demo/", title, description },
  twitter: { title, description },
};

export default function DemoPage() {
  return (
    <section className="py-14 md:py-20">
      <DocumentLang lang="zh" />
      <div className="container max-w-5xl">
        <div className="mx-auto max-w-[760px] text-center">
          <h1 className="font-display text-4xl font-bold tracking-[-0.035em] md:text-5xl">{copy.title}</h1>
          <p className="section-lead mx-auto mt-5 max-w-[640px]">{copy.description}</p>
        </div>
        <div className="mt-12">
          <DemoEmbed lang="zh" />
        </div>
      </div>
    </section>
  );
}
