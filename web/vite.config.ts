import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// The build goes to assets/web, which `ork` carries inside its binary: fixed file names, so the
// Rust side can name them.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: "../assets/web",
    emptyOutDir: true,
    rollupOptions: {
      output: {
        entryFileNames: "app.js",
        assetFileNames: "app[extname]",
        codeSplitting: false,
      },
    },
  },
  test: { environment: "jsdom", globals: true, setupFiles: ["src/setup.ts"] },
});
