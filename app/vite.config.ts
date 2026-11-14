import { defineConfig } from "vite";

// Tauri drives the dev server, so the port is fixed and failure to bind must be
// loud rather than silently moving to another port the app is not pointed at.
export default defineConfig({
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "safari15",
    sourcemap: true,
  },
});
