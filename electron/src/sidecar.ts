// Sidecar lifecycle: locate the `hertzscape` binary, pick a free loopback port, spawn
// `hertzscape serve`, wait for /healthz, and make sure the child never outlives us (E-01).
import { spawn, type ChildProcess } from "node:child_process";
import { randomBytes } from "node:crypto";
import { accessSync, constants, existsSync, statSync } from "node:fs";
import { createServer } from "node:net";
import path from "node:path";

const EXE = process.platform === "win32" ? "hertzscape.exe" : "hertzscape";
const STDERR_TAIL_BYTES = 8 * 1024;

export interface BinaryCandidate {
  path: string;
  via: "HERTZSCAPE_BIN" | "resources" | "CARGO_TARGET_DIR" | "PATH";
}

function isExecutable(p: string): boolean {
  try {
    if (!statSync(p).isFile()) return false;
    if (process.platform !== "win32") accessSync(p, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/** Binary lookup order: HERTZSCAPE_BIN, bundled resources, $CARGO_TARGET_DIR/{release,debug}, PATH. */
export function findBinary(env: NodeJS.ProcessEnv = process.env, resourcesPath?: string): BinaryCandidate | null {
  const fromEnv = env.HERTZSCAPE_BIN;
  if (fromEnv) {
    // An explicit override that does not exist is a configuration error, not a reason to fall through.
    return isExecutable(fromEnv) ? { path: path.resolve(fromEnv), via: "HERTZSCAPE_BIN" } : null;
  }
  if (resourcesPath) {
    const p = path.join(resourcesPath, "bin", EXE);
    if (isExecutable(p)) return { path: p, via: "resources" };
  }
  if (env.CARGO_TARGET_DIR) {
    for (const profile of ["release", "debug"]) {
      const p = path.join(env.CARGO_TARGET_DIR, profile, EXE);
      if (isExecutable(p)) return { path: p, via: "CARGO_TARGET_DIR" };
    }
  }
  for (const dir of (env.PATH ?? "").split(path.delimiter)) {
    if (!dir) continue;
    const p = path.join(dir, EXE);
    if (isExecutable(p)) return { path: p, via: "PATH" };
  }
  return null;
}

/** Asks the OS for a free ephemeral port on 127.0.0.1 (never a hardcoded port; plan §adversarial). */
export function pickFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const srv = createServer();
    srv.unref();
    srv.on("error", reject);
    srv.listen(0, "127.0.0.1", () => {
      const addr = srv.address();
      const port = typeof addr === "object" && addr ? addr.port : 0;
      srv.close(() => (port ? resolve(port) : reject(new Error("could not allocate a port"))));
    });
  });
}

/** 32 random bytes, hex encoded. */
export function newToken(): string {
  return randomBytes(32).toString("hex");
}

export interface SidecarOptions {
  binary: string;
  port: number;
  token: string;
  webDir: string | null;
  /** Extra allowed browser origin (dev mode: the Vite dev server). */
  cors?: string;
  extraArgs?: string[];
}

export class SidecarError extends Error {
  constructor(
    message: string,
    readonly stderrTail: string,
  ) {
    super(message);
  }
}

export class Sidecar {
  readonly port: number;
  readonly token: string;
  private child: ChildProcess;
  private stderr = "";
  private exited = false;
  private exitInfo: { code: number | null; signal: NodeJS.Signals | null } | null = null;

  constructor(opts: SidecarOptions) {
    this.port = opts.port;
    this.token = opts.token;
    const args = ["serve", "--bind", "127.0.0.1", "--port", String(opts.port)];
    if (opts.webDir) args.push("--web-dir", opts.webDir);
    if (opts.cors) args.push("--cors", opts.cors);
    if (opts.extraArgs) args.push(...opts.extraArgs);
    // The token goes through the environment (HERTZSCAPE_TOKEN), not argv: argv is visible to
    // every local user via ps(1). `hertzscape serve` reads --token from this variable.
    const env = { ...process.env, HERTZSCAPE_TOKEN: opts.token };
    this.child = spawn(opts.binary, args, {
      env,
      stdio: ["ignore", "ignore", "pipe"],
      windowsHide: true,
    });
    this.child.stderr?.setEncoding("utf8");
    this.child.stderr?.on("data", (chunk: string) => {
      this.stderr = (this.stderr + chunk).slice(-STDERR_TAIL_BYTES);
    });
    this.child.on("error", (e) => {
      this.stderr += `\n[spawn error] ${e.message}`;
      this.exited = true;
    });
    this.child.on("exit", (code, signal) => {
      this.exited = true;
      this.exitInfo = { code, signal };
    });
  }

  get pid(): number | undefined {
    return this.child.pid;
  }

  get origin(): string {
    return `http://127.0.0.1:${this.port}`;
  }

  get wsUrl(): string {
    return `ws://127.0.0.1:${this.port}/ws`;
  }

  get stderrTail(): string {
    return this.stderr;
  }

  get running(): boolean {
    return !this.exited;
  }

  /** Polls GET /healthz until 200, the child exits, or the timeout elapses. */
  async waitHealthy(timeoutMs = 10_000): Promise<void> {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (this.exited) {
        const how = this.exitInfo
          ? this.exitInfo.signal
            ? `signal ${this.exitInfo.signal}`
            : `exit code ${this.exitInfo.code}`
          : "spawn failure";
        throw new SidecarError(`hertzscape serve exited before becoming healthy (${how})`, this.stderr);
      }
      try {
        const res = await fetch(`${this.origin}/healthz`, { signal: AbortSignal.timeout(1000) });
        if (res.status === 200) return;
      } catch {
        // not listening yet
      }
      await new Promise((r) => setTimeout(r, 100));
    }
    throw new SidecarError(`hertzscape serve did not answer /healthz within ${timeoutMs / 1000} s`, this.stderr);
  }

  /** Synchronous kill, safe to call from `process.on("exit")`. */
  killNow(): void {
    if (this.exited || this.child.pid === undefined) return;
    try {
      this.child.kill("SIGKILL");
    } catch {
      // already gone
    }
  }

  /** SIGTERM, then SIGKILL after `graceMs`. Resolves when the child has exited. */
  stop(graceMs = 2000): Promise<void> {
    if (this.exited || this.child.pid === undefined) return Promise.resolve();
    return new Promise((resolve) => {
      const timer = setTimeout(() => this.killNow(), graceMs);
      this.child.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
      try {
        this.child.kill("SIGTERM");
      } catch {
        clearTimeout(timer);
        resolve();
      }
    });
  }
}

/** Where the built web viewer lives: env override, packaged resources, repo web/dist, else the stub page. */
export function findWebDir(env: NodeJS.ProcessEnv, appRoot: string, resourcesPath?: string): { dir: string; stub: boolean } {
  const candidates: string[] = [];
  if (env.HERTZSCAPE_WEB_DIR) candidates.push(env.HERTZSCAPE_WEB_DIR);
  if (resourcesPath) candidates.push(path.join(resourcesPath, "web"));
  candidates.push(path.resolve(appRoot, "..", "web", "dist"));
  for (const c of candidates) {
    if (existsSync(path.join(c, "index.html"))) return { dir: path.resolve(c), stub: false };
  }
  // Packaged builds unpack the stub next to app.asar (the sidecar cannot read inside the archive).
  const stub = path.join(appRoot.replace(/app\.asar$/, "app.asar.unpacked"), "stub");
  return { dir: stub, stub: true };
}
