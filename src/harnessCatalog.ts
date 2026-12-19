import aionuiIcon from "./assets/harnesses/aionui.svg?raw";
import ampIcon from "./assets/harnesses/amp.svg?raw";
import antigravityIcon from "./assets/harnesses/antigravity.svg?raw";
import cherryStudioIcon from "./assets/harnesses/cherry-studio.svg?raw";
import claudeCodeIcon from "./assets/harnesses/claude-code.svg?raw";
import clineIcon from "./assets/harnesses/cline.svg?raw";
import codebuddyIcon from "./assets/harnesses/codebuddy.svg?raw";
import codexIcon from "./assets/harnesses/codex.svg?raw";
import copilotIcon from "./assets/harnesses/copilot.svg?raw";
import crushIcon from "./assets/harnesses/crush.png?inline";
import curlIcon from "./assets/harnesses/curl.svg?raw";
import cursorIcon from "./assets/harnesses/cursor.svg?raw";
import devinIcon from "./assets/harnesses/devin.svg?raw";
import dshIcon from "./assets/harnesses/dsh.svg?raw";
import factoryIcon from "./assets/harnesses/factory.svg?raw";
import geminiCliIcon from "./assets/harnesses/gemini-cli.svg?raw";
import gooseIcon from "./assets/harnesses/goose.svg?raw";
import grokIcon from "./assets/harnesses/grok.svg?raw";
import hermesIcon from "./assets/harnesses/hermes.svg?raw";
import kiloIcon from "./assets/harnesses/kilo.svg?raw";
import kimiIcon from "./assets/harnesses/kimi.svg?raw";
import lobehubIcon from "./assets/harnesses/lobehub.svg?raw";
import magpieIcon from "./assets/harnesses/magpie.svg?raw";
import ompIcon from "./assets/harnesses/omp.svg?raw";
import openchamberIcon from "./assets/harnesses/openchamber.svg?raw";
import openclawIcon from "./assets/harnesses/openclaw.svg?raw";
import opencodeIcon from "./assets/harnesses/opencode.svg?raw";
import piIcon from "./assets/harnesses/pi.svg?raw";
import qoderIcon from "./assets/harnesses/qoder.svg?raw";
import qwenIcon from "./assets/harnesses/qwen.svg?raw";
import rooIcon from "./assets/harnesses/roo.svg?raw";
import traeIcon from "./assets/harnesses/trae.svg?raw";
import warpIcon from "./assets/harnesses/warp.svg?raw";
import windsurfIcon from "./assets/harnesses/windsurf.svg?raw";
import workbuddyIcon from "./assets/harnesses/workbuddy.svg?raw";
import zcodeIcon from "./assets/harnesses/zcode.png?inline";
import zedIcon from "./assets/harnesses/zed.svg?raw";
import { allHarnesses, harnessName, resolveHarness } from "./harnessNames.ts";

export interface HarnessChoice {
  id: string;
  name: string;
}

const ICONS: Readonly<Record<string, string>> = {
  aionui: aionuiIcon,
  amp: ampIcon,
  antigravity: antigravityIcon,
  "cherry-studio": cherryStudioIcon,
  claude: claudeCodeIcon,
  cline: clineIcon,
  codebuddy: codebuddyIcon,
  codex: codexIcon,
  copilot: copilotIcon,
  crush: crushIcon,
  curl: curlIcon,
  cursor: cursorIcon,
  devin: devinIcon,
  dsh: dshIcon,
  factory: factoryIcon,
  gemini: geminiCliIcon,
  goose: gooseIcon,
  grok: grokIcon,
  hermes: hermesIcon,
  kilo: kiloIcon,
  kimi: kimiIcon,
  lobehub: lobehubIcon,
  magpie: magpieIcon,
  omp: ompIcon,
  openchamber: openchamberIcon,
  openclaw: openclawIcon,
  opencode: opencodeIcon,
  pi: piIcon,
  qoder: qoderIcon,
  qwen: qwenIcon,
  roo: rooIcon,
  trae: traeIcon,
  warp: warpIcon,
  windsurf: windsurfIcon,
  workbuddy: workbuddyIcon,
  zcode: zcodeIcon,
  zed: zedIcon,
};

const escapeHtml = (text: string) => text.replace(/[&<>"']/g, (character) => ({
  "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;",
})[character]!);

export function harnessChoices(observedAgents: readonly string[]): HarnessChoice[] {
  const choices: HarnessChoice[] = allHarnesses().map(({ id, name }) => ({ id, name }));
  const seen = new Set(choices.map((choice) => choice.id));
  for (const agent of observedAgents) {
    const identity = resolveHarness(agent);
    if (identity.matched || !identity.id || seen.has(identity.id)) continue;
    choices.push({ id: identity.id, name: identity.name });
    seen.add(identity.id);
  }
  return choices;
}

export function harnessIconHtml(agent: string): string {
  const id = resolveHarness(agent).id;
  const visual = ICONS[id];
  if (visual) {
    const content = visual.trimStart().startsWith("<svg")
      ? visual
      : `<img src="${visual}" alt="" width="16" height="16">`;
    return `<span class="mp-harness-icon" aria-hidden="true">${content}</span>`;
  }
  const letter = harnessName(agent).replace(/[^A-Za-z0-9\u4e00-\u9fff]/g, "").slice(0, 1).toUpperCase() || "?";
  return `<span class="mp-harness-icon mp-harness-icon-fallback" aria-hidden="true">${escapeHtml(letter)}</span>`;
}
