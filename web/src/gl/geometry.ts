// Vertex data for the generated programs. Attribute names follow naga's `_p2vs_location<N>`.
import * as THREE from "three";

const A0 = "_p2vs_location0";
const A1 = "_p2vs_location1";
const A2 = "_p2vs_location2";

/** Two triangles over [x0,x1]×[y0,y1] in `_p2vs_location0` (vec2). */
export function quad(x0: number, y0: number, x1: number, y1: number): THREE.BufferGeometry {
  const g = new THREE.BufferGeometry();
  g.setAttribute(A0, new THREE.BufferAttribute(new Float32Array([x0, y0, x1, y0, x1, y1, x0, y0, x1, y1, x0, y1]), 2));
  g.setDrawRange(0, 6);
  return g;
}

export const ndcQuad = () => quad(-1, -1, 1, 1);
export const unitQuad = () => quad(0, 0, 1, 1);

/** Regular (nx × ny) vertex grid of grid_uv in [0,1]² with 2 triangles per cell. */
export function uvGrid(nx: number, ny: number): THREE.BufferGeometry {
  const pos = new Float32Array(nx * ny * 2);
  for (let y = 0; y < ny; y++) {
    for (let x = 0; x < nx; x++) {
      const i = (y * nx + x) * 2;
      pos[i] = x / (nx - 1);
      pos[i + 1] = y / (ny - 1);
    }
  }
  const idx = new Uint32Array((nx - 1) * (ny - 1) * 6);
  let k = 0;
  for (let y = 0; y < ny - 1; y++) {
    for (let x = 0; x < nx - 1; x++) {
      const a = y * nx + x;
      const b = a + 1;
      const c = a + nx;
      const d = c + 1;
      idx.set([a, b, d, a, d, c], k);
      k += 6;
    }
  }
  const g = new THREE.BufferGeometry();
  g.setAttribute(A0, new THREE.BufferAttribute(pos, 2));
  g.setIndex(new THREE.BufferAttribute(idx, 1));
  return g;
}

/**
 * Instanced polyline for trace.wgsl: per-vertex corner (6 verts), per-instance p0/p1 read from one
 * interleaved point array (stride 2 floats; p1 is p0 shifted by one point). Draw `n - 1` instances.
 */
export class TraceGeometry extends THREE.InstancedBufferGeometry {
  readonly points: Float32Array;
  readonly capacity: number;
  private ib: THREE.InstancedInterleavedBuffer;

  constructor(capacity: number) {
    super();
    this.capacity = capacity;
    this.points = new Float32Array((capacity + 1) * 2);
    const corners = new Float32Array([0, -1, 1, -1, 1, 1, 0, -1, 1, 1, 0, 1]);
    this.setAttribute(A0, new THREE.BufferAttribute(corners, 2));
    this.ib = new THREE.InstancedInterleavedBuffer(this.points, 2, 1);
    this.ib.setUsage(THREE.DynamicDrawUsage);
    this.setAttribute(A1, new THREE.InterleavedBufferAttribute(this.ib, 2, 0));
    this.setAttribute(A2, new THREE.InterleavedBufferAttribute(this.ib, 2, 2));
    // No `position` attribute: three needs an explicit vertex count.
    this.setDrawRange(0, 6);
    this.instanceCount = 0;
  }

  /** Mark `n` points (data space [0,1]²) written into `points`. */
  commit(n: number): void {
    const m = Math.min(n, this.capacity);
    this.instanceCount = Math.max(m - 1, 0);
    this.ib.needsUpdate = true;
  }
}

/** Instanced sprites for points.wgsl vs_point: corner quad + per-instance vec4 (x, y, intensity, age). */
export class PointsGeometry extends THREE.InstancedBufferGeometry {
  readonly data: Float32Array;
  readonly capacity: number;
  private attr: THREE.InstancedBufferAttribute;

  constructor(capacity: number) {
    super();
    this.capacity = capacity;
    this.data = new Float32Array(capacity * 4);
    const corners = new Float32Array([-1, -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, 1]);
    this.setAttribute(A0, new THREE.BufferAttribute(corners, 2));
    this.attr = new THREE.InstancedBufferAttribute(this.data, 4);
    this.attr.setUsage(THREE.DynamicDrawUsage);
    this.setAttribute(A1, this.attr);
    this.setDrawRange(0, 6);
    this.instanceCount = 0;
  }

  commit(n: number): void {
    this.instanceCount = Math.min(n, this.capacity);
    this.attr.needsUpdate = true;
  }
}
