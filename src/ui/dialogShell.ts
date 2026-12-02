// The one dialog shell every Pane overlay should have used from the start.
//
// Twenty overlays each re-implemented the same five things (build the host,
// append it, watch Esc, restore focus on close, remove the node) and got
// different subsets right. Two of them trapped Tab, two returned focus, none of
// them locked background scrolling. This module is that shared behaviour in one
// place, written with no framework so the overlays that are still plain DOM can
// adopt it without a rewrite.
//
// It deliberately does NOT render anything. Callers keep their own markup and
// class names, because the three shipping skins paint by matching those names.

export type DialogShell = {
  /// The mounted host element. Callers build their markup inside it.
  host: HTMLElement;
  /// Which element had focus when the dialog opened; `null` when the body did.
  opener: HTMLElement | null;
  /// Close and resolve: unmounts, restores focus, drops listeners.
  close: () => void;
  /// Put focus on the dialog's first focusable node (or `prefer`).
  focusFirst: (prefer?: HTMLElement | null) => void;
};

/// True while an IME is composing. Two checks because neither alone is
/// reliable: `isComposing` is the standard flag, and `keyCode === 229` is the
/// legacy signal some Windows IMEs send on the commit keystroke, where
/// `isComposing` has already flipped back to false.
function composing(e: KeyboardEvent): boolean {
  return e.isComposing || e.keyCode === 229;
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex]:not([tabindex="-1"])';

/// Mount order, so Escape and Tab only act on the topmost dialog.
///
/// Every shell listens on `document` in the capture phase. `stopPropagation()`
/// does not stop another listener on the SAME node — only
/// `stopImmediatePropagation()` does, and that would also break unrelated
/// listeners. Two stacked dialogs (a group panel that opens a confirm) each
/// used to consume one Escape, so one press closed both and the outer scroll
/// lock was never released.
const stack: symbol[] = [];

function releaseFrame(frame: symbol): void {
  const at = stack.lastIndexOf(frame);
  if (at >= 0) stack.splice(at, 1);
}

/// Focusable descendants in DOM order, skipping nodes inside `hidden`/`inert`
/// subtrees so a collapsed section cannot swallow Tab.
function focusables(root: HTMLElement): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (el) => el.offsetParent !== null || el === document.activeElement,
  );
}

/// Mount a modal overlay and own its lifecycle.
///
/// `options.dismissOnBackdrop` follows the existing convention: clicking the
/// dimmed area resolves as a cancel. `options.trapFocus` wraps Tab/Shift+Tab
/// inside the dialog; `options.arrowKeys` adds Up/Down/Home/End movement,
/// which a `role="menu"` promises its users but none of the hand-written menus
/// actually delivered — they only listened for Escape.
export function mountDialogShell(
  options: {
    /// Class on the dimmed backdrop host. Defaults to `confirm-overlay`.
    overlayClass?: string;
    overlayId?: string;
    trapFocus?: boolean;
    arrowKeys?: boolean;
    dismissOnBackdrop?: boolean;
    /// Veto a dismissal while it returns false. Used by dialogs that own an
    /// in-flight write whose result cannot be recovered if the node goes away.
    canClose?: () => boolean;
    /// Handle a dialog-specific key before shared Escape and arrow navigation.
    handleKey?: (event: KeyboardEvent) => boolean;
    /// Called after the node is removed. Use for listener cleanup.
    onClose?: () => void;
  } = {},
): DialogShell {
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const host = document.createElement("div");
  if (options.overlayId) host.id = options.overlayId;
  host.className = options.overlayClass ?? "confirm-overlay";

  /// This dialog's place in the mount order. A fresh symbol each time, so a
  /// dialog that closes and reopens cannot be confused with its predecessor.
  const frame = Symbol("dialog");
  stack.push(frame);
  const topmost = () => stack[stack.length - 1] === frame;

  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    document.removeEventListener("keydown", onKey, true);
    releaseFrame(frame);
    host.remove();
    // The opener can be gone by now: the board re-renders on every refresh, so
    // the button that opened this dialog may have been replaced. Fall back to
    // nothing rather than focusing a detached node.
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    options.onClose?.();
  };

  /// The path Esc and the backdrop take. `canClose` only vetoes these — a
  /// caller that calls `close()` itself knows the write has landed.
  const dismiss = () => {
    if (closed) return;
    if (options.canClose && !options.canClose()) return;
    close();
  };

  const focusFirst = (prefer?: HTMLElement | null) => {
    const list = focusables(host);
    const target = prefer && host.contains(prefer) ? prefer : list[0];
    target?.focus({ preventScroll: true });
  };

  const trapFocus = options.trapFocus !== false;
  const arrowKeys = options.arrowKeys === true;
  const onKey = (e: KeyboardEvent) => {
    // Only the topmost dialog reacts. A confirm opened from inside a menu
    // would otherwise see the same Escape as the menu underneath it.
    if (!topmost()) return;
    if (!composing(e) && options.handleKey?.(e)) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (e.key === "Escape") {
      // An IME candidate window closes with Escape too. Treating that as
      // "dismiss the dialog" swallowed the keystroke mid-composition, which is
      // how the import dialog used to behave before it shared this shell.
      if (composing(e)) return;
      e.preventDefault();
      e.stopPropagation();
      dismiss();
      return;
    }
    if (arrowKeys && (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Home" || e.key === "End")) {
      const activeMenu = document.activeElement?.closest<HTMLElement>('[role="menu"]');
      const list = focusables(activeMenu && host.contains(activeMenu) ? activeMenu : host);
      if (list.length === 0) return;
      const at = list.indexOf(document.activeElement as HTMLElement);
      const next =
        e.key === "Home"
          ? 0
          : e.key === "End"
            ? list.length - 1
            : e.key === "ArrowDown"
              ? at < 0 || at === list.length - 1 ? 0 : at + 1
              : at <= 0 ? list.length - 1 : at - 1;
      e.preventDefault();
      // Arrow navigation has to scroll long menus so selection stays visible.
      list[next].focus();
      return;
    }
    if (!trapFocus || e.key !== "Tab") return;
    const list = focusables(host);
    if (list.length === 0) return;
    const first = list[0];
    const last = list[list.length - 1];
    // Only intercept at the edges: the browser's own move is correct in the
    // middle of the list and preserves the reading order.
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  };

  document.addEventListener("keydown", onKey, true);
  if (options.dismissOnBackdrop !== false) {
    host.addEventListener("click", (e) => {
      if (e.target === host) dismiss();
    });
  }
  document.body.append(host);

  return { host, opener, close, focusFirst };
}

/// Lock background scrolling for as long as a modal is open.
///
/// Pane's overlays are `position: fixed` over a scrolling document, so a wheel
/// event over the dimmed area still scrolled the board underneath. Returns the
/// undo function; calling it twice is safe.
///
/// Reference-counted, not save/restore. Two stacked dialogs each saved
/// `overflow: "hidden"` as "the previous value", so the inner one unlocking
/// wrote `"hidden"` back and the outer one then wrote `"hidden"` again — the
/// page stayed unscrollable after both closed.
let scrollLocks = 0;
let scrollLockPrevious = "";

export function lockBackgroundScroll(): () => void {
  const body = document.body;
  if (scrollLocks === 0) {
    scrollLockPrevious = body.style.overflow;
    body.style.overflow = "hidden";
  }
  scrollLocks += 1;
  let done = false;
  return () => {
    if (done) return;
    done = true;
    scrollLocks -= 1;
    if (scrollLocks === 0) body.style.overflow = scrollLockPrevious;
  };
}
