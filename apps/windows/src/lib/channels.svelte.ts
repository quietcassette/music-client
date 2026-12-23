// A Google account can have several channels, each with its own playlists and likes. Which one is shown is the listener's choice.
import { api, type Channel } from "../api";
import { fail, lib, likes, refreshLikes, refreshPlaylists, toast, ui } from "./state.svelte";

export const channels = $state({ all: [] as Channel[], ask: false, busy: false });

export async function loadChannels() {
  try { const r = await api.accountChannels(); channels.all = r.channels; channels.ask = r.ask; } catch { /* not signed in, or no network: later */ }
}
export async function chooseChannel(id: string) {
  if (channels.busy) return;
  const changes = !channels.all.find((c) => c.id === id)?.chosen;
  channels.busy = true;
  try {
    await api.accountChoose(id);
    channels.ask = false;
    channels.all = channels.all.map((c) => ({ ...c, chosen: c.id === id }));
    if (!changes) return;
    lib.playlists = []; likes.clear();
    ui.reload++;
    toast(`This is ${channels.all.find((c) => c.chosen)?.name}’s library now.`);
    await Promise.all([refreshLikes(), refreshPlaylists()]);
  } catch (e) { fail(e); } finally { channels.busy = false; }
}
