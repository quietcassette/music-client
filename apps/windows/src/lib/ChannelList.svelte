<script lang="ts">
  // The channels of the account, to choose one.
  import { channels, chooseChannel } from "./channels.svelte";
  import Icon from "./Icon.svelte";
</script>

<div class="chs" role="radiogroup" aria-label="YouTube channel">
  {#each channels.all as c (c.id)}
    <button data-slot="raw" class="chn" role="radio" aria-checked={c.chosen} disabled={channels.busy} onclick={() => chooseChannel(c.id)}>
      <span class="cover round">{#if c.photo}<img src={c.photo} alt="" referrerpolicy="no-referrer" />{:else}<span class="none"><Icon name="person" size={20} /></span>{/if}</span>
      <span class="who"><span class="nm cut">{c.name}</span><span class="t4 cut">{c.handle}</span></span>
      {#if c.chosen}<Icon name="check" size={20} />{/if}
    </button>
  {/each}
</div>

<style>
  .chs { display: grid; gap: 4px; }
  .chn { display: flex; align-items: center; gap: 13px; width: 100%; padding: 9px 11px; border-radius: var(--r-s); text-align: left; transition: background var(--motion-fast); }
  .chn:hover:enabled { background: var(--tone); }
  .chn[aria-checked=true] { color: var(--highlight); }
  .chn:disabled { opacity: .6; }
  .cover { width: 42px; height: 42px; }
  .who { flex: 1; min-width: 0; }
  .nm { display: block; font-size: var(--t3); font-weight: 600; }
  .who .t4 { display: block; }
</style>
