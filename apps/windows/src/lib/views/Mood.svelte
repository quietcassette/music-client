<script lang="ts">
  // One mood or genre page: the provider's own playlist shelves for that mood (nothing is invented or filtered locally).
  import { api, type MoodSection } from "../../api";
  import { moodNames, openPlaylist, playPlaylistMeta } from "../state.svelte";
  import Card from "../Card.svelte";
  import PageHead from "../PageHead.svelte";
  import SectionTitle from "../SectionTitle.svelte";

  let { id }: { id: string } = $props();
  let sections = $state<MoodSection[] | null>(null);
  let err = $state("");
  let retry = $state(0);
  $effect(() => {
    id; retry;
    sections = null; err = "";
    api.moodPage(id).then((r) => (sections = r)).catch((e) => (err = String(e)));
  });
</script>

<div class="page scroll">
  <PageHead title={moodNames[id] ?? "Mood"} />
  {#if err}<p class="retry" role="alert">{err} <button data-slot="raw" onclick={() => retry++}>Retry</button></p>
  {:else if !sections}<div class="skel hero-skel" aria-busy="true"></div>
  {:else if !sections.length}<p>Nothing to show for this mood right now.</p>
  {:else}
    {#each sections as s (s.name)}
      <SectionTitle title={s.name} />
      <div class="media-grid">
        {#each s.playlists as p (p.id)}<Card sub={p.track_count == null ? "Playlist" : p.track_count.toLocaleString() + (p.track_count === 1 ? " song" : " songs")} title={p.title} img={p.thumbnail_url} onclick={() => openPlaylist(p)} onplay={() => playPlaylistMeta(p)} />{/each}
      </div>
    {/each}
  {/if}
</div>
