// Small factories for the 2D programs (trace, points, waterfall, strip) bound to a canvas rig.
import * as THREE from "three";
import { PointsGeometry, TraceGeometry, unitQuad } from "../gl/geometry";
import { GridlineMaterial, gridlineMesh } from "../gl/material";
import type { NeonRig } from "../gl/NeonCanvas";
import { StructBuffer } from "../gl/struct";
import { paletteTexture } from "../gl/textures";
import { hexToLinear } from "../theme/tron";

export interface TraceObj {
  geom: TraceGeometry;
  mesh: THREE.Mesh;
  params: StructBuffer;
}

export function makeTrace(rig: NeonRig, capacity: number, color: string, intensity: number, widthPx: number, glowPx: number, coreWhite = 0.35, order = 10): TraceObj {
  const params = new StructBuffer("TraceParams");
  params.set("rect", [-1, -1, 1, 1]).set("color", [...hexToLinear(color), intensity]).set("width_px", widthPx).set("glow_px", glowPx).set("core_white", coreWhite);
  const geom = new TraceGeometry(capacity);
  const mesh = gridlineMesh(geom, new GridlineMaterial("trace", "vs_main", "fs_main", { structs: [rig.globals, params], blending: "additive" }));
  mesh.renderOrder = order;
  return { geom, mesh, params };
}

export interface PointsObj {
  geom: PointsGeometry;
  mesh: THREE.Mesh;
  params: StructBuffer;
}

export function makePoints(rig: NeonRig, capacity: number, color: string, intensity: number, sizePx: number, order = 12): PointsObj {
  const params = new StructBuffer("PointParams");
  params.set("rect", [-1, -1, 1, 1]).set("color", [...hexToLinear(color), intensity]).set("size_px", sizePx).set("persistence", 0.85).set("age_decay", 0);
  const geom = new PointsGeometry(capacity);
  const mesh = gridlineMesh(geom, new GridlineMaterial("points", "vs_point", "fs_point", { structs: [rig.globals, params], blending: "additive" }));
  mesh.renderOrder = order;
  return { geom, mesh, params };
}

/** A unit quad drawn by a history-ring program (waterfall / strip). */
export function makeRingQuad(rig: NeonRig, module: "waterfall" | "strip", structName: "WaterfallParams" | "StripParams") {
  const params = new StructBuffer(structName);
  const mat = new GridlineMaterial(module, "vs_main", "fs_main", {
    structs: [rig.globals, params],
    textures: { palette: paletteTexture() },
    blending: module === "strip" ? "premultiplied" : "opaque",
  });
  const mesh = gridlineMesh(unitQuad(), mat);
  return { params, mat, mesh };
}
