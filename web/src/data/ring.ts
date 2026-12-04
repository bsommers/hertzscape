// History ring buffer: `rows` rows of `width` f32 values (dB). Row `head` is the newest; row
// (head - k) mod rows is k frames old. Matches the ring contract of shaders/mesh_surface.wgsl,
// waterfall.wgsl and strip.wgsl, so the GPU texture is a byte-for-byte mirror of `data`.

/** plan.md §5.3: the history ring is capped at 4096 rows. */
export const MAX_HISTORY_ROWS = 4096;
/** Display columns are capped so the ring always fits a WebGL2 texture (min MAX_TEXTURE_SIZE 2048 + margin). */
export const MAX_RING_WIDTH = 4096;

export class HistoryRing {
  readonly width: number;
  readonly rows: number;
  readonly data: Float32Array;
  /** Ring row holding the newest row; -1 before the first push. */
  head = -1;
  /** Total rows ever pushed (monotonic, drives incremental texture uploads). */
  written = 0;

  constructor(width: number, rows: number, fill = Number.NaN) {
    if (!Number.isInteger(width) || width < 1 || width > MAX_RING_WIDTH) {
      throw new RangeError(`ring width must be 1..=${MAX_RING_WIDTH}, got ${width}`);
    }
    if (!Number.isInteger(rows) || rows < 1 || rows > MAX_HISTORY_ROWS) {
      throw new RangeError(`ring rows must be 1..=${MAX_HISTORY_ROWS}, got ${rows}`);
    }
    this.width = width;
    this.rows = rows;
    this.data = new Float32Array(width * rows).fill(fill);
  }

  /** Writable view of the next row. Call `commit()` after filling it. */
  beginRow(): Float32Array {
    const next = (this.head + 1) % this.rows;
    return this.data.subarray(next * this.width, (next + 1) * this.width);
  }

  commit(): void {
    this.head = (this.head + 1) % this.rows;
    this.written++;
  }

  /** Copy `row` (truncated / NaN-padded to `width`) in as the newest row. */
  push(row: ArrayLike<number>): void {
    const dst = this.beginRow();
    const n = Math.min(row.length, this.width);
    for (let i = 0; i < n; i++) dst[i] = row[i]!;
    if (n < this.width) dst.fill(Number.NaN, n);
    this.commit();
  }

  /** Row index of the row `age` frames old (0 = newest). Same math as the shaders' `load_db`. */
  rowIndex(age: number): number {
    const head = Math.max(this.head, 0) % this.rows;
    const a = Math.min(Math.max(age, 0), this.rows - 1);
    return (head - a + this.rows) % this.rows;
  }

  /** Value at (col, age); NaN for never-written rows. */
  at(col: number, age: number): number {
    const c = Math.min(Math.max(col, 0), this.width - 1);
    return this.data[this.rowIndex(age) * this.width + c]!;
  }

  /** The newest row (empty view before the first push). */
  latest(): Float32Array {
    if (this.head < 0) return new Float32Array(0);
    return this.data.subarray(this.head * this.width, (this.head + 1) * this.width);
  }

  clear(fill = Number.NaN): void {
    this.data.fill(fill);
    this.head = -1;
    this.written = 0;
  }
}
