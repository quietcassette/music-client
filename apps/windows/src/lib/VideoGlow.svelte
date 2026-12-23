<script lang="ts">
  // The video's own colours behind it, moving with the picture. The backend reads them once from a small copy of the video (bars.rs):
  // tiny pictures, a few per second. Here two neighbours are blended at the playing position and drawn soft and large.
  import { onDestroy } from "svelte";
  import { api, type VideoColors } from "../api";
  import { playhead } from "./clock.svelte";
  import { fxMs } from "./theme.svelte";
  import { video } from "./video.svelte";
  let { ready = $bindable(false) }: { ready?: boolean } = $props();

  const W = 16, H = 9; // bars.rs TINY
  let out: HTMLCanvasElement;
  const tiny = new OffscreenCanvas(W, H), mix = tiny.getContext("2d")!;
  let colors: VideoColors | null = null;
  let sheets: ImageBitmap[] = [];
  let drawn = "";
  const drop = () => { ready = false; colors = null; drawn = ""; for (const s of sheets) s.close(); sheets = []; };

  const id = $derived(video.status.colors ? video.status.video_id : null);
  let run = 0;
  $effect(() => {
    const v = id, mine = ++run;
    drop();
    if (!v) return;
    void (async () => {
      const c = await api.videoColors(v);
      const got = c ? await Promise.all(c.sheets.map(async (s) => { const i = new Image(); i.src = s; await i.decode(); return createImageBitmap(i); })) : [];
      if (mine !== run || !c) { for (const s of got) s.close(); return; }
      colors = c; sheets = got; draw(); ready = true;
    })().catch(() => {});
  });

  /** The video's time while the song's own sound plays. A stretch the video does not share holds the last picture. */
  function videoTime(ms: number) {
    const m = colors!.map;
    if (!m.length) return ms;
    let s = m[0];
    for (const x of m) if (x.start_ms <= ms) s = x;
    return s.twin_start_ms + Math.max(0, Math.min(ms - s.start_ms, s.duration_ms));
  }

  function put(n: number) {
    const c = colors!, per = c.cols * c.rows, k = n % per;
    mix.drawImage(sheets[(n / per) | 0], (k % c.cols) * W, ((k / c.cols) | 0) * H, W, H, 0, 0, W, H);
  }
  function draw() {
    if (!colors) return;
    const end = sheets.length * colors.cols * colors.rows - 1;
    const at = Math.max(0, Math.min((videoTime(playhead()) / 1000) * colors.rate, end)), n = Math.floor(at), f = Math.round((at - n) * 8) / 8;
    const [x, y, w, h] = video.part ?? [0, 0, 1, 1], now = `${n}:${f}:${x}:${y}:${w}`;
    if (now === drawn) return;
    drawn = now;
    mix.globalAlpha = 1; put(n);
    if (f && n < end) { mix.globalAlpha = f; put(n + 1); }
    const g = out.getContext("2d")!, cw = out.width, ch = out.height, pad = 10;
    g.imageSmoothingQuality = "high";
    g.filter = "blur(5px) saturate(1.3) brightness(.8)"; // lyrics stay readable beside a white scene
    g.drawImage(tiny, x * W, y * H, w * W, h * H, -pad, -pad, cw + 2 * pad, ch + 2 * pad);
  }
  const t = setInterval(draw, fxMs(1) ? 66 : 1000);
  onDestroy(() => { clearInterval(t); run++; drop(); });
</script>

<canvas bind:this={out} width="80" height="45" class:ready></canvas>

<style>
  canvas { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; transition: opacity .9s ease; }
  .ready { opacity: .72; }
</style>
