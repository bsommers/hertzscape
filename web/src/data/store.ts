// GridlineStore: per-stream state fed by decoded GLF1 frames (from the WASM analyzer or the server).
// Plain TypeScript, no React: views read it every animation frame; the React UI polls `version`.

import { peakHz, type SpectrumFrame } from "../proto/decode";
import { HistoryRing, MAX_HISTORY_ROWS } from "./ring";
import { applyColumnMap, buildColumnMap, type AxisSpec, type ColumnMap } from "./resample";

export const DEFAULT_ROWS = 256;
/** Display columns of the default channel (mesh, waterfall, tunnel share it). */
export const DEFAULT_COLS = 768;
/** Cap for scope / IQ copies (the DSP already strides to ≤ 4096 points). */
export const MAX_POINTS = 8192;

export interface StreamInfo {
  id: number;
  label: string;
  sampleRate: number;
  centerHz: number;
  complex: boolean;
}

export interface Peak {
  hz: number;
  db: number;
}

/** A view-requested projection of a stream's power spectrum: its own axis, columns and ring. */
export class DisplayChannel {
  readonly key: string;
  readonly axis: AxisSpec;
  readonly ring: HistoryRing;
  map: ColumnMap | null = null;

  constructor(key: string, axis: AxisSpec, cols: number, rows: number) {
    this.key = key;
    this.axis = axis;
    this.ring = new HistoryRing(cols, rows);
  }

  push(power: Float32Array, fStart: number, fStep: number): void {
    const cols = this.ring.width;
    const want = `${fStart}|${fStep}|${power.length}|${cols}|${this.axis.scale}|${this.axis.fMin}|${this.axis.fMax}`;
    if (!this.map || this.map.key !== want) this.map = buildColumnMap(fStart, fStep, power.length, cols, this.axis);
    applyColumnMap(this.map, power, this.ring.beginRow());
    this.ring.commit();
  }
}

/** Slow auto-ranging dB window: fast attack on the max, slow release; floor from a low percentile. */
export class AutoRange {
  dbMax = -20;
  dbMin = -110;
  private init = false;

  update(row: ArrayLike<number>, span = 90): void {
    let max = -Infinity;
    const vals: number[] = [];
    const stride = Math.max(1, Math.floor(row.length / 256));
    for (let i = 0; i < row.length; i++) {
      const v = row[i]!;
      if (!Number.isFinite(v)) continue;
      if (v > max) max = v;
      if (i % stride === 0) vals.push(v);
    }
    if (max === -Infinity || vals.length === 0) return;
    vals.sort((a, b) => a - b);
    const floor = vals[Math.floor(vals.length * 0.2)]!;
    const targetMax = Math.ceil((max + 12) / 5) * 5;
    const targetMin = Math.max(floor - 22, targetMax - span);
    if (!this.init) {
      this.dbMax = targetMax;
      this.dbMin = targetMin;
      this.init = true;
      return;
    }
    this.dbMax += (targetMax - this.dbMax) * (targetMax > this.dbMax ? 0.3 : 0.01);
    this.dbMin += (targetMin - this.dbMin) * 0.01;
    if (this.dbMax - this.dbMin < 30) this.dbMin = this.dbMax - 30;
  }
}

export class StreamState {
  info: StreamInfo;
  fStart = 0;
  fStep = 0;
  power = new Float32Array(0);
  powerSeq = 0n;
  frames = 0;
  lastRowAt = 0;
  rowPeriod = 1 / 60;
  bandsRing: HistoryRing | null = null;
  bands = new Float32Array(0);
  bandCenters: number[] = [];
  peaks: Peak[] = [];
  time = new Float32Array(0);
  timeRate = 0;
  iq = new Float32Array(0);
  overload = false;
  range = new AutoRange();
  /** Smoothed 0..1 transient energy (drives the grid pulse). */
  energy = 0;
  private meanDb = Number.NaN;
  readonly channels = new Map<string, DisplayChannel>();

  constructor(info: StreamInfo) {
    this.info = info;
  }

  get bins(): number {
    return this.power.length;
  }

  /** Default axis: log 20 Hz..fs/2 for real audio-rate sources, the full linear span otherwise. */
  defaultAxis(): AxisSpec {
    const { sampleRate, complex, centerHz } = this.info;
    if (!complex && sampleRate <= 400_000) {
      return { scale: "log", fMin: 20, fMax: Math.max(sampleRate / 2, 40) };
    }
    const lo = complex ? centerHz - sampleRate / 2 : 0;
    return { scale: "linear", fMin: lo, fMax: lo + (complex ? sampleRate : sampleRate / 2) };
  }

  channel(axis: AxisSpec = this.defaultAxis(), cols = DEFAULT_COLS, rows = DEFAULT_ROWS): DisplayChannel {
    const key = `${axis.scale}:${axis.fMin}:${axis.fMax}:${cols}:${Math.min(rows, MAX_HISTORY_ROWS)}`;
    let ch = this.channels.get(key);
    if (!ch) {
      ch = new DisplayChannel(key, axis, cols, Math.min(rows, MAX_HISTORY_ROWS));
      if (this.power.length > 0) ch.push(this.power, this.fStart, this.fStep);
      this.channels.set(key, ch);
    }
    return ch;
  }

  ingest(f: SpectrumFrame, now: number): void {
    switch (f.kind) {
      case "power_db": {
        if (this.power.length !== f.data.length) this.power = new Float32Array(f.data.length);
        this.power.set(f.data);
        if (this.info.sampleRate === 0 && f.data.length > 1) this.inferInfo(f);
        this.fStart = f.f_start_hz;
        this.fStep = f.f_step_hz;
        this.powerSeq = f.seq;
        this.overload = f.overload;
        this.frames++;
        if (this.lastRowAt > 0) {
          const dt = Math.min(Math.max(now - this.lastRowAt, 0.001), 0.5);
          this.rowPeriod += (dt - this.rowPeriod) * 0.05;
        }
        this.lastRowAt = now;
        this.range.update(this.power, this.info.complex ? 70 : 90);
        this.updateEnergy();
        // The default channel exists from the first frame so its history is complete when views mount.
        // (channel() pushes the current spectrum itself when it creates a channel.)
        if (this.channels.size === 0) this.channel();
        else for (const ch of this.channels.values()) ch.push(this.power, this.fStart, this.fStep);
        break;
      }
      case "bands_db": {
        const n = f.data.length;
        if (n === 0) break;
        if (!this.bandsRing || this.bandsRing.width !== n) {
          this.bandsRing = new HistoryRing(Math.min(n, 4096), DEFAULT_ROWS);
          this.bands = new Float32Array(n);
        }
        this.bands.set(f.data.subarray(0, this.bands.length));
        this.bandsRing.push(f.data);
        this.bandCenters = bandCenters(f, n);
        break;
      }
      case "peaks": {
        const out: Peak[] = [];
        // peakHz prefers the exact f64 TLV 4 (wire v1.1) over the f32 copy in `data`.
        for (let i = 0; i + 1 < f.data.length; i += 2) out.push({ hz: peakHz(f, i / 2)!, db: f.data[i + 1]! });
        this.peaks = out;
        break;
      }
      case "time_samples": {
        const n = Math.min(f.data.length, MAX_POINTS);
        if (this.time.length !== n) this.time = new Float32Array(n);
        this.time.set(f.data.subarray(0, n));
        this.timeRate = f.f_step_hz;
        break;
      }
      case "iq_points": {
        const n = Math.min(f.data.length, MAX_POINTS * 2);
        if (this.iq.length !== n) this.iq = new Float32Array(n);
        this.iq.set(f.data.subarray(0, n));
        break;
      }
    }
  }

  /** Server streams subscribed without an `opened` reply: derive fs / centre from the bin grid. */
  private inferInfo(f: SpectrumFrame): void {
    const n = f.data.length;
    const complex = f.complex_source;
    this.info = {
      ...this.info,
      complex,
      sampleRate: complex ? f.f_step_hz * n : 2 * (f.f_start_hz + f.f_step_hz * (n - 1)),
      centerHz: complex ? f.f_start_hz + (f.f_step_hz * n) / 2 : 0,
    };
  }

  private updateEnergy(): void {
    const { dbMin, dbMax } = this.range;
    let sum = 0;
    let cnt = 0;
    const stride = Math.max(1, Math.floor(this.power.length / 512));
    for (let i = 0; i < this.power.length; i += stride) {
      const v = this.power[i]!;
      if (Number.isFinite(v)) {
        sum += Math.min(Math.max((v - dbMin) / Math.max(dbMax - dbMin, 1), 0), 1);
        cnt++;
      }
    }
    const mean = cnt ? sum / cnt : 0;
    const prev = Number.isNaN(this.meanDb) ? mean : this.meanDb;
    this.meanDb = prev + (mean - prev) * 0.1;
    const transient = Math.max(0, mean - prev) * 12;
    this.energy = Math.min(1, Math.max(this.energy * 0.9, transient, mean * 0.6));
  }
}

function bandCenters(f: SpectrumFrame, n: number): number[] {
  const out: number[] = [];
  const e = f.band_edges_hz;
  for (let i = 0; i < n; i++) {
    if (e && e.length >= n + 1) out.push(Math.sqrt(Math.max(e[i]!, 1e-3) * Math.max(e[i + 1]!, 1e-3)));
    else out.push(f.f_start_hz + f.f_step_hz * (i + 0.5));
  }
  return out;
}

export interface Clock {
  /** Virtual time in seconds (frozen while paused and in deterministic mode after the burst). */
  t: number;
}

export class GridlineStore {
  readonly streams = new Map<number, StreamState>();
  readonly clock: Clock = { t: 0 };
  version = 0;
  paused = false;
  deterministic = false;
  /** 3D camera distance factor (keyboard + / −). */
  zoom = 1;
  /** Bumped when streams are added/removed (views re-bind). */
  epoch = 0;
  private listeners = new Set<() => void>();

  registerStream(info: StreamInfo): StreamState {
    let s = this.streams.get(info.id);
    if (!s) {
      s = new StreamState(info);
      this.streams.set(info.id, s);
      this.epoch++;
      this.emit();
    } else {
      s.info = info;
    }
    return s;
  }

  stream(id: number): StreamState | undefined {
    return this.streams.get(id);
  }

  /** First stream (by id), if any. */
  primary(): StreamState | undefined {
    let best: StreamState | undefined;
    for (const s of this.streams.values()) if (!best || s.info.id < best.info.id) best = s;
    return best;
  }

  /** First complex stream with IQ points, else the primary stream. */
  iqStream(): StreamState | undefined {
    for (const s of this.streams.values()) if (s.info.complex) return s;
    return this.primary();
  }

  /** Raw GLF1 bytes of every ingested frame go here while recording (cap:record). */
  rawTap: ((bytes: Uint8Array, streamId: number) => void) | null = null;

  /** Ingest a decoded frame. `idOffset` remaps stream ids of a local analyzer lane; `raw` is the frame's wire bytes. */
  ingest(frame: SpectrumFrame, idOffset = 0, now = this.now(), raw?: Uint8Array): void {
    const id = frame.stream_id + idOffset;
    if (raw && this.rawTap) this.rawTap(raw, id);
    let s = this.streams.get(id);
    if (!s) {
      s = this.registerStream({ id, label: `stream ${id}`, sampleRate: 0, centerHz: 0, complex: frame.complex_source });
    }
    s.ingest(frame, now);
    this.version++;
  }

  now(): number {
    return this.deterministic ? this.clock.t : performance.now() / 1000;
  }

  clear(): void {
    this.streams.clear();
    this.epoch++;
    this.version++;
    this.emit();
  }

  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  emit(): void {
    for (const fn of this.listeners) fn();
  }
}
