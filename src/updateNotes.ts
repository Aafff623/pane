export type UpdateNotes = {
  featured: string[];
  more: string[];
};

/// Release bodies are composed from CHANGELOG.md plus a download table. Pick
/// the bullet items (folding wrapped continuation lines) and fall back to
/// plain paragraphs for older paragraph-only bodies. Markdown emphasis is
/// left intact for the caller's inline renderer.
export function parseUpdateNotes(
  markdown: string | null | undefined,
  featuredCount = 3,
): UpdateNotes {
  const body = (markdown ?? "").replace(/\r\n?/g, "\n").trim();
  if (!body) return { featured: [], more: [] };

  const items: string[] = [];
  const paragraphs: string[] = [];
  let bullet = -1;
  let paragraph = "";
  let inFence = false;
  const flushParagraph = () => {
    if (paragraph) paragraphs.push(paragraph);
    paragraph = "";
  };

  for (const raw of body.split("\n")) {
    const line = raw.replace(/\s+$/, "");
    const trimmed = line.trim();
    if (trimmed.startsWith("```")) {
      inFence = !inFence;
      bullet = -1;
      flushParagraph();
      continue;
    }
    if (inFence) continue;
    if (!trimmed) {
      bullet = -1;
      flushParagraph();
      continue;
    }
    if (
      trimmed.startsWith("|") ||
      /^#{1,6}\s/.test(trimmed) ||
      /^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)
    ) {
      bullet = -1;
      flushParagraph();
      continue;
    }
    const match = trimmed.match(/^[-*+]\s+(.+)$/);
    if (match) {
      flushParagraph();
      items.push(match[1].trim());
      bullet = items.length - 1;
      continue;
    }
    if (/^\s+\S/.test(line) && bullet >= 0) {
      items[bullet] += ` ${trimmed}`;
      continue;
    }
    bullet = -1;
    paragraph = paragraph ? `${paragraph} ${trimmed}` : trimmed;
  }
  flushParagraph();

  const picked = items.length ? items : paragraphs;
  const count = Math.max(0, Math.floor(featuredCount));
  return {
    featured: picked.slice(0, count),
    more: picked.slice(count),
  };
}
