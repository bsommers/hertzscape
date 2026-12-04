// Hero view: neon height-field meshes (mesh_surface) over the Tron floor grid (grid_floor),
// mirrored reflections, light-cycle peak trails (trace), fog to the horizon, bloom.
import { DEFAULT_COLS } from "../data/store";
import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef, type RefObject } from "react";
import * as THREE from "three";
import { freqTicks, formatHzShort, hzToAxis } from "../data/resample";
import type { GridlineStore, StreamState } from "../data/store";
import { ndcQuad, TraceGeometry, uvGrid } from "../gl/geometry";
import { GridlineMaterial, gridlineMesh } from "../gl/material";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { StructBuffer } from "../gl/struct";
import { HistoryTexture, paletteTexture } from "../gl/textures";
import { paletteCss, paletteV } from "../theme/palette";
import { hexToLinear, TRON } from "../theme/tron";
import { makeNeonPlugin, type MeshBinding, type ViewProps } from "./common";
import { bindingAxis, normDb, scrollFrac } from "./viewkit";

export const MESH_W = 16;
export const MESH_D = 20;
export const MESH_H = 4.2;
export const MESH_GAP = 1.6;
export const MESH_COLS = DEFAULT_COLS;
export const MESH_ROWS = 256;
export const MAX_MESHES = 4;

/** x of mesh i's left edge for n meshes laid out side by side. */
export function meshX0(i: number, n: number): number {
  const total = n * MESH_W + (n - 1) * MESH_GAP;
  return -total / 2 + i * (MESH_W + MESH_GAP);
}

function meshModel(x0: number, mirror: boolean): THREE.Matrix4 {
  // grid space (u, height, v) → world: x = x0 + u·W, y = ±height, z = -v·D (v = 0 front / newest).
  return new THREE.Matrix4().set(MESH_W, 0, 0, x0, 0, mirror ? -0.75 : 1, 0, 0, 0, 0, -MESH_D, 0, 0, 0, 0, 1);
}

let sharedGrid: THREE.BufferGeometry | null = null;
const meshGrid = () => (sharedGrid ??= uvGrid(240, 160));

function SurfaceMesh({ store, binding, index, count }: { store: GridlineStore; binding: MeshBinding; index: number; count: number }) {
  const rig = useRig();
  const { gl } = useThree();
  const texRef = useRef<HistoryTexture | null>(null);
  const objs = useMemo(() => {
    const main = new StructBuffer("MeshParams");
    const refl = new StructBuffer("MeshParams");
    const pal = paletteTexture();
    const mMain = new GridlineMaterial("mesh_surface", "vs_main", "fs_main", {
      structs: [rig.globals, main],
      textures: { palette: pal },
      blending: "premultiplied",
      depthTest: true,
      depthWrite: true,
    });
    const mRefl = new GridlineMaterial("mesh_surface", "vs_main", "fs_main", {
      structs: [rig.globals, refl],
      textures: { palette: pal },
      blending: "additive",
    });
    const a = gridlineMesh(meshGrid(), mMain);
    a.renderOrder = 5;
    const b = gridlineMesh(meshGrid(), mRefl);
    b.renderOrder = 0;
    a.visible = b.visible = false;
    return { main, refl, mMain, mRefl, a, b };
  }, [rig]);

  useEffect(
    () => () => {
      objs.mMain.dispose();
      objs.mRefl.dispose();
      texRef.current?.dispose();
    },
    [objs],
  );

  useFrame(() => {
    const s = store.stream(binding.streamId);
    if (!s || s.bins === 0) {
      objs.a.visible = objs.b.visible = false;
      return;
    }
    const ch = s.channel(bindingAxis(s, binding.band), MESH_COLS, MESH_ROWS);
    if (texRef.current?.ring !== ch.ring) {
      texRef.current?.dispose();
      texRef.current = new HistoryTexture(ch.ring);
      objs.mMain.setTexture("history", texRef.current.texture);
      objs.mRefl.setTexture("history", texRef.current.texture);
    }
    texRef.current.sync(gl);
    const frac = scrollFrac(store, s);
    const x0 = meshX0(index, count);
    const pv = paletteV(binding.palette);
    for (const [p, mirror] of [[objs.main, false], [objs.refl, true]] as const) {
      p.setMat4("model", meshModel(x0, mirror))
        .set("db_min", s.range.dbMin)
        .set("db_max", s.range.dbMax)
        .set("height_scale", MESH_H)
        .set("scroll_frac", frac)
        .setU32("head", Math.max(ch.ring.head, 0))
        .setU32("rows", ch.ring.rows)
        .setU32("bins", ch.ring.width)
        .set("palette_v", pv)
        .set("wire_cells", [88, 40])
        .set("line_width", mirror ? 1.0 : 1.25)
        .set("fill_alpha", mirror ? 0.015 : 0.045)
        .set("line_gain", mirror ? 0.3 : 1.15)
        .set("halo_px", mirror ? 2.0 : 3.0);
    }
    objs.a.visible = objs.b.visible = true;
  });

  return (
    <>
      <primitive object={objs.b} />
      <primitive object={objs.a} />
    </>
  );
}

function Floor() {
  const rig = useRig();
  const mesh = useMemo(() => {
    const p = new StructBuffer("GridParams");
    const lin = (h: string, a: number) => [...hexToLinear(h), a];
    p.set("floor_color", lin(TRON.grid.floor, 0.05))
      .set("major_color", lin(TRON.grid.major, 0.12))
      .set("minor_color", lin(TRON.grid.minor, 0.07))
      .set("major_spacing", 2)
      .set("minor_spacing", 0.5)
      .set("line_width", 1.1)
      .set("extent", 120)
      .set("floor_y", -0.02)
      .set("pulse_speed", 6)
      .set("pulse_gain", 1.4)
      .set("halo_px", 3.5);
    const m = gridlineMesh(ndcQuad(), new GridlineMaterial("grid_floor", "vs_main", "fs_main", { structs: [rig.globals, p], blending: "additive", depthTest: true, depthWrite: true }));
    m.renderOrder = 1;
    return m;
  }, [rig]);
  return <primitive object={mesh} />;
}

const _v = new THREE.Vector3();

/** Ridge-following "light cycle" trails over the newest history of the first mesh. */
function Trails({ store, binding, count }: { store: GridlineStore; binding: MeshBinding; count: number }) {
  const rig = useRig();
  const { camera } = useThree();
  const trails = useMemo(
    () =>
      [TRON.accents.amber, TRON.accents.magenta].map((c, k) => {
        const p = new StructBuffer("TraceParams");
        p.set("rect", [-1, -1, 1, 1])
          .set("color", [...hexToLinear(c), k === 0 ? 1.1 : 0.8])
          .set("width_px", 2.0)
          .set("glow_px", 3.5)
          .set("core_white", 0.55);
        const g = new TraceGeometry(96);
        const m = gridlineMesh(g, new GridlineMaterial("trace", "vs_main", "fs_main", { structs: [rig.globals, p], blending: "additive" }));
        m.renderOrder = 20;
        return { g, m };
      }),
    [rig],
  );

  useFrame(() => {
    const s = store.stream(binding.streamId);
    const ch = s && s.bins > 0 ? s.channel(bindingAxis(s, binding.band), MESH_COLS, MESH_ROWS) : undefined;
    if (!s || !ch || ch.ring.written < 8) {
      trails.forEach((t) => t.g.commit(0));
      return;
    }
    const ring = ch.ring;
    const cols = ring.width;
    const len = Math.min(90, ring.written - 1);
    const frac = scrollFrac(store, s);
    const x0 = meshX0(0, count);
    const { dbMin, dbMax } = s.range;
    // Start columns: the two strongest well-separated columns of the newest row (skip the lowest 3%).
    const lo = Math.floor(cols * 0.03);
    let c1 = lo;
    for (let c = lo; c < cols; c++) if (ring.at(c, 0) > ring.at(c1, 0)) c1 = c;
    let c2 = -1;
    for (let c = lo; c < cols; c++) if (Math.abs(c - c1) > cols * 0.08 && (c2 < 0 || ring.at(c, 0) > ring.at(c2, 0))) c2 = c;
    [c1, c2].forEach((start, k) => {
      const t = trails[k]!;
      if (start < 0) {
        t.g.commit(0);
        return;
      }
      let col = start;
      let n = 0;
      for (let age = 0; age < len; age++) {
        let best = col;
        for (let c = Math.max(lo, col - 10); c <= Math.min(cols - 1, col + 10); c++) if (ring.at(c, age) > ring.at(best, age)) best = c;
        col = best;
        const h = normDb(ring.at(col, age), dbMin, dbMax) * MESH_H + 0.05;
        const v = (age + frac) / (ring.rows - 1);
        _v.set(x0 + (col / (cols - 1)) * MESH_W, h, -v * MESH_D).project(camera);
        if (_v.z > 1) break;
        t.g.points[n * 2] = (_v.x + 1) / 2;
        t.g.points[n * 2 + 1] = (_v.y + 1) / 2;
        n++;
      }
      t.g.commit(n);
    });
  });

  return (
    <>
      {trails.map((t, i) => (
        <primitive key={i} object={t.m} />
      ))}
    </>
  );
}

interface CamState {
  az: number;
  pol: number;
  zoom: number;
}

function CameraRig({ store, count, drag }: { store: GridlineStore; count: number; drag: CamState }) {
  const { camera, gl } = useThree();
  useEffect(() => {
    const el = gl.domElement;
    let down: { x: number; y: number } | null = null;
    const onDown = (e: PointerEvent) => {
      down = { x: e.clientX, y: e.clientY };
      el.setPointerCapture(e.pointerId);
    };
    const onMove = (e: PointerEvent) => {
      if (!down) return;
      drag.az -= (e.clientX - down.x) * 0.005;
      drag.pol = Math.min(Math.max(drag.pol - (e.clientY - down.y) * 0.004, -0.5), 0.35);
      down = { x: e.clientX, y: e.clientY };
    };
    const onUp = () => (down = null);
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      drag.zoom = Math.min(Math.max(drag.zoom * Math.exp(e.deltaY * 0.001), 0.45), 2.2);
    };
    el.addEventListener("pointerdown", onDown);
    el.addEventListener("pointermove", onMove);
    el.addEventListener("pointerup", onUp);
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      el.removeEventListener("pointerdown", onDown);
      el.removeEventListener("pointermove", onMove);
      el.removeEventListener("pointerup", onUp);
      el.removeEventListener("wheel", onWheel);
    };
  }, [gl, drag]);

  useFrame(() => {
    const t = store.clock.t;
    const total = count * MESH_W + (count - 1) * MESH_GAP;
    const target = new THREE.Vector3(0, 1.0, -MESH_D * 0.36);
    const r = Math.max(19, total * 1.05) * drag.zoom * store.zoom;
    const az = drag.az + 0.16 * Math.sin((t * Math.PI * 2) / 48);
    const pol = 1.25 + drag.pol + 0.03 * Math.sin((t * Math.PI * 2) / 31);
    camera.position.set(target.x + r * Math.sin(pol) * Math.sin(az), target.y + r * Math.cos(pol), target.z + r * Math.sin(pol) * Math.cos(az));
    camera.lookAt(target);
    if (camera instanceof THREE.PerspectiveCamera && camera.fov !== 46) {
      camera.fov = 46;
      camera.far = 400;
      camera.updateProjectionMatrix();
    }
  });
  return null;
}

/** HTML frequency ticks projected along the front edge of the first mesh. */
function AxisLabels({ store, binding, count, host }: { store: GridlineStore; binding: MeshBinding; count: number; host: RefObject<HTMLDivElement | null> }) {
  const { camera, size } = useThree();
  const state = useRef<{ key: string; ticks: number[]; els: HTMLSpanElement[] }>({ key: "", ticks: [], els: [] });
  useFrame(() => {
    const el = host.current;
    const s: StreamState | undefined = store.stream(binding.streamId);
    if (!el || !s || s.bins === 0) return;
    const axis = bindingAxis(s, binding.band);
    const key = `${axis.scale}:${axis.fMin}:${axis.fMax}`;
    const st = state.current;
    if (st.key !== key) {
      el.replaceChildren();
      st.ticks = freqTicks(axis, 8);
      st.els = st.ticks.map((f) => {
        const span = document.createElement("span");
        span.className = "mesh-tick";
        span.textContent = formatHzShort(f);
        el.appendChild(span);
        return span;
      });
      st.key = key;
    }
    const x0 = meshX0(0, count);
    st.ticks.forEach((f, i) => {
      const u = hzToAxis(f, axis);
      _v.set(x0 + u * MESH_W, 0, 0.2).project(camera);
      const x = ((_v.x + 1) / 2) * size.width;
      const y = ((1 - _v.y) / 2) * size.height;
      st.els[i]!.style.transform = `translate(${x.toFixed(1)}px, ${y.toFixed(1)}px) translate(-50%, 0)`;
    });
  });
  return null;
}

function Mesh3DView({ store, config, theme }: ViewProps) {
  const bindings: MeshBinding[] = (config.meshes?.length ? config.meshes : [{ streamId: config.streamId ?? 0, palette: config.palette ?? "tron-ice" }]).slice(0, MAX_MESHES);
  const host = useRef<HTMLDivElement>(null);
  const drag = useMemo<CamState>(() => ({ az: 0, pol: 0, zoom: 1 }), []);
  const n = bindings.length;
  // Thinner fog when the camera pulls back to frame several meshes.
  const fog = 0.03 * Math.min(1, 19 / Math.max(19, (n * MESH_W + (n - 1) * MESH_GAP) * 1.05));
  const label = `Neon 3D mesh: ${n} mesh${n > 1 ? "es" : ""} of power vs frequency vs time`;
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label={label} time={() => store.clock.t} energy={() => store.primary()?.energy ?? 0} camera={{ position: [0, 6, 14], fov: 46 }} dpr={config.dpr} fogDensity={fog} exposure={0.95} bloom={{ threshold: 0.8, intensity: 1.1, grain: 0.012 }}>
        <CameraRig store={store} count={n} drag={drag} />
        <Floor />
        {bindings.map((b, i) => (
          <SurfaceMesh key={`${i}:${b.streamId}:${b.band?.join("-") ?? ""}`} store={store} binding={b} index={i} count={n} />
        ))}
        <Trails store={store} binding={bindings[0]!} count={n} />
        <AxisLabels store={store} binding={bindings[0]!} count={n} host={host} />
      </NeonCanvas>
      <div ref={host} className="mesh-ticks" aria-hidden="true" />
      <div className="mesh-legend" aria-hidden="true" style={{ color: theme.muted }}>
        {bindings.map((b, i) => (
          <MeshTag key={i} store={store} binding={b} index={i} />
        ))}
      </div>
    </div>
  );
}

function MeshTag({ store, binding, index }: { store: GridlineStore; binding: MeshBinding; index: number }) {
  const s = store.stream(binding.streamId);
  const grad = `linear-gradient(90deg, ${[0, 0.25, 0.5, 0.75, 1].map((t) => paletteCss(binding.palette, t)).join(",")})`;
  return (
    <div className="mesh-tag">
      <i style={{ background: grad }} />
      <span>
        M{index + 1} · {s?.info.label ?? `stream ${binding.streamId}`}
        {binding.band ? ` · ${formatHzShort(binding.band[0])}–${formatHzShort(binding.band[1])}` : ""}
      </span>
    </div>
  );
}

export const neonMesh3dPlugin = makeNeonPlugin("neonMesh3d", "3D Mesh", (d) => `Neon 3D spectrum mesh, ${d.source}`, Mesh3DView);
