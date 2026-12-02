type MenuRect = { left: number; right: number; top: number };
type MenuSize = { width: number; height: number };

export function placeContextSubmenu(
  parent: MenuRect, triggerTop: number, child: MenuSize, viewport: MenuSize,
): { side: "right" | "left" | "inline"; x: number; y: number } {
  const margin = 8;
  const gap = 4;
  const right = parent.right + gap;
  const left = parent.left - gap - child.width;
  const side = right + child.width <= viewport.width - margin ? "right"
    : left >= margin ? "left" : "inline";
  const desiredX = side === "right" ? right : side === "left" ? left : parent.left;
  const desiredY = side === "inline" ? parent.top : triggerTop;
  return {
    side,
    x: Math.max(margin, Math.min(desiredX, viewport.width - child.width - margin)),
    y: Math.max(margin, Math.min(desiredY, viewport.height - child.height - margin)),
  };
}
