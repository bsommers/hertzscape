// Signal sources. Standalone sources run the Rust DSP compiled to WASM (`WasmAnalyzer`, T6) in the
// page; the attached source talks to `gridline serve` over the GLF1 WebSocket protocol.

import init, { WasmAnalyzer } from "../wasm/pkg/sa_wasm.js";
import { encodeClientMsg, parseServerMsg, type ClientMsg, type RecordAction, type RecordingInfo, type SourceInfo } from "../proto/control";
import { decode, splitLengthPrefixed, type FrameKindName } from "../proto/decode";
import { analyzerConfig, type ViewerSettings } from "./config";
import { DemoAudio, DemoIq } from "./demo";
import { fileKind, MAX_FILE_BYTES, normalizePeak, parseCf32, parseCsv, parseCu8, wavSampleRate } from "./parse";
import type { ServerConn } from "./serverApi";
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
  /** Attached mode: the server's sources (control op `list_sources`, cap:list-sources). */
  listSources?(): Promise<SourceInfo[]>;
  /** Attached mode: open a source URI on the server and follow its streams. */
  openUri?(uri: string): void;
  /** Attached mode: how to reach the server's REST API. */
  readonly conn?: ServerConn;
  /** Attached mode: control op `record` (raw input samples into the server's record dir), cap:record. */
  record?(action: RecordAction, streamId: number): Promise<RecordingInfo>;
  /** Attached mode: called for `recording` broadcasts (e.g. a recording that stopped on its own). */
  onRecording?: ((r: RecordingInfo) => void) | null;
}

/** A control-channel `error` answering a request (code is the server's stable snake_case id). */
export class ServerError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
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
    if (r.ok) store.ingest(r.frame, lane.idOffset, undefined, bytes);
  }
}

/** Built-in generator sets: both lanes (default), or one of them alone. */
export type DemoSet = "both" | "audio" | "iq";
export const DEMO_LABELS: Record<DemoSet, string> = {
  both: "Demo · chirp + multitone + 16-QAM",
  audio: "Demo audio · chirp + multitone",
  iq: "Demo IQ · 16-QAM @ 433.92 MHz",
};

export async function startDemo(opts: SourceOptions, set: DemoSet = "both"): Promise<SourceHandle> {
  await loadWasm();
  const audio = new DemoAudio(48_000, 1);
  const iq = new DemoIq(250_000, 433.92e6, 7);
  const lanes: Lane[] = [];
  if (set !== "iq") lanes.push(makeLane(opts, audio.fs, false, lanes.length, 0, "demo audio · chirp + multitone", (o) => audio.fill(o)));
  if (set !== "audio") lanes.push(makeLane(opts, iq.fs, true, lanes.length, iq.centerHz, "demo IQ · 16-QAM @ 433.92 MHz", (o) => iq.fill(o)));
  const p = new LocalPipeline("demo", DEMO_LABELS[set], lanes, opts);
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
  let clearOnOpened = false;
  let settings = opts.settings;
  let sourceWaiters: { ok: (items: SourceInfo[]) => void; fail: (e: Error) => void }[] = [];
  let recordWaiters: { ok: (r: RecordingInfo) => void; fail: (e: Error) => void }[] = [];
  const failRecord = (e: Error) => {
    const w = recordWaiters;
    recordWaiters = [];
    for (const x of w) x.fail(e);
  };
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
  ws.onclose = (ev) => {
    opts.onStatus({ state: "error", message: `disconnected (${ev.code})` });
    for (const w of sourceWaiters) w.fail(new Error("disconnected"));
    sourceWaiters = [];
    failRecord(new Error("disconnected"));
  };
  ws.onmessage = (ev: MessageEvent<ArrayBuffer | string>) => {
    if (typeof ev.data !== "string") {
      const r = decode(ev.data);
      // Frames still in flight for streams we no longer follow (after a picker `open`) are dropped.
      if (r.ok && streamIds.includes(r.frame.stream_id)) opts.store.ingest(r.frame, 0, undefined, new Uint8Array(ev.data));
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
        if (clearOnOpened) {
          clearOnOpened = false;
          opts.store.clear();
        }
        registerServerStreams(opts.store, m.source, m.stream_ids);
        subscribe(m.stream_ids);
        configureAll();
        break;
      case "status":
        opts.onStatus({ state: m.state, message: m.message ?? m.state });
        break;
      case "recording": {
        const w = recordWaiters.shift();
        if (w) w.ok(m.recording);
        else handle.onRecording?.(m.recording);
        break;
      }
      case "error":
        // Errors answer requests in order; a pending `record` takes the next one.
        if (recordWaiters.length > 0) recordWaiters.shift()!.fail(new ServerError(m.code, m.message));
        else if (m.code === "unknown_stream" && !triedOpen) open(DEFAULT_SERVER_SOURCE);
        else opts.onStatus({ state: "error", message: `${m.code}: ${m.message}` });
        break;
      case "sources": {
        const waiters = sourceWaiters;
        sourceWaiters = [];
        for (const w of waiters) w.ok(Array.isArray(m.items) ? m.items : []);
        break;
      }
    }
  };
  const handle: SourceHandle = {
    kind: "server",
    label: `Server ${url}`,
    conn: { wsUrl: url, token },
    onRecording: null,
    record(action, streamId) {
      if (ws.readyState !== WebSocket.OPEN) return Promise.reject(new Error("not connected"));
      return new Promise<RecordingInfo>((ok, fail) => {
        const w = {
          ok: (r: RecordingInfo) => {
            clearTimeout(timer);
            ok(r);
          },
          fail: (e: Error) => {
            clearTimeout(timer);
            fail(e);
          },
        };
        const timer = setTimeout(() => {
          recordWaiters = recordWaiters.filter((x) => x !== w);
          fail(new Error("record: no answer"));
        }, 10_000);
        recordWaiters.push(w);
        send({ op: "record", stream_id: streamId, action });
      });
    },
    stop() {
      ws.onclose = null;
      ws.close();
      for (const w of sourceWaiters) w.fail(new Error("closed"));
      sourceWaiters = [];
      failRecord(new Error("closed"));
    },
    listSources() {
      if (ws.readyState !== WebSocket.OPEN) return Promise.reject(new Error("not connected"));
      return new Promise<SourceInfo[]>((ok, fail) => {
        const w = {
          ok: (items: SourceInfo[]) => {
            clearTimeout(timer);
            ok(items);
          },
          fail: (e: Error) => {
            clearTimeout(timer);
            fail(e);
          },
        };
        const timer = setTimeout(() => {
          sourceWaiters = sourceWaiters.filter((x) => x !== w);
          fail(new Error("list_sources: no answer"));
        }, 5000);
        sourceWaiters.push(w);
        if (sourceWaiters.length === 1) send({ op: "list_sources" });
      });
    },
    openUri(uri) {
      clearOnOpened = true;
      open(uri);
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
  return handle;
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
