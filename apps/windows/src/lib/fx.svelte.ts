// Audio effects state (Phase 6). The backend (audio_fx.rs + engine.rs) owns the filter chain and persists the
// profile; this file only edits a copy and sends it. Values are re-clamped by the backend (`sanitized`).
import { api, type AudioDevice, type AudioFx } from "../api";

export const BANDS = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
export const bandLabel = (f: number) => (f >= 1000 ? f / 1000 + "k" : String(f));
// Mirrors PRESETS in src-tauri/src/audio_fx.rs (gains in dB per band).
export const EQ_PRESETS: { id: string; label: string; gains: number[] }[] = [
  { id: "flat", label: "Flat", gains: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  { id: "bass", label: "Bass boost", gains: [6, 5, 4, 2, 0, 0, 0, 0, 0, 0] },
  { id: "treble", label: "Treble boost", gains: [0, 0, 0, 0, 0, 1, 2, 4, 5, 6] },
  { id: "vocal", label: "Vocal", gains: [-2, -2, -1, 1, 3, 4, 3, 1, 0, -1] },
  { id: "rock", label: "Rock", gains: [4, 3, 2, 0, -1, -1, 1, 3, 4, 4] },
  { id: "pop", label: "Pop", gains: [-1, 1, 3, 4, 3, 0, -1, -1, 1, 2] },
  { id: "classical", label: "Classical", gains: [0, 0, 0, 0, 0, 0, -2, -2, -2, -4] },
  { id: "electronic", label: "Electronic", gains: [5, 4, 1, 0, -2, 2, 1, 1, 4, 5] },
  { id: "acoustic", label: "Acoustic", gains: [3, 3, 2, 1, 1, 1, 2, 3, 3, 2] },
];
export const DEFAULT_FX: AudioFx = { eq_enabled: true, eq_preset: "flat", eq_gains: Array(10).fill(0), normalize: false, speed: 1, pitch: 0, gapless: true, device: "auto" };

export const fx = $state({ v: { ...DEFAULT_FX } as AudioFx, loaded: false, problems: [] as string[], devices: [] as AudioDevice[], deviceError: false, scanning: false, saveFailed:false, loadFailed:false });

let revision = 0;
export async function loadFx() {
  const before = revision;
  fx.loadFailed = false;
  try {
    const profile = await api.audioFxGet();
    if (before === revision) fx.v = profile;
    fx.loaded = true;
  } catch { fx.loadFailed = true; }
}
export async function loadDevices() {
  if (fx.scanning) return;
  fx.scanning = true;
  try { fx.devices = await api.audioDevices(); fx.deviceError = false; }
  catch { fx.deviceError = true; }
  finally { fx.scanning = false; }
}

let writes = Promise.resolve();
let timer: ReturnType<typeof setTimeout> | undefined;
/** Merge a change and send it (debounced so dragging a slider does not rebuild the filter graph per pixel). */
export function setFx(patch: Partial<AudioFx>, immediate = false) {
  fx.v = { ...fx.v, ...patch, eq_gains: patch.eq_gains ? [...patch.eq_gains] : [...fx.v.eq_gains] };
  clearTimeout(timer);
  const mine = ++revision;
  const send = () => {
    const profile = $state.snapshot(fx.v) as AudioFx;
    writes = writes.then(async () => {
      try {
        const report = await api.audioFxSet(profile);
        if (mine === revision) { fx.problems = report.problems; fx.saveFailed = false; }
      } catch { if (mine === revision) fx.saveFailed = true; }
    });
  };
  if (immediate) void send(); else timer = setTimeout(send, 150);
}
export function setBand(i: number, db: number) {
  const g = [...fx.v.eq_gains];
  g[i] = db;
  setFx({ eq_gains: g, eq_preset: "custom" });
}
export function applyPreset(id: string) {
  const p = EQ_PRESETS.find((x) => x.id === id);
  if (p) setFx({ eq_gains: p.gains, eq_preset: id }, true);
}
export const fxIsDefault = () => (Object.keys(DEFAULT_FX) as (keyof AudioFx)[]).every(key =>
  key === "device" || JSON.stringify(fx.v[key]) === JSON.stringify(DEFAULT_FX[key]));
