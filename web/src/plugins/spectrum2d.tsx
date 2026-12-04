// 2D spectrum (trace.wgsl): live trace, decaying peak-hold trace, glowing peak markers (points.wgsl)
// with HTML labels in Hz.
import { useFrame } from "@react-three/fiber";
import { useMemo } from "react";
import { applyColumnMap, buildColumnMap, columnToAxis, formatHz, formatHzShort, freqTicks, hzToAxis, type ColumnMap } from "../data/resample";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { paletteCss } from "../theme/palette";
import { TRON } from "../theme/tron";
import { makeNeonPlugin, type ViewProps } from "./common";
import { makePoints, makeTrace } from "./objects";
import { Graticule, plotBox, useTicker, type Margins } from "./overlay";
import { bindingAxis, normDb, pxRectToNdc } from "./viewkit";

const M: Margins = { left: 36, right: 10, top: 10, bottom: 18 };
export const SPEC_COLS = 640;
/** Peak-hold decay, dB per second. */
export const PEAK_DECAY_DB_S = 10;

/** Peak-hold update: max(prev - decay, cur). NaN current keeps the decayed value. */
export function peakHoldStep(hold: Float32Array, cur: Float32Array, decayDb: number): void {
  for (let i = 0; i < hold.length; i++) {
    const c = cur[i]!;
    const h = hold[i]! - decayDb;
    hold[i] = Number.isFinite(c) ? (Number.isFinite(h) ? Math.max(h, c) : c) : h;
  }
}

function SpectrumScene({ store, streamId, palette, width, height }: { store: ViewProps["store"]; streamId: number; palette: string; width: number; height: number }) {
  const rig = useRig();
  const st = useMemo(() => {
    // Few, long segments: the additive halos of overlapping segments would otherwise saturate.
    const live = makeTrace(rig, SPEC_COLS, paletteCss(palette, 0.72), 1.0, 1.4, 3, 0.35, 11);
    const hold = makeTrace(rig, SPEC_COLS, TRON.accents.magenta, 0.55, 1.0, 2, 0.05, 10);
    const marks = makePoints(rig, 16, TRON.accents.amber, 1.4, 7);
    return { live, hold, marks, map: null as ColumnMap | null, cur: new Float32Array(SPEC_COLS), peak: new Float32Array(SPEC_COLS).fill(Number.NaN), lastSeq: -1n, lastT: 0 };
  }, [rig, palette]);

  useFrame(() => {
    const s = store.stream(streamId);
    if (!s || s.bins === 0) return;
    const axis = bindingAxis(s);
    const cols = Math.min(SPEC_COLS, Math.max(32, Math.floor((width - M.left - M.right) / 3)));
    const key = `${s.fStart}|${s.fStep}|${s.bins}|${cols}|${axis.scale}|${axis.fMin}|${axis.fMax}`;
    if (!st.map || st.map.key !== key) {
      st.map = buildColumnMap(s.fStart, s.fStep, s.bins, cols, axis);
      st.cur = new Float32Array(cols);
      st.peak = new Float32Array(cols).fill(Number.NaN);
      st.lastSeq = -1n;
    }
    const rect = pxRectToNdc(width, height, M.left, M.top, M.right, M.bottom);
    for (const o of [st.live, st.hold, st.marks]) o.params.set("rect", rect);
    if (s.powerSeq !== st.lastSeq) {
      applyColumnMap(st.map, s.power, st.cur);
      const t = store.clock.t;
      const dt = st.lastT > 0 ? Math.min(Math.max(t - st.lastT, 0), 0.5) : 0;
      st.lastT = t;
      peakHoldStep(st.peak, st.cur, PEAK_DECAY_DB_S * (store.deterministic ? 1 / 60 : dt));
      st.lastSeq = s.powerSeq;
    }
    const { dbMin, dbMax } = s.range;
    for (let j = 0; j < cols; j++) {
      const x = columnToAxis(j, cols);
      st.live.geom.points[j * 2] = x;
      st.live.geom.points[j * 2 + 1] = normDb(st.cur[j]!, dbMin, dbMax);
      st.hold.geom.points[j * 2] = x;
      st.hold.geom.points[j * 2 + 1] = normDb(st.peak[j]!, dbMin, dbMax);
    }
    st.live.geom.commit(cols);
    st.hold.geom.commit(cols);
    let n = 0;
    for (const p of s.peaks.slice(0, 8)) {
      const x = hzToAxis(p.hz, axis);
      if (x < 0 || x > 1) continue;
      st.marks.geom.data.set([x, normDb(p.db, dbMin, dbMax), 1, 0], n * 4);
      n++;
    }
    st.marks.geom.commit(n);
  });

  return (
    <>
      <primitive object={st.hold.mesh} />
      <primitive object={st.live.mesh} />
      <primitive object={st.marks.mesh} />
    </>
  );
}

/** Stack labels that would overlap (≈ 64 × 16 px boxes) upward, in order of x. */
export function placeLabels(pts: { x: number; y: number }[], w = 64, h = 16): { x: number; y: number }[] {
  const order = pts.map((p, i) => ({ ...p, i })).sort((a, b) => a.x - b.x);
  const done: { x: number; y: number }[] = [];
  const out: { x: number; y: number }[] = new Array(pts.length);
  for (const p of order) {
    let y = p.y;
    for (let k = 0; k < done.length + 1; k++) {
      const hit = done.find((q) => Math.abs(q.x - p.x) < w && Math.abs(q.y - y) < h);
      if (!hit) break;
      y = hit.y - h - 2;
    }
    done.push({ x: p.x, y });
    out[p.i] = { x: p.x, y };
  }
  return out;
}

function Spectrum2DView({ store, config, width, height, theme }: ViewProps) {
  useTicker(4);
  const id = config.streamId ?? 0;
  const s = store.stream(id);
  const axis = s && s.bins > 0 ? bindingAxis(s) : null;
  const xs = axis ? freqTicks(axis, 8).map((f) => ({ pos: hzToAxis(f, axis), label: formatHzShort(f) })) : [];
  const r = s?.range;
  const ys: { pos: number; label: string }[] = [];
  if (r) {
    const step = 20;
    for (let d = Math.ceil(r.dbMin / step) * step; d <= r.dbMax; d += step) ys.push({ pos: normDb(d, r.dbMin, r.dbMax), label: `${d}` });
  }
  const b = plotBox(width, height, M);
  const peaks = s && axis && r ? s.peaks.slice(0, 6).filter((p) => hzToAxis(p.hz, axis) >= 0 && hzToAxis(p.hz, axis) <= 1) : [];
  const placed = peaks.length && axis && r ? placeLabels(peaks.map((p) => ({ x: b.x + hzToAxis(p.hz, axis) * b.w, y: b.y + (1 - normDb(p.db, r.dbMin, r.dbMax)) * b.h - 22 }))) : [];
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={`Spectrum trace with peak hold of ${s?.info.label ?? `stream ${id}`}`} time={() => store.clock.t} dpr={config.dpr} bloom={{ grain: 0.012, threshold: 0.85, intensity: 0.55 }}>
        <SpectrumScene store={store} streamId={id} palette={config.palette ?? "tron-ice"} width={width} height={height} />
      </NeonCanvas>
      <Graticule width={width} height={height} m={M} xs={xs} ys={ys} color={theme.accent} text={theme.muted} font={theme.font} />
      <div className="peak-labels" aria-label="Spectral peaks">
        {peaks.map((p, i) => {
          const { x, y } = placed[i]!;
          return (
            <span key={i} className="peak-label" style={{ transform: `translate(${x.toFixed(0)}px, ${Math.max(y, 2).toFixed(0)}px) translate(-50%, 0)` }}>
              {formatHz(p.hz)}
            </span>
          );
        })}
      </div>
      <span className="corner-tag" style={{ color: theme.muted }}>
        dBFS · <b style={{ color: TRON.accents.magenta }}>peak hold</b>
      </span>
    </div>
  );
}

export const spectrum2dPlugin = makeNeonPlugin("spectrum2d", "Spectrum", (d) => `Spectrum trace with peak hold, ${d.source}`, Spectrum2DView);
