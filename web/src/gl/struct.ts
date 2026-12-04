// CPU mirror of a WGSL uniform struct (std140 layout from shaders.json), uploaded as one UBO.
import type { Matrix4 } from "three";
import { structLayout, type Member } from "./shaders";

export class StructBuffer {
  readonly name: string;
  readonly size: number;
  readonly bytes: ArrayBuffer;
  readonly f32: Float32Array;
  readonly u32: Uint32Array;
  /** Bumped on every change; per-context GPU copies re-upload when it moves. */
  version = 1;
  private members: Map<string, Member>;

  constructor(structName: string) {
    const layout = structLayout(structName);
    this.name = structName;
    this.size = layout.size;
    this.bytes = new ArrayBuffer(layout.size);
    this.f32 = new Float32Array(this.bytes);
    this.u32 = new Uint32Array(this.bytes);
    this.members = new Map(layout.members.map((m) => [m.name, m]));
  }

  private member(name: string): Member {
    const m = this.members.get(name);
    if (!m) throw new Error(`${this.name} has no member ${name}`);
    return m;
  }

  /** f32 / vecN<f32> / mat4x4<f32> (column-major array). */
  set(name: string, value: number | ArrayLike<number>): this {
    const m = this.member(name);
    const i = m.offset / 4;
    if (typeof value === "number") {
      if (m.type === "u32") throw new Error(`${this.name}.${name} is u32: use setU32`);
      if (this.f32[i] !== value) {
        this.f32[i] = value;
        this.version++;
      }
    } else {
      let changed = false;
      for (let k = 0; k < value.length; k++) {
        if (this.f32[i + k] !== value[k]) {
          this.f32[i + k] = value[k]!;
          changed = true;
        }
      }
      if (changed) this.version++;
    }
    return this;
  }

  setU32(name: string, value: number): this {
    const m = this.member(name);
    if (m.type !== "u32") throw new Error(`${this.name}.${name} is ${m.type}, not u32`);
    const v = value >>> 0;
    if (this.u32[m.offset / 4] !== v) {
      this.u32[m.offset / 4] = v;
      this.version++;
    }
    return this;
  }

  setMat4(name: string, m: Matrix4): this {
    return this.set(name, m.elements);
  }

  get(name: string): number {
    const m = this.member(name);
    return m.type === "u32" ? this.u32[m.offset / 4]! : this.f32[m.offset / 4]!;
  }
}
