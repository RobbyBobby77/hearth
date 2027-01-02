import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";

// Match Tauri's devUrl and serve the built `dist/` in release.
export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  base: "./",
  clearScreen: false,
  server: { port: Number(process.env.HEARTH_E2E_VITE_PORT || 5199), strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: "es2022",
    sourcemap: false,
    // The offline preview embeds assets. Keep the PNGs out of production JS.
    assetsInlineLimit: process.env.HEARTH_PREVIEW ? () => true : undefined,
    // Single-chunk build for static design previews (HEARTH_PREVIEW=1).
    rollupOptions: process.env.HEARTH_PREVIEW ? { output: { inlineDynamicImports: true } } : {},
  },
});
