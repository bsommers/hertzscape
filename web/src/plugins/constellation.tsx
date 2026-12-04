// IQ constellation (points.wgsl) with phosphor persistence: every frame vs_fade/fs_fade decays a
// persistent HalfFloat accumulation target, vs_point/fs_point add gaussian sprites, and the bloom
// pass composites that target. Real sources show a phase portrait (x[n], x[n+d]) instead.
import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo } from "react";
import * as THREE from "three";
import { ndcQuad } from "../gl/geometry";
import { GridlineMaterial, gridlineMesh } from "../gl/material";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { StructBuffer } from "../gl/struct";
import { paletteCss } from "../theme/palette";
import { makeNeonPlugin, type ViewProps } from "./common";
import { makePoints } from "./objects";
import { useTicker } from "./overlay";

const CAP = 4096;
export const PERSISTENCE = 0.86;

/** Square plot rect (NDC) centred in a width × height canvas with `pad` px margin. */
export function squareRect(width: number, height: number, pad: number): [number, number, number, number] {
  const side = Math.max(Math.min(width, height) - 2 * pad, 1);
  const hx = side / width;
  const hy = side / height;
  return [-hx, -hy, hx, hy];
}

/** Fill `out` (x, y, intensity, age) from IQ pairs or a real phase portrait; returns the count. */
export function constellationPoints(iq: Float32Array, time: Float32Array, gain: number, out: Float32Array, cap: number): number {
  let n = 0;
  if (iq.length >= 2) {
    for (let i = 0; i + 1 < iq.length && n < cap; i += 2, n++) out.set([0.5 + iq[i]! * gain, 0.5 + iq[i + 1]! * gain, 0.55, 0], n * 4);
  } else if (time.length > 8) {
    const d = 6;
    for (let i = 0; i + d < time.length && n < cap; i++, n++) out.set([0.5 + time[i]! * gain, 0.5 + time[i + d]! * gain, 0.45, 0], n * 4);
  }
  return n;
}

function Persistence({ store, streamId, palette, width, height, iqMode }: { store: ViewProps["store"]; streamId: number | null; palette: string; width: number; height: number; iqMode: boolean }) {
  const rig = useRig();
  const { gl } = useThree();
  const st = useMemo(() => {
    const scene = new THREE.Scene();
    const cam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
    const pts = makePoints(rig, CAP, paletteCss(palette, 0.68), 0.09, 2.2);
    pts.params.set("persistence", PERSISTENCE);
    const fadeParams = new StructBuffer("PointParams");
    fadeParams.set("persistence", PERSISTENCE);
    const fade = gridlineMesh(ndcQuad(), new GridlineMaterial("points", "vs_fade", "fs_fade", { structs: [fadeParams], blending: "fade" }));
    fade.renderOrder = 0;
    pts.mesh.renderOrder = 1;
    scene.add(fade, pts.mesh);
    const size = gl.getDrawingBufferSize(new THREE.Vector2());
    const type = (gl.getContext() as WebGL2RenderingContext).getExtension("EXT_color_buffer_float") ? THREE.HalfFloatType : THREE.UnsignedByteType;
    const target = new THREE.WebGLRenderTarget(size.x, size.y, { type, depthBuffer: false });
    return { scene, cam, pts, fade, target, gain: 0, cleared: false };
  }, [rig, gl, palette]);

  useEffect(() => () => st.target.dispose(), [st]);
  useEffect(() => {
    const size = gl.getDrawingBufferSize(new THREE.Vector2());
    st.target.setSize(size.x, size.y);
    st.cleared = false;
  }, [gl, st, width, height]);

  useFrame(() => {
    const s = streamId === null ? undefined : store.stream(streamId);
    const rect = squareRect(width, height, 10);
    st.pts.params.set("rect", rect);
    let n = 0;
    if (s) {
      // Slow RMS auto-gain (a jumpy gain would smear the persistence buffer radially).
      const src = iqMode ? s.iq : s.time;
      let ss = 0;
      for (let i = 0; i < src.length; i++) ss += src[i]! * src[i]!;
      const rms = Math.sqrt(ss / Math.max(src.length, 1)) || 1e-3;
      const target = (iqMode ? 0.2 : 0.16) / rms;
      st.gain = st.gain === 0 ? target : st.gain + (target - st.gain) * 0.01;
      n = constellationPoints(iqMode ? s.iq : new Float32Array(0), s.time, st.gain, st.pts.geom.data, CAP);
    }
    st.pts.geom.commit(n);
    const prevAuto = gl.autoClear;
    gl.setRenderTarget(st.target);
    if (!st.cleared) {
      gl.setClearColor(0x000000, 1);
      gl.clear(true, false, false);
      st.cleared = true;
    }
    gl.autoClear = false;
    gl.render(st.scene, st.cam);
    gl.autoClear = prevAuto;
    gl.setRenderTarget(null);
    if (rig.bloom) rig.bloom.source = st.target.texture;
  });
  return null;
}

function ConstellationView({ store, config, width, height, theme }: ViewProps) {
  useTicker(1);
  const iqS = store.iqStream();
  const id = config.streamId ?? iqS?.info.id ?? null;
  const s = id === null ? undefined : store.stream(id);
  const iqMode = !!s && s.info.complex;
  const side = Math.max(Math.min(width, height) - 20, 1);
  const cx = width / 2;
  const cy = height / 2;
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={iqMode ? `IQ constellation of ${s?.info.label}` : "Phase portrait (real source, no IQ)"} time={() => store.clock.t} dpr={config.dpr} bloom={{ threshold: 0.4, grain: 0.012 }}>
        <Persistence store={store} streamId={id} palette={config.palette === "tron-ice" || !config.palette ? "synthwave" : config.palette} width={width} height={height} iqMode={iqMode} />
      </NeonCanvas>
      <svg width={width} height={height} aria-hidden="true" style={{ position: "absolute", inset: 0, pointerEvents: "none" }}>
        <circle cx={cx} cy={cy} r={side * 0.42} fill="none" stroke={theme.accent} strokeOpacity={0.25} strokeDasharray="2 4" />
        <line x1={cx - side / 2} x2={cx + side / 2} y1={cy} y2={cy} stroke={theme.accent} strokeOpacity={0.2} />
        <line x1={cx} x2={cx} y1={cy - side / 2} y2={cy + side / 2} stroke={theme.accent} strokeOpacity={0.2} />
        <rect x={cx - side / 2 + 0.5} y={cy - side / 2 + 0.5} width={side - 1} height={side - 1} fill="none" stroke={theme.accent} strokeOpacity={0.35} />
      </svg>
      <span className="corner-tag" style={{ color: theme.muted }}>
        {iqMode ? "I / Q" : "x[n] / x[n+6]"}
      </span>
    </div>
  );
}

export const constellationPlugin = makeNeonPlugin("constellation", "Constellation", (d) => `IQ constellation, ${d.source}`, ConstellationView);
