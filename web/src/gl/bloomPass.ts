// HDR post chain as a `postprocessing` Pass driven by the generated bloom programs:
// scene → fs_bright (½ res) → fs_down ×N → fs_up ×N → fs_composite (ACES, scanlines, grain,
// chromatic aberration, vignette, sRGB encode) to the canvas.
import { Pass } from "postprocessing";
import * as THREE from "three";
import { ndcQuad } from "./geometry";
import { GridlineMaterial, gridlineMesh } from "./material";
import { StructBuffer } from "./struct";

export interface BloomSettings {
  threshold: number;
  knee: number;
  intensity: number;
  radius: number;
  scanline: number;
  grain: number;
  aberration: number;
  vignette: number;
}

const LEVELS = 5;

function rt(w: number, h: number, type: THREE.TextureDataType): THREE.WebGLRenderTarget {
  return new THREE.WebGLRenderTarget(Math.max(1, w), Math.max(1, h), {
    type,
    format: THREE.RGBAFormat,
    minFilter: THREE.LinearFilter,
    magFilter: THREE.LinearFilter,
    wrapS: THREE.ClampToEdgeWrapping,
    wrapT: THREE.ClampToEdgeWrapping,
    depthBuffer: false,
    generateMipmaps: false,
  });
}

export class GridlineBloomPass extends Pass {
  readonly params = new StructBuffer("BloomParams");
  /** Render this texture instead of the composer input (constellation persistence buffer). */
  source: THREE.Texture | null = null;
  private globals: StructBuffer;
  private downs: THREE.WebGLRenderTarget[] = [];
  private ups: THREE.WebGLRenderTarget[] = [];
  private bright: GridlineMaterial;
  private down: GridlineMaterial;
  private up: GridlineMaterial;
  private composite: GridlineMaterial;
  private quadScene = new THREE.Scene();
  private quadCam = new THREE.OrthographicCamera(-1, 1, 1, -1, 0, 1);
  private quad: THREE.Mesh;
  private type: THREE.TextureDataType = THREE.HalfFloatType;

  constructor(globals: StructBuffer, s: BloomSettings) {
    super("GridlineBloomPass");
    this.globals = globals;
    this.needsSwap = false;
    const structs = [globals, this.params];
    this.bright = new GridlineMaterial("bloom", "vs_fullscreen", "fs_bright", { structs });
    this.down = new GridlineMaterial("bloom", "vs_fullscreen", "fs_down", { structs });
    this.up = new GridlineMaterial("bloom", "vs_fullscreen", "fs_up", { structs });
    this.composite = new GridlineMaterial("bloom", "vs_fullscreen", "fs_composite", { structs });
    this.quad = gridlineMesh(ndcQuad(), this.bright);
    this.quadScene.add(this.quad);
    this.apply(s);
    this.params.set("encode_srgb", 1);
  }

  apply(s: BloomSettings): void {
    this.params
      .set("threshold", s.threshold)
      .set("knee", s.knee)
      .set("intensity", s.intensity)
      .set("radius", s.radius)
      .set("scanline", s.scanline)
      .set("grain", s.grain)
      .set("aberration", s.aberration)
      .set("vignette", s.vignette);
  }

  override initialize(renderer: THREE.WebGLRenderer, _alpha: boolean, frameBufferType: number): void {
    const gl = renderer.getContext() as WebGL2RenderingContext;
    this.type = frameBufferType === THREE.HalfFloatType && gl.getExtension("EXT_color_buffer_float") ? THREE.HalfFloatType : THREE.UnsignedByteType;
  }

  override setSize(width: number, height: number): void {
    for (const t of [...this.downs, ...this.ups]) t.dispose();
    this.downs = [];
    this.ups = [];
    let w = Math.ceil(width / 2);
    let h = Math.ceil(height / 2);
    for (let i = 0; i < LEVELS; i++) {
      this.downs.push(rt(w, h, this.type));
      this.ups.push(rt(w, h, this.type));
      w = Math.ceil(w / 2);
      h = Math.ceil(h / 2);
    }
  }

  private draw(renderer: THREE.WebGLRenderer, mat: GridlineMaterial, src: THREE.Texture, srcW: number, srcH: number, target: THREE.WebGLRenderTarget | null): void {
    mat.setTexture("src_tex", src);
    this.params.set("texel", [1 / Math.max(srcW, 1), 1 / Math.max(srcH, 1)]);
    this.quad.material = mat;
    renderer.setRenderTarget(target);
    renderer.render(this.quadScene, this.quadCam);
  }

  override render(renderer: THREE.WebGLRenderer, inputBuffer: THREE.WebGLRenderTarget | null, outputBuffer: THREE.WebGLRenderTarget | null): void {
    if (!inputBuffer) return;
    if (this.downs.length === 0) this.setSize(inputBuffer.width, inputBuffer.height);
    const src = this.source ?? inputBuffer.texture;
    const sw = inputBuffer.width;
    const sh = inputBuffer.height;
    const d0 = this.downs[0]!;
    this.draw(renderer, this.bright, src, sw, sh, d0);
    for (let i = 1; i < LEVELS; i++) {
      const s = this.downs[i - 1]!;
      this.draw(renderer, this.down, s.texture, s.width, s.height, this.downs[i]!);
    }
    let cur = this.downs[LEVELS - 1]!;
    for (let i = LEVELS - 2; i >= 0; i--) {
      this.draw(renderer, this.up, cur.texture, cur.width, cur.height, this.ups[i]!);
      cur = this.ups[i]!;
    }
    this.composite.setTexture("bloom_tex", cur.texture);
    this.draw(renderer, this.composite, src, sw, sh, this.renderToScreen ? null : outputBuffer);
    void this.globals;
  }

  override dispose(): void {
    for (const t of [...this.downs, ...this.ups]) t.dispose();
    for (const m of [this.bright, this.down, this.up, this.composite]) m.dispose();
    this.quad.geometry.dispose();
  }
}
