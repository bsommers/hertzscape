// Viewer analysis settings → AnalyzerConfig (contracts/control.schema.json).
import type { AnalyzerConfig, Averaging, BandSpec, Window, Zoom } from "../proto/control";

export const FFT_SIZES = [256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536] as const;
export const WINDOWS = ["hann", "hamming", "blackman", "blackman_harris", "flat_top", "rect"] as const;
export type WindowName = (typeof WINDOWS)[number];
export const AVERAGING = ["exponential", "none", "peak_hold", "max_decay"] as const;
export type AveragingName = (typeof AVERAGING)[number];
export const PALETTES = ["tron-ice", "tron-ember", "synthwave"] as const;
export type PaletteName = (typeof PALETTES)[number];

export interface ViewerSettings {
  fftSize: number;
  window: WindowName;
  averaging: AveragingName;
  palette: PaletteName;
  /** Zoom FFT band as "CENTER:SPAN" (k/M/G suffixes), "" = full band. */
  zoom: string;
}

export const DEFAULT_SETTINGS: ViewerSettings = {
  fftSize: 4096,
  window: "hann",
  averaging: "exponential",
  palette: "tron-ice",
  zoom: "",
};

/** "1.5k" → 1500 (k/K, M, G, optional "Hz"); null if not a finite number. Mirrors sa_core::parse_hz. */
export function parseHz(s: string): number | null {
  let t = s.trim().replace(/\s*[Hh]z$/, "");
  let mul = 1;
  const last = t.slice(-1);
  if (last === "k" || last === "K") mul = 1e3;
  else if (last === "M") mul = 1e6;
  else if (last === "G") mul = 1e9;
  if (mul !== 1) t = t.slice(0, -1);
  t = t.trim();
  if (!/^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/.test(t)) return null;
  const v = Number(t) * mul;
  return Number.isFinite(v) ? v : null;
}

/**
 * "CENTER:SPAN" → Zoom (mirrors sa_core::Zoom::parse). "" → null (zoom off).
 * Invalid text → undefined; the server/wasm analyzer does the source-band checks (Z-04).
 */
export function parseZoom(s: string): Zoom | null | undefined {
  if (s.trim() === "") return null;
  const parts = s.split(":");
  if (parts.length !== 2) return undefined;
  const center_hz = parseHz(parts[0]!);
  const span_hz = parseHz(parts[1]!);
  if (center_hz === null || span_hz === null || !(span_hz > 0)) return undefined;
  return { center_hz, span_hz };
}

/** Mirrors sa_core::limits::MAX_ZOOM_DECIMATION. */
const MAX_ZOOM_DECIMATION = 2 ** 24;

/**
 * Keyboard zoom (`z` in, `Z` out) on the settings text; mirrors sa_core::Zoom::stepped. In from the
 * full band starts at fs/8 on `focusHz` (band middle when null), then halves the span keeping the
 * centre; out doubles it and returns "" (full band) once it would reach fs. A step the source
 * cannot take leaves `current` unchanged.
 */
export function steppedZoom(current: string, src: { sampleRate: number; centerHz: number; complex: boolean }, focusHz: number | null, zoomIn: boolean): string {
  const fs = src.sampleRate;
  if (!(Number.isFinite(fs) && fs > 0)) return current;
  const [lo, hi] = src.complex ? [src.centerHz - fs / 2, src.centerHz + fs / 2] : [0, fs / 2];
  const z = parseZoom(current) ?? null;
  let next: Zoom;
  if (!z) {
    if (!zoomIn) return "";
    const focus = focusHz !== null && Number.isFinite(focusHz) ? focusHz : (lo + hi) / 2;
    next = { center_hz: Math.min(Math.max(focus, lo), hi), span_hz: fs / 8 };
  } else if (zoomIn) {
    next = { center_hz: z.center_hz, span_hz: z.span_hz / 2 };
  } else {
    if (z.span_hz * 2 >= fs) return "";
    next = { center_hz: z.center_hz, span_hz: z.span_hz * 2 };
  }
  const fits = next.span_hz <= fs && fs / next.span_hz <= MAX_ZOOM_DECIMATION && next.center_hz >= lo && next.center_hz <= hi;
  return fits ? `${next.center_hz}:${next.span_hz}` : current;
}

export function averagingConfig(a: AveragingName): Averaging {
  switch (a) {
    case "none":
      return { mode: "none" };
    case "peak_hold":
      return { mode: "peak_hold" };
    case "max_decay":
      return { mode: "max_decay", db_per_s: 30 };
    default:
      return { mode: "exponential", alpha: 0.35 };
  }
}

export function analyzerConfig(s: ViewerSettings, complex: boolean): AnalyzerConfig {
  const bands: BandSpec = complex ? { kind: "linear", count: 16 } : { kind: "octave" };
  return {
    fft_size: s.fftSize,
    window: s.window as Window,
    // High overlap so the hop rate reaches output_rate_hz (60 rows/s) at fft 4096 @ 48 kHz.
    overlap: 0.85,
    averaging: averagingConfig(s.averaging),
    db_ref: 0,
    db_floor: -160,
    bands,
    peaks: 8,
    output_rate_hz: 60,
    emit_time: true,
    emit_iq: complex,
    zoom: parseZoom(s.zoom) ?? null,
  };
}

/** Next FFT size up (dir=+1) or down (dir=-1), clamped to 64..=65536 powers of two in FFT_SIZES. */
export function stepFftSize(current: number, dir: 1 | -1): number {
  const i = FFT_SIZES.indexOf(current as (typeof FFT_SIZES)[number]);
  const idx = i < 0 ? FFT_SIZES.indexOf(4096) : i;
  return FFT_SIZES[Math.min(Math.max(idx + dir, 0), FFT_SIZES.length - 1)]!;
}

export function cycle<T>(list: readonly T[], current: T): T {
  const i = list.indexOf(current);
  return list[(i + 1) % list.length]!;
}
