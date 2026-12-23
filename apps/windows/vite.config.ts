import { defineConfig, type Plugin } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";

// Benchmark-only (`vite build --mode fixture`): route the Tauri JS API through synthetic fixtures (src/fixtures). Never active in production builds.
const fixtures = (mode: string): Plugin[] => mode !== "fixture" ? [] : [{
  name: "music-fixtures", enforce: "pre",
  resolveId(source, importer) {
    if (importer?.includes("/src/fixtures/") || importer?.includes("\\src\\fixtures\\")) return null;
    if (source === "@tauri-apps/api/core") return fileURLToPath(new URL("./src/fixtures/invoke.ts", import.meta.url));
    if (source === "@tauri-apps/api/event") return fileURLToPath(new URL("./src/fixtures/event.ts", import.meta.url));
    return null;
  },
}];

export default defineConfig(({ mode }) => ({
  plugins: [...fixtures(mode), tailwindcss(), svelte()],
  resolve: { alias: { $lib: fileURLToPath(new URL("./src/lib", import.meta.url)) } },
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  build: { target: "es2022", outDir: mode === "fixture" ? "dist-fixture" : "dist", emptyOutDir: true },
}));
