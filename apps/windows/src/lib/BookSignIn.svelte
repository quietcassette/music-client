<script lang="ts">
  // Connecting to the user's own Audiobookshelf. The password goes to the backend once and is not kept anywhere.
  import { api } from "../api";
  import { books, showBooks } from "./books.svelte";
  let { onclose }: { onclose?: () => void } = $props();
  let server = $state(books.s?.server ?? "");
  let user = $state(books.s?.user ?? "");
  let password = $state("");
  let busy = $state(false);
  let wrong = $state("");
  async function connect(e: Event | null, open = false) {
    e?.preventDefault();
    if (busy || !server.trim() || !user.trim()) return;
    busy = true; wrong = "";
    try { await api.booksSignIn(server, user, password, open); password = ""; await showBooks(); onclose?.(); } catch (x) { wrong = String(x); } finally { busy = false; }
  }
</script>

<form class="empty" onsubmit={connect}>
  <h2>Connect your Audiobookshelf</h2>
  <p>Your books play from your own server, or from this PC once downloaded. Your place is the same on every device.</p>
  <input class="field" type="text" placeholder="Server, like 192.168.1.20:13378" aria-label="Server address" spellcheck="false" autocomplete="off" bind:value={server} />
  <input class="field" type="text" placeholder="Name" aria-label="Name" spellcheck="false" autocomplete="off" bind:value={user} />
  <input class="field" type="password" placeholder="Password" aria-label="Password" autocomplete="off" bind:value={password} />
  {#if wrong === "unencrypted"}
    <div role="alert"><b>This server isn’t encrypted</b><p>At home that is fine. Away from home, others on the way could read your password and take over your account there.</p></div>
    <div class="row2"><button data-slot="raw" class="btn main" type="button" disabled={busy} onclick={() => connect(null, true)}>Connect anyway</button><button data-slot="raw" class="btn" type="button" onclick={() => (wrong = "")}>Cancel</button></div>
  {:else}
  {#if wrong}<p role="alert" class="wrong">{wrong}</p>{/if}
  <div class="row2">
    <button data-slot="raw" class="btn main" type="submit" disabled={busy || !server.trim() || !user.trim()}>{busy ? "Connecting…" : "Connect"}</button>
    {#if onclose}<button data-slot="raw" class="btn" type="button" onclick={onclose}>Cancel</button>{/if}
  </div>
  {/if}
  <p>The password is used once and not kept.</p>
</form>

<style>
  .field { width: min(100%, 380px); }
  .row2 { display: flex; gap: 8px; }
  .wrong { color: var(--highlight); }
</style>
