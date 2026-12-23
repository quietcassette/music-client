<script lang="ts">
  import { saveUi, ui } from "./state.svelte";
  import Icon from "./Icon.svelte";
  import LyricsView from "./LyricsView.svelte";
</script>

<aside class="lp" aria-label="Lyrics" style="width:min({ui.lyricsW}px, 100vw)">
  <div class="top"><h2 class="t2">Lyrics</h2>
    <button data-slot="raw" class="ib" title="Close lyrics" aria-label="Close lyrics" onclick={() => { ui.lyricsOpen = false; saveUi(); }}><Icon name="close" size={18} /></button>
  </div>
  <div class="in"><LyricsView /></div>
</aside>

<style>
  .lp { display: flex; flex-direction: column; min-height: 0; max-width: 100vw; overflow: hidden; }
  .top { display: flex; justify-content: space-between; align-items: center; padding: 12px 10px 6px 20px; }
  .in { flex: 1; min-height: 0; }
</style>
