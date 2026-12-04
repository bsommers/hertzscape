// Per-frame helpers shared by the views (no React).
import type { StreamState } from "../data/store";
import type { AxisSpec } from "../data/resample";
import type { GridlineStore } from "../data/store";

/** Axis of a mesh binding: the stream's default axis, narrowed to `band` when given. */
export function bindingAxis(stream: StreamState, band?: [number, number]): AxisSpec {
  const a = stream.defaultAxis();
  if (!band) return a;
  return { scale: a.scale, fMin: Math.max(band[0], a.scale === "log" ? 1 : -Infinity), fMax: band[1] };
}

/** Sub-row scroll phase [0,1) for smooth history motion (0 in deterministic or paused mode). */
export function scrollFrac(store: GridlineStore, s: StreamState): number {
  if (store.deterministic || store.paused || s.lastRowAt <= 0) return 0;
  const f = (performance.now() / 1000 - s.lastRowAt) / Math.max(s.rowPeriod, 1e-3);
  return Math.min(Math.max(f, 0), 0.98);
}

export function normDb(v: number, min: number, max: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.min(Math.max((v - min) / Math.max(max - min, 1e-3), 0), 1);
}

/** Pixel rect (CSS px, top-left origin) → NDC rect x0, y0, x1, y1 for the 2D programs. */
export function pxRectToNdc(width: number, height: number, left: number, top: number, right: number, bottom: number): [number, number, number, number] {
  const x0 = (left / width) * 2 - 1;
  const x1 = ((width - right) / width) * 2 - 1;
  const y0 = 1 - ((height - bottom) / height) * 2;
  const y1 = 1 - (top / height) * 2;
  return [x0, y0, x1, y1];
}
