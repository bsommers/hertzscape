// Shared plumbing for the Hertzscape lumagrid ChartPlugins.
//
// Live data does not travel as rows: TransformedData.meta.hertzscape carries the GridlineStore
// handle and each view reads its rings every animation frame. Without a store (the conformance
// kit's sampleData, or any plain table) the adapter turns the first numeric column into a static
// one-row spectrum, so every plugin still renders meaningful output from ordinary rows.
import type { ChartPlugin, RendererProps, ThemeDefinition, TransformedData } from "lumagrid";
import { useEffect, useState, type ComponentType, type ReactNode } from "react";
import { GridlineStore } from "../data/store";

export const META_KEY = "hertzscape";

export interface MeshBinding {
  streamId: number;
  palette: string;
  /** Optional frequency window (Hz) for a band mesh; default = the stream's full axis. */
  band?: [number, number];
}

export interface NeonConfig {
  streamId?: number;
  palette?: string;
  meshes?: MeshBinding[];
  /** Fixed DPR (deterministic runs). */
  dpr?: number;
  [key: string]: unknown;
}

export interface NeonData {
  store: GridlineStore | null;
  /** Static fallback levels normalized to 0..1 (from rows) when there is no live store. */
  levels: number[];
  /** Source description for the accessible name. */
  source: string;
  streamId: number;
  palette: string;
}

export interface NeonTheme {
  background: string;
  surface: string;
  border: string;
  text: string;
  muted: string;
  accent: string;
  accent2: string;
  accent3: string;
  font: string;
}

/** TransformedData carrying a live store. */
export function liveData(store: GridlineStore): TransformedData {
  return { rows: [], fields: [], meta: { [META_KEY]: store } };
}

export function neonDataAdapter(data: TransformedData, config?: NeonConfig): NeonData {
  const raw = data.meta?.[META_KEY];
  const store = raw instanceof GridlineStore ? raw : null;
  const numKey = data.fields.find((f) => f.type === "number")?.key;
  const vals = numKey ? data.rows.map((r) => Number(r[numKey] ?? 0)).filter(Number.isFinite) : [];
  const max = vals.reduce((m, v) => Math.max(m, Math.abs(v)), 0) || 1;
  return {
    store,
    levels: vals.map((v) => Math.max(0, v) / max),
    source: store ? "live stream" : `${vals.length} values`,
    streamId: config?.streamId ?? 0,
    palette: config?.palette ?? "tron-ice",
  };
}

export function neonThemeAdapter(theme: ThemeDefinition): NeonTheme {
  return {
    background: theme.surface.background,
    surface: theme.surface.surface,
    border: theme.surface.border,
    text: theme.text.primary,
    muted: theme.text.secondary,
    accent: theme.colors.categorical[0] ?? "#18e0ff",
    accent2: theme.colors.categorical[1] ?? "#ff2fb4",
    accent3: theme.colors.categorical[2] ?? "#ffb000",
    font: theme.typography.fontFamily,
  };
}

export function useMounted(): boolean {
  const [m, setM] = useState(false);
  useEffect(() => setM(true), []);
  return m;
}

export interface ViewProps {
  data: NeonData;
  theme: NeonTheme;
  width: number;
  height: number;
  config: NeonConfig;
  store: GridlineStore;
}

/**
 * Frame shared by every neon view: sized root with an accessible name. The WebGL view mounts only
 * on the client (after the first effect), so server / conformance renders are pure markup: a
 * static SVG preview of `levels`, which also responds to width/height and theme.
 */
export function NeonFrame(props: { name: string; width: number; height: number; theme: NeonTheme; data: NeonData; children?: ReactNode }) {
  const { width, height, theme, data } = props;
  const mounted = useMounted();
  const live = mounted && data.store !== null;
  return (
    <div
      role="figure"
      aria-label={props.name}
      className="neon-view"
      style={{ position: "relative", width, height, background: theme.background, overflow: "hidden", fontFamily: theme.font }}
    >
      {live ? props.children : <Preview width={width} height={height} theme={theme} levels={data.levels} name={props.name} />}
    </div>
  );
}

function Preview({ width, height, theme, levels, name }: { width: number; height: number; theme: NeonTheme; levels: number[]; name: string }) {
  const n = Math.max(levels.length, 1);
  const pts = levels.map((v, i) => `${((i + 0.5) / n) * width},${height - 8 - v * (height - 16)}`).join(" ");
  return (
    <svg width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
      <title>{name}</title>
      <polyline points={pts} fill="none" stroke={theme.accent} strokeWidth={2} />
    </svg>
  );
}

/** Builds a ChartPlugin whose Renderer wraps `View` in a NeonFrame. */
export function makeNeonPlugin(id: string, label: string, describe: (d: NeonData) => string, View: ComponentType<ViewProps>): ChartPlugin<NeonData, NeonTheme, NeonConfig> {
  function Renderer({ data, theme, width, height, config }: RendererProps<NeonData, NeonTheme, NeonConfig>) {
    const name = describe(data);
    return (
      <NeonFrame name={name} width={width} height={height} theme={theme} data={data}>
        {data.store ? <View data={data} theme={theme} width={width} height={height} config={config ?? {}} store={data.store} /> : null}
      </NeonFrame>
    );
  }
  Renderer.displayName = `${id}Renderer`;
  return { id, label, dataAdapter: neonDataAdapter, themeAdapter: neonThemeAdapter, Renderer };
}
