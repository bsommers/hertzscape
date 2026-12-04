// E-02: renderer hardening. CSP header injection, navigation/new-window lockdown, permission policy.
import { app, shell, type Session, type WebContents, type WebPreferences } from "electron";

/** The only webPreferences any Hertzscape window is created with. */
export function secureWebPreferences(preload?: string): WebPreferences {
  return {
    contextIsolation: true,
    nodeIntegration: false,
    nodeIntegrationInWorker: false,
    nodeIntegrationInSubFrames: false,
    sandbox: true,
    webSecurity: true,
    allowRunningInsecureContent: false,
    webviewTag: false,
    navigateOnDragDrop: false,
    spellcheck: false,
    ...(preload ? { preload } : {}),
  };
}

export interface CspOptions {
  /** Sidecar port; the only WebSocket the renderer may open. */
  port: number;
  /** Dev mode (Vite dev server): allow its inline preamble script and HMR socket. */
  devOrigin?: string;
}

export function buildCsp({ port, devOrigin }: CspOptions): string {
  const connect = ["'self'", `ws://127.0.0.1:${port}`];
  const script = ["'self'", "'wasm-unsafe-eval'"];
  if (devOrigin) {
    const u = new URL(devOrigin);
    connect.push(`ws://${u.host}`, `http://127.0.0.1:${port}`);
    script.push("'unsafe-inline'");
  }
  return [
    "default-src 'self'",
    `connect-src ${connect.join(" ")}`,
    "img-src 'self' blob: data:",
    `script-src ${script.join(" ")}`,
    "style-src 'self' 'unsafe-inline'",
    "object-src 'none'",
    "base-uri 'none'",
    "frame-ancestors 'none'",
    "form-action 'none'",
  ].join("; ");
}

/** Injects the CSP on every response for our app origin (and strips any weaker CSP the server sent). */
export function installCsp(ses: Session, appOrigin: string, csp: string): void {
  ses.webRequest.onHeadersReceived((details, callback) => {
    let origin = "";
    try {
      origin = new URL(details.url).origin;
    } catch {
      // ignore
    }
    if (origin !== appOrigin) {
      callback({});
      return;
    }
    const headers: Record<string, string | string[]> = {};
    for (const [k, v] of Object.entries(details.responseHeaders ?? {})) {
      if (k.toLowerCase() !== "content-security-policy") headers[k] = v;
    }
    headers["Content-Security-Policy"] = [csp];
    callback({ responseHeaders: headers });
  });
}

/** Only the microphone (`media` with audio only) for our own origin; everything else is denied. */
export function installPermissionPolicy(ses: Session, appOrigin: string): void {
  const sameOrigin = (url: string | undefined): boolean => {
    if (!url) return false;
    try {
      return new URL(url).origin === appOrigin;
    } catch {
      return false;
    }
  };
  ses.setPermissionRequestHandler((wc, permission, callback, details) => {
    if (permission !== "media" || !sameOrigin(details.requestingUrl ?? wc?.getURL())) {
      callback(false);
      return;
    }
    const types = (details as { mediaTypes?: string[] }).mediaTypes ?? [];
    callback(types.length > 0 && types.every((t) => t === "audio"));
  });
  ses.setPermissionCheckHandler((_wc, permission, requestingOrigin) => {
    return permission === "media" && requestingOrigin === appOrigin;
  });
  ses.setDevicePermissionHandler(() => false);
}

/** Test hook: with HERTZSCAPE_TEST_NO_EXTERNAL=1 external opens are recorded instead of launched. */
const externalOpens: string[] = [];
(globalThis as Record<string, unknown>).__hertzscapeExternalOpens = externalOpens;

export function openExternalHttps(url: string): void {
  let u: URL;
  try {
    u = new URL(url);
  } catch {
    return;
  }
  if (u.protocol !== "https:") return;
  if (process.env.HERTZSCAPE_TEST_NO_EXTERNAL === "1") {
    externalOpens.push(u.href);
    return;
  }
  void shell.openExternal(u.href);
}

/** Navigation + window lockdown for every webContents the app ever creates. */
export function installNavigationGuards(getAppOrigin: () => string | null): void {
  const allowed = (url: string): boolean => {
    const origin = getAppOrigin();
    if (!origin) return false;
    try {
      return new URL(url).origin === origin;
    } catch {
      return false;
    }
  };
  app.on("web-contents-created", (_e, wc: WebContents) => {
    wc.setWindowOpenHandler(({ url }) => {
      openExternalHttps(url);
      return { action: "deny" };
    });
    const block = (event: { preventDefault: () => void; url: string }) => {
      if (allowed(event.url)) return;
      event.preventDefault();
      openExternalHttps(event.url);
    };
    wc.on("will-navigate", block);
    wc.on("will-frame-navigate", (event) => {
      if (!allowed(event.url)) event.preventDefault();
    });
    wc.on("will-redirect", (event) => {
      if (!allowed(event.url)) event.preventDefault();
    });
    wc.on("will-attach-webview", (event) => event.preventDefault());
  });
}
