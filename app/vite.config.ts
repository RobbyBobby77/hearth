import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";

// Tauri expects a fixed dev port and serves the built `dist/` in release.
export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  base: "./",
  clearScreen: false,
  server: { port: 5199, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: {
    target: "es2022",
    sourcemap: false,
    // Single-chunk build for static design previews (HEARTH_PREVIEW=1).
    rollupOptions: process.env.HEARTH_PREVIEW ? { output: { inlineDynamicImports: true } } : {},
  },
});
