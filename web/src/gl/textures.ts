// GPU mirrors of history rings (R32F, partial row uploads) and the palette texture.
import * as THREE from "three";
import type { HistoryRing } from "../data/ring";
import { rowUploadRanges } from "../data/uploadMath";
import { PALETTE_ORDER, paletteBytes } from "../theme/palette";

/**
 * A HistoryRing as a THREE.DataTexture. After the first full upload only rows written since the
 * last sync are sent, via renderer.copyTextureToTexture (texSubImage2D with UNPACK_SKIP_ROWS from a
 * never-bound staging DataTexture that shares the ring's array): no full re-uploads.
 */
export class HistoryTexture {
  readonly ring: HistoryRing;
  readonly texture: THREE.DataTexture;
  private staging: THREE.DataTexture;
  private uploaded = -1;
  private box = new THREE.Box2();
  private dst = new THREE.Vector2();
  /** Rows uploaded by the last sync (for tests / stats). */
  lastUploadRows = 0;

  constructor(ring: HistoryRing) {
    this.ring = ring;
    const mk = () => {
      const t = new THREE.DataTexture(ring.data, ring.width, ring.rows, THREE.RedFormat, THREE.FloatType);
      t.minFilter = THREE.NearestFilter;
      t.magFilter = THREE.NearestFilter;
      t.generateMipmaps = false;
      t.flipY = false;
      t.unpackAlignment = 4;
      return t;
    };
    this.texture = mk();
    this.staging = mk();
  }

  sync(renderer: THREE.WebGLRenderer): void {
    const r = this.ring;
    if (this.uploaded < 0) {
      this.texture.needsUpdate = true;
      renderer.initTexture(this.texture);
      this.uploaded = r.written;
      this.lastUploadRows = r.rows;
      return;
    }
    const ranges = rowUploadRanges(this.uploaded, r.written, r.head, r.rows);
    let rows = 0;
    for (const g of ranges) {
      this.box.min.set(0, g.start);
      this.box.max.set(r.width, g.start + g.count);
      this.dst.set(0, g.start);
      renderer.copyTextureToTexture(this.staging, this.texture, this.box, this.dst);
      rows += g.count;
    }
    this.lastUploadRows = rows;
    this.uploaded = r.written;
  }

  dispose(): void {
    this.texture.dispose();
  }
}

let palette: THREE.DataTexture | null = null;

/** 256 × N RGBA8 sRGB palette texture, rows in palettes.json `order`. Shared (one per page). */
export function paletteTexture(): THREE.DataTexture {
  if (palette) return palette;
  const t = new THREE.DataTexture(paletteBytes(), 256, PALETTE_ORDER.length, THREE.RGBAFormat, THREE.UnsignedByteType);
  t.colorSpace = THREE.SRGBColorSpace;
  t.minFilter = THREE.LinearFilter;
  t.magFilter = THREE.LinearFilter;
  t.wrapS = THREE.ClampToEdgeWrapping;
  t.wrapT = THREE.ClampToEdgeWrapping;
  t.generateMipmaps = false;
  t.flipY = false;
  t.needsUpdate = true;
  palette = t;
  return t;
}
