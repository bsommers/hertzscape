// React entry to the data layer: owns the store and the active source (demo / mic / file / server).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getBridge } from "../app/electron";
import type { UrlParams } from "../app/params";
import { DEFAULT_SETTINGS, type ViewerSettings } from "./config";
import { resolveServerUrl, startDemo, startFile, startMic, startServer, type AskParams, type SourceHandle, type SourceKind, type SourceStatus } from "./sources";
import { GridlineStore } from "./store";

export interface HertzscapeStream {
  store: GridlineStore;
  kind: SourceKind;
  status: SourceStatus;
  settings: ViewerSettings;
  setSettings: (s: ViewerSettings) => void;
  paused: boolean;
  setPaused: (p: boolean) => void;
  openDemo: () => void;
  openMic: () => void;
  openFile: (f: File) => void;
  openServer: (url: string) => void;
  seek: (dt: number) => void;
  /** Attached mode: follow streams the server opened (Electron native Open). */
  subscribeStreams: (ids: number[], label: string) => void;
}

export function useHertzscapeStream(params: UrlParams, ask: AskParams): HertzscapeStream {
  const store = useMemo(() => {
    const s = new GridlineStore();
    s.deterministic = params.deterministic;
    return s;
  }, [params.deterministic]);
  const [kind, setKind] = useState<SourceKind>("demo");
  const [status, setStatus] = useState<SourceStatus>({ state: "idle", message: "" });
  const [settings, setSettingsState] = useState<ViewerSettings>(DEFAULT_SETTINGS);
  const [paused, setPausedState] = useState(false);
  const handle = useRef<SourceHandle | null>(null);
  const settingsRef = useRef(settings);
  const gen = useRef(0);

  const launch = useCallback(
    (k: SourceKind, start: () => Promise<SourceHandle> | SourceHandle) => {
      const my = ++gen.current;
      handle.current?.stop();
      handle.current = null;
      store.clear();
      store.clock.t = 0;
      store.paused = false;
      setPausedState(false);
      setKind(k);
      setStatus({ state: "starting", message: k });
      Promise.resolve()
        .then(start)
        .then((h) => {
          if (my !== gen.current) h.stop();
          else handle.current = h;
        })
        .catch((e: unknown) => {
          if (my === gen.current) setStatus({ state: "error", message: e instanceof Error ? e.message : String(e) });
        });
    },
    [store],
  );

  const opts = useCallback(
    () => ({ store, settings: settingsRef.current, deterministic: params.deterministic, detTicks: params.frames, onStatus: setStatus }),
    [store, params.deterministic, params.frames],
  );

  const openDemo = useCallback(() => launch("demo", () => startDemo(opts())), [launch, opts]);
  const openMic = useCallback(() => launch("mic", () => startMic(opts())), [launch, opts]);
  const openFile = useCallback((f: File) => launch("file", () => startFile(opts(), f, ask)), [launch, opts, ask]);
  const openServer = useCallback(
    (url: string) => launch("server", () => startServer(opts(), resolveServerUrl(url || null, window.location), params.token, params.source)),
    [launch, opts, params.token, params.source],
  );

  // Initial source: ?server= → attach; same-origin `hertzscape serve` → attach; else the demo.
  useEffect(() => {
    let cancelled = false;
    const bridge = getBridge();
    if (bridge && !params.deterministic) {
      // Electron: attach to the sidecar with the bridge's token (only ever sent in `hello`, never in the URL).
      // The bridge wins over ?server=: Electron's page URL carries ?server= but no token.
      bridge
        .getConnection()
        .then((c) => !cancelled && launch("server", () => startServer(opts(), c.wsUrl, c.token, params.source)))
        .catch(() => !cancelled && openDemo());
      return () => {
        cancelled = true;
      };
    }
    if (params.server) {
      openServer(params.server);
      return;
    }
    if (params.deterministic) {
      openDemo();
      return;
    }
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), 700);
    fetch("/api/status", { signal: ctl.signal })
      .then((r) => (r.ok && (r.headers.get("content-type") ?? "").includes("json") ? r.json() : Promise.reject(new Error("no server"))))
      .then(() => !cancelled && openServer(""))
      .catch(() => !cancelled && openDemo())
      .finally(() => clearTimeout(timer));
    return () => {
      cancelled = true;
      ctl.abort();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => () => handle.current?.stop(), []);

  // Wall clock for animation (sources in deterministic mode drive the clock themselves).
  useEffect(() => {
    if (params.deterministic) return;
    let raf = 0;
    let last = performance.now();
    const loop = (now: number) => {
      const dt = Math.min((now - last) / 1000, 0.1);
      last = now;
      if (!store.paused) store.clock.t += dt;
      raf = requestAnimationFrame(loop);
    };
    raf = requestAnimationFrame(loop);
    return () => cancelAnimationFrame(raf);
  }, [store, params.deterministic]);

  const setSettings = useCallback((s: ViewerSettings) => {
    const prev = settingsRef.current;
    settingsRef.current = s;
    setSettingsState(s);
    if (prev.fftSize !== s.fftSize || prev.window !== s.window || prev.averaging !== s.averaging || prev.zoom !== s.zoom) handle.current?.configure(s);
  }, []);

  const setPaused = useCallback(
    (p: boolean) => {
      store.paused = p;
      setPausedState(p);
      handle.current?.setPaused(p);
    },
    [store],
  );

  const seek = useCallback((dt: number) => handle.current?.seek(dt), []);
  const subscribeStreams = useCallback((ids: number[], label: string) => handle.current?.subscribeStreams?.(ids, label), []);

  return { store, kind, status, settings, setSettings, paused, setPaused, openDemo, openMic, openFile, openServer, seek, subscribeStreams };
}
