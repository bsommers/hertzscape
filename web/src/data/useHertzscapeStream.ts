// React entry to the data layer: owns the store and the active source (demo / mic / file / server).
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getBridge } from "../app/electron";
import type { UrlParams } from "../app/params";
import { DEFAULT_SETTINGS, type ViewerSettings } from "./config";
import { localPipelineDesc } from "../pipeline/local";
import { pipelineD2 } from "../pipeline/d2";
import { localSourceEntries, serverSourceEntries, type SourceEntry } from "./catalog";
import { fetchPipelineD2, type ServerConn } from "./serverApi";
import { resolveServerUrl, startDemo, startFile, startMic, startServer, type AskParams, type DemoSet, type SourceHandle, type SourceKind, type SourceStatus } from "./sources";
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
  openDemoSet: (set: DemoSet) => void;
  /** Picker entries: server `list_sources` when attached, built-in sources otherwise (cap:list-sources). */
  listSources: () => Promise<SourceEntry[]>;
  /** Attached mode: open a server source URI. */
  openUri: (uri: string) => void;
  /** D2 text of the processing pipeline: `GET /api/pipeline.d2` when attached, generated locally otherwise. */
  pipelineText: () => Promise<string>;
  /** REST endpoint of the attached server, if any. */
  server: () => ServerConn | null;
  /** The active source handle when attached (control-channel `record`, `recording` broadcasts). */
  serverHandle: () => SourceHandle | null;
  setStatus: (s: SourceStatus) => void;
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
  const openDemoSet = useCallback((set: DemoSet) => launch("demo", () => startDemo(opts(), set)), [launch, opts]);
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
    if (params.deterministic || params.demo) {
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

  const server = useCallback(() => handle.current?.conn ?? null, []);
  const serverHandle = useCallback(() => (handle.current?.kind === "server" ? handle.current : null), []);
  const listSources = useCallback(async (): Promise<SourceEntry[]> => {
    const h = handle.current;
    if (h?.listSources) return serverSourceEntries(await h.listSources());
    return localSourceEntries();
  }, []);
  const openUri = useCallback((uri: string) => handle.current?.openUri?.(uri), []);
  const kindRef = useRef(kind);
  kindRef.current = kind;
  const pausedRef = useRef(paused);
  pausedRef.current = paused;
  const pipelineText = useCallback(async (): Promise<string> => {
    const conn = handle.current?.conn;
    if (conn) return fetchPipelineD2(conn);
    return pipelineD2(
      localPipelineDesc({
        kind: kindRef.current,
        streams: [...store.streams.values()].map((s) => s.info),
        settings: settingsRef.current,
        paused: pausedRef.current,
        client: getBridge() ? "electron" : "web",
      }),
    );
  }, [store]);

  return { store, kind, status, settings, setSettings, paused, setPaused, openDemo, openMic, openFile, openServer, seek, subscribeStreams, openDemoSet, listSources, openUri, pipelineText, server, serverHandle, setStatus };
}
