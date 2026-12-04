// Signal sources. Standalone sources run the Rust DSP compiled to WASM (`WasmAnalyzer`, T6) in the
// page; the attached source talks to `gridline serve` over the GLF1 WebSocket protocol.

import init, { WasmAnalyzer } from "../wasm/pkg/sa_wasm.js";
import { encodeClientMsg, parseServerMsg, type ClientMsg, type SourceInfo } from "../proto/control";
import { decode, splitLengthPrefixed, type FrameKindName } from "../proto/decode";
import { analyzerConfig, type ViewerSettings } from "./config";
import { DemoAudio, DemoIq } from "./demo";
import { fileKind, MAX_FILE_BYTES, normalizePeak, parseCf32, parseCsv, parseCu8, wavSampleRate } from "./parse";
import type { GridlineStore } from "./store";
import tapWorkletUrl from "./tap.worklet.js?url";

export type SourceKind = "demo" | "mic" | "file" | "server";
export type SourceState = "idle" | "starting" | "running" | "paused" | "eof" | "error";

export interface SourceStatus {
  state: SourceState;
  message: string;
}

export interface SourceHandle {
  readonly kind: SourceKind;
  readonly label: string;
  stop(): void;
  setPaused(p: boolean): void;
  configure(s: ViewerSettings): void;
  /** Seek relative (seconds); no-op for live sources. */
  seek(dt: number): void;
  /** Attached mode: switch the subscription to streams the server just opened (Electron Open). */
  subscribeStreams?(ids: number[], label: string): void;
}

export interface SourceOptions {
  store: GridlineStore;
  settings: ViewerSettings;
  deterministic: boolean;
  /** Ticks (1/60 s each) to run in deterministic mode before freezing. */
  detTicks: number;
  onStatus: (s: SourceStatus) => void;
}

let wasmReady: Promise<unknown> | null = null;
export function loadWasm(): Promise<unknown> {
  return (wasmReady ??= init());
}

// ── Local (WASM) pipeline ─────────────────────────────────────────────────────

interface Lane {
  analyzer: WasmAnalyzer;
  fs: number;
  complex: boolean;
  idOffset: number;
  /** Fill `out` with the next samples (interleaved IQ for complex lanes). */
  gen: (out: Float32Array) => void;
  /** Samples (frames, not values) produced so far. */
  produced: number;
  carry: number;
}

function makeLane(opts: SourceOptions, fs: number, complex: boolean, idOffset: number, centerHz: number, label: string, gen: Lane["gen"]): Lane {
  const cfg = analyzerConfig(opts.settings, complex);
  let analyzer: WasmAnalyzer;
  try {
    analyzer = new WasmAnalyzer(JSON.stringify(cfg), fs, centerHz, 1, complex);
  } catch (e) {
    if (cfg.zoom === null) throw e;
    // The zoom does not fit this source's band (Z-04): open it full-band instead.
    analyzer = new WasmAnalyzer(JSON.stringify({ ...cfg, zoom: null }), fs, centerHz, 1, complex);
  }
  opts.store.registerStream({ id: idOffset, label, sampleRate: fs, centerHz, complex });
  return { analyzer, fs, complex, idOffset, gen, produced: 0, carry: 0 };
}

class LocalPipeline implements SourceHandle {
  readonly kind: SourceKind;
  readonly label: string;
  private timer: ReturnType<typeof setInterval> | null = null;
  private last = 0;
  private paused = false;
  private stopped = false;
  private buf = new Float32Array(0);
  /** Optional seek hook for file lanes. */
  onSeek: ((dt: number) => void) | null = null;

  constructor(
    kind: SourceKind,
    label: string,
    private lanes: Lane[],
    private opts: SourceOptions,
  ) {
    this.kind = kind;
    this.label = label;
  }

  start(): void {
    this.opts.onStatus({ state: "running", message: this.label });
    if (this.opts.deterministic) {
      // Fixed burst, then freeze: identical frames on every run (W-01 screenshot).
      for (let i = 0; i < this.opts.detTicks; i++) {
        this.opts.store.clock.t += 1 / 60;
        this.tick(1 / 60);
      }
      this.opts.store.emit();
      return;
    }
    this.last = performance.now();
    this.timer = setInterval(() => {
      const now = performance.now();
      const dt = Math.min((now - this.last) / 1000, 0.25);
      this.last = now;
      if (!this.paused) this.tick(dt);
    }, 1000 / 60);
  }

  private tick(dt: number): void {
    for (const lane of this.lanes) {
      const want = lane.fs * dt + lane.carry;
      const n = Math.floor(want);
      lane.carry = want - n;
      if (n <= 0) continue;
      const len = lane.complex ? n * 2 : n;
      if (this.buf.length < len) this.buf = new Float32Array(len);
      const chunk = this.buf.subarray(0, len);
      lane.gen(chunk);
      pushLane(this.opts.store, lane, chunk, n);
    }
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearInterval(this.timer);
    this.timer = null;
    for (const l of this.lanes) l.analyzer.free();
    this.lanes = [];
  }

  setPaused(p: boolean): void {
    this.paused = p;
    if (!this.stopped) this.opts.onStatus({ state: p ? "paused" : "running", message: this.label });
  }

  configure(s: ViewerSettings): void {
    for (const l of this.lanes) {
      try {
        l.analyzer.reconfigure(JSON.stringify(analyzerConfig(s, l.complex)));
      } catch (e) {
        this.opts.onStatus({ state: "error", message: `configure: ${String(e)}` });
      }
    }
  }

  seek(dt: number): void {
    this.onSeek?.(dt);
  }
}

function pushLane(store: GridlineStore, lane: Lane, chunk: Float32Array, frames: number): void {
  const t0 = BigInt(Math.round((lane.produced / lane.fs) * 1e9));
  lane.produced += frames;
  const out = lane.complex ? lane.analyzer.push_iq(chunk, t0) : lane.analyzer.push_real(chunk, t0);
  for (const bytes of splitLengthPrefixed(out)) {
    const r = decode(bytes);
    if (r.ok) store.ingest(r.frame, lane.idOffset);
  }
}

export async function startDemo(opts: SourceOptions): Promise<SourceHandle> {
  await loadWasm();
  const audio = new DemoAudio(48_000, 1);
  const iq = new DemoIq(250_000, 433.92e6, 7);
  const lanes = [
    makeLane(opts, audio.fs, false, 0, 0, "demo audio · chirp + multitone", (o) => audio.fill(o)),
    makeLane(opts, iq.fs, true, 1, iq.centerHz, "demo IQ · 16-QAM @ 433.92 MHz", (o) => iq.fill(o)),
  ];
  const p = new LocalPipeline("demo", "Demo · chirp + multitone + 16-QAM", lanes, opts);
  p.start();
  return p;
}

/** Plays a decoded sample buffer in a loop at real time (or as a burst in deterministic mode). */
function bufferLane(opts: SourceOptions, data: Float32Array, fs: number, complex: boolean, centerHz: number, label: string) {
  const frames = complex ? data.length / 2 : data.length;
  let cursor = 0;
  const lane = makeLane(opts, fs, complex, 0, centerHz, label, (out) => {
    const step = complex ? 2 : 1;
    for (let i = 0; i < out.length; i += step) {
      out[i] = data[cursor * step]!;
      if (complex) out[i + 1] = data[cursor * step + 1]!;
      cursor = (cursor + 1) % Math.max(frames, 1);
    }
  });
  const seek = (dt: number) => {
    cursor = (((cursor + Math.round(dt * fs)) % frames) + frames) % frames;
  };
  return { lane, seek };
}

export interface IqParams {
  fs: number;
  fc: number;
}

export type AskParams = (fileName: string, kind: "iq" | "csv") => Promise<IqParams | null>;

export async function startFile(opts: SourceOptions, file: File, ask: AskParams): Promise<SourceHandle> {
  if (file.size > MAX_FILE_BYTES) throw new Error(`file larger than ${MAX_FILE_BYTES >> 20} MiB`);
  await loadWasm();
  const kind = fileKind(file.name);
  const buf = await file.arrayBuffer();
  let lane: { lane: Lane; seek: (dt: number) => void };
  if (kind === "cf32" || kind === "cu8") {
    const p = await ask(file.name, "iq");
    if (!p) throw new Error("cancelled");
    const iq = kind === "cf32" ? parseCf32(buf) : parseCu8(buf);
    lane = bufferLane(opts, iq, p.fs, true, p.fc, `${file.name} · ${kind} @ ${p.fs} S/s`);
  } else if (kind === "csv") {
    const csv = parseCsv(new TextDecoder().decode(buf));
    let fs = csv.rate;
    if (!fs) {
      const p = await ask(file.name, "csv");
      if (!p) throw new Error("cancelled");
      fs = p.fs;
    }
    lane = bufferLane(opts, normalizePeak(csv.samples), fs, false, 0, `${file.name} · column ${csv.column}`);
  } else {
    const rate = wavSampleRate(buf) ?? 48_000;
    const ctx = new OfflineAudioContext(1, 1, rate);
    const audio = await ctx.decodeAudioData(buf.slice(0));
    const mono = new Float32Array(audio.length);
    for (let c = 0; c < audio.numberOfChannels; c++) {
      const ch = audio.getChannelData(c);
      for (let i = 0; i < mono.length; i++) mono[i]! += ch[i]! / audio.numberOfChannels;
    }
    lane = bufferLane(opts, mono, audio.sampleRate, false, 0, `${file.name} · ${audio.sampleRate} Hz`);
  }
  const p = new LocalPipeline("file", opts.store.stream(0)?.info.label ?? file.name, [lane.lane], opts);
  p.onSeek = lane.seek;
  p.start();
  return p;
}


export async function startMic(opts: SourceOptions): Promise<SourceHandle> {
  await loadWasm();
  const media = await navigator.mediaDevices.getUserMedia({
    audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
  });
  const ctx = new AudioContext();
  await ctx.audioWorklet.addModule(tapWorkletUrl);
  const src = ctx.createMediaStreamSource(media);
  const node = new AudioWorkletNode(ctx, "hertzscape-tap");
  const mute = ctx.createGain();
  mute.gain.value = 0;
  src.connect(node).connect(mute).connect(ctx.destination);
  const lane = makeLane(opts, ctx.sampleRate, false, 0, 0, `microphone · ${ctx.sampleRate} Hz`, () => {});
  let paused = false;
  node.port.onmessage = (ev: MessageEvent<Float32Array>) => {
    if (!paused) pushLane(opts.store, lane, ev.data, ev.data.length);
  };
  opts.onStatus({ state: "running", message: "microphone" });
  return {
    kind: "mic",
    label: "Microphone",
    stop() {
      node.port.onmessage = null;
      media.getTracks().forEach((t) => t.stop());
      void ctx.close();
      lane.analyzer.free();
    },
    setPaused(p) {
      paused = p;
      opts.onStatus({ state: p ? "paused" : "running", message: "microphone" });
    },
    configure(s) {
      try {
        lane.analyzer.reconfigure(JSON.stringify(analyzerConfig(s, false)));
      } catch (e) {
        // e.g. a zoom outside the mic's band (Z-04): keep the previous config running
        opts.onStatus({ state: "error", message: `configure: ${String(e)}` });
      }
    },
    seek() {},
  };
}

// ── Attached (gridline serve) ─────────────────────────────────────────────────

export const SUBSCRIBE_KINDS: FrameKindName[] = ["power_db", "bands_db", "peaks", "time_samples", "iq_points"];
export const DEFAULT_SERVER_SOURCE = "gen:sine?f=1000";

/** ws(s) URL for a server param: `ws://h:p/ws`, `http://h:p` or `h:p`; empty → same origin /ws. */
export function resolveServerUrl(param: string | null, loc: { protocol: string; host: string }): string {
  const wsProto = loc.protocol === "https:" ? "wss:" : "ws:";
  if (!param) return `${wsProto}//${loc.host}/ws`;
  if (/^wss?:\/\//.test(param)) return param;
  if (/^https?:\/\//.test(param)) {
    const u = new URL(param);
    return `${u.protocol === "https:" ? "wss:" : "ws:"}//${u.host}${u.pathname === "/" ? "/ws" : u.pathname}`;
  }
  return `${wsProto}//${param.replace(/\/+$/, "")}/ws`;
}

export function startServer(opts: SourceOptions, url: string, token: string | null, sourceUri: string | null): SourceHandle {
  const ws = new WebSocket(url);
  ws.binaryType = "arraybuffer";
  let streamIds: number[] = [];
  let triedOpen = false;
  let settings = opts.settings;
  const send = (m: ClientMsg) => {
    if (ws.readyState === WebSocket.OPEN) ws.send(encodeClientMsg(m));
  };
  const subscribe = (ids: number[]) => {
    streamIds = ids;
    send({ op: "subscribe", stream_ids: ids, kinds: SUBSCRIBE_KINDS, max_bins: 4096 });
  };
  const configureAll = () => {
    for (const id of streamIds) {
      const complex = opts.store.stream(id)?.info.complex ?? false;
      send({ op: "configure", stream_id: id, config: analyzerConfig(settings, complex) });
    }
  };
  const open = (uri: string) => {
    triedOpen = true;
    send({ op: "open", uri });
  };
  opts.onStatus({ state: "starting", message: `connecting ${url}` });
  ws.onopen = () => send({ op: "hello", client: "web", version: "1", token });
  ws.onerror = () => opts.onStatus({ state: "error", message: `cannot reach ${url}` });
  ws.onclose = (ev) => opts.onStatus({ state: "error", message: `disconnected (${ev.code})` });
  ws.onmessage = (ev: MessageEvent<ArrayBuffer | string>) => {
    if (typeof ev.data !== "string") {
      const r = decode(ev.data);
      if (r.ok) opts.store.ingest(r.frame);
      return;
    }
    const m = parseServerMsg(ev.data);
    if (!m) return;
    switch (m.op) {
      case "hello_ok":
        opts.onStatus({ state: "running", message: `attached ${url}` });
        if (sourceUri) open(sourceUri);
        else subscribe([0]);
        break;
      case "opened":
        registerServerStreams(opts.store, m.source, m.stream_ids);
        subscribe(m.stream_ids);
        configureAll();
        break;
      case "status":
        opts.onStatus({ state: m.state, message: m.message ?? m.state });
        break;
      case "error":
        if (m.code === "unknown_stream" && !triedOpen) open(DEFAULT_SERVER_SOURCE);
        else opts.onStatus({ state: "error", message: `${m.code}: ${m.message}` });
        break;
      case "sources":
        break;
    }
  };
  return {
    kind: "server",
    label: `Server ${url}`,
    stop() {
      ws.onclose = null;
      ws.close();
    },
    setPaused(p) {
      send(p ? { op: "pause" } : { op: "resume" });
    },
    configure(s) {
      settings = s;
      configureAll();
    },
    subscribeStreams(ids, label) {
      opts.store.clear();
      ids.forEach((id, i) => opts.store.registerStream({ id, label: ids.length > 1 ? `${label} · ch ${i}` : label, sampleRate: 0, centerHz: 0, complex: false }));
      subscribe(ids);
      configureAll();
    },
    seek(dt) {
      const t = opts.store.primary();
      const now = t ? Number(t.powerSeq) / 60 : 0;
      send({ op: "seek", t_s: Math.max(0, now + dt) });
    },
  };
}

function registerServerStreams(store: GridlineStore, src: SourceInfo, ids: number[]): void {
  ids.forEach((id, i) => {
    store.registerStream({
      id,
      label: ids.length > 1 ? `${src.id} · ch ${i}` : src.id,
      sampleRate: src.sample_rate,
      centerHz: src.center_hz,
      complex: src.complex,
    });
  });
}
