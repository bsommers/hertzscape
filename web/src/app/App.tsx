// Hertzscape dashboard: hero 3D view (lumagrid ViewSwitcher over the 7 neon plugins), side
// waterfall / strip / band heatmap, bottom spectrum / scope / constellation / peak table.
import { getPlugin, ThemeProvider, useTheme, ViewSwitcher, WidgetContainer, type TransformedData } from "lumagrid";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { cycle, stepFftSize, steppedZoom, WINDOWS } from "../data/config";
import type { AskParams, IqParams } from "../data/sources";
import { useHertzscapeStream } from "../data/useHertzscapeStream";
import { liveData, type NeonConfig } from "../plugins/common";
import { VIEW_ORDER } from "../plugins/index";
import { bandHeatmapData, peakTableData } from "../plugins/widgets";
import { tronTheme, TRON } from "../theme/tron";
import { getBridge, menuToKey } from "./electron";
import { keyToAction, KEY_HELP, type Action } from "./keymap";
import { bindingsFor, nextSlot, slotsFromStore, type MeshSlot } from "./meshes";
import { readParams } from "./params";
import { downloadSnapshot, snapshotCanvas } from "./snapshot";
import { TopBar } from "./TopBar";
import { PipelineDialog, SourcesDialog } from "./Dialogs";
import { useRecording, type RecordingInfo, type RecordMode } from "./useRecording";
import type { SourceEntry } from "../data/catalog";

declare global {
  interface Window {
    __hertzscape?: { frames: () => number; streams: () => number; lastSnapshot: string | null; heroView: () => string; zoom: () => number; paused: () => boolean; bins: () => number; sourceKind: () => string; sourceState: () => string; recording: () => RecordMode; recordFrames: () => number; lastRecording: () => RecordingInfo | null };
  }
}

/** Renders one registered plugin through its adapters (the ChartPlugin contract), no tab strip. */
function PluginView({ id, data, width, height, config }: { id: string; data: TransformedData; width: number; height: number; config?: Record<string, unknown> }) {
  const theme = useTheme();
  const p = getPlugin(id);
  if (!p) return null;
  const Renderer = p.Renderer;
  return <Renderer data={p.dataAdapter(data, config)} theme={p.themeAdapter(theme, config)} width={width} height={height} config={config} />;
}

function Panel({ title, hint, area, data, children }: { title: string; hint?: ReactNode; area: string; data: TransformedData; children: (d: TransformedData, w: number, h: number) => ReactNode }) {
  return (
    <section className="panel" style={{ gridArea: area }} aria-label={title}>
      <header className="panel-head">
        <span className="panel-title">{title}</span>
        {hint !== undefined && <span className="panel-hint">{hint}</span>}
      </header>
      <div className="panel-body">
        <WidgetContainer data={data} width="100%" height="100%">
          {(d, w, h) => (w > 4 && h > 4 ? children(d, Math.floor(w), Math.floor(h)) : null)}
        </WidgetContainer>
      </div>
    </section>
  );
}

function useNow(hz: number): number {
  const [n, setN] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setN((x) => x + 1), 1000 / hz);
    return () => clearInterval(id);
  }, [hz]);
  return n;
}

function IqDialog({ req, onDone }: { req: { name: string; kind: "iq" | "csv" }; onDone: (p: IqParams | null) => void }) {
  const [fs, setFs] = useState(req.kind === "iq" ? "2400000" : "48000");
  const [fc, setFc] = useState(req.kind === "iq" ? "100000000" : "0");
  return (
    <div className="modal" role="dialog" aria-modal="true" aria-labelledby="iq-title">
      <form
        onSubmit={(e) => {
          e.preventDefault();
          onDone({ fs: Number(fs), fc: Number(fc) });
        }}
      >
        <h2 id="iq-title">{req.name}</h2>
        <label>
          Sample rate (S/s)
          <input autoFocus value={fs} onChange={(e) => setFs(e.target.value)} inputMode="numeric" />
        </label>
        {req.kind === "iq" && (
          <label>
            Centre frequency (Hz)
            <input value={fc} onChange={(e) => setFc(e.target.value)} inputMode="numeric" />
          </label>
        )}
        <div className="modal-actions">
          <button type="button" onClick={() => onDone(null)}>
            Cancel
          </button>
          <button type="submit">Open</button>
        </div>
      </form>
    </div>
  );
}

export function App() {
  const params = useMemo(() => readParams(window.location.search), []);
  const [askReq, setAskReq] = useState<{ name: string; kind: "iq" | "csv"; resolve: (p: IqParams | null) => void } | null>(null);
  const ask = useCallback<AskParams>((name, kind) => new Promise((resolve) => setAskReq({ name, kind, resolve })), []);
  const hs = useHertzscapeStream(params, ask);
  const { store, settings } = hs;
  const [hero, setHero] = useState<string>(params.view && VIEW_ORDER.includes(params.view as never) ? params.view : "neonMesh3d");
  const [slots, setSlots] = useState<MeshSlot[]>([{ streamId: 0 }]);
  const [help, setHelp] = useState(false);
  const [dialog, setDialog] = useState<"sources" | "pipeline" | null>(null);
  const recording = useRecording(hs);
  const recRef = useRef(recording);
  recRef.current = recording;
  const [dragOver, setDragOver] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLDivElement>(null);
  const data = useMemo(() => liveData(store), [store]);
  const tick = useNow(4);

  useEffect(() => setSlots([{ streamId: 0 }]), [hs.kind]);

  const dpr = params.deterministic ? 1 : undefined;
  const meshes = bindingsFor(slots, settings.palette);
  const viewConfig: NeonConfig = { palette: settings.palette, dpr };
  const heroConfig: NeonConfig = { ...viewConfig, meshes };

  const primary = store.primary();
  const peakData = useMemo(() => peakTableData(primary?.peaks ?? [], !(primary?.info.complex ?? false)), [primary, tick]); // eslint-disable-line react-hooks/exhaustive-deps
  const heatData = useMemo(() => bandHeatmapData(primary?.bandsRing ?? null, primary?.bandCenters ?? [], primary?.rowPeriod ?? 1 / 60), [primary, tick]); // eslint-disable-line react-hooks/exhaustive-deps

  const addMesh = useCallback(() => {
    setSlots((cur) => {
      const n = nextSlot(cur, slotsFromStore(store));
      return n ? [...cur, n] : cur;
    });
    setHero("neonMesh3d");
  }, [store]);
  const removeMesh = useCallback(() => setSlots((cur) => (cur.length > 1 ? cur.slice(0, -1) : cur)), []);

  const snapshot = useCallback(() => {
    if (!root.current) return;
    const bridge = getBridge();
    if (bridge) {
      snapshotCanvas(root.current, TRON.background).toBlob((b) => {
        if (b) void b.arrayBuffer().then((buf) => bridge.saveSnapshot(new Uint8Array(buf)));
      }, "image/png");
      return;
    }
    const url = downloadSnapshot(root.current, TRON.background);
    if (window.__hertzscape) window.__hertzscape.lastSnapshot = url.slice(0, 64);
  }, []);

  // Test / automation hooks.
  useEffect(() => {
    window.__hertzscape = {
      frames: () => store.primary()?.frames ?? 0,
      streams: () => store.streams.size,
      lastSnapshot: null,
      heroView: () => heroRef.current,
      zoom: () => store.zoom,
      paused: () => store.paused,
      bins: () => store.primary()?.bins ?? 0,
      sourceKind: () => kindRef.current,
      sourceState: () => stateRef.current,
      recording: () => recRef.current.mode,
      recordFrames: () => recRef.current.frames(),
      lastRecording: () => recRef.current.last(),
    };
  }, [store]);
  const kindRef = useRef(hs.kind);
  kindRef.current = hs.kind;
  const stateRef = useRef(hs.status.state);
  stateRef.current = hs.status.state;
  const heroRef = useRef(hero);
  heroRef.current = hero;

  const openAction = useCallback(() => {
    const bridge = getBridge();
    if (bridge) {
      void bridge.openFile().then((r) => r && hs.subscribeStreams(r.streamIds, r.name));
      return;
    }
    fileInput.current?.click();
  }, [hs]);

  const runAction = useCallback(
    (a: Action) => {
      switch (a.type) {
        case "pause":
          hs.setPaused(!hs.paused);
          break;
        case "view":
          if (VIEW_ORDER[a.index]) setHero(VIEW_ORDER[a.index]!);
          break;
        case "addMesh":
          addMesh();
          break;
        case "removeMesh":
          removeMesh();
          break;
        case "fft":
          hs.setSettings({ ...hs.settings, fftSize: stepFftSize(hs.settings.fftSize, a.dir) });
          break;
        case "window":
          hs.setSettings({ ...hs.settings, window: cycle(WINDOWS, hs.settings.window) });
          break;
        case "snapshot":
          snapshot();
          break;
        case "open":
          openAction();
          break;
        case "seek":
          hs.seek(a.dt);
          break;
        case "zoom":
          store.zoom = Math.min(Math.max(store.zoom * a.factor, 0.4), 2.5);
          break;
        case "bandZoom": {
          const s = store.primary();
          if (!s) break;
          const zoom = steppedZoom(hs.settings.zoom, s.info, s.peaks[0]?.hz ?? null, a.in);
          if (zoom !== hs.settings.zoom) hs.setSettings({ ...hs.settings, zoom });
          break;
        }
        case "record":
          recording.toggle();
          break;
        case "help":
          setHelp((h) => !h);
          break;
      }
    },
    [hs, store, addMesh, removeMesh, snapshot, openAction, recording],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      const a = keyToAction({ key: e.key, ctrlKey: e.ctrlKey, metaKey: e.metaKey, altKey: e.altKey, targetTag: t?.tagName });
      if (!a) {
        if (e.key === "Escape") setHelp(false);
        return;
      }
      e.preventDefault();
      runAction(a);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [runAction]);

  // Electron menu → the same actions as the keyboard map.
  const runRef = useRef(runAction);
  runRef.current = runAction;
  useEffect(() => {
    const bridge = getBridge();
    if (!bridge) return;
    const off = bridge.onMenu((name) => {
      if (name === "open-server-url") {
        document.querySelector<HTMLInputElement>('input[aria-label="Server URL"]')?.focus();
        return;
      }
      const key = menuToKey(name);
      const a = key ? keyToAction({ key }) : null;
      if (a) runRef.current(a);
    });
    return () => {
      if (typeof off === "function") off();
    };
  }, []);

  // Drag & drop a file anywhere.
  useEffect(() => {
    const over = (e: DragEvent) => {
      if (!e.dataTransfer?.types.includes("Files")) return;
      e.preventDefault();
      setDragOver(true);
    };
    const leave = () => setDragOver(false);
    const drop = (e: DragEvent) => {
      e.preventDefault();
      setDragOver(false);
      const f = e.dataTransfer?.files[0];
      if (f) hs.openFile(f);
    };
    window.addEventListener("dragover", over);
    window.addEventListener("dragleave", leave);
    window.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("dragleave", leave);
      window.removeEventListener("drop", drop);
    };
  }, [hs]);

  const pickSource = useCallback(
    (e: SourceEntry) => {
      setDialog(null);
      const a = e.action;
      if (a.type === "demo") hs.openDemoSet(a.set);
      else if (a.type === "mic") hs.openMic();
      else if (a.type === "file") openAction();
      else hs.openUri(a.uri);
    },
    [hs, openAction],
  );

  const views = VIEW_ORDER.map((id) => ({ id, config: id === "neonMesh3d" ? heroConfig : viewConfig }));

  return (
    <ThemeProvider theme={tronTheme}>
      <div className={`app${params.deterministic ? " deterministic" : ""}`} ref={root}>
        <TopBar hs={hs} onOpenFile={openAction} onAddMesh={addMesh} meshCount={slots.length} onSnapshot={snapshot} onHelp={() => setHelp((h) => !h)} defaultServer={params.server ?? ""}
          onSources={() => setDialog("sources")}
          onPipeline={() => setDialog("pipeline")}
          onRecord={recording.toggle}
          recording={recording.mode}
        />
        {dialog === "sources" && <SourcesDialog load={hs.listSources} attached={hs.kind === "server"} onPick={pickSource} onClose={() => setDialog(null)} />}
        {dialog === "pipeline" && <PipelineDialog load={hs.pipelineText} attached={hs.kind === "server"} onClose={() => setDialog(null)} />}
        <input
          ref={fileInput}
          type="file"
          aria-label="Open signal file"
          accept=".wav,.flac,.mp3,.ogg,.cf32,.fc32,.cu8,.iq,.csv,.tsv,.txt"
          style={{ display: "none" }}
          data-testid="file-input"
          onChange={(e) => {
            const f = e.target.files?.[0];
            if (f) hs.openFile(f);
            e.target.value = "";
          }}
        />
        <main className="dash">
          <section className="panel hero" style={{ gridArea: "hero" }} aria-label="Hero view">
            <WidgetContainer data={data} width="100%" height="100%">
              {(d, w, h) =>
                w > 4 && h > 4 ? <ViewSwitcher views={views} data={d} width={Math.floor(w)} height={Math.floor(h)} activeView={hero} onViewChange={setHero} /> : null
              }
            </WidgetContainer>
          </section>
          <Panel title="Waterfall" hint={primary ? `${primary.info.label}` : ""} area="wf" data={data}>
            {(d, w, h) => <PluginView id="waterfall" data={d} width={w} height={h} config={viewConfig} />}
          </Panel>
          <Panel title="Band strip" hint="octave lanes · time →" area="strip" data={data}>
            {(d, w, h) => <PluginView id="strip" data={d} width={w} height={h} config={viewConfig} />}
          </Panel>
          <Panel title="Band power" hint="dB per band · newest on top" area="heat" data={heatData}>
            {(d, w, h) => <PluginView id="heatmap" data={d} width={w} height={h} config={{ columnField: "band", rowField: "time", valueField: "db", showValues: false, showLegend: false, ariaLabel: "Band power heatmap" }} />}
          </Panel>
          <Panel title="Spectrum" hint={<SpecHint hs={hs} />} area="spec" data={data}>
            {(d, w, h) => <PluginView id="spectrum2d" data={d} width={w} height={h} config={viewConfig} />}
          </Panel>
          <Panel title="Scope" area="scope" data={data}>
            {(d, w, h) => <PluginView id="scope" data={d} width={w} height={h} config={viewConfig} />}
          </Panel>
          <Panel title="Constellation" area="const" data={data}>
            {(d, w, h) => <PluginView id="constellation" data={d} width={w} height={h} config={viewConfig} />}
          </Panel>
          <Panel title="Peaks" area="peaks" data={peakData}>
            {(d, w, h) => <PluginView id="table" data={d} width={w} height={h} />}
          </Panel>
        </main>
        {dragOver && <div className="drop-hint">drop WAV · FLAC · CSV · cf32 · cu8</div>}
        {help && (
          <div className="modal" role="dialog" aria-modal="true" aria-labelledby="help-title" onClick={() => setHelp(false)}>
            <div className="help">
              <h2 id="help-title">Keyboard</h2>
              <dl>
                {KEY_HELP.map(([k, v]) => (
                  <div key={k}>
                    <dt>{k}</dt>
                    <dd>{v}</dd>
                  </div>
                ))}
              </dl>
            </div>
          </div>
        )}
        {askReq && (
          <IqDialog
            req={askReq}
            onDone={(p) => {
              askReq.resolve(p);
              setAskReq(null);
            }}
          />
        )}
      </div>
    </ThemeProvider>
  );
}

function SpecHint({ hs }: { hs: ReturnType<typeof useHertzscapeStream> }) {
  const s = hs.store.primary();
  if (!s || s.bins === 0) return null;
  return (
    <>
      {s.bins} bins · Δf {s.fStep.toFixed(s.fStep < 10 ? 2 : 1)} Hz{s.overload ? <b className="overload"> · OVERLOAD</b> : null}
    </>
  );
}
