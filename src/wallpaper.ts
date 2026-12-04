import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import "./wallpaper.css";

export const WALLPAPER_EVENT = "wallpaper-updated";
export const MAX_WALLPAPER_BYTES = 16 * 1024 * 1024;

export type WallpaperFormat = "png" | "jpeg" | "webp" | "gif";

export interface WallpaperState {
  format: WallpaperFormat;
  width: number;
  height: number;
  bytes: number;
  updatedAt: number;
  dataUrl: string;
}

let current: WallpaperState | null = null;
let refreshSequence = 0;
let initialized: Promise<() => void> | null = null;
let changedListener: (() => void) | null = null;

function inTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function validDataUrl(state: WallpaperState): boolean {
  if (
    !state
    || typeof state.dataUrl !== "string"
    || !Number.isFinite(state.width)
    || !Number.isFinite(state.height)
    || typeof state.updatedAt !== "number"
  ) {
    return false;
  }
  const comma = state.dataUrl.indexOf(",");
  if (comma < 0 || !/^data:image\/(?:png|jpeg|webp|gif);base64$/.test(state.dataUrl.slice(0, comma))) {
    return false;
  }
  const payload = state.dataUrl.slice(comma + 1);
  if (!payload || payload.length > Math.ceil(MAX_WALLPAPER_BYTES / 3) * 4 + 4) {
    return false;
  }
  for (let index = 0; index < payload.length; index += 1) {
    const code = payload.charCodeAt(index);
    const base64 =
      (code >= 65 && code <= 90)
      || (code >= 97 && code <= 122)
      || (code >= 48 && code <= 57)
      || code === 43
      || code === 47
      || code === 61;
    if (!base64) return false;
  }
  return true;
}

function clearDocument(): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.style.removeProperty("--pane-wallpaper-image");
  delete root.dataset.paneWallpaper;
  delete root.dataset.paneWallpaperFormat;
}

function applyDocument(state: WallpaperState | null): void {
  if (typeof document === "undefined") return;
  if (!state || !validDataUrl(state)) {
    clearDocument();
    return;
  }
  const root = document.documentElement;
  root.style.setProperty("--pane-wallpaper-image", `url("${state.dataUrl}")`);
  root.dataset.paneWallpaper = "on";
  root.dataset.paneWallpaperFormat = state.format;
}

function normalize(state: WallpaperState | null): WallpaperState | null {
  if (!state) return null;
  return validDataUrl(state) ? state : null;
}

function sameState(left: WallpaperState | null, right: WallpaperState | null): boolean {
  if (!left || !right) return left === right;
  return left.updatedAt === right.updatedAt
    && left.format === right.format
    && left.bytes === right.bytes
    && left.width === right.width
    && left.height === right.height;
}

function commit(state: WallpaperState | null): void {
  const changed = !sameState(current, state);
  current = state;
  applyDocument(state);
  if (changed) notifyChanged();
}

function notifyChanged(): void {
  if (!changedListener) return;
  try {
    changedListener();
  } catch (error) {
    console.error("wallpaper change listener failed", error);
  }
}

/**
 * Pull the active wallpaper from Rust and apply it to this window.
 * A failed read keeps the last known state so a transient IPC error cannot
 * erase an otherwise valid wallpaper.
 */
export async function refreshWallpaper(): Promise<WallpaperState | null> {
  if (!inTauri()) {
    current = null;
    applyDocument(null);
    return null;
  }
  const sequence = ++refreshSequence;
  try {
    const state = normalize(await invoke<WallpaperState | null>("wallpaper_get"));
    if (sequence !== refreshSequence) return current;
    commit(state);
    return state;
  } catch (error) {
    if (sequence === refreshSequence) {
      console.warn("wallpaper_get failed", error);
    }
    return current;
  }
}

/**
 * Open Pane's native image picker, validate/copy the image in Rust, and apply
 * it locally. `null` means the user cancelled the picker.
 */
export async function chooseWallpaper(): Promise<WallpaperState | null> {
  if (!inTauri()) throw new Error("Wallpaper selection requires the Pane desktop app.");
  ++refreshSequence;
  const state = normalize(await invoke<WallpaperState | null>("wallpaper_set"));
  // A cancelled native picker returns null. It must not clear an existing
  // wallpaper or notify controls that an accepted change happened.
  if (state) commit(state);
  return state;
}

/** Remove the single app-owned wallpaper from disk and from every window. */
export async function removeWallpaper(): Promise<void> {
  if (!inTauri()) throw new Error("Wallpaper removal requires the Pane desktop app.");
  ++refreshSequence;
  await invoke("wallpaper_remove");
  commit(null);
}

/** Last state applied in this window. */
export function wallpaperState(): WallpaperState | null {
  return current;
}

/**
 * Call once per window during boot. `onChanged` runs after an accepted state
 * change (pick, cross-window refresh, or removal), never after cancellation.
 * The returned disposer removes the cross-window listener; calling init twice
 * returns the same lifecycle and updates the callback.
 */
export function initWallpaper(onChanged?: () => void): Promise<() => void> {
  if (onChanged) {
    changedListener = onChanged;
    if (current) queueMicrotask(notifyChanged);
  }
  if (!initialized) {
    initialized = (async () => {
      if (!inTauri()) {
        applyDocument(null);
        return () => {};
      }
      const unlisten: UnlistenFn = await listen(WALLPAPER_EVENT, () => {
        void refreshWallpaper();
      });
      await refreshWallpaper();
      return () => {
        unlisten();
        initialized = null;
      };
    })().catch((error) => {
      initialized = null;
      console.warn("wallpaper init failed", error);
      applyDocument(null);
      return () => {};
    });
  }
  return initialized;
}
