<script lang="ts">
  // Navigation: the four places, then playlists. Plain words on the backdrop; where you are is white. (First laid out after Limusic
  // v1.5.0 Sidebar.svelte, GPL-3.0, docs/limusic-provenance.md.)
  import { art } from "../api";
  import { go, lib, saveUi, ui, type View } from "./state.svelte";
  import Icon from "./Icon.svelte";
  import { isLocal } from "./local.svelte";
  let { rail = false }: { rail?: boolean } = $props();
  const top = [["home", "home", "Home"], ["search", "search", "Search"], ["library", "library", "Library"], ["local", "folder", "Local files"], ["books", "book", "Audiobooks"], ["stats", "stats", "Stats"]] as const;
  const here = $derived(isLocal(ui.loc.id) ? "local" : ({ playlist: "", album: "library", artist: "library", playlists: "library", mood: "home", book: "books" } as Record<string, View | "">)[ui.loc.view] ?? ui.loc.view);
  // Albums, artists and playlists of own files belong to Local files.
</script>

<aside class="nav" class:rail data-nav-rail aria-label="Main navigation">
  <nav>
    {#each top as [v, icon, label] (v)}
      <button data-slot="raw" class="place" title={label} aria-label={label} aria-current={here === v ? "page" : undefined} onclick={() => go(v)}><Icon name={icon} size={21} />{#if !rail}<span>{label}</span>{/if}</button>
    {/each}
  </nav>

  {#if !rail}
    <div class="head"><button data-slot="raw" class="link" onclick={() => go("playlists")}>Playlists</button>
      <button data-slot="raw" class="ib sm" title="New playlist" aria-label="New playlist" onclick={() => go("playlists")}><Icon name="plus" size={18} /></button></div>
  {/if}
  <div class="lists">
    <button data-slot="raw" class="list" title="Liked songs" aria-label="Liked songs" aria-current={here === "liked" ? "page" : undefined} onclick={() => go("liked")}>
      <span class="cover s"><span class="none liked-art"><Icon name="heart" size={17} filled /></span></span>{#if !rail}<span class="cut">Liked songs</span>{/if}
    </button>
    {#each lib.playlists as p (p.id)}
      <button data-slot="raw" class="list" title={p.title} aria-label={p.title} aria-current={ui.loc.view === "playlist" && ui.loc.id === p.id ? "page" : undefined} onclick={() => go("playlist", p.id)}>
        <span class="cover s">{#if p.thumbnail_url}<img src={art(p.thumbnail_url, 40)} alt="" loading="lazy" decoding="async" draggable="false" />{:else}<span class="none"><Icon name="note" size={17} /></span>{/if}</span>{#if !rail}<span class="cut">{p.title}</span>{/if}
      </button>
    {/each}
  </div>

  <div class="foot">
    <button data-slot="raw" class="place" title="Settings" aria-label="Settings" aria-haspopup="dialog" onclick={() => (ui.settingsOpen = true)}><Icon name="settings" size={21} />{#if !rail}<span>Settings</span>{/if}</button>
    {#if ui.width >= 1100}<button data-slot="raw" class="ib sm fold" title={rail ? "Expand sidebar" : "Collapse sidebar"} aria-label={rail ? "Expand sidebar" : "Collapse sidebar"} aria-pressed={rail} onclick={() => { ui.rail = !ui.rail; saveUi(); }}><Icon name={rail ? "forward" : "back"} size={17} /></button>{/if}
  </div>
</aside>

<style>
  .nav { display: flex; flex-direction: column; width: 232px; height: 100%; padding: 14px 6px 6px calc(var(--gut) - 10px); }
  .place, .list { display: flex; align-items: center; gap: 13px; width: 100%; min-width: 0; padding: 0 10px; border-radius: var(--r-s); font-size: var(--t3); font-weight: 600; text-align: left; color: var(--ink-2); transition: color var(--motion-fast); }
  .place { height: 40px; }
  .list { height: 48px; gap: 11px; }
  :is(.place, .list):hover, [aria-current=page] { color: var(--ink); }
  .list:hover .cover { filter: brightness(1.15); }
  .place :global(svg), .list .cover { transition: color var(--motion-normal), filter var(--motion-fast); }
  .place[aria-current=page] :global(svg) { color: var(--highlight); }
  .list[aria-current=page] { color: var(--highlight); }
  .cover { width: 36px; height: 36px; }
  .head { display: flex; align-items: center; justify-content: space-between; margin: 18px 0 4px; padding: 0 4px 0 10px; }
  .lists { flex: 1; min-height: 0; overflow-y: auto; scrollbar-width: none; mask-image: linear-gradient(#000 calc(100% - 22px), transparent); }
  .foot { display: flex; align-items: center; padding-top: 6px; }
  .rail { width: 68px; padding-left: 12px; }
  .rail .place, .rail .list { justify-content: center; padding: 0; }
  .rail .lists { margin-top: 12px; }
  .rail .foot { flex-direction: column; }
</style>
