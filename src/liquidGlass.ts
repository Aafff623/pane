/// Liquid-glass lens (prasen.dev original). A rounded-rect signed-distance
/// field drives the displacement map, so refraction is concentrated at the
/// rim while the center stays optically flat — like iOS Liquid Glass.
///
/// `lensField` is the pure part: RGBA bytes for a width×height displacement
/// map. `generateLensMap` only encodes those bytes through a canvas, and
/// `applyGlass` owns the one-time DOM wiring.

/// RGBA displacement map. The center stays neutral (128, 128, 128); the rim
/// bends red/green toward the edge, and alpha is always opaque.
export function lensField(width: number, height: number): Uint8ClampedArray {
  const data = new Uint8ClampedArray(width * height * 4);
  const cx = width / 2;
  const cy = height / 2;
  const radius = Math.min(width, height) / 2;
  const halfW = Math.max(width / 2 - radius, 0);
  const halfH = Math.max(height / 2 - radius, 0);
  const rim = 1.1 * radius; // bend zone width, measured inward from the edge
  let i = 0;
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const ax = x + 0.5 - cx;
      const ay = y + 0.5 - cy;
      const px = Math.abs(ax) - halfW;
      const py = Math.abs(ay) - halfH;
      const sdf =
        Math.min(Math.max(px, py), 0) + Math.hypot(Math.max(px, 0), Math.max(py, 0)) - radius;
      let g = 0;
      if (sdf > -rim) {
        const e = Math.min(Math.max(1 + sdf / rim, 0), 1);
        g = e * e * (3 - 2 * e); // smoothstep toward the edge
      }
      data[i++] = Math.round(128 + (ax / (width / 2)) * g * 110);
      data[i++] = Math.round(128 + (ay / (height / 2)) * g * 110);
      data[i++] = 128;
      data[i++] = 255;
    }
  }
  return data;
}

export function generateLensMap(width: number, height: number): string | null {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  const image = ctx.createImageData(width, height);
  image.data.set(lensField(width, height));
  ctx.putImageData(image, 0, 0);
  return canvas.toDataURL();
}

export function applyLens(el: HTMLElement | null, filterId: string, imgId: string): void {
  if (!el) return;
  const w = 4 * Math.round(el.offsetWidth / 4);
  const h = 4 * Math.round(el.offsetHeight / 4);
  if (w < 8 || h < 8) return;
  const filter = document.getElementById(filterId);
  const img = document.getElementById(imgId);
  const map = generateLensMap(w, h);
  if (!filter || !img || !map) return;
  filter.setAttribute("width", String(w));
  filter.setAttribute("height", String(h));
  img.setAttribute("width", String(w));
  img.setAttribute("height", String(h));
  img.setAttribute("href", map);
  const f = `url(#${filterId}) blur(2px) saturate(1.8) brightness(1.04)`;
  el.style.backdropFilter = f;
  (el.style as unknown as Record<string, string>).webkitBackdropFilter = f;
}

let lensReady = false;

function initLiquidLens(enabled: boolean): void {
  if (!enabled || lensReady) return;
  lensReady = true;
  const surfaces: [string, string, HTMLElement | null][] = [
    // The provider rail is intentionally solid; keep the lens only on the
    // footer surface where the glass treatment remains useful.
    ["lens-footer", "lens-map-footer", document.querySelector(".main-col footer")],
  ];
  for (const [filterId, imgId, el] of surfaces) {
    if (!el) continue;
    applyLens(el, filterId, imgId);
    new ResizeObserver(() => applyLens(el, filterId, imgId)).observe(el);
  }

  // Panel header bars (Customize / Settings) share one lens sized to the
  // window width. Applied through a CSS variable so re-rendered bars keep
  // the effect without JS re-application.
  const w = 4 * Math.round(window.innerWidth / 4);
  const h = 44;
  const filter = document.getElementById("lens-bar");
  const img = document.getElementById("lens-map-bar");
  const map = generateLensMap(w, h);
  if (filter && img && map) {
    filter.setAttribute("width", String(w));
    filter.setAttribute("height", String(h));
    img.setAttribute("width", String(w));
    img.setAttribute("height", String(h));
    img.setAttribute("href", map);
    document.documentElement.style.setProperty(
      "--bar-filter",
      "url(#lens-bar) blur(2px) saturate(1.8) brightness(1.04)",
    );
  }
}

/// "Liquid glass effects" off swaps the SDF refraction + backdrop blurs for
/// flat surfaces (body.no-glass CSS overrides win over the inline styles
/// applyLens sets). The expensive displacement filters then never run — the
/// fix for laptops where the popover animates below 60 fps. Lens init is
/// skipped entirely while glass is off; the maps are built the first time
/// the user turns it on.
export function applyGlass(enabled: boolean): void {
  document.body.classList.toggle("no-glass", !enabled);
  if (enabled && !lensReady) initLiquidLens(enabled);
}
