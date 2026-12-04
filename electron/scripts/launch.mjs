#!/usr/bin/env node
// Starts the dev Electron app after checking that Chromium's sandbox can start on this host.
//
// On Ubuntu 23.10+ AppArmor blocks unprivileged user namespaces
// (kernel.apparmor_restrict_unprivileged_userns=1), so Chromium falls back to the setuid
// helper node_modules/electron/dist/chrome-sandbox, which npm installs owned by the user.
// Electron then aborts with "The SUID sandbox helper binary was found, but is not configured
// correctly". This script detects that state and explains the fix instead of crashing.
//
// Fixes, best first:
//   npm run setup-sandbox     one-time AppArmor profile for this Electron binary (sudo; keeps the sandbox)
//   HERTZSCAPE_NO_SANDBOX=1   dev-only escape hatch: runs Chromium without its OS sandbox
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const electronBin = require("electron"); // path to the binary

export const PROFILE_NAME = "hertzscape-electron-dev";

export function sandboxProblem({
  platform = process.platform,
  readFile = (p) => fs.readFileSync(p, "utf8"),
  stat = (p) => fs.statSync(p),
  exists = (p) => fs.existsSync(p),
  bin = electronBin,
} = {}) {
  if (platform !== "linux") return null;
  let restricted = false;
  try {
    restricted = readFile("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").trim() === "1";
  } catch {
    return null; // no such sysctl: user namespaces are not restricted by AppArmor
  }
  if (!restricted) return null;
  if (exists(`/etc/apparmor.d/${PROFILE_NAME}`)) return null;
  const helper = path.join(path.dirname(bin), "chrome-sandbox");
  try {
    const st = stat(helper);
    if (st.uid === 0 && (st.mode & 0o4000) !== 0) return null; // setuid root helper works
  } catch {
    /* missing helper: Chromium cannot sandbox either */
  }
  return { helper, bin };
}

function explain({ helper }) {
  const lines = [
    "",
    "Hertzscape: Electron's sandbox cannot start on this machine.",
    "  AppArmor restricts unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns=1),",
    `  and ${helper}`,
    "  is not owned by root with mode 4755, so Chromium would abort.",
    "",
    "Fix (one time, needs sudo; keeps the sandbox on):",
    "  npm run setup-sandbox",
    "",
    "Or, for this run only and without the OS sandbox (development only):",
    "  HERTZSCAPE_NO_SANDBOX=1 npm start",
    "",
  ];
  process.stderr.write(lines.join("\n"));
}

/** Spawn Electron on this app (after the sandbox check) and mirror its exit code. */
export function start({ env = process.env, extraArgs = process.argv.slice(2) } = {}) {
  const args = [ROOT, ...extraArgs];
  if (process.env.HERTZSCAPE_NO_SANDBOX === "1") {
    process.stderr.write("Hertzscape: HERTZSCAPE_NO_SANDBOX=1, starting Chromium with --no-sandbox (development only).\n");
    args.unshift("--no-sandbox");
  } else {
    const problem = sandboxProblem();
    if (problem) {
      explain(problem);
      process.exit(1);
    }
  }
  const child = spawn(electronBin, args, { stdio: "inherit", cwd: ROOT, env });
  for (const sig of ["SIGINT", "SIGTERM"]) process.on(sig, () => child.kill(sig));
  child.on("exit", (code, signal) => process.exit(signal ? 1 : (code ?? 0)));
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) start();
