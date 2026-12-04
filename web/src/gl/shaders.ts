// Generated GLSL (web/src/gen, from shaders/*.wgsl via naga) + its reflection (shaders.json).
// Nothing here writes GLSL: programs are the generated files, looked up by module/entry.
import reflection from "../gen/shaders.json";

export interface Member {
  name: string;
  offset: number;
  type: string;
}
export interface UniformBlock {
  glsl_block: string;
  wgsl_var: string;
  group: number;
  binding: number;
  wgsl_struct: string;
  size: number;
  members: Member[];
}
export interface TextureRef {
  glsl: string;
  wgsl_texture: string;
  group: number;
  binding: number;
  wgsl_sampler: string | null;
}
export interface Attribute {
  wgsl: string;
  location: number;
  type: string;
}
export interface ShaderEntry {
  module: string;
  entry: string;
  stage: "vert" | "frag";
  file: string;
  uniform_blocks: UniformBlock[];
  textures: TextureRef[];
  attributes: Attribute[];
}

export const ENTRIES = (reflection as { entries: ShaderEntry[] }).entries;

const SOURCES = import.meta.glob("../gen/*.glsl", { query: "?raw", import: "default", eager: true }) as Record<string, string>;

export function glslSource(file: string): string {
  const src = SOURCES[`../gen/${file}`];
  if (src === undefined) throw new Error(`generated shader ${file} not found`);
  return src;
}

/** All generated GLSL files by name (for the R-03 compile check). */
export function allSources(): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(SOURCES)) out[k.replace("../gen/", "")] = v;
  return out;
}

/** Drop the leading `#version` line: three.js adds its own with `glslVersion: GLSL3`
 *  (it puts `#define SHADER_NAME` before user code, so the version cannot stay in the source). */
export function stripVersion(src: string): string {
  return src.replace(/^\s*#version[^\n]*\n/, "");
}

export function findEntry(module: string, entry: string): ShaderEntry {
  const e = ENTRIES.find((x) => x.module === module && x.entry === entry);
  if (!e) throw new Error(`no shader entry ${module}.${entry}`);
  return e;
}

/** Struct layout (size + member offsets) by WGSL struct name. */
export function structLayout(name: string): { size: number; members: Member[] } {
  for (const e of ENTRIES) {
    for (const b of e.uniform_blocks) if (b.wgsl_struct === name) return { size: b.size, members: b.members };
  }
  throw new Error(`no uniform struct ${name}`);
}

export interface ProgramPair {
  module: string;
  vs: ShaderEntry;
  fs: ShaderEntry;
}

/**
 * The vertex/fragment pairs that form programs. A module with one vertex entry pairs it with every
 * fragment entry (bloom: vs_fullscreen × bright/down/up/composite); with several, entries pair by
 * suffix (points: vs_point ↔ fs_point, vs_fade ↔ fs_fade).
 */
export function programPairs(entries: ShaderEntry[] = ENTRIES): ProgramPair[] {
  const modules = [...new Set(entries.map((e) => e.module))];
  const out: ProgramPair[] = [];
  for (const m of modules) {
    const vss = entries.filter((e) => e.module === m && e.stage === "vert");
    const fss = entries.filter((e) => e.module === m && e.stage === "frag");
    if (vss.length === 1) {
      for (const fs of fss) out.push({ module: m, vs: vss[0]!, fs });
    } else {
      for (const vs of vss) {
        const suffix = vs.entry.replace(/^vs_/, "");
        const fs = fss.find((f) => f.entry.replace(/^fs_/, "") === suffix);
        if (fs) out.push({ module: m, vs, fs });
      }
    }
  }
  return out;
}
