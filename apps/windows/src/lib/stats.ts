// Pure listening statistics & recap formatting helpers (adapted from Limusic v1.5.0 stats.ts / recap.ts, GPL-3.0).

export type Range = "7d" | "30d" | "12m" | "all";
export const RANGES: [Range, string][] = [
  ["7d", "7 days"],
  ["30d", "30 days"],
  ["12m", "12 months"],
  ["all", "All time"],
];

export interface Bar {
  key: string;
  date: Date;
  secs: number;
}

const pad = (n: number) => String(n).padStart(2, "0");
export const dayKey = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

export function rangeStartUtc(range: Range, now = new Date()): number | null {
  if (range === "all") return null;
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  if (range === "7d") d.setDate(d.getDate() - 6);
  else if (range === "30d") d.setDate(d.getDate() - 29);
  else if (range === "12m") d.setMonth(d.getMonth() - 11, 1);
  return Math.floor(d.getTime() / 1000);
}

export function yearWindowUtc(year: number): [number, number] {
  const s = Math.floor(new Date(year, 0, 1, 0, 0, 0).getTime() / 1000);
  const e = Math.floor(new Date(year + 1, 0, 1, 0, 0, 0).getTime() / 1000);
  return [s, e];
}

const DAILY_UP_TO = 92;

export function toBars(days: [string, number][], range: Range, now = new Date()): Bar[] {
  const startSec = rangeStartUtc(range, now);
  const first =
    range === "all"
      ? days.length
        ? new Date(`${days[0][0]}T00:00`)
        : now
      : new Date((startSec ?? 0) * 1000);
  const monthly =
    range === "12m" || (range === "all" && (now.getTime() - first.getTime()) / 864e5 > DAILY_UP_TO);
  const secs = new Map<string, number>();
  for (const [day, s] of days) {
    const k = monthly ? day.slice(0, 7) : day;
    secs.set(k, (secs.get(k) ?? 0) + s);
  }
  const out: Bar[] = [];
  const at = new Date(first.getFullYear(), first.getMonth(), monthly ? 1 : first.getDate());
  while (at <= now) {
    const key = monthly ? dayKey(at).slice(0, 7) : dayKey(at);
    out.push({ key, date: new Date(at), secs: secs.get(key) ?? 0 });
    if (monthly) at.setMonth(at.getMonth() + 1);
    else at.setDate(at.getDate() + 1);
  }
  return out;
}

export function listened(secs: number): string {
  const mins = Math.round(secs / 60);
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return h ? (m ? `${h} hr ${m} min` : `${h} hr`) : `${m} min`;
}

export function bigDuration(secs: number): { n: string; unit: string }[] {
  const mins = Math.round(secs / 60);
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  if (h >= 100 || (h && !m)) return [{ n: String(h), unit: "h" }];
  return h ? [{ n: String(h), unit: "h" }, { n: String(m), unit: "m" }] : [{ n: String(m), unit: "m" }];
}

export function pctChange(secs: number, prev: number | null): number | null {
  if (!prev) return null;
  return Math.round(((secs - prev) / prev) * 100);
}

export function heat(secs: number, max: number): number {
  return secs <= 0 || max <= 0 ? 0 : Math.min(4, Math.ceil((secs / max) * 4));
}

export type Daypart = "morning" | "afternoon" | "evening" | "night";
export const DAYPARTS: { key: Daypart; label: string; from: number; to: number; persona: string }[] = [
  { key: "morning", label: "Morning", from: 5, to: 12, persona: "Morning listener" },
  { key: "afternoon", label: "Afternoon", from: 12, to: 17, persona: "Afternoon listener" },
  { key: "evening", label: "Evening", from: 17, to: 22, persona: "Evening listener" },
  { key: "night", label: "Night", from: 22, to: 5, persona: "Night owl" },
];

export function dayparts(hours: number[]): Record<Daypart, number> {
  const out: Record<Daypart, number> = { morning: 0, afternoon: 0, evening: 0, night: 0 };
  hours.forEach((secs, i) => {
    const h = i % 24;
    out[DAYPARTS.find((p) => h >= p.from && h < p.to)?.key ?? "night"] += secs;
  });
  return out;
}

export function byHour(hours: number[]): number[] {
  return Array.from({ length: 24 }, (_, h) =>
    Array.from({ length: 7 }, (_, d) => hours[d * 24 + h] ?? 0).reduce((a, b) => a + b, 0),
  );
}

export function listenerType(s: { secs: number; plays: number; songs: number; topArtistSecs: number; topSongPlays: number }): {
  title: string;
  desc: string;
} {
  if (s.secs && s.topArtistSecs / s.secs >= 0.25) {
    return { title: "The Loyalist", desc: "Over a quarter of your listening went to your #1 artist." };
  }
  if (s.plays && (s.topSongPlays / s.plays >= 0.05 || s.plays / Math.max(s.songs, 1) >= 4)) {
    return { title: "The Replayer", desc: "When a song hits, you keep it on repeat." };
  }
  if (s.plays && s.songs / s.plays >= 0.6) {
    return { title: "The Explorer", desc: "You constantly seek out different tracks and fresh sounds." };
  }
  return { title: "The Curator", desc: "A balanced mix of trusted favorites and new discoveries." };
}
