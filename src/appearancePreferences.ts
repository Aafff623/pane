export type SidebarMode = "auto" | "expanded" | "compact";
export const COLOR_PALETTES = [
  ["default", "settings.colorPaletteDefault"],
  ["jade-vermilion", "settings.colorPaletteJadeVermilion"],
  ["mountain-celadon", "settings.colorPaletteMountainCeladon"],
  ["gold-cinnabar", "settings.colorPaletteGoldCinnabar"],
  ["camellia", "settings.colorPaletteCamellia"],
  ["crabapple", "settings.colorPaletteCrabapple"],
] as const;

export type ColorPalette = (typeof COLOR_PALETTES)[number][0];

export function normalizeColorPalette(value: unknown): ColorPalette {
  return COLOR_PALETTES.find(([id]) => id === value)?.[0] ?? "default";
}

export interface AccentPreset {
  value: string;
  labelKey: string;
  color: string;
}

/// Magpie keeps one default accent and a short, quiet preset row. Pane keeps
/// its own default through `var(--primary)` and uses the same shape for the
/// other choices.
export const ACCENT_PRESETS: readonly AccentPreset[] = [
  {
    value: "",
    labelKey: "settings.accentDefault",
    color: "linear-gradient(135deg, #f4f4f6 0 50%, #1a1a1e 50% 100%)",
  },
  { value: "#2563eb", labelKey: "settings.accentBlue", color: "#2563eb" },
  { value: "#0d9488", labelKey: "settings.accentTeal", color: "#0d9488" },
  { value: "#16a34a", labelKey: "settings.accentGreen", color: "#16a34a" },
  { value: "#ea580c", labelKey: "settings.accentOrange", color: "#ea580c" },
  { value: "#db2777", labelKey: "settings.accentPink", color: "#db2777" },
  { value: "#52525b", labelKey: "settings.accentGraphite", color: "#52525b" },
];

export function normalizeAccentColor(value: unknown): string {
  const color = typeof value === "string" ? value.trim().toLowerCase() : "";
  return /^#[0-9a-f]{6}$/.test(color) ? color : "";
}

/// White on dark colours, near-black on light ones. This is the only place an
/// accent choice decides its own foreground; every surface still reads its
/// colour from the normal theme tokens.
export function accentForeground(value: string): "#ffffff" | "#111114" {
  const color = normalizeAccentColor(value);
  if (!color) return "#ffffff";
  const channels = [1, 3, 5].map((index) => parseInt(color.slice(index, index + 2), 16) / 255);
  const linear = channels.map((channel) =>
    channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4,
  );
  const luminance = linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722;
  return luminance > 0.46 ? "#111114" : "#ffffff";
}

export function accentCssVars(value: string): Record<string, string> {
  const color = normalizeAccentColor(value);
  if (!color) return {};
  return {
    "--primary": color,
    "--primary-foreground": accentForeground(color),
    "--link-text": color,
    "--chart-blue": color,
    "--chart-blue-bright": color,
  };
}

export function normalizeSidebarMode(value: unknown): SidebarMode {
  return value === "expanded" || value === "compact" ? value : "auto";
}

export function sidebarModeIsCompact(mode: SidebarMode, narrow: boolean): boolean {
  return mode === "compact" || (mode === "auto" && narrow);
}
