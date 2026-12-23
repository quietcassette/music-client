// Audiobooks on the user's own Audiobookshelf server. The backend (books.rs, music_core::books) owns the list, the copies on this PC and
// the place in each book; the page shows them.
import { api, type Book, type BookChapter, type BookSleep, type BooksStatus, type BookView } from "../api";
import { fail, go, player, pos, toast } from "./state.svelte";

export const isBook = (id: string | null | undefined) => !!id && id.startsWith("book:");
/** The book a queue entry belongs to, and the number of its file. */
export function bookOf(track: string | null | undefined): [string, number] | null {
  const m = /^book:(.+):(\d+)$/.exec(track ?? "");
  return m && m[1] !== "cover" ? [m[1], +m[2]] : null;
}

export type BookPick = "author" | "series" | "narrator";
export type BookSort = "heard" | "title" | "author" | "added";

export const books = $state({
  s: null as BooksStatus | null,
  all: [] as Book[],
  /** The book in the player, with its chapters. */
  now: null as BookView | null,
  speed: 1,
  /** When the book stops by itself. The backend keeps the time. */
  sleep: { until: null, place: null } as BookSleep,
  which: "all" as "all" | "begun" | "here" | "finished",
  /** What the page shows of them. Empty = all. */
  words: "",
  sort: "heard" as BookSort,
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
/** Letters as they are typed: without accents, dots and apostrophes. */
const plain = (s: string) => s.normalize("NFD").replace(/[\u0300-\u036f.'’]/g, "").toLowerCase();
const wordsOf = (q: string) => plain(q).split(/\s+/).filter(Boolean);
/** Every word somewhere in title, author, series or reader. */
const hasWords = (b: Book, w: string[]) => { const all = plain(`${b.title} ${b.author} ${b.series} ${b.narrator}`); return w.every((x) => all.includes(x)); };
export const findBooks = (q: string, n: number) => { const w = wordsOf(q); return w.join("").length < 2 ? [] : books.all.filter((b) => hasWords(b, w)).slice(0, n); };

const valuesOf = (b: Book, k: BookPick) => (k === "author" ? b.authors : k === "narrator" ? b.narrators : b.in_series.map((s) => s.name));
const inTab = (b: Book) => books.which === "all" || (books.which === "begun" ? begun(b) : books.which === "here" ? b.kept || b.loading !== null : b.finished);
/** The series, authors or narrators of the books in this tab: name, cover of the first book, number of books. */
export function shownGroups(by: BookPick): { name: string; cover: string; n: number }[] {
  const w = wordsOf(books.words), all = new Map<string, Book[]>();
  for (const b of books.all) if (inTab(b)) for (const v of new Set(valuesOf(b, by))) if (w.every((x) => plain(v).includes(x))) all.set(v, [...(all.get(v) ?? []), b]);
  return [...all].map(([name, l]) => ({ name, n: l.length, cover: (by === "series" ? inOrder(l, name) : l)[0].cover_url })).sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
}
const byTitle = (a: Book, b: Book) => a.title.localeCompare(b.title, undefined, { numeric: true });
function inOrder(l: Book[], series: string): Book[] {
  const place = (b: Book) => b.in_series.find((s) => s.name === series)?.number ?? Infinity;
  return [...l].sort((a, b) => (place(a) === place(b) ? byTitle(a, b) : place(a) - place(b)));
}
/** The books in this tab, all or those of one series, author or narrator. A series is in its own order. */
export function shownBooks(by: BookPick | "", one: string): Book[] {
  const w = wordsOf(books.words);
  const list = books.all.filter((b) => inTab(b) && (!by || !one || valuesOf(b, by).includes(one)) && hasWords(b, w));
  if (by === "series" && one) return inOrder(list, one);
  if (books.sort === "title") return list.sort(byTitle);
  if (books.sort === "author") return list.sort((a, b) => a.author.localeCompare(b.author) || byTitle(a, b));
  if (books.sort === "added") return list.sort((a, b) => b.added - a.added || byTitle(a, b));
  return list; // as the backend gives it: heard last, then by title
}
/** The page of one author, series or narrator. */
export function booksOf(k: BookPick, v: string) { books.which = "all"; books.words = ""; go("books", `${k}:${v}`); }
export function allBooks() { books.which = "all"; books.words = ""; }
const paused = () => player.ps?.status !== "playing" && player.ps?.status !== "buffering";
/** Between music and book: each goes on at its own place. What was paused stays paused. */
export function toBook() { const b = lastBook(); if (b) void playBook(b.id, null, paused()); }
export async function playBook(id: string, at: number | null = null, still = false) { try { await api.bookPlay(id, at, still); } catch (e) { fail(e); } }

/** "5 h 12 min", "12 min", "under a minute" */
export function span(ms: number): string { const m = Math.floor(ms / 60_000); return m >= 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : m > 0 ? `${m} min` : "under a minute"; }
export const begun = (b: Book) => !b.finished && b.at_ms > 0;
export const stateOf = (b: Book) => b.loading !== null ? `Downloading ${Math.round(b.loading * 100)} %` : b.finished ? "Finished" : begun(b) ? span(Math.max(0, b.duration_ms - b.at_ms)) + " left" : b.author || span(b.duration_ms);
