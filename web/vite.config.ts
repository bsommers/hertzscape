import { defineConfig } from "vite";

export default defineConfig({
  // The wasm-bindgen `--target web` module loads `sa_wasm_bg.wasm` via `new URL(..., import.meta.url)`,
  // which Vite resolves and copies as an asset.
  build: { target: "es2022" },
  server: { fs: { allow: [".."] } },
});
