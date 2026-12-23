<script lang="ts">
  // Asked once after signing in, when the account has more than one channel.
  import { onMount } from "svelte";
  import { channels, chooseChannel } from "./channels.svelte";
  import ChannelList from "./ChannelList.svelte";
  let el: HTMLDialogElement;
  const keep = () => { const c = channels.all.find((x) => x.chosen); if (c) void chooseChannel(c.id); else channels.ask = false; };
  onMount(() => { el.showModal(); return () => el.close(); });
</script>

<dialog class="float" bind:this={el} aria-labelledby="ca-t" oncancel={(e) => { e.preventDefault(); keep(); }}>
  <h2 id="ca-t" class="t2">Which channel do you use for music?</h2>
  <p>Your account has {channels.all.length} channels, and each has its own playlists and likes. You can change this later in Settings &gt; Account.</p>
  <ChannelList />
</dialog>

<style>
  dialog { width: min(430px, 92vw); margin: auto; padding: 24px; }
  p { margin: 8px 0 16px; font-size: var(--t4); color: var(--ink-2); }
</style>
