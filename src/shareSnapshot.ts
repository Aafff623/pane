// Offscreen card rasterizer shared by provider-card snapshots and the themed
// usage report export (#106). Collects page CSS with animations frozen, measures
// the element offscreen, wraps it in an SVG image document (self-contained CSS,
// inline data-URI assets), then draws it onto a 2x canvas.
import paneIcon from "./assets/pane-icon.png?inline";

export interface SnapshotOptions {
  /// Frame padding around the card (default 20).
  pad?: number;
  /// Include the logo + tagline footer row (default true).
  foot?: boolean;
  /// Raster scale; 2 = 2x PNG (default 2).
  scale?: number;
  /// Outer frame background; defaults to the live app background token.
  background?: string;
  footColor?: string;
  /// Extra CSS appended after the collected page CSS (e.g. embedded @font-face).
  extraCss?: string;
  tagline?: string;
  colorPalette?: string;
}

function escapeXml(text: string): string {
  return text.replace(/[&<>"']/g, (char) => {
    const map: Record<string, string> = {
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    };
    return map[char];
  });
}

export async function renderSnapshot(
  el: HTMLElement,
  W: number,
  opts: SnapshotOptions = {},
): Promise<string> {
  await document.fonts.ready;
  const S = opts.scale ?? 2;
  const PAD = opts.pad ?? 20;
  const showFoot = opts.foot !== false;
  const FOOT = showFoot ? 30 : 0;

  let css = "";
  const appendRules = (rules: CSSRuleList) => {
    for (const rule of Array.from(rules)) {
      // SVG image dimensions include the 2x export scale; media queries
      // must retain the live window's layout rather than reflow at 2x width.
      if (rule instanceof CSSMediaRule) {
        if (matchMedia(rule.conditionText).matches) appendRules(rule.cssRules);
      } else css += rule.cssText + "\n";
    }
  };
  // Installed packs inject their whole (self-contained) stylesheet, artwork
  // included. A snapshot only needs the pack it was taken under; carrying the
  // others would bloat the SVG data URL by megabytes for no visible effect.
  for (const sheet of Array.from(document.styleSheets)) {
    try {
      appendRules(sheet.cssRules);
    } catch {
      // Inaccessible sheet (shouldn't happen — all styles are bundled).
    }
  }
  // Static rasterization renders CSS animations at time zero, which for
  // the entrance animations means an invisible card. Freeze final state.
  // The body's inherited text styles are re-declared on the wrapper since
  // the snapshot document has no <body>.
  const bodyStyle = getComputedStyle(document.body);
  const footColor = opts.footColor ?? "var(--muted-foreground)";
  css +=
    "*{animation:none!important;transition:none!important}" +
    "#snap-root .share-btn{display:none!important}" +
    `#snap-foot{display:flex;align-items:center;justify-content:center;gap:6px;` +
    `height:${FOOT}px;color:${footColor};font-size:12px}` +
    "#snap-foot img{width:16px;height:16px;border-radius:4px}";
  if (opts.extraCss) css += opts.extraCss + "\n";

  el.style.margin = "0";
  el.style.width = `${W}px`;
  el.style.boxSizing = "border-box";

  // The curated clone is shorter than the on-screen card (chrome removed),
  // so measure IT — briefly attached offscreen — instead of sizing the
  // canvas from the original and leaving dead space.
  el.style.position = "fixed";
  el.style.left = "-99999px";
  el.style.top = "0";
  document.body.appendChild(el);
  // scrollHeight catches content that overflows the measured box (narrow
  // cards wrap more, and a clipped tagline in the saved PNG is unfixable
  // afterwards). The extra 12px is breathing room for the footer row.
  const H = Math.ceil(Math.max(el.getBoundingClientRect().height, el.scrollHeight));
  el.remove();
  el.style.position = "";
  el.style.left = "";
  el.style.top = "";
  const W2 = W + PAD * 2;
  const H2 = H + PAD * 2 + FOOT + (showFoot ? 12 : 0);
  const background = opts.background ?? "var(--background)";
  css +=
    `#snap-root{font-family:${bodyStyle.fontFamily};font-size:${bodyStyle.fontSize};` +
    `color:${bodyStyle.color};letter-spacing:${bodyStyle.letterSpacing};` +
    `background:${background};padding:${PAD}px;box-sizing:border-box;` +
    `width:${W2}px;height:${H2}px}`;

  // data-theme / data-density live on <html>; :root of the snapshot
  // document is the <svg>, so the attributes are mirrored there for the
  // :root[data-…] rules to keep matching.
  const root = document.documentElement;
  const svgMarkup =
    `<svg xmlns="http://www.w3.org/2000/svg" width="${W2 * S}" height="${H2 * S}" ` +
    `viewBox="0 0 ${W2} ${H2}" data-theme="${root.dataset.theme ?? ""}" ` +
    `data-density="${root.dataset.density ?? ""}" data-color-palette="${opts.colorPalette ?? ""}" ` +
    `style="${escapeXml(root.style.cssText)}">` +
    // CDATA so CSS containing XML-special characters (`<`, `&` — e.g. in
    // a content: string) can never malform the snapshot document. A
    // literal "]]>" inside CSS would end the section early, so split it.
    // An SVG-namespace style is parsed as CSS in an SVG image document;
    // XHTML style + CDATA inside foreignObject loses theme rules in Chromium.
    `<style xmlns="http://www.w3.org/2000/svg"><![CDATA[${css.split("]]>").join("]]]]><![CDATA[>")}]]></style>` +
    `<foreignObject width="${W2}" height="${H2}">` +
    `<div xmlns="http://www.w3.org/1999/xhtml" id="snap-root">` +
    new XMLSerializer().serializeToString(el) +
    (showFoot
      ? `<div id="snap-foot"><img src="${paneIcon}" alt="" /><span>${escapeXml(opts.tagline ?? "")}</span></div>`
      : "") +
    `</div></foreignObject></svg>`;

  const img = new Image();
  img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svgMarkup)}`;
  await img.decode();

  const canvas = document.createElement("canvas");
  canvas.width = W2 * S;
  canvas.height = H2 * S;
  const ctx = canvas.getContext("2d")!;
  ctx.drawImage(img, 0, 0);

  return canvas.toDataURL("image/png");
}

const pixelFontLoads = new Map<string, Promise<void>>();

/// Register the embedded pixel font in the live document so offscreen
/// measurement lays text out with the same metrics the snapshot uses.
export async function ensurePixelFontLoaded(dataUrl: string, family = "Pane Pixel CJK"): Promise<void> {
  let pending = pixelFontLoads.get(dataUrl);
  if (!pending) {
    pending = (async () => {
      try {
        const face = new FontFace(family, `url(${dataUrl})`);
        await face.load();
        document.fonts.add(face);
      } catch {
        // The card falls back to the monospace stack if decoding fails.
      }
    })();
    pixelFontLoads.set(dataUrl, pending);
  }
  await pending;
}

/// @font-face rule with the font inlined as a data URI so the exported SVG/PNG
/// stays self-contained.
export function pixelFontFaceCss(dataUrl: string, family = "Pane Pixel CJK"): string {
  return `@font-face{font-family:"${family}";src:url("${dataUrl}") format("woff2");font-display:block}`;
}
