// Hertzscape desktop main process: spawn the `hertzscape serve` sidecar on a free loopback port with a
// random token, load the web viewer from it, and expose a narrow, validated IPC surface.
import { app, BrowserWindow, dialog, ipcMain, Menu, session, type IpcMainInvokeEvent } from "electron";
import { writeFile } from "node:fs/promises";
import path from "node:path";
import { CH, GLF1_HEADER_LEN, GLF1_MAGIC, MAX_GLF1_FRAME, MAX_RECORDING_BYTES, MAX_SNAPSHOT_BYTES, OPEN_EXTENSIONS, PNG_SIGNATURE, type MenuAction } from "./channels";
import { buildMenu } from "./menu";
import { buildCsp, installCsp, installNavigationGuards, installPermissionPolicy, secureWebPreferences } from "./security";
import { findBinary, findWebDir, newToken, pickFreePort, Sidecar, SidecarError } from "./sidecar";

const BG = "#02040a";
const APP_ROOT = path.resolve(__dirname, "..");
/** Window/taskbar icon on Linux and Windows (macOS takes the bundle icon). Packed into the asar via electron-builder `files`. */
const WINDOW_ICON = path.join(APP_ROOT, "build", "icon.png");
const HEALTH_TIMEOUT_MS = Number(process.env.HERTZSCAPE_HEALTH_TIMEOUT_MS) || 10_000;

app.setName("Hertzscape");

let sidecar: Sidecar | null = null;
let mainWindow: BrowserWindow | null = null;
/** Origin the renderer is allowed to live on (sidecar, or the Vite dev server in dev mode). */
let appOrigin: string | null = null;
let quitting = false;

// Exposed for the Playwright tests (main-process `evaluate`); never reachable from a renderer.
const testState = {
  sidecarPid: undefined as number | undefined,
  port: 0,
  webDir: "",
  stub: false,
  binary: "",
  via: "",
  webPreferences: {} as Record<string, unknown>,
};
(globalThis as Record<string, unknown>).__hertzscape = testState;

// ---- shutdown: the sidecar must never outlive us (E-01) -------------------------------------
async function stopSidecar(): Promise<void> {
  const s = sidecar;
  sidecar = null;
  if (s) await s.stop();
}

process.on("exit", () => sidecar?.killNow());
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
  process.on(sig, () => {
    sidecar?.killNow();
    app.quit();
    // If quit is blocked for any reason, do not linger.
    setTimeout(() => process.exit(0), 3000).unref();
  });
}
process.on("uncaughtException", (e) => {
  console.error("hertzscape: uncaught exception:", e);
  sidecar?.killNow();
  process.exit(1);
});

app.on("before-quit", (e) => {
  if (quitting || !sidecar) return;
  e.preventDefault();
  quitting = true;
  void stopSidecar().finally(() => app.quit());
});
app.on("window-all-closed", () => {
  // Hertzscape is a single-window app: closing it quits on every platform (and stops the sidecar).
  app.quit();
});
app.on("child-process-gone", (_e, d) => {
  if (d.type === "GPU" && d.reason !== "clean-exit") console.warn("GPU process gone:", d.reason);
});
app.on("render-process-gone", () => {
  // A crashed renderer leaves a dead window; tear down rather than keep a headless sidecar.
  sidecar?.killNow();
  app.quit();
});

// ---- IPC: allow-listed channels, sender-checked, args validated -------------------------------
function trustedSender(e: IpcMainInvokeEvent): boolean {
  const url = e.senderFrame?.url;
  if (!url || !appOrigin || !mainWindow || e.sender !== mainWindow.webContents) return false;
  try {
    return new URL(url).origin === appOrigin && e.senderFrame === mainWindow.webContents.mainFrame;
  } catch {
    return false;
  }
}

function guard<A extends unknown[], R>(fn: (...args: A) => Promise<R> | R) {
  return async (e: IpcMainInvokeEvent, ...args: unknown[]): Promise<R> => {
    if (!trustedSender(e)) throw new Error("hertzscape: IPC from an untrusted frame");
    return fn(...(args as A));
  };
}

/** Percent-encodes the characters the sa-ingest URI parser treats specially. */
export function fileUri(p: string): string {
  return "file:" + p.replace(/[%?&#]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase().padStart(2, "0"));
}

async function apiOpen(uri: string): Promise<number[]> {
  if (!sidecar) throw new Error("sidecar not running");
  const res = await fetch(`${sidecar.origin}/api/open`, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${sidecar.token}` },
    body: JSON.stringify({ uri }),
    signal: AbortSignal.timeout(15_000),
  });
  const body = (await res.json().catch(() => ({}))) as { stream_ids?: number[]; message?: string };
  if (!res.ok) throw new Error(body.message ?? `open failed: HTTP ${res.status}`);
  return Array.isArray(body.stream_ids) ? body.stream_ids : [];
}

async function openFileFlow(): Promise<{ path: string; name: string; streamIds: number[] } | null> {
  if (!mainWindow) return null;
  const r = await dialog.showOpenDialog(mainWindow, {
    title: "Open recording",
    properties: ["openFile"],
    filters: [
      { name: "Signals", extensions: [...OPEN_EXTENSIONS] },
      { name: "All files", extensions: ["*"] },
    ],
  });
  const file = r.canceled ? undefined : r.filePaths[0];
  if (!file) return null;
  try {
    const streamIds = await apiOpen(fileUri(file));
    return { path: file, name: path.basename(file), streamIds };
  } catch (e) {
    dialog.showErrorBox("Could not open file", `${path.basename(file)}: ${(e as Error).message}`);
    return null;
  }
}

function isPng(b: Uint8Array): boolean {
  return b.byteLength > PNG_SIGNATURE.length && PNG_SIGNATURE.every((v, i) => b[i] === v);
}

/** A `.glfs` recording: one or more `u32 LE length + GLF1 frame` records filling the buffer exactly. */
export function isGlfs(b: Uint8Array): boolean {
  if (b.byteLength === 0 || b.byteLength > MAX_RECORDING_BYTES) return false;
  const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
  let o = 0;
  while (o < b.byteLength) {
    if (b.byteLength - o < 4) return false;
    const n = dv.getUint32(o, true);
    o += 4;
    if (n < GLF1_HEADER_LEN || n > MAX_GLF1_FRAME || b.byteLength - o < n) return false;
    if (!GLF1_MAGIC.every((v, i) => b[o + i] === v)) return false;
    o += n;
  }
  return true;
}

async function saveGlfs(bytes: Uint8Array): Promise<string | null> {
  if (!mainWindow) return null;
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  const r = await dialog.showSaveDialog(mainWindow, {
    title: "Save recording",
    defaultPath: `hertzscape-${stamp}.glfs`,
    filters: [{ name: "Hertzscape recording (GLF1 frames)", extensions: ["glfs"] }],
  });
  if (r.canceled || !r.filePath) return null;
  await writeFile(r.filePath, bytes);
  return r.filePath;
}

async function savePng(bytes: Uint8Array): Promise<string | null> {
  if (!mainWindow) return null;
  const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
  const r = await dialog.showSaveDialog(mainWindow, {
    title: "Save snapshot",
    defaultPath: `hertzscape-${stamp}.png`,
    filters: [{ name: "PNG image", extensions: ["png"] }],
  });
  if (r.canceled || !r.filePath) return null;
  await writeFile(r.filePath, bytes);
  return r.filePath;
}

function registerIpc(): void {
  ipcMain.handle(
    CH.getConnection,
    guard(() => {
      if (!sidecar) throw new Error("sidecar not running");
      return { wsUrl: sidecar.wsUrl, token: sidecar.token };
    }),
  );
  ipcMain.handle(
    CH.openFile,
    guard((...args: unknown[]) => {
      if (args.length !== 0) throw new TypeError("openFile takes no arguments");
      return openFileFlow();
    }),
  );
  ipcMain.handle(
    CH.saveSnapshot,
    guard((png: unknown, ...rest: unknown[]) => {
      if (rest.length !== 0) throw new TypeError("saveSnapshot takes one argument");
      if (!(png instanceof Uint8Array) || png.byteLength > MAX_SNAPSHOT_BYTES || !isPng(png)) {
        throw new TypeError("saveSnapshot expects PNG bytes (<= 64 MiB)");
      }
      return savePng(png);
    }),
  );
  ipcMain.handle(
    CH.saveRecording,
    guard((glfs: unknown, ...rest: unknown[]) => {
      if (rest.length !== 0) throw new TypeError("saveRecording takes one argument");
      if (!(glfs instanceof Uint8Array) || !isGlfs(glfs)) {
        throw new TypeError("saveRecording expects .glfs bytes (length-prefixed GLF1 frames, <= 256 MiB)");
      }
      return saveGlfs(glfs);
    }),
  );
}

function sendMenu(action: MenuAction, payload?: unknown): void {
  mainWindow?.webContents.send(CH.menu, action, payload);
}

// ---- windows ---------------------------------------------------------------------------------
function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

function showErrorWindow(title: string, detail: string, stderrTail: string): BrowserWindow {
  const win = new BrowserWindow({
    width: 860,
    height: 560,
    title: "Hertzscape — sidecar failed",
    backgroundColor: BG,
    icon: WINDOW_ICON,
    webPreferences: secureWebPreferences(),
  });
  const html = `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>Hertzscape — sidecar failed</title>
<style>body{background:${BG};color:#cfefff;font:14px/1.45 system-ui,sans-serif;margin:24px}
h1{color:#ff3b6b;font-size:20px;text-shadow:0 0 8px #ff3b6b88}code,pre{color:#00e5ff}
pre{background:#060b18;border:1px solid #0b3b52;padding:12px;white-space:pre-wrap;max-height:330px;overflow:auto}</style>
</head><body><h1 id="title">${escapeHtml(title)}</h1><p id="detail">${escapeHtml(detail)}</p>
<p>Last output from <code>hertzscape serve</code> (stderr):</p><pre id="stderr">${escapeHtml(stderrTail || "(no output)")}</pre>
</body></html>`;
  void win.loadURL("data:text/html;charset=utf-8," + encodeURIComponent(html));
  return win;
}

function createMainWindow(url: string): BrowserWindow {
  const webPreferences = secureWebPreferences(path.join(__dirname, "preload.js"));
  testState.webPreferences = { ...webPreferences };
  const win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 800,
    minHeight: 500,
    title: "Hertzscape",
    backgroundColor: BG,
    icon: WINDOW_ICON,
    show: false,
    autoHideMenuBar: false,
    ...(process.platform === "darwin" ? { titleBarStyle: "hiddenInset" as const } : {}),
    ...(process.platform === "win32"
      ? { titleBarStyle: "hidden" as const, titleBarOverlay: { color: BG, symbolColor: "#00e5ff", height: 32 } }
      : {}),
    webPreferences,
  });
  win.once("ready-to-show", () => win.show());
  win.on("closed", () => {
    if (mainWindow === win) mainWindow = null;
  });
  void win.loadURL(url);
  return win;
}

async function startSidecar(binary: string, webDir: string, cors: string | undefined): Promise<Sidecar> {
  let lastErr: unknown;
  // A freshly picked port can in principle be taken before the sidecar binds it; retry a couple of times.
  for (let attempt = 0; attempt < 3; attempt++) {
    const s = new Sidecar({ binary, port: await pickFreePort(), token: newToken(), webDir, cors });
    sidecar = s;
    try {
      await s.waitHealthy(HEALTH_TIMEOUT_MS);
      return s;
    } catch (e) {
      lastErr = e;
      sidecar = null;
      await s.stop(500);
      // Exit code 2 is a usage/security refusal: retrying cannot help.
      if (!(e instanceof SidecarError) || /exit code 2\b/.test(e.message) || /within/.test(e.message)) break;
    }
  }
  throw lastErr;
}

async function boot(): Promise<void> {
  const devUrl = process.env.HERTZSCAPE_WEB_URL || undefined;
  const resources = app.isPackaged ? process.resourcesPath : undefined;
  const web = findWebDir(process.env, APP_ROOT, resources);
  const bin = findBinary(process.env, resources);
  Object.assign(testState, { webDir: web.dir, stub: web.stub, binary: bin?.path ?? "", via: bin?.via ?? "" });

  if (!bin) {
    const hint = process.env.HERTZSCAPE_BIN
      ? `HERTZSCAPE_BIN=${process.env.HERTZSCAPE_BIN} is not an executable file.`
      : "Set HERTZSCAPE_BIN, build it with `cargo build -p hertzscape`, or put `hertzscape` on PATH.";
    showErrorWindow("Could not find the hertzscape binary", hint, "");
    return;
  }

  let devOrigin: string | undefined;
  if (devUrl) devOrigin = new URL(devUrl).origin;

  let s: Sidecar;
  try {
    s = await startSidecar(bin.path, web.dir, devOrigin);
  } catch (e) {
    const tail = e instanceof SidecarError ? e.stderrTail : "";
    showErrorWindow("The hertzscape server did not start", `${(e as Error).message}\nBinary: ${bin.path}`, tail);
    return;
  }
  testState.sidecarPid = s.pid;
  testState.port = s.port;

  appOrigin = devOrigin ?? s.origin;
  const ses = session.defaultSession;
  installCsp(ses, appOrigin, buildCsp({ port: s.port, devOrigin }));
  installPermissionPolicy(ses, appOrigin);

  // Token travels only over the preload bridge (getConnection), never in the URL.
  const url = new URL(devUrl ?? `${s.origin}/`);
  url.searchParams.set("server", s.wsUrl);
  mainWindow = createMainWindow(url.href);
}

app.enableSandbox();
installNavigationGuards(() => appOrigin);

const gotLock = process.env.HERTZSCAPE_ALLOW_MULTI === "1" || app.requestSingleInstanceLock();
if (!gotLock) {
  app.quit();
} else {
  app.on("second-instance", () => {
    if (mainWindow) {
      if (mainWindow.isMinimized()) mainWindow.restore();
      mainWindow.focus();
    }
  });
  void app.whenReady().then(async () => {
    app.setAboutPanelOptions({
      applicationName: "Hertzscape",
      applicationVersion: app.getVersion(),
      copyright: "Neon spectrum analyzer",
    });
    registerIpc();
    Menu.setApplicationMenu(
      buildMenu({
        openFile: () => {
          void openFileFlow().then((f) => f && sendMenu("file-opened", f));
        },
        saveSnapshot: () => {
          const win = mainWindow;
          if (!win) return;
          void win.webContents
            .capturePage()
            .then((img) => savePng(new Uint8Array(img.toPNG())))
            .catch((e) => dialog.showErrorBox("Snapshot failed", String(e)));
        },
        about: () => app.showAboutPanel(),
        send: (a) => sendMenu(a),
      }),
    );
    await boot();
  });
}
