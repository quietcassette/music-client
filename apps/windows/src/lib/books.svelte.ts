// Audiobooks on the user's own Audiobookshelf server. The backend (books.rs, music_core::books) owns the list, the copies on this PC and
// the place in each book; the page shows them.
import { api, type Book, type BookChapter, type BookSleep, type BooksStatus, type BookView } from "../api";
import { fail, player, pos, toast } from "./state.svelte";

export const isBook = (id: string | null | undefined) => !!id && id.startsWith("book:");
/** The book a queue entry belongs to, and the number of its file. */
export function bookOf(track: string | null | undefined): [string, number] | null {
  const m = /^book:(.+):(\d+)$/.exec(track ?? "");
  return m && m[1] !== "cover" ? [m[1], +m[2]] : null;
}

export const books = $state({
  s: null as BooksStatus | null,
  all: [] as Book[],
  /** The book in the player, with its chapters. */
  now: null as BookView | null,
  speed: 1,
  /** When the book stops by itself. The backend keeps the time. */
  sleep: { until: null, place: null } as BookSleep,
  which: "all" as "all" | "begun" | "here" | "finished",
  busy: false,
});

export async function showBooks() {
  try { [books.s, books.all] = await Promise.all([api.booksStatus(), api.booksAll()]); } catch { /* keep what is there */ }
}
let asked = 0;
/** What is known at once, then what the server says. */
export async function refreshBooks(now = false) {
  await showBooks();
  if (!books.s || books.s.link === "none" || (!now && Date.now() - asked < 30_000)) return;
  asked = Date.now();
  books.busy = true;
  // The page itself says when the server cannot be reached.
  try { await api.booksRefresh(); } catch (e) { if (now) fail(e); } finally { books.busy = false; await showBooks(); }
}
api.onBooks(() => void showBooks());
api.onBooksError((m) => toast(m, "error"));
api.bookSleeping().then((s) => (books.sleep = s)).catch(() => {});
api.bookSpeed().then((x) => (books.speed = x)).catch(() => {});
export function setBookSpeed(x: number) { books.speed = x; void api.bookSetSpeed(x); }

let wanted = "";
/** Follow the player: load the chapters of the book it begins. */
export function followBook(track: string | null | undefined) {
  const id = bookOf(track)?.[0] ?? "";
  if (id === wanted) return;
  wanted = id;
  books.now = null;
  if (id) api.bookView(id).then((v) => { if (wanted === id) books.now = v; }).catch(() => { wanted = ""; });
}
/** The place in the whole book. */
export function bookPlace(): number {
  const b = bookOf(player.ps?.track?.id);
  return b && books.now?.book.id === b[0] ? (books.now.files[b[1]] ?? 0) + pos.ms : 0;
}
export const chapterAt = (v: BookView | null, ms: number): BookChapter | null => v?.chapters.filter((c) => c.start_ms <= ms).at(-1) ?? null;
export function goInBook(ms: number) { void api.bookGo(Math.max(0, Math.round(ms))); }
/** Minutes, "chapter", or nothing. */
export function setSleep(minutes: number | null, chapter = false) {
  const c = chapter ? chapterAt(books.now, bookPlace()) : null;
  books.sleep = { until: minutes ? Date.now() + minutes * 60_000 : null, place: c && books.now ? [books.now.book.id, c.end_ms] : null };
  void api.bookSleep(minutes, books.sleep.place);
}
/** What is left of the timer, in words; empty when there is none (any more). */
export function sleepLeft(): string {
  void pos.ms; // looked at again as the book goes on
  const s = books.sleep;
  if (s.place) return books.now?.book.id === s.place[0] && bookPlace() < s.place[1] ? "Chapter" : "";
  return s.until && s.until > Date.now() ? `${Math.ceil((s.until - Date.now()) / 60_000)} min` : "";
}
/** The book to go on with: the one heard last that is not finished. */
export const lastBook = () => books.all.find(begun) ?? null;
/** Every word somewhere in title, author, series or reader. */
export const findBooks = (q: string, n: number) => { const w = q.trim().toLowerCase().split(/\s+/).filter(Boolean); return w.join("").length < 2 ? [] : books.all.filter((b) => w.every((x) => `${b.title} ${b.author} ${b.series} ${b.narrator}`.toLowerCase().includes(x))).slice(0, n); };
const paused = () => player.ps?.status !== "playing" && player.ps?.status !== "buffering";
/** Between music and book: each goes on at its own place. What was paused stays paused. */
export function toBook() { const b = lastBook(); if (b) void playBook(b.id, null, paused()); }
export async function playBook(id: string, at: number | null = null, still = false) { try { await api.bookPlay(id, at, still); } catch (e) { fail(e); } }

/** "5 h 12 min", "12 min", "under a minute" */
export function span(ms: number): string { const m = Math.floor(ms / 60_000); return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : m > 0 ? `${m} min` : "under a minute"; }
export const begun = (b: Book) => !b.finished && b.at_ms > 0;
export const stateOf = (b: Book) => b.loading !== null ? `Downloading ${Math.round(b.loading * 100)} %` : b.finished ? "Finished" : begun(b) ? span(Math.max(0, b.duration_ms - b.at_ms)) + " left" : b.author || span(b.duration_ms);
