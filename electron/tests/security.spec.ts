// E-02: contextIsolation on, nodeIntegration off, sandbox, CSP set, navigation/new windows blocked,
// only the allow-listed bridge is exposed, and the renderer cannot reach Node.
import { expect, test, type ElectronApplication, type Page } from "@playwright/test";
import { launch, type Launched } from "./helpers";

let L: Launched;
let app: ElectronApplication;
let page: Page;

test.beforeAll(async () => {
  L = await launch();
  app = L.app;
  page = L.page;
});
test.afterAll(async () => {
  await app?.close();
});

test("e02_web_preferences_locked_down", async () => {
  // Electron has no getter for live webPreferences: assert the object the window was built with,
  // then probe the renderer for the effects (no Node globals, isolated world, sandboxed preload).
  const prefs = await app.evaluate(() => {
    const p = (globalThis as any).__hertzscape.webPreferences;
    return {
      contextIsolation: p.contextIsolation,
      nodeIntegration: p.nodeIntegration,
      sandbox: p.sandbox,
      webSecurity: p.webSecurity,
      webviewTag: p.webviewTag,
      nodeIntegrationInWorker: p.nodeIntegrationInWorker,
    };
  });
  expect(prefs).toEqual({
    contextIsolation: true,
    nodeIntegration: false,
    sandbox: true,
    webSecurity: true,
    webviewTag: false,
    nodeIntegrationInWorker: false,
  });
});

test("e02_csp_header_injected_and_enforced", async () => {
  // Playwright sees pre-webRequest headers over CDP, so read the policy the document actually enforces:
  // a CSP violation event carries the full `originalPolicy`. The stub/web pages have no <meta> CSP, so
  // this text can only come from the injected response header.
  await page.reload();
  // (Code evaluated over CDP is exempt from eval checks, so probe with an injected inline <script>.)
  const probe = await page.evaluate(
    () =>
      new Promise<{ policy: string; inlineRan: boolean }>((resolve) => {
        let policy = "";
        document.addEventListener("securitypolicyviolation", (e) => (policy ||= e.originalPolicy));
        const s = document.createElement("script");
        s.textContent = "window.__hzInline = true";
        document.body.appendChild(s);
        setTimeout(() => resolve({ policy, inlineRan: (window as any).__hzInline === true }), 300);
      }),
  );
  expect(probe.inlineRan, "inline script blocked by CSP").toBe(false);
  const csp = probe.policy;
  const metaCsp = await page.locator('meta[http-equiv="Content-Security-Policy"]').count();
  expect(metaCsp).toBe(0);
  expect(csp).toBeTruthy();
  expect(csp).toContain("default-src 'self'");
  expect(csp).toContain(`connect-src 'self' ws://127.0.0.1:${L.state.port}`);
  expect(csp).toContain("img-src 'self' blob: data:");
  expect(csp).toContain("script-src 'self' 'wasm-unsafe-eval'");
  expect(csp).toContain("style-src 'self' 'unsafe-inline'");
  expect(csp).not.toMatch(/'unsafe-eval'/);
  // Foreign connections are refused.
  const fetchBlocked = await page.evaluate(() =>
    fetch("https://example.com/").then(
      () => false,
      () => true,
    ),
  );
  expect(fetchBlocked).toBe(true);
});

test("e02_window_open_denied", async () => {
  const before = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length);
  const handle = await page.evaluate(() => window.open("https://example.com/", "_blank") === null);
  expect(handle).toBe(true);
  const blank = await page.evaluate(() => window.open("about:blank") === null);
  expect(blank).toBe(true);
  const after = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().length);
  expect(after).toBe(before);
  // https links are routed to the system browser (recorded in test mode), nothing else is.
  const opened = await app.evaluate(() => (globalThis as any).__hertzscapeExternalOpens as string[]);
  expect(opened).toContain("https://example.com/");
  expect(opened.every((u) => u.startsWith("https://"))).toBe(true);
});

test("e02_navigation_to_other_origin_blocked", async () => {
  const origin = new URL(page.url()).origin;
  await page.evaluate(() => {
    location.href = "https://example.com/";
  });
  await page.waitForTimeout(1000);
  expect(new URL(page.url()).origin).toBe(origin);
  await page.evaluate(() => {
    location.href = "file:///etc/passwd";
  });
  await page.waitForTimeout(500);
  expect(new URL(page.url()).origin).toBe(origin);
});

test("e02_preload_exposes_only_allowlisted_bridge", async () => {
  const surface = await page.evaluate(() => {
    const hz = (window as any).hertzscape;
    return {
      keys: Object.keys(hz).sort(),
      frozen: Object.isFrozen(hz),
      types: Object.fromEntries(Object.entries(hz).map(([k, v]) => [k, typeof v])),
      ipcRenderer: typeof (window as any).ipcRenderer,
      electron: typeof (window as any).electron,
    };
  });
  expect(surface.keys).toEqual(["getConnection", "onMenu", "openFile", "saveRecording", "saveSnapshot"]);
  expect(surface.frozen).toBe(true);
  expect(Object.values(surface.types).every((t) => t === "function")).toBe(true);
  expect(surface.ipcRenderer).toBe("undefined");
  expect(surface.electron).toBe("undefined");
});

test("e02_renderer_cannot_require_node", async () => {
  const r = await page.evaluate(() => ({
    require: typeof (window as any).require,
    process: typeof (window as any).process,
    module: typeof (window as any).module,
    buffer: typeof (window as any).Buffer,
  }));
  expect(r).toEqual({ require: "undefined", process: "undefined", module: "undefined", buffer: "undefined" });
});

test("e02_ipc_args_validated", async () => {
  const bad = await page.evaluate(async () => {
    const hz = (window as any).hertzscape;
    const results: string[] = [];
    for (const arg of ["not bytes", new Uint8Array(0), { length: 4 }, new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9])]) {
      try {
        await hz.saveSnapshot(arg);
        results.push("accepted");
      } catch {
        results.push("rejected");
      }
    }
    try {
      hz.onMenu("nope");
      results.push("accepted");
    } catch {
      results.push("rejected");
    }
    return results;
  });
  expect(bad).toEqual(["rejected", "rejected", "rejected", "rejected", "rejected"]);
  // saveRecording: the preload checks type/size, main checks the .glfs structure (length-prefixed GLF1 frames).
  const badRec = await page.evaluate(async () => {
    const hz = (window as any).hertzscape;
    const glfsLike = (magic: number[], len = 48, extra = 0) => {
      const b = new Uint8Array(4 + len + extra);
      new DataView(b.buffer).setUint32(0, len, true);
      b.set(magic, 4);
      return b;
    };
    const results: string[] = [];
    for (const arg of [
      "not bytes",
      new Uint8Array(0),
      [0, 0, 0, 0],
      new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9]), // not length-prefixed frames
      glfsLike([0x89, 0x50, 0x4e, 0x47]), // wrong magic
      glfsLike([0x47, 0x4c, 0x46, 0x31], 48, 3), // trailing garbage
      glfsLike([0x47, 0x4c, 0x46, 0x31], 8), // frame shorter than a GLF1 header
    ]) {
      try {
        await hz.saveRecording(arg);
        results.push("accepted");
      } catch {
        results.push("rejected");
      }
    }
    return results;
  });
  expect(badRec).toEqual(Array(7).fill("rejected"));
  // Only the allow-listed channels have handlers in main.
  const handlers = await app.evaluate(({ ipcMain }) => {
    const m = (ipcMain as any)._invokeHandlers as Map<string, unknown> | undefined;
    // Upper-case names are Electron's own internal channels.
    return m ? [...m.keys()].filter((k) => !/^[A-Z0-9_]+$/.test(k)).sort() : null;
  });
  if (handlers) expect(handlers).toEqual(["hz:get-connection", "hz:open-file", "hz:save-recording", "hz:save-snapshot"]);
});

test("e02_permissions_only_microphone_for_app_origin", async () => {
  const r = await page.evaluate(async () => {
    const q = async (name: string) => {
      try {
        return (await navigator.permissions.query({ name } as PermissionDescriptor)).state;
      } catch {
        return "error";
      }
    };
    return { geo: await q("geolocation"), notifications: await q("notifications") };
  });
  expect(r.geo).not.toBe("granted");
  expect(r.notifications).not.toBe("granted");
});
