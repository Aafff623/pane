import Image from "next/image";

import styles from "./sources-ledger.module.css";

import { messages, type Lang } from "@/components/i18n";
import { SITE_FACTS } from "@/content/facts";


const PROVIDERS = [
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["cursor", "Cursor"],
  ["windsurf", "Windsurf"],
  ["copilot", "GitHub Copilot"],
  ["antigravity", "Antigravity"],
  ["qodercn", "Qoder CN"],
  ["kiro", "Kiro"],
  ["zed", "Zed"],
  ["opencode", "OpenCode"],
  ["clinepass", "ClinePass"],
  ["codebuddy", "CodeBuddy"],
  ["workbuddy", "WorkBuddy"],
  ["trae", "Trae"],
  ["kimi", "Kimi"],
  ["zai", "Z.ai"],
  ["minimax", "MiniMax"],
  ["deepseek", "DeepSeek"],
  ["openrouter", "OpenRouter"],
  ["grok", "Grok"],
  ["amp", "Amp"],
  ["mistral", "Mistral"],
  ["qwen", "Qwen"],
  ["hermes", "Hermes"],
  ["bibigpt", "BibiGPT"],
  ["perplexity", "Perplexity"],
  ["firecrawl", "Firecrawl"],
  ["tavily", "Tavily"],
] as const;

export function SourcesLedger({ lang = "en" }: { lang?: Lang }) {
  const copy = messages[lang].sources;
  const providersDoc = `${SITE_FACTS.repo}/blob/main/docs/providers.md`;

  return (
    <section className={styles.section} aria-labelledby="sources-title">
      <div className="container">
        <div className={styles.head}>
          <div>
            <p className="folio">{copy.folio}</p>
            <h2 id="sources-title" className={styles.title}>
              {copy.title}
            </h2>
          </div>
          <p className={styles.desc}>{copy.description}</p>
        </div>

        <ul className={styles.grid}>
          {PROVIDERS.map(([logo, name], index) => (
            <li key={logo} className={`${styles.cell} ${index >= 8 ? styles.extra : ""}`}>
              <Image src={`/logos/providers/${logo}.svg`} alt="" width={18} height={18} />
              <span>{name}</span>
            </li>
          ))}
          <li className={styles.moreCell}>
            <span>{copy.more}</span>
            <a href={providersDoc} target="_blank" rel="noopener noreferrer" aria-label={copy.all}>
              ↗
            </a>
          </li>
        </ul>

        <a href={providersDoc} target="_blank" rel="noopener noreferrer" className={styles.all}>
          {copy.all}
          <span aria-hidden="true">↗</span>
        </a>
      </div>
    </section>
  );
}
