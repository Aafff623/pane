/// Fixed-position tooltips and help cards.
///
/// Two delegated implementations instead of one tooltip per rendered card:
/// `setupTooltips` upgrades every `title`/`data-tip` attribute, and
/// `setupHelpTips` owns the richer `data-help-title` cards. Both anchor
/// through `placeFixedTip`, so the clamp/scale policy lives in one place.
///
/// `tipPosition` is pure: the caller passes the element size and viewport,
/// and `scale` is the CSS zoom factor the caller already knows.

export interface TipOptions {
  gap?: number;
  placement?: "above" | "below";
  align?: "center" | "left";
  offsetX?: number;
}

export interface TipRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface TipSize {
  width: number;
  height: number;
}

export interface TipViewport {
  width: number;
  height: number;
}

/// DOMRects include CSS zoom while style offsets do not, so every coordinate
/// and the gap are divided by `scale`. Clamps keep the tip 6px inside the
/// viewport; an `above` tip without room flips below its anchor.
export function tipPosition(
  anchor: TipRect,
  size: TipSize,
  viewport: TipViewport,
  opts: TipOptions = {},
  scale = 1,
): { x: number; y: number } {
  const gap = (opts.gap ?? 6) / scale;
  const { width, height } = size;
  const viewportW = viewport.width / scale;
  const viewportH = viewport.height / scale;
  const left = anchor.left / scale;
  const top = anchor.top / scale;
  const right = anchor.right / scale;
  const bottom = anchor.bottom / scale;
  let x = opts.align === "left" ? left + (opts.offsetX ?? 0) : (left + right) / 2 - width / 2;
  x = Math.max(6, Math.min(x, viewportW - width - 6));
  let y = opts.placement === "below" ? bottom + gap : top - height - gap;
  if (opts.placement !== "below" && y < 6) y = bottom + gap;
  y = Math.max(6, Math.min(y, viewportH - height - 6));
  return { x, y };
}

export function placeFixedTip(
  el: HTMLElement,
  anchor: TipRect,
  opts: TipOptions = {},
  scale = 1,
): void {
  const { x, y } = tipPosition(
    anchor,
    { width: el.offsetWidth, height: el.offsetHeight },
    { width: window.innerWidth, height: window.innerHeight },
    opts,
    scale,
  );
  el.style.left = `${x}px`;
  el.style.top = `${y}px`;
}

/// Rich help cards for `?` buttons: title + body, 300 ms hover dwell,
/// 200 ms leave delay, click to pin, focus-visible immediate, Escape or an
/// outside click to close.
export function setupHelpTips(getScale: () => number = () => 1): void {
  const card = document.createElement("div");
  card.className = "help-card";
  card.hidden = true;
  card.setAttribute("role", "tooltip");
  document.body.appendChild(card);
  let active: HTMLElement | null = null;
  let pinned = false;
  let openTimer = 0;
  let closeTimer = 0;

  const cancelClose = () => window.clearTimeout(closeTimer);
  const close = (force = false) => {
    if (pinned && !force) return;
    card.hidden = true;
    active = null;
    pinned = false;
  };
  const open = (el: HTMLElement) => {
    const title = el.dataset.helpTitle ?? "";
    const body = el.dataset.helpBody ?? "";
    if (!title && !body) return;
    card.replaceChildren();
    if (title) {
      const strong = document.createElement("strong");
      strong.textContent = title;
      card.appendChild(strong);
    }
    if (body) {
      const p = document.createElement("p");
      p.textContent = body;
      card.appendChild(p);
    }
    active = el;
    card.hidden = false;
    placeFixedTip(card, el.getBoundingClientRect(), { gap: 8, placement: "below" }, getScale());
  };
  const scheduleOpen = (el: HTMLElement) => {
    cancelClose();
    window.clearTimeout(openTimer);
    if (el === active && !card.hidden) return;
    openTimer = window.setTimeout(() => open(el), 300);
  };
  const scheduleClose = () => {
    cancelClose();
    closeTimer = window.setTimeout(() => close(), 200);
  };

  card.addEventListener("mouseenter", cancelClose);
  card.addEventListener("mouseleave", scheduleClose);
  document.addEventListener("mouseover", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-help-title]");
    if (!el) return;
    scheduleOpen(el);
  });
  document.addEventListener("mouseout", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-help-title]");
    if (!el) return;
    const to = e.relatedTarget as Node | null;
    if (to && (el.contains(to) || card.contains(to))) return;
    scheduleClose();
  });
  document.addEventListener("focusin", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-help-title]");
    if (el) open(el);
  });
  document.addEventListener("focusout", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-help-title]");
    if (!el) return;
    const to = e.relatedTarget as Node | null;
    if (to && (el.contains(to) || card.contains(to))) return;
    scheduleClose();
  });
  document.addEventListener("click", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-help-title]");
    // The peak button already opens a full schedule dialog on click; its
    // card is hover/focus only so the two interactions do not fight.
    if (el && !el.hasAttribute("data-overview-peak-help")) {
      e.preventDefault();
      if (pinned && active === el) close(true);
      else {
        pinned = true;
        open(el);
      }
      return;
    }
    if (!card.contains(e.target as Node)) close(true);
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !card.hidden) {
      e.stopPropagation();
      close(true);
    }
  }, true);
  document.addEventListener("scroll", () => close(true), true);
}

/// 400 ms deliberate dwell, anchored to the hovered element. The native
/// `title` is moved to `data-tip` and removed so the browser's own tooltip
/// does not race the custom one.
export function setupTooltips(
  getScale: () => number = () => 1,
  renderContent?: (anchor: HTMLElement) => HTMLElement | null,
): void {
  const tip = document.createElement("div");
  tip.id = "hover-tip";
  tip.hidden = true;
  document.body.appendChild(tip);
  let timer = 0;
  let anchor: HTMLElement | null = null;

  const hide = () => {
    clearTimeout(timer);
    tip.hidden = true;
    anchor = null;
  };

  document.addEventListener("mouseover", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[title], [data-tip]");
    if (!el) return;
    const title = el.getAttribute("title");
    if (title) {
      el.dataset.tip = title;
      el.removeAttribute("title"); // suppress the native tooltip
    }
    if (!el.dataset.tip || el === anchor) return;
    anchor = el;
    clearTimeout(timer);
    timer = window.setTimeout(() => {
      if (anchor !== el || !document.contains(el)) return;
      tip.replaceChildren(renderContent?.(el) ?? el.dataset.tip ?? "");
      tip.hidden = false;
      placeFixedTip(tip, el.getBoundingClientRect(), { gap: 8, placement: "above" }, getScale());
    }, 400);
  });
  document.addEventListener("mouseout", (e) => {
    const el = (e.target as HTMLElement).closest<HTMLElement>("[data-tip]");
    const to = e.relatedTarget as HTMLElement | null;
    if (el && (!to || !el.contains(to))) hide();
  });
  document.addEventListener("scroll", hide, true);
  document.addEventListener("mousedown", hide, true);
}
