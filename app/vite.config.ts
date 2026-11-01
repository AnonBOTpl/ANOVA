import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

// Port 1420 is the one `devUrl` in src-tauri/tauri.conf.json points at.
export default defineConfig({
  plugins: [vue()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    // The bundle is loaded by the Windows WebView2 inside Tauri, not by an
    // old browser, so the modern baseline is safe.
    target: "chrome110",
    outDir: "dist",
    emptyOutDir: true,
  },
});
