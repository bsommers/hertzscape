// `npm run dev`: run the Electron shell against the Vite dev server (web/, `npm run dev` there)
// while still spawning the hertzscape sidecar. Override the URL with HERTZSCAPE_WEB_URL.
import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const electron = require("electron");
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const env = { ...process.env, HERTZSCAPE_WEB_URL: process.env.HERTZSCAPE_WEB_URL || "http://localhost:5173", HERTZSCAPE_DEVTOOLS: "1" };
const child = spawn(electron, [root], { stdio: "inherit", env });
for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => child.kill(s));
child.on("exit", (code) => process.exit(code ?? 0));
