import { _electron as electron, type ElectronApplication, type Page } from "@playwright/test";
import { existsSync } from "node:fs";
import path from "node:path";

export const ROOT = path.resolve(__dirname, "..");
export const FAKE_SIDECAR = path.join(ROOT, "tests", "fake-sidecar.mjs");
export const STUB_DIR = path.join(ROOT, "stub");

/**
 * Sidecar selection: HERTZSCAPE_TEST_SIDECAR=fake|real|auto (default auto). `real` uses HERTZSCAPE_BIN
 * or $CARGO_TARGET_DIR/{release,debug}/hertzscape; auto falls back to the fake when none is built.
 */
export function sidecarBinary(): { bin: string; kind: "real" | "fake" } {
  const mode = process.env.HERTZSCAPE_TEST_SIDECAR ?? "auto";
  if (mode === "fake") return { bin: FAKE_SIDECAR, kind: "fake" };
  const candidates = [process.env.HERTZSCAPE_BIN];
  const target = process.env.CARGO_TARGET_DIR ?? "/datanapps/cargo-target/spectrum-analyzer";
  for (const p of ["release", "debug"]) candidates.push(path.join(target, p, "hertzscape"));
  const real = candidates.find((c) => c && existsSync(c));
  if (real) return { bin: real, kind: "real" };
  if (mode === "real") throw new Error("HERTZSCAPE_TEST_SIDECAR=real but no hertzscape binary was found");
  return { bin: FAKE_SIDECAR, kind: "fake" };
}

export interface Launched {
  app: ElectronApplication;
  page: Page;
  state: { sidecarPid?: number; port: number; webDir: string; stub: boolean; binary: string; via: string; webPreferences: Record<string, unknown> };
}

export async function launch(extraEnv: Record<string, string> = {}): Promise<Launched> {
  const { bin } = sidecarBinary();
  const env: Record<string, string> = {};
  for (const [k, v] of Object.entries(process.env)) if (v !== undefined) env[k] = v;
  delete env.HERTZSCAPE_WEB_URL;
  Object.assign(
    env,
    {
      HERTZSCAPE_BIN: bin,
      // The stub page keeps these tests independent of the web viewer build (T8); set
      // HERTZSCAPE_TEST_WEB=dist to run them against web/dist instead.
      HERTZSCAPE_WEB_DIR: process.env.HERTZSCAPE_TEST_WEB === "dist" ? path.join(ROOT, "..", "web", "dist") : STUB_DIR,
      HERTZSCAPE_TEST_NO_EXTERNAL: "1",
      // Without this, a running installed Hertzscape holds the single-instance lock and every
      // test instance quits at once ("Target page, context or browser has been closed").
      HERTZSCAPE_ALLOW_MULTI: "1",
    },
    extraEnv,
  );
  const app = await electron.launch({ args: [ROOT], env, cwd: ROOT });
  const page = await app.firstWindow();
  await page.waitForLoadState("domcontentloaded");
  const state = await app.evaluate(() => (globalThis as any).__hertzscape);
  return { app, page, state };
}

export function pidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

export async function waitGone(pid: number, ms = 5000): Promise<boolean> {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (!pidAlive(pid)) return true;
    await new Promise((r) => setTimeout(r, 50));
  }
  return !pidAlive(pid);
}
