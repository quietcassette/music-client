// Fixture-mode `@tauri-apps/api/event`: decorates the player's track with synthetic metadata and artwork.
import { listen as real } from "@tauri-apps/api/event";
import { nowPlaying } from "./data";
export * from "@tauri-apps/api/event";
export function listen<T>(name: string, handler: (e: { payload: T } & Record<string, unknown>) => void, opts?: unknown) {
  return (real as any)(name, (e: any) => {
    if (name === "player-state" && e.payload?.track) e = { ...e, payload: { ...e.payload, track: nowPlaying(e.payload.track) } };
    handler(e);
  }, opts);
}
