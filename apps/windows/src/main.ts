import { mount } from "svelte";
import "./limusic.css";
import "./app.css";
import "./system.css";
import { getCurrentWindow } from "@tauri-apps/api/window";

// Keep artwork slots intact on transient CDN errors, including recycled virtual rows.
// Resource errors do not bubble. Components with their own empty state can still hide the image.
document.addEventListener("error", e => {
  if (e.target instanceof HTMLImageElement) e.target.classList.add("missing-art");
}, true);
document.addEventListener("load", e => {
  if (e.target instanceof HTMLImageElement) e.target.classList.remove("missing-art");
}, true);

// The mini-player is the same page loaded in a window labelled "mini" (see lib.rs mini_open). Each window loads
// only its own code: the mini window never pulls in the main app, and the main window never pulls in the mini.
const mini = getCurrentWindow().label === "mini";
// Fixture builds only (vite --mode fixture): navigation hook for the benchmark driver (main window only). Dead code in production.
if (import.meta.env.MODE === "fixture" && !mini) await import("./fixtures/hook");
const root = (await (mini ? import("./lib/MiniPlayer.svelte") : import("./App.svelte"))).default;
mount(root, { target: document.getElementById("app")! });
