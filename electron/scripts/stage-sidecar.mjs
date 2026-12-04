// Copies the release `hertzscape` sidecar into electron/sidecar/ for electron-builder's
// extraResources (which cannot take an absolute `from`, such as $CARGO_TARGET_DIR).
// Build it first: cargo build --release -p hertzscape
import { copyFileSync, existsSync, mkdirSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const electronDir = path.resolve(here, "..");
const repo = path.resolve(electronDir, "..");
const exe = process.platform === "win32" ? "hertzscape.exe" : "hertzscape";
const targetDir = process.env.CARGO_TARGET_DIR
  ? path.resolve(repo, process.env.CARGO_TARGET_DIR)
  : path.join(repo, "target");
const src = path.join(targetDir, "release", exe);
if (!existsSync(src)) {
  console.error(`stage-sidecar: ${src} not found. Run: cargo build --release -p hertzscape`);
  process.exit(1);
}
const outDir = path.join(electronDir, "sidecar");
rmSync(outDir, { recursive: true, force: true });
mkdirSync(outDir, { recursive: true });
copyFileSync(src, path.join(outDir, exe));
console.log(`stage-sidecar: ${src} -> ${path.join(outDir, exe)}`);
