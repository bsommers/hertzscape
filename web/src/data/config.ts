// Viewer analysis settings → AnalyzerConfig (contracts/control.schema.json).
import type { AnalyzerConfig, Averaging, BandSpec, Window } from "../proto/control";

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
}

export const DEFAULT_SETTINGS: ViewerSettings = {
  fftSize: 4096,
  window: "hann",
  averaging: "exponential",
  palette: "tron-ice",
};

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
