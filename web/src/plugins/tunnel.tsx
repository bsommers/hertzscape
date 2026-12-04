// Tunnel: eight mesh_surface walls (the spectrum mirrored like a kaleidoscope) arranged as an
// octagonal tube; history streams away from the camera into the fog.
import { DEFAULT_COLS } from "../data/store";
import { useFrame, useThree } from "@react-three/fiber";
import { useEffect, useMemo, useRef } from "react";
import * as THREE from "three";
import { uvGrid } from "../gl/geometry";
import { GridlineMaterial, gridlineMesh } from "../gl/material";
import { NeonCanvas, useRig } from "../gl/NeonCanvas";
import { StructBuffer } from "../gl/struct";
import { HistoryTexture, paletteTexture } from "../gl/textures";
import { paletteV } from "../theme/palette";
import { makeNeonPlugin, type ViewProps } from "./common";
import { bindingAxis, scrollFrac } from "./viewkit";

export const SIDES = 8;
const R = 3;
const DEPTH = 40;
const COLS = DEFAULT_COLS;
const ROWS = 256;

/** Model matrix of wall k: grid (u, h, v) → a wall of the octagon at radius R, height pointing inward. */
export function wallModel(k: number): THREE.Matrix4 {
  const chord = 2 * R * Math.tan(Math.PI / SIDES);
  const local = new THREE.Matrix4().set(chord, 0, 0, -chord / 2, 0, 1, 0, -R, 0, 0, -DEPTH, 0, 0, 0, 0, 1);
  return new THREE.Matrix4().makeRotationZ((k * 2 * Math.PI) / SIDES).multiply(local);
}

function Walls({ store, streamId, palette }: { store: ViewProps["store"]; streamId: number; palette: string }) {
  const rig = useRig();
  const { gl, camera } = useThree();
  const tex = useRef<HistoryTexture | null>(null);
  const walls = useMemo(() => {
    const geom = uvGrid(128, 128);
    return Array.from({ length: SIDES }, (_, k) => {
      const p = new StructBuffer("MeshParams");
      p.setMat4("model", wallModel(k));
      const m = new GridlineMaterial("mesh_surface", "vs_main", "fs_main", { structs: [rig.globals, p], textures: { palette: paletteTexture() }, blending: "additive" });
      const mesh = gridlineMesh(geom, m);
      return { p, m, mesh };
    });
  }, [rig]);
  useEffect(() => () => walls.forEach((w) => w.m.dispose()), [walls]);

  useFrame(() => {
    const t = store.clock.t;
    camera.position.set(0.25 * Math.sin(t * 0.3), 0.2 * Math.cos(t * 0.23), 1.5);
    camera.lookAt(0, 0, -20);
    camera.rotation.z = 0.15 * Math.sin(t * 0.11);
    if (camera instanceof THREE.PerspectiveCamera && camera.fov !== 75) {
      camera.fov = 75;
      camera.updateProjectionMatrix();
    }
    const s = store.stream(streamId);
    if (!s || s.bins === 0) return;
    const ch = s.channel(bindingAxis(s), COLS, ROWS);
    if (tex.current?.ring !== ch.ring) {
      tex.current?.dispose();
      tex.current = new HistoryTexture(ch.ring);
      walls.forEach((w) => w.m.setTexture("history", tex.current!.texture));
    }
    tex.current.sync(gl);
    const frac = scrollFrac(store, s);
    for (const w of walls) {
      w.p.set("db_min", s.range.dbMin)
        .set("db_max", s.range.dbMax)
        .set("height_scale", 1.6)
        .set("scroll_frac", frac)
        .setU32("head", Math.max(ch.ring.head, 0))
        .setU32("rows", ch.ring.rows)
        .setU32("bins", ch.ring.width)
        .set("palette_v", paletteV(palette))
        .set("wire_cells", [16, 80])
        .set("line_width", 1.1)
        .set("fill_alpha", 0.03)
        .set("line_gain", 1.25)
        .set("halo_px", 2.5);
    }
  });
  return (
    <>
      {walls.map((w, i) => (
        <primitive key={i} object={w.mesh} />
      ))}
    </>
  );
}

function TunnelView({ store, config }: ViewProps) {
  const id = config.streamId ?? 0;
  return (
    <div style={{ position: "absolute", inset: 0 }}>
      <NeonCanvas label="Spectrum tunnel: history flowing away from the viewer" time={() => store.clock.t} energy={() => store.stream(id)?.energy ?? 0} dpr={config.dpr} fogDensity={0.06}>
        <Walls store={store} streamId={id} palette={config.palette ?? "tron-ice"} />
      </NeonCanvas>
    </div>
  );
}

export const tunnelPlugin = makeNeonPlugin("tunnel", "Tunnel", (d) => `Spectrum tunnel, ${d.source}`, TunnelView);
