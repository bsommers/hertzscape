// RawShaderMaterial factory for the generated programs + raw WebGL2 UBO binding.
// three.js packs UniformsGroups as floats (wrong for u32 members), so the std140 bytes from
// StructBuffer are uploaded with raw WebGL2 in onBeforeRender (gen/README.md option 1).
import * as THREE from "three";
import { findEntry, glslSource, stripVersion } from "./shaders";
import type { StructBuffer } from "./struct";

interface BlockRef {
  glsl: string;
  struct: string;
}

export interface GridlineMaterialOptions {
  structs: StructBuffer[];
  textures?: Record<string, THREE.Texture | null>;
  blending?: "opaque" | "premultiplied" | "additive" | "fade";
  depthTest?: boolean;
  depthWrite?: boolean;
}

/** UBO binding point per WGSL struct: Globals = 0, the per-pass params struct = 1. */
export function bindingPoint(struct: string): number {
  return struct === "Globals" ? 0 : 1;
}

export class GridlineMaterial extends THREE.RawShaderMaterial {
  readonly blocks: BlockRef[];
  readonly structMap: Map<string, StructBuffer>;
  /** WGSL texture name → GLSL sampler uniform names (vertex and/or fragment). */
  private texNames = new Map<string, string[]>();

  constructor(module: string, vsEntry: string, fsEntry: string, opts: GridlineMaterialOptions) {
    const vs = findEntry(module, vsEntry);
    const fs = findEntry(module, fsEntry);
    const uniforms: Record<string, THREE.IUniform> = {};
    const texNames = new Map<string, string[]>();
    for (const e of [vs, fs]) {
      for (const t of e.textures) {
        uniforms[t.glsl] = { value: opts.textures?.[t.wgsl_texture] ?? null };
        texNames.set(t.wgsl_texture, [...(texNames.get(t.wgsl_texture) ?? []), t.glsl]);
      }
    }
    super({
      name: `${module}.${vsEntry}+${fsEntry}`,
      glslVersion: THREE.GLSL3,
      vertexShader: stripVersion(glslSource(vs.file)),
      fragmentShader: stripVersion(glslSource(fs.file)),
      uniforms,
      depthTest: opts.depthTest ?? false,
      depthWrite: opts.depthWrite ?? false,
      side: THREE.DoubleSide,
      transparent: (opts.blending ?? "opaque") !== "opaque",
    });
    this.texNames = texNames;
    const b = opts.blending ?? "opaque";
    if (b === "premultiplied") {
      this.blending = THREE.CustomBlending;
      this.blendSrc = THREE.OneFactor;
      this.blendDst = THREE.OneMinusSrcAlphaFactor;
      this.blendSrcAlpha = THREE.OneFactor;
      this.blendDstAlpha = THREE.OneMinusSrcAlphaFactor;
    } else if (b === "additive") {
      this.blending = THREE.CustomBlending;
      this.blendSrc = THREE.OneFactor;
      this.blendDst = THREE.OneFactor;
      this.blendSrcAlpha = THREE.OneFactor;
      this.blendDstAlpha = THREE.OneFactor;
    } else if (b === "fade") {
      this.blending = THREE.CustomBlending;
      this.blendSrc = THREE.SrcAlphaFactor;
      this.blendDst = THREE.OneMinusSrcAlphaFactor;
      this.blendSrcAlpha = THREE.ZeroFactor;
      this.blendDstAlpha = THREE.OneFactor;
    } else {
      this.blending = THREE.NoBlending;
    }
    const blocks: BlockRef[] = [];
    for (const e of [vs, fs]) for (const ub of e.uniform_blocks) blocks.push({ glsl: ub.glsl_block, struct: ub.wgsl_struct });
    this.blocks = blocks;
    this.structMap = new Map(opts.structs.map((s) => [s.name, s]));
    for (const blk of blocks) {
      if (!this.structMap.has(blk.struct)) throw new Error(`${this.name}: missing StructBuffer ${blk.struct}`);
    }
  }

  setTexture(wgslName: string, tex: THREE.Texture | null): void {
    for (const n of this.texNames.get(wgslName) ?? []) {
      const u = this.uniforms[n];
      if (u) u.value = tex;
    }
  }
}

// Per-context GPU copies of each StructBuffer.
const gpu = new WeakMap<WebGL2RenderingContext, WeakMap<StructBuffer, { buf: WebGLBuffer; version: number }>>();
const configured = new WeakMap<WebGLProgram, true>();

function upload(gl: WebGL2RenderingContext, s: StructBuffer): WebGLBuffer {
  let per = gpu.get(gl);
  if (!per) {
    per = new WeakMap();
    gpu.set(gl, per);
  }
  let rec = per.get(s);
  if (!rec) {
    const buf = gl.createBuffer()!;
    gl.bindBuffer(gl.UNIFORM_BUFFER, buf);
    gl.bufferData(gl.UNIFORM_BUFFER, s.size, gl.DYNAMIC_DRAW);
    rec = { buf, version: -1 };
    per.set(s, rec);
  }
  if (rec.version !== s.version) {
    gl.bindBuffer(gl.UNIFORM_BUFFER, rec.buf);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, s.bytes);
    rec.version = s.version;
  }
  return rec.buf;
}

/** Bind the material's UBOs. Runs right before the draw (Object3D.onBeforeRender). */
export function bindUbos(renderer: THREE.WebGLRenderer, material: THREE.Material): void {
  if (!(material instanceof GridlineMaterial)) return;
  const gl = renderer.getContext() as WebGL2RenderingContext;
  const props = renderer.properties.get(material) as { currentProgram?: { program: WebGLProgram } };
  const program = props.currentProgram?.program;
  if (program && !configured.has(program)) {
    for (const b of material.blocks) {
      const idx = gl.getUniformBlockIndex(program, b.glsl);
      if (idx !== gl.INVALID_INDEX) gl.uniformBlockBinding(program, idx, bindingPoint(b.struct));
    }
    configured.set(program, true);
  }
  for (const s of material.structMap.values()) {
    gl.bindBufferBase(gl.UNIFORM_BUFFER, bindingPoint(s.name), upload(gl, s));
  }
  if (!program) {
    // Program not linked yet (first frame): every block still has binding 0, so put the largest
    // struct there to keep the draw valid.
    const largest = [...material.structMap.values()].sort((a, b) => b.size - a.size)[0];
    if (largest) gl.bindBufferBase(gl.UNIFORM_BUFFER, 0, upload(gl, largest));
  }
  gl.bindBuffer(gl.UNIFORM_BUFFER, null);
}

/** A mesh that binds its GridlineMaterial's UBOs before every draw. */
export function gridlineMesh(geometry: THREE.BufferGeometry, material: GridlineMaterial): THREE.Mesh {
  const m = new THREE.Mesh(geometry, material);
  m.frustumCulled = false;
  m.onBeforeRender = (renderer, _s, _c, _g, mat) => bindUbos(renderer, mat);
  return m;
}
