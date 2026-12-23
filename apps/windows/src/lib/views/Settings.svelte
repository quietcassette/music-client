<script lang="ts">
  import ChannelList from "../ChannelList.svelte";
  import { channels, loadChannels } from "../channels.svelte";
  import { api, type Settings, type UpdateSettings } from "../../api";
  import { fail, toast, ui, refreshLikes, refreshPlaylists, lyricsPrefs } from "../state.svelte";
  import { onDestroy } from "svelte";
  import { applyLook, theme, theater, look, PRESETS, resetLook, isDefaultLook } from "../theme.svelte";
  import { Button } from "$lib/components/ui/button/index.js";
  import * as Tabs from "$lib/components/ui/tabs/index.js";
  import { Slider } from "$lib/components/ui/slider/index.js";
  import { Switch } from "$lib/components/ui/switch/index.js";
  import { saveUi } from "../state.svelte";
  import { upd, describe } from "../updates.svelte";
  import { local } from "../local.svelte";
  import AudioFx from "../AudioFx.svelte";

  let us = $state<UpdateSettings | null>(null);
  let tokenText = $state("");
  let repoText = $state("");
  let updMsg = $state("");
  async function loadUpd() {
    try { us = await api.updateSettings(); repoText = us.repo; } catch (e) { fail(e); }
  }
  $effect(() => { loadUpd(); });
  async function updSet(key: string, value: string) {
    updMsg = "";
    try { await api.updateSetSetting(key, value); await loadUpd(); } catch (e) { updMsg = String(e); }
  }
  async function saveToken() {
    updMsg = "";
    try { await api.updateTokenSet(tokenText); tokenText = ""; await loadUpd(); updMsg = "Token saved."; } catch (e) { updMsg = String(e); }
  }
  async function removeToken() {
    updMsg = "";
    try { await api.updateTokenClear(); await loadUpd(); updMsg = "Token removed."; } catch (e) { updMsg = String(e); }
  }
  const busy = $derived(["checking", "downloading", "verifying"].includes(upd.s.state));

  let { tab = "general", query = "" }: { tab?: string; query?: string } = $props();
  // Which settings pane each section lives on, and the words a settings search matches against.
  const PANES: Record<string, { tab: string; words: string }> = {
    appearance: { tab: "appearance", words: "appearance theme palette accent colour color hue radius effects motion animation theater controls" },
    account: { tab: "account", words: "account sign in google cookie session sign out" },
    audio: { tab: "playback", words: "audio quality data saver cache clear storage playback similar songs autoplay radio queue recommendations" },
    effects: { tab: "sound", words: "sound audio equalizer eq bass treble preset normalize normalization loudness gapless crossfade speed tempo pitch semitone output device speakers headphones" },
    local: { tab: "local", words: "local files folders music on this pc own songs scan mp3 flac" },
    lyrics: { tab: "lyrics", words: "lyrics synced timed lrclib provider fallback plain text" },
    history: { tab: "general", words: "history search sync listening stats statistics privacy export clear" },
    discord: { tab: "discord", words: "discord rich presence application id" },
    token: { tab: "account", words: "token provider endpoint po token" },
    updates: { tab: "updates", words: "updates version check download install github release token repository" },
    tray: { tab: "general", words: "tray close background playback" },
  };
  const q = $derived(query.trim().toLowerCase());
  const vis = (id: string) => (q ? (PANES[id].words + " " + id).includes(q) || q.split(/\s+/).every((w) => (PANES[id].words + " " + id).includes(w)) : PANES[id].tab === tab);

  let s = $state<Settings | null>(null);
  let cache = $state({ usage_bytes: 0, cap_bytes: 0 });
  let cookieText = $state("");
  let importMsg = $state("");
  let importing = $state(false);
  let appId = $state("");
  let endpoint = $state("");

  let loadFailed = $state(false);
  async function load() {
    loadFailed = false;
    try {
      s = await api.settings();
      appId = s.discord_app_id;
      endpoint = s.token_endpoint;
      ui.auth = await api.authState();
      cache = await api.cacheInfo();
    } catch { loadFailed = true; }
  }
  $effect(() => { load(); });

  let signingIn = $state(false);
  let unlistenSignin: (() => void) | undefined;
  api.onSignin(async (r) => {
    signingIn = false;
    if (r.ok) {
      ui.auth = r.state ?? (await api.authState());
      importMsg = ui.auth === "authenticated" ? "Signed in." : `Session state: ${ui.auth}`;
      if (ui.auth === "authenticated") { void loadChannels(); await refreshLikes(); await refreshPlaylists(); }
    } else importMsg = r.error ?? "Sign-in failed";
  }).then((u) => (unlistenSignin = u));
  onDestroy(() => unlistenSignin?.());
  async function signInGoogle() {
    signingIn = true; importMsg = "";
    try { await api.signInGoogle(); } catch (e) { signingIn = false; importMsg = String(e); }
  }

  async function set(key: string, value: string) {
    try { await api.setSetting(key, value); await load(); } catch (e) { fail(e); }
  }
  async function doImport() {
    importing = true; importMsg = "";
    try {
      ui.auth = await api.importCookies(cookieText);
      cookieText = "";
      importMsg = ui.auth === "authenticated" ? "Signed in." : `Session state: ${ui.auth}`;
    } catch (e) { importMsg = String(e); }
    importing = false;
  }
  async function signOut() {
    try { await api.signOut(); ui.auth = await api.authState(); toast("Signed out. Local credentials removed."); } catch (e) { fail(e); }
  }
  const size = (b: number) => (b >= 1e9 ? (b / 1e9).toFixed(1).replace(".0", "") + " GB" : Math.round(b / 1e6) + " MB");
  const later = (f: () => void) => setTimeout(f, 350);
  const authText = $derived(({ authenticated: "Signed in", guest: "Guest (not signed in)", no_session: "Not signed in", invalid_or_expired: "Session expired: import a fresh session", validating: "Checking session…", temporarily_unavailable: "Temporarily unavailable" } as Record<string, string>)[ui.auth] ?? ui.auth);
  const presets = [["data_saver", "Data saver"], ["normal", "Normal"], ["high", "High"], ["maximum", "Maximum"]];
  const rpcText = $derived(({ connected: "Connected to Discord", disconnected: "Discord is not running (retrying in the background)", no_app_id: "Enter a Discord Application ID to enable", disabled: "Off" } as Record<string, string>)[s?.discord_status ?? "disabled"]);
</script>

<div class="settings">
  {#if loadFailed}<p class="retry" role="alert">Couldn’t refresh settings. <button data-slot="raw" onclick={load}>Retry</button></p>{/if}
  {#if s}
    {#if q && !Object.keys(PANES).some(vis)}<p class="s">No matching settings.</p>{/if}
    {#if vis("appearance")}<section>
      {#if q}<h3>Appearance</h3>{/if}
      <p class="s">Palette</p>
      <div class="flex flex-wrap gap-2" role="radiogroup" aria-label="Palette">
        {#each PRESETS as p}
          <Button variant={look.preset === p.id ? "secondary" : "outline"} size="sm" role="radio" aria-checked={look.preset === p.id} onclick={() => { look.preset = p.id; saveUi(); }}>
            <span class="size-3.5 rounded-full border border-white/20" style="background:{p.color}"></span>{p.label}
          </Button>
        {/each}
      </div>
      <p class="s mt-4">Accent colour</p>
      <Tabs.Root value={theme.mode} onValueChange={(v) => { theme.mode = v as typeof theme.mode; saveUi(); }}>
        <Tabs.List class="h-auto max-w-full flex-wrap">
          {#each [["preset", "Palette"], ["adaptive", "Album art"], ["fixed", "Custom"], ["neutral", "Neutral"]] as [v, label]}
            <Tabs.Trigger value={v}>{label}</Tabs.Trigger>
          {/each}
        </Tabs.List>
      </Tabs.Root>
      {#if theme.mode === "fixed"}
        <p class="inline"><input type="color" aria-label="Accent colour" value={theme.fixed} oninput={(e) => { theme.fixed = e.currentTarget.value; }} onchange={saveUi} /> <span class="s">Used for buttons, progress and highlights.</span></p>
      {/if}
      <div class="mt-4 grid max-w-md gap-4">
        <label class="grid gap-2 text-sm">Background tint ({look.hue ?? "from palette"})
          <Slider type="single" min={0} max={360} step={1} value={look.hue ?? 326} onValueChange={(v) => { look.hue = v; }} onValueCommit={() => saveUi()} />
        </label>
      </div>
      <div class="mt-4"><Button variant="outline" size="sm" disabled={isDefaultLook()} onclick={() => { resetLook(); saveUi(); }}>Reset appearance</Button></div>
      <p class="s mt-4">Effects</p>
      <Tabs.Root value={theme.effects} onValueChange={(v) => { theme.effects = v as typeof theme.effects; saveUi(); }}>
        <Tabs.List class="h-auto max-w-full flex-wrap">
          {#each [["reduced", "Reduced"], ["balanced", "Balanced"], ["cinematic", "Cinematic"]] as [v, label]}
            <Tabs.Trigger value={v}>{label}</Tabs.Trigger>
          {/each}
        </Tabs.List>
      </Tabs.Root>
      <p class="s">Reduced is always used when Windows reduced motion is on.</p>
      <p class="s mt-4">Text size</p>
      <Tabs.Root value={String(look.scale)} onValueChange={(v) => { look.scale = Number(v); applyLook(); saveUi(); }}>
        <Tabs.List class="h-auto max-w-full flex-wrap">
          {#each [90, 95, 100, 105, 110] as sc}
            <Tabs.Trigger value={String(sc)}>{sc}%</Tabs.Trigger>
          {/each}
        </Tabs.List>
      </Tabs.Root>
      <label class="mt-3 flex items-center gap-3 text-sm"><Switch checked={look.ambient} onCheckedChange={(v) => { look.ambient = v; saveUi(); }} /> Tint the background with album art</label>
      <label class="mt-3 flex items-center gap-3 text-sm"><Switch checked={theater.autohide} onCheckedChange={(v) => { theater.autohide = v; saveUi(); }} /> Auto-hide Theater controls in full screen</label>
    </section>{/if}

    {#if vis("account")}<section>
      {#if q}<h3>Account</h3>{/if}
      <p>Status: <b>{authText}</b> {#if ui.auth === "authenticated"}<button onclick={signOut}>Sign out</button>{/if}</p>
      {#if channels.all.length > 1}
        <h3>Channel</h3>
        <p class="s">Each channel of your account has its own playlists and likes.</p>
        <ChannelList />
      {/if}
      <p><button class="primary" disabled={signingIn} onclick={signInGoogle}>{signingIn ? "Waiting for sign-in window…" : "Sign in with Google"}</button> <span class="s">{importMsg}</span></p>
      <p class="s">Opens Google’s own sign-in page in a temporary window. This app never sees your password.</p>
      <details>
        <summary>Sign in with a cookie instead</summary>
        <ol class="s">
          <li>Open <b>music.youtube.com</b> in your browser and sign in.</li>
          <li>Open the developer tools (F12), go to the <b>Network</b> tab and reload the page.</li>
          <li>Click any request to <code>music.youtube.com</code>, find the <b>Cookie</b> request header and copy its value.</li>
          <li>Paste it below and press Import. Windows encrypts it for your account on this PC, and it is never logged.</li>
        </ol>
        <label for="cookies" class="s">Cookie header value or cookies.txt contents</label>
        <textarea id="cookies" rows="4" bind:value={cookieText} placeholder="Cookie header or cookies.txt"></textarea>
        <p><button disabled={!cookieText.trim() || importing} onclick={doImport}>Import session</button></p>
      </details>
    </section>{/if}

    {#if vis("audio")}<section>
      <h3>Audio quality</h3>
      <div class="seg" role="radiogroup" aria-label="Audio quality">
        {#each presets as [v, label]}
          <button role="radio" aria-checked={s.quality === v} class:on={s.quality === v} onclick={() => set("quality", v)}>{label}</button>
        {/each}
      </div>
      <p class="s">Applies from the next song.</p>
    </section>
    <section>
      <h3>Similar songs</h3>
      <label class="flex items-center gap-3 text-sm">
        <Switch checked={s.similar_enabled} onCheckedChange={(v) => set("queue.similar", v ? "1" : "0")} />
        <span>Keep playing similar songs</span>
      </label>
      <p class="s mt-1.5">When little is left in the queue, songs like the one playing are added after yours.</p>
    </section>
    <section>
      <h3>Audio cache</h3>
      <p class="s">Songs you play are cached on this PC so they start faster next time. Using {size(cache.usage_bytes)}{cache.cap_bytes ? " of " + size(cache.cap_bytes) : ""}.</p>
      <div class="seg" role="group" aria-label="Audio cache size">
        {#each [0, 256, 512, 1000, 2000, 5000] as mb}
          <button class:on={cache.cap_bytes === mb * 1e6} onclick={async () => { await api.setCacheCapMb(mb); later(async () => (cache = await api.cacheInfo())); }}>{mb === 0 ? "Off" : mb >= 1000 ? mb / 1000 + " GB" : mb + " MB"}</button>
        {/each}
      </div>
      <p><button onclick={async () => { await api.clearCache(); later(async () => { cache = await api.cacheInfo(); toast("Cached audio cleared"); }); }}>Clear cached audio</button></p>
    </section>{/if}

    {#if vis("effects")}<section><AudioFx /></section>{/if}

    {#if vis("lyrics")}<section>
      {#if q}<h3>Lyrics</h3>{/if}
      <label class="flex items-center gap-3 text-sm">
        <Switch checked={s.lrclib_enabled} onCheckedChange={async (v) => { await set("lyrics.lrclib", v ? "1" : "0"); lyricsPrefs.lrclib = v; }} />
        <span>Synced lyrics from LRCLIB</span>
      </label>
      <p class="s mt-2">Looks up lyrics that follow the song. This sends the title, artist, album and length to <code>lrclib.net</code>.</p>
      <p class="s">When this is off, or nothing is found, you get plain lyrics from YouTube Music.</p>
    </section>{/if}

    {#if vis("history")}<section>
      <h3>Listening stats</h3>
      <label class="flex items-center gap-3 text-sm">
        <Switch checked={s.stats_enabled} onCheckedChange={(v) => set("stats.enabled", v ? "1" : "0")} />
        <span>Keep listening stats</span>
      </label>
      <p class="s mt-1.5">Your stats stay on this PC and are never uploaded. Turning this off stops new listening from being counted and keeps what you already have.</p>
      <div class="mt-2 flex flex-wrap gap-2">
        <Button variant="outline" size="sm" onclick={async () => { try { const r = await api.statsExport(); toast(`Exported ${r.count} records to ${r.path}`); } catch (e) { fail(e); } }}>Export as JSON</Button>
        <Button variant="outline" size="sm" onclick={() => {
          ui.confirm = {
            title: "Clear listening statistics?",
            body: "All locally recorded listening time, play counts, streaks, and skip records for this account will be permanently deleted.",
            action: "Clear stats",
            run: async () => { try { await api.statsClear(); toast("Listening statistics cleared"); } catch (e) { fail(e); } },
          };
        }}>Clear stats…</Button>
      </div>
    </section>
    <section>
      <h3>History</h3>
      <label class="flex items-center gap-3 text-sm text-muted-foreground"><Switch checked={false} disabled /> Add plays to your YouTube Music history</label>
      <p class="s">Not available yet. Plays from this app don’t show up in your YouTube Music history.</p>
      <p><button onclick={async () => { try { await api.clearSearchHistory(); toast("Search history cleared"); } catch (e) { fail(e); } }}>Clear search history</button></p>
    </section>{/if}

    {#if vis("local")}<section>
      {#if q}<h3>Local files</h3>{/if}
      <p class="s">Music from these folders is shown under Local files. New and removed songs are noticed by themselves. Your files are never changed.</p>
      {#each local.s.roots as p (p)}
        <div class="inline"><span class="cut">{p}{local.s.missing.includes(p) ? " (not connected)" : ""}</span><button onclick={() => api.localRemoveFolder(p).catch(fail)}>Remove</button></div>
      {/each}
      <div class="inline"><button class="primary" onclick={() => api.localAddFolder(null).catch(fail)}>Add a folder</button>{#if local.s.roots.length}<button disabled={local.s.scanning} onclick={() => api.localScan()}>Look for new songs</button>{/if}</div>
      <p class="s" role="status">{local.s.scanning ? `Reading your files… ${local.s.done.toLocaleString()}` : `${local.s.songs.toLocaleString()} songs, ${local.s.albums.toLocaleString()} albums`}</p>
    </section>{/if}

    {#if vis("discord")}<section>
      {#if q}<h3>Discord</h3>{/if}
      <label class="flex items-center gap-3 text-sm"><Switch checked={s.discord_enabled} onCheckedChange={(v) => set("discord.enabled", v ? "1" : "0")} /> Enable Discord Rich Presence</label>
      <p class="s">Status: {rpcText}</p>
      {#if !s.discord_builtin}
      <label for="appid" class="s">Discord Application ID</label>
      <div class="inline">
        <input id="appid" type="text" inputmode="numeric" bind:value={appId} placeholder="e.g. 123456789012345678" />
        <button disabled={appId.trim() === s.discord_app_id} onclick={() => set("discord.app_id", appId)}>Save</button>
      </div>
      {/if}
    </section>{/if}

    {#if vis("token")}<section>
      <details open={!!q}>
        <summary>Advanced: token provider</summary>
        <p class="s mt-2">For testing only. Playback doesn’t use this address yet.</p>
        <label for="ep" class="s">Address on this PC</label>
        <div class="inline">
          <input id="ep" type="text" bind:value={endpoint} placeholder="http://127.0.0.1:4416" />
          <button disabled={endpoint.trim() === s.token_endpoint} onclick={() => set("token.endpoint", endpoint)}>Save</button>
        </div>
      </details>
    </section>{/if}

    {#if vis("updates")}<section>
      {#if q}<h3>Updates</h3>{/if}
      <p class="s">You have version {us?.version ?? "…"}. Nothing downloads or installs until you click.</p>
      <div class="inline">
        <button disabled={busy || upd.s.state === "ready"} onclick={() => { updMsg = ""; api.updateCheck(); }}>Check for updates</button>
        {#if upd.s.state === "available"}<button class="primary" onclick={() => api.updateDownload()}>Download</button>{/if}
        {#if upd.s.state === "downloading"}<button onclick={() => api.updateCancel()}>Cancel</button>{/if}
        {#if upd.s.state === "ready"}<button class="primary" onclick={() => api.updateInstall().catch((e) => (updMsg = String(e)))}>Install and restart</button>{/if}
      </div>
      <p class="s" role="status" aria-live="polite">{describe(upd.s)}</p>
      {#if upd.s.state === "downloading"}<progress max={upd.s.total} value={upd.s.received} aria-label="Download progress"></progress>{/if}
      {#if upd.s.state === "available" && upd.s.notes}<pre class="notes">{upd.s.notes}</pre>{/if}
      {#if upd.s.state === "failed" && upd.s.stage === "check"}<p class="s"><button onclick={() => api.updateCheck()}>Retry</button></p>{/if}
      {#if us}
        <label class="flex items-center gap-3 text-sm"><Switch checked={us.check_on_launch} onCheckedChange={(v) => updSet("check_on_launch", v ? "1" : "0")} /> Check for updates once a day</label>
        {#if updMsg}<p class="s" role="status">{updMsg}</p>{/if}
        <details class="adv" open={!!q}>
        <summary>Advanced: another repository</summary>
        <label for="updrepo" class="s">Release repository</label>
        <div class="inline">
          <input id="updrepo" type="text" bind:value={repoText} placeholder="owner/repository" />
          <button disabled={repoText.trim() === us.repo} onclick={() => updSet("repo", repoText)}>Save</button>
        </div>
        <label for="updtok" class="s">Access token (read-only). Only a private repository needs one. {us.has_token ? "A token is saved." : "No token saved."}</label>
        <div class="inline">
          <input id="updtok" type="password" autocomplete="off" spellcheck="false" bind:value={tokenText} placeholder={us.has_token ? "Paste a new token to replace it" : "Fine-grained token with Contents: read-only"} />
          <button disabled={tokenText.trim() === ""} onclick={saveToken}>Save</button>
          <button disabled={!us.has_token} onclick={removeToken}>Remove</button>
        </div>
        </details>
      {/if}
      <p class="s">Each download is checked against its published SHA-256 before it can be installed. The installer is not signed, so Windows may show a SmartScreen warning.</p>
    </section>{/if}

    {#if vis("tray")}<section>
      <h3>When you close the window</h3>
      <p class="s">Music keeps playing from the system tray. Use the tray icon to reopen the app or quit.</p>
    </section>{/if}
  {:else if !loadFailed}
    <p class="s">Loading…</p>
  {/if}
</div>

<style>
  .settings > section { display: flex; flex-direction: column; align-items: flex-start; gap: 10px; padding-bottom: 30px; overflow-wrap: anywhere; }
  .settings > section > :global(*) { min-width: 0; max-width: 100%; margin: 0; }
  .settings :global(h3) { margin: 0 0 2px; font-size: var(--t3); font-weight: 700; letter-spacing: -.01em; }
  .adv[open] { display: grid; gap: 10px; }
  .settings > section :global(.s) { font-size: var(--t4); }
  .settings :global(label:has([role=switch])) { display: flex; align-items: center; gap: 13px; font-size: var(--t4); font-weight: 600; }
  .inline { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; width: 100%; }
  .inline > input[type=text], .inline > input[type=password] { flex: 1; max-width: 380px; }
  textarea { width: 100%; margin-top: 4px; }
  .notes { max-height: 160px; padding: 10px 14px; border-radius: var(--r-s); background: var(--tone); font: inherit; font-size: var(--t4); white-space: pre-wrap; overflow: auto; }
  progress { width: 100%; }
  summary { font-size: var(--t4); font-weight: 600; cursor: pointer; }
  ol { margin: 6px 0; padding-left: 20px; }
  code { padding: 0 4px; border-radius: 3px; background: var(--tone); }
</style>
