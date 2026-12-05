// prebuild/pretypecheck hook: the web viewer imports the Rust DSP compiled to WASM from
// src/wasm/pkg/ (generated, gitignored). Build it when it is missing so `npm run build` works
// from a fresh clone. To rebuild after changing crates/sa-wasm or sa-dsp: npm run wasm.
import { existsSync } from "node:fs";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const web = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
if (existsSync(path.join(web, "src/wasm/pkg/sa_wasm.js"))) process.exit(0);

console.log("ensure-wasm: src/wasm/pkg is missing; building it with scripts/build_wasm.sh (needs cargo + rustup)");
const r = spawnSync("bash", [path.join(web, "..", "scripts", "build_wasm.sh")], { stdio: "inherit" });
if (r.error) {
  console.error(`ensure-wasm: could not run bash: ${r.error.message}`);
  process.exit(1);
}
process.exit(r.status ?? 1);
