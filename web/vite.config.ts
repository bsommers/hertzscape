import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// lumagrid is a `file:` dependency symlinked from ~/src/graphics/lumagrid (no node_modules of its
// own), so its bare imports of react/three must resolve to this package's copies: `dedupe`.
const lumagridDir = fileURLToPath(new URL("../../graphics/lumagrid", import.meta.url));

export default defineConfig({
  plugins: [react()],
  // Relative asset URLs: the same build works from `hertzscape serve`, a sub-path, or Electron.
  base: "./",
  resolve: {
    dedupe: ["react", "react-dom", "three", "@react-three/fiber", "@react-three/drei", "scheduler"],
  },
  // The wasm-bindgen `--target web` module loads `sa_wasm_bg.wasm` via `new URL(..., import.meta.url)`,
  // which Vite resolves and copies as an asset.
  // assetsInlineLimit 0: never inline assets as data: URLs (the mic worklet must load from 'self'
  // under the Electron CSP).
  build: { target: "es2022", chunkSizeWarningLimit: 2000, assetsInlineLimit: 0 },
  server: { fs: { allow: ["..", lumagridDir] } },
  preview: { port: 4173, strictPort: true },
});
