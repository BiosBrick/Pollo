import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
  // noVNC usa "await" fuori dalle funzioni: serve anche in sviluppo, non solo nella build.
  optimizeDeps: { esbuildOptions: { target: "es2022" } },
  build: { target: "es2022", chunkSizeWarningLimit: 1500 },
});
