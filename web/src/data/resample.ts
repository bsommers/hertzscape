// Spectrum → display columns. Every view draws a fixed number of display columns over a frequency
// span on a linear or log axis. Columns wider than a bin take the max of their bins (max-hold,
// plan.md review note: averaging hides narrow carriers); columns narrower than a bin interpolate.

export type FreqScale = "linear" | "log";

export interface AxisSpec {
  scale: FreqScale;
  fMin: number;
  fMax: number;
}

export interface ColumnMap {
  cols: number;
  /** First bin per column (inclusive). */
  b0: Int32Array;
  /** Last bin per column (inclusive). b1 < b0 marks an interpolated column. */
  b1: Int32Array;
  /** Fractional bin position for interpolated columns. */
  pos: Float32Array;
  key: string;
}

/** Normalized axis position x in [0,1] → Hz. */
export function axisToHz(x: number, axis: AxisSpec): number {
  const t = Math.min(Math.max(x, 0), 1);
  if (axis.scale === "log") {
    const lo = Math.max(axis.fMin, 1e-3);
    return lo * Math.pow(Math.max(axis.fMax, lo * 1.0001) / lo, t);
  }
  return axis.fMin + (axis.fMax - axis.fMin) * t;
}

/** Hz → normalized axis position (unclamped). */
export function hzToAxis(hz: number, axis: AxisSpec): number {
  if (axis.scale === "log") {
    const lo = Math.max(axis.fMin, 1e-3);
    const hi = Math.max(axis.fMax, lo * 1.0001);
    return Math.log(Math.max(hz, 1e-6) / lo) / Math.log(hi / lo);
  }
  return (hz - axis.fMin) / Math.max(axis.fMax - axis.fMin, 1e-9);
}

/** Column j's centre sits at axis position j / (cols - 1), so the first and last columns are the edges. */
export function columnToAxis(j: number, cols: number): number {
  return cols <= 1 ? 0 : j / (cols - 1);
}

export function buildColumnMap(fStart: number, fStep: number, bins: number, cols: number, axis: AxisSpec): ColumnMap {
  const b0 = new Int32Array(cols);
  const b1 = new Int32Array(cols);
  const pos = new Float32Array(cols);
  const step = fStep !== 0 ? fStep : 1;
  const half = cols <= 1 ? 0.5 : 0.5 / (cols - 1);
  const maxBin = Math.max(bins - 1, 0);
  for (let j = 0; j < cols; j++) {
    const x = columnToAxis(j, cols);
    const fLo = axisToHz(x - half, axis);
    const fHi = axisToHz(x + half, axis);
    const fC = axisToHz(x, axis);
    const lo = Math.ceil((fLo - fStart) / step);
    const hi = Math.floor((fHi - fStart) / step);
    if (hi >= lo) {
      b0[j] = Math.min(Math.max(lo, 0), maxBin);
      b1[j] = Math.min(Math.max(hi, 0), maxBin);
    } else {
      b0[j] = 0;
      b1[j] = -1;
      pos[j] = Math.min(Math.max((fC - fStart) / step, 0), maxBin);
    }
  }
  return { cols, b0, b1, pos, key: `${fStart}|${fStep}|${bins}|${cols}|${axis.scale}|${axis.fMin}|${axis.fMax}` };
}

/** Resample `src` (dB per bin) into `dst` (dB per column). NaN bins are skipped. */
export function applyColumnMap(map: ColumnMap, src: ArrayLike<number>, dst: Float32Array): void {
  const n = src.length;
  for (let j = 0; j < map.cols; j++) {
    const a = map.b0[j]!;
    const b = map.b1[j]!;
    if (n === 0) {
      dst[j] = Number.NaN;
    } else if (b >= a) {
      let m = -Infinity;
      for (let i = a; i <= b && i < n; i++) {
        const v = src[i]!;
        if (v > m) m = v;
      }
      dst[j] = m === -Infinity ? Number.NaN : m;
    } else {
      const p = Math.min(map.pos[j]!, n - 1);
      const i0 = Math.floor(p);
      const i1 = Math.min(i0 + 1, n - 1);
      const f = p - i0;
      dst[j] = src[i0]! * (1 - f) + src[i1]! * f;
    }
  }
}

/** Max-hold decimation of `src` into `out.length` values (used for server frames > display width). */
export function maxHoldDecimate(src: ArrayLike<number>, out: Float32Array): void {
  const n = src.length;
  const m = out.length;
  for (let j = 0; j < m; j++) {
    const a = Math.floor((j * n) / m);
    const b = Math.max(Math.floor(((j + 1) * n) / m), a + 1);
    let v = -Infinity;
    for (let i = a; i < b && i < n; i++) if (src[i]! > v) v = src[i]!;
    out[j] = v === -Infinity ? Number.NaN : v;
  }
}

/** "Nice" axis ticks in Hz for a span (1-2-5 per decade on log axes). */
export function freqTicks(axis: AxisSpec, maxTicks = 8): number[] {
  const out: number[] = [];
  if (axis.scale === "log") {
    const lo = Math.max(axis.fMin, 1e-3);
    const startDec = Math.floor(Math.log10(lo));
    const endDec = Math.ceil(Math.log10(axis.fMax));
    const steps = endDec - startDec > 3 ? [1] : [1, 2, 5];
    for (let d = startDec; d <= endDec; d++) {
      for (const s of steps) {
        const f = s * Math.pow(10, d);
        if (f >= lo && f <= axis.fMax) out.push(f);
      }
    }
    return out;
  }
  const span = axis.fMax - axis.fMin;
  if (!(span > 0)) return [axis.fMin];
  const raw = span / maxTicks;
  const mag = Math.pow(10, Math.floor(Math.log10(raw)));
  const step = [1, 2, 5, 10].map((k) => k * mag).find((s) => s >= raw) ?? raw;
  for (let f = Math.ceil(axis.fMin / step) * step; f <= axis.fMax + 1e-9; f += step) out.push(f);
  return out;
}

/** "1.00 kHz", "432 Hz", "100.100 MHz". */
export function formatHz(hz: number): string {
  const a = Math.abs(hz);
  if (a >= 1e9) return `${(hz / 1e9).toFixed(3)} GHz`;
  if (a >= 1e6) return `${(hz / 1e6).toFixed(3)} MHz`;
  if (a >= 1e3) return `${(hz / 1e3).toFixed(a >= 1e4 ? 1 : 2)} kHz`;
  return `${hz.toFixed(a >= 100 ? 0 : 1)} Hz`;
}

/** Compact tick label: "20", "1k", "10k", "100.1M". */
export function formatHzShort(hz: number): string {
  const a = Math.abs(hz);
  const trim = (v: number, d: number) => String(Number(v.toFixed(d)));
  if (a >= 1e9) return `${trim(hz / 1e9, 3)}G`;
  if (a >= 1e6) return `${trim(hz / 1e6, 3)}M`;
  if (a >= 1e3) return `${trim(hz / 1e3, 2)}k`;
  return trim(hz, 0);
}
