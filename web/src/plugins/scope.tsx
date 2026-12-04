// Oscilloscope (trace.wgsl): amplitude vs time with a rising-edge trigger and auto-gain.
import { useFrame } from "@react-three/fiber";
import { useMemo } from "react";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { TRON } from "../theme/tron";
import { makeNeonPlugin, type ViewProps } from "./common";
import { makeTrace } from "./objects";
import { Graticule, useTicker, type Margins } from "./overlay";
import { pxRectToNdc } from "./viewkit";

const M: Margins = { left: 8, right: 8, top: 8, bottom: 8 };
const CAP = 1024;

/** First rising zero crossing in the first half of `x` (0 when none): a stable scope trigger. */
export function findTrigger(x: ArrayLike<number>): number {
  const half = Math.floor(x.length / 2);
  for (let i = 1; i < half; i++) if (x[i - 1]! < 0 && x[i]! >= 0) return i;
  return 0;
}

function ScopeScene({ store, streamId, width, height }: { store: ViewProps["store"]; streamId: number; width: number; height: number }) {
  const rig = useRig();
  const st = useMemo(() => ({ tr: makeTrace(rig, CAP, TRON.accents.lime, 1.0, 1.4, 3, 0.35), gain: 1 }), [rig]);
  useFrame(() => {
    const s = store.stream(streamId);
    if (!s || s.time.length < 2) return;
    st.tr.params.set("rect", pxRectToNdc(width, height, M.left, M.top, M.right, M.bottom));
    const x = s.time;
    const start = findTrigger(x);
    const span = Math.min(x.length - start, Math.floor(x.length / 4));
    // ~3 px per segment: halos of dense segments would add up to a solid glow.
    const n = Math.max(2, Math.min(CAP, Math.floor((width - M.left - M.right) / 3), span));
    const stride = span / n;
    let peak = 1e-4;
    for (let i = 0; i < x.length; i++) peak = Math.max(peak, Math.abs(x[i]!));
    st.gain += (0.9 / peak - st.gain) * 0.15;
    for (let i = 0; i < n; i++) {
      st.tr.geom.points[i * 2] = i / Math.max(n - 1, 1);
      st.tr.geom.points[i * 2 + 1] = 0.5 + 0.5 * Math.max(-1, Math.min(1, x[start + Math.floor(i * stride)]! * st.gain));
    }
    st.tr.geom.commit(n);
  });
  return <primitive object={st.tr.mesh} />;
}

function ScopeView({ store, config, width, height, theme }: ViewProps) {
  useTicker(2);
  const id = config.streamId ?? 0;
  const s = store.stream(id);
  const span = s && s.timeRate > 0 ? ((Math.floor(s.time.length / 4) / s.timeRate) * 1000).toFixed(1) : "–";
  const xs = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9].map((p) => ({ pos: p, label: "" }));
  const ys = [0.25, 0.5, 0.75].map((p) => ({ pos: p, label: "" }));
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={`Oscilloscope of ${s?.info.label ?? `stream ${id}`}`} time={() => store.clock.t} dpr={config.dpr} bloom={{ grain: 0.012, threshold: 0.85, intensity: 0.55 }}>
        <ScopeScene store={store} streamId={id} width={width} height={height} />
      </NeonCanvas>
      <Graticule width={width} height={height} m={M} xs={xs} ys={ys} color={theme.accent} text={theme.muted} font={theme.font} yLabels={false} />
      <span className="corner-tag" style={{ color: theme.muted }}>
        {span} ms · trig ↑0 · auto-gain
      </span>
    </div>
  );
}

export const scopePlugin = makeNeonPlugin("scope", "Scope", (d) => `Oscilloscope, ${d.source}`, ScopeView);
