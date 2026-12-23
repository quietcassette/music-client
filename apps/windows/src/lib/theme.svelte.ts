// Theme + effects preferences and artwork-derived accent (UI_SPEC 2.3, 9). Presentation only.
import { api } from "../api";

/** preset = the Limusic palette untouched (default); adaptive/fixed/neutral override --primary/--accent. */
export type ThemeMode = "preset" | "adaptive" | "fixed" | "neutral";
export type Effects = "reduced" | "balanced" | "cinematic";

export const theme = $state({ mode: "preset" as ThemeMode, fixed: "#f3aa89", effects: "balanced" as Effects });
/** Limusic palette presets (limusic.css `.theme-<id>`); swatch colours are upstream's. */
export const PRESETS = [
  { id: "default", label: "Default", color: "oklch(0.514 0.222 16.935)" },
  { id: "catppuccin", label: "Catppuccin", color: "oklch(0.5547 0.2503 297.0156)" },
  { id: "tokyonight", label: "Tokyo Night", color: "oklch(0.3593 0.0513 273.1802)" },
  { id: "caffeine", label: "Caffeine", color: "oklch(0.4341 0.0392 41.9938)" },
  { id: "neon", label: "Neon", color: "oklch(0.6726 0.2904 341.4084)" },
  { id: "breeze", label: "Breeze", color: "oklch(0.7227 0.1920 149.5793)" },
  { id: "amoled", label: "AMOLED", color: "oklch(0 0 0)" },
  { id: "material", label: "Material You", color: "oklch(0.4955 0.1305 293.7091)" },
] as const;
/** Appearance overrides on top of the preset: neutral hue (0-360), corner radius (rem), font, text scale, ambient wash. */
export type FontChoice = "default" | "sans" | "oxanium" | "system";
export const look = $state({ preset: "default", hue: null as number | null, radius: null as number | null, font: "default" as FontChoice, scale: 100, ambient: true });
export function applyLook() {
  const root = document.documentElement;
  for (const p of PRESETS) root.classList.remove(`theme-${p.id}`);
  if (look.preset !== "default") root.classList.add(`theme-${look.preset}`);
  if (look.hue === null) root.style.removeProperty("--hue"); else root.style.setProperty("--hue", String(look.hue));
  if (look.scale === 100) root.style.removeProperty("font-size");
  else root.style.fontSize = `${look.scale}%`;
}
export function resetLook() { look.preset = "default"; look.hue = null; look.radius = null; look.font = "default"; look.scale = 100; look.ambient = true; theme.mode = "preset"; applyLook(); }
export const isDefaultLook = () => look.preset === "default" && look.hue === null && look.radius === null && look.font === "default" && look.scale === 100 && look.ambient && theme.mode === "preset";

export type TheaterMode = "song" | "video";
/** Theater preferences (UI_SPEC 8.1): whether controls auto-hide while playing. */
export const theater = $state({ mode: "song" as TheaterMode, autohide: true, /** Lyrics next to or over the video. */ videoLyrics: true });

/** Transition length for the current effects level (0 when Reduced or OS reduced-motion). */
/** The heart jumps when it is clicked, not when a song comes that is liked already. */
export function beat(e: Event) {
  const ms = fxMs(420), el = e.currentTarget as HTMLElement;
  if (ms) el.animate([{ scale: 1 }, { scale: 1.3, offset: 0.35 }, { scale: 0.95, offset: 0.7 }, { scale: 1 }], { duration: ms, easing: "ease-out" });
}
export function fxMs(base: number): number {
  const fx = typeof document === "undefined" ? "balanced" : document.documentElement.dataset.fx;
  return fx === "reduced" ? 0 : fx === "cinematic" ? Math.round(base * 1.3) : base;
}

const NEUTRAL = "#b7b4c1";
const FALLBACK = "#f3aa89"; // adaptive mode with no usable artwork: brand peach (UI_POLISH_SPEC tokens)
let token = 0;

function hex(rgb: [number, number, number]) { return "#" + rgb.map((c) => Math.round(c).toString(16).padStart(2, "0")).join(""); }
function parse(h: string): [number, number, number] | null {
  const m = /^#([0-9a-f]{6})$/i.exec(h.trim());
  return m ? [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as [number, number, number] : null;
}
function toHsl([r, g, b]: number[]): [number, number, number] {
  r /= 255; g /= 255; b /= 255;
  const mx = Math.max(r, g, b), mn = Math.min(r, g, b), l = (mx + mn) / 2, d = mx - mn;
  if (!d) return [0, 0, l];
  const s = d / (1 - Math.abs(2 * l - 1));
  const h = mx === r ? ((g - b) / d + 6) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [h * 60, s, l];
}
function fromHsl(h: number, s: number, l: number): [number, number, number] {
  const c = (1 - Math.abs(2 * l - 1)) * s, x = c * (1 - Math.abs(((h / 60) % 2) - 1)), m = l - c / 2;
  const [r, g, b] = h < 60 ? [c, x, 0] : h < 120 ? [x, c, 0] : h < 180 ? [0, c, x] : h < 240 ? [0, x, c] : h < 300 ? [x, 0, c] : [c, 0, x];
  return [(r + m) * 255, (g + m) * 255, (b + m) * 255];
}
function lum([r, g, b]: number[]) {
  const f = (c: number) => ((c /= 255) <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
}
const contrast = (a: number[], b: number[]) => { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };

/** Accent fit for a dark UI: keep hue, clamp saturation/lightness so it reads on the neutral surfaces. */
export function fitAccent(rgb: [number, number, number]): { accent: string; on: string } {
  const [h, s, l] = toHsl(rgb);
  const a = fromHsl(h, Math.min(0.75, Math.max(0.4, s)), Math.min(0.74, Math.max(0.62, l)));
  const dark: [number, number, number] = [16, 12, 18], white: [number, number, number] = [255, 255, 255];
  return { accent: hex(a), on: hex(contrast(a, dark) >= contrast(a, white) ? dark : white) };
}

function setAccent(rgb: [number, number, number]) {
  const { accent, on } = fitAccent(rgb);
  const st = document.documentElement.style;
  // Same variables Limusic's theme store overrides: --primary and --accent move together.
  for (const v of ["--accent", "--primary", "--ring"]) st.setProperty(v, accent);
  for (const v of ["--accent-on", "--primary-foreground", "--accent-foreground"]) st.setProperty(v, on);
}
function clearAccent() {
  const st = document.documentElement.style;
  for (const v of ["--accent", "--primary", "--ring", "--accent-on", "--primary-foreground", "--accent-foreground"]) st.removeProperty(v);
}

const reducedOs = () => typeof matchMedia !== "undefined" && matchMedia("(prefers-reduced-motion: reduce)").matches;
export function applyEffects() {
  document.documentElement.dataset.fx = reducedOs() ? "reduced" : theme.effects;
}

/** Recompute the accent for the current artwork. Stale async results are dropped by token. */
export async function updateAccent(coverUrl: string | null | undefined) {
  const my = ++token;
  if (theme.mode === "preset") { clearAccent(); return; }
  if (theme.mode === "fixed") { const c = parse(theme.fixed); if (c) setAccent(c); return; }
  if (theme.mode === "neutral") { setAccent(parse(NEUTRAL)!); return; }
  if (!coverUrl) { setAccent(parse(FALLBACK)!); return; }
  try {
    const h = await api.artPalette(coverUrl);
    if (my !== token) return;
    const c = h ? parse(h) : null;
    setAccent(c ?? parse(FALLBACK)!);
  } catch { if (my === token) setAccent(parse(FALLBACK)!); }
}

export function themeSnapshot() { return { mode: theme.mode, fixed: theme.fixed, effects: theme.effects, look: { preset: look.preset, hue: look.hue, radius: look.radius, font: look.font, scale: look.scale, ambient: look.ambient }, theater: { autohide: theater.autohide, videoLyrics: theater.videoLyrics } }; }
export function restoreTheme(t: any) {
  if (!t || typeof t !== "object") return;
  if (["preset", "adaptive", "fixed", "neutral"].includes(t.mode)) theme.mode = t.mode;
  if (typeof t.fixed === "string" && parse(t.fixed)) theme.fixed = t.fixed;
  if (["reduced", "balanced", "cinematic"].includes(t.effects)) theme.effects = t.effects;
  const lk = t.look;
  if (lk && typeof lk === "object") {
    if (PRESETS.some((p) => p.id === lk.preset)) look.preset = lk.preset;
    look.hue = typeof lk.hue === "number" && lk.hue >= 0 && lk.hue <= 360 ? lk.hue : null;
    look.radius = typeof lk.radius === "number" && lk.radius >= 0 && lk.radius <= 1.5 ? lk.radius : null;
    if (["default", "sans", "oxanium", "system"].includes(lk.font)) look.font = lk.font;
    if (typeof lk.scale === "number" && [90, 95, 100, 105, 110].includes(lk.scale)) look.scale = lk.scale;
    if (typeof lk.ambient === "boolean") look.ambient = lk.ambient;
  }
  applyLook();
  const th = t.theater;
  if (th && typeof th === "object") {
    if (typeof th.videoLyrics === "boolean") theater.videoLyrics = th.videoLyrics;
    if (typeof th.autohide === "boolean") theater.autohide = th.autohide;
  }
}
