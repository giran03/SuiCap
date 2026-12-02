import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Tauri expects a fixed port and the page sources in ui/.
export default defineConfig({
  root: "ui",
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 1421, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/target/**"] } },
  // Unit tests cover plain .ts logic only; no component is imported, so no .svelte file is loaded.
  test: { include: ["editor/**/*.test.ts"], environment: "node" },
  build: { outDir: "../dist", emptyOutDir: true, target: "es2022" },
});
