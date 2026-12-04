// Control-channel message types (WebSocket text frames, JSON). Hand-written mirror of
// specs/001-neon-spectrum/contracts/control.schema.json (generated from crates/sa-proto);
// web/tests/control.test.ts validates sample messages against that schema.
//
// Optional fields (`token`, `max_bins`, `message`, `stats`, `duration_s`) may be omitted or null.
// The server rejects unknown fields in client messages.

import type { FrameKindName } from "./decode";

export const PROTOCOL_VERSION = "1";

export type ClientKind = "web" | "client" | "gpui" | "electron" | "cli";

export type SourceKind =
  | "generator"
  | "audio"
  | "file"
  | "stdin"
  | "tcp"
  | "rtl_tcp"
  | "soapy"
  | "web_socket";

export type StreamState = "running" | "paused" | "eof" | "error";

export type Window =
  | "rect"
  | "hann"
  | "hamming"
  | "blackman"
  | "blackman_harris"
  | "flat_top"
  | { kaiser: { beta: number } };

export type Averaging =
  | { mode: "none" }
  | { mode: "exponential"; alpha: number }
  | { mode: "peak_hold" }
  | { mode: "max_decay"; db_per_s: number };

export type BandSpec =
  | { kind: "octave" }
  | { kind: "third_octave" }
  | { kind: "linear"; count: number }
  | { kind: "edges"; hz: number[] };

/** Zoom FFT band (T14): absolute centre and span in Hz; the analyzer decimates by floor(fs/span). */
export interface Zoom {
  center_hz: number;
  span_hz: number;
}

/** All fields optional on the wire (serde defaults); see DEFAULT_ANALYZER_CONFIG. */
export interface AnalyzerConfig {
  /** Power of two, 64..=65536. */
  fft_size: number;
  window: Window;
  /** 0..=0.95 */
  overlap: number;
  averaging: Averaging;
  db_ref: number;
  /** Replaces -inf. */
  db_floor: number;
  bands: BandSpec | null;
  /** 0..=32 */
  peaks: number;
  /** 1..=240 */
  output_rate_hz: number;
  emit_time: boolean;
  emit_iq: boolean;
  /** Zoom FFT band; null = full band. */
  zoom: Zoom | null;
}

/** Mirrors `impl Default for AnalyzerConfig` in crates/sa-core. */
export const DEFAULT_ANALYZER_CONFIG: Readonly<AnalyzerConfig> = Object.freeze<AnalyzerConfig>({
  fft_size: 4096,
  window: "hann",
  overlap: 0.5,
  averaging: { mode: "exponential", alpha: 0.3 },
  db_ref: 0,
  db_floor: -160,
  bands: null,
  peaks: 8,
  output_rate_hz: 60,
  emit_time: true,
  emit_iq: false,
  zoom: null,
});

export interface SourceInfo {
  id: string;
  kind: SourceKind;
  sample_rate: number;
  center_hz: number;
  channels: number;
  complex: boolean;
  seekable: boolean;
  duration_s?: number | null;
}

export interface AnalyzerStats {
  frames_out: number;
  sanitized_samples: number;
  dropped_blocks: number;
}

// ── Client → server ────────────────────────────────────────────────────────────
export interface HelloMsg {
  op: "hello";
  client: ClientKind;
  /** Protocol version; currently "1". */
  version: string;
  token?: string | null;
}
export interface ListSourcesMsg {
  op: "list_sources";
}
export interface OpenMsg {
  op: "open";
  uri: string;
}
export interface ConfigureMsg {
  op: "configure";
  stream_id: number;
  config: Partial<AnalyzerConfig>;
}
export interface SubscribeMsg {
  op: "subscribe";
  stream_ids: number[];
  kinds: FrameKindName[];
  max_bins?: number | null;
}
export interface PauseMsg {
  op: "pause";
}
export interface ResumeMsg {
  op: "resume";
}
export interface SeekMsg {
  op: "seek";
  t_s: number;
}

export type RecordAction = "start" | "stop";
/** `cf32` = interleaved LE f32 I/Q; `wav` = 32-bit float WAV. */
export type RecordFormat = "cf32" | "wav";
/** Start/stop recording the raw input of the source behind `stream_id` (server `--record-dir`). Answered by `recording`. */
export interface RecordMsg {
  op: "record";
  stream_id: number;
  action: RecordAction;
  format?: RecordFormat | null;
  max_s?: number | null;
}

export type ClientMsg =
  | HelloMsg
  | RecordMsg
  | ListSourcesMsg
  | OpenMsg
  | ConfigureMsg
  | SubscribeMsg
  | PauseMsg
  | ResumeMsg
  | SeekMsg;

// ── Server → client ────────────────────────────────────────────────────────────
export interface HelloOkMsg {
  op: "hello_ok";
  server_version: string;
}
export interface SourcesMsg {
  op: "sources";
  items: SourceInfo[];
}
export interface OpenedMsg {
  op: "opened";
  source: SourceInfo;
  stream_ids: number[];
}
export interface StatusMsg {
  op: "status";
  state: StreamState;
  message?: string | null;
  stats?: AnalyzerStats | null;
}
export interface RecordingInfo {
  stream_ids: number[];
  active: boolean;
  /** File name inside the server's record directory (never a path). */
  file: string;
  format: RecordFormat;
  samples: number;
  seconds: number;
  bytes: number;
  max_s: number;
  message?: string | null;
}
/** Reply to `record`; also broadcast when a recording stops on its own. */
export interface RecordingMsg {
  op: "recording";
  recording: RecordingInfo;
}
export interface ErrorMsg {
  op: "error";
  /** Stable snake_case identifier, e.g. `bad_request`, `unauthorized`, `limit`. */
  code: string;
  message: string;
}

export type ServerMsg = HelloOkMsg | SourcesMsg | OpenedMsg | StatusMsg | RecordingMsg | ErrorMsg;

const SERVER_OPS: ReadonlySet<string> = new Set(["hello_ok", "sources", "opened", "status", "recording", "error"]);

/** Max accepted control message size (sa_core::limits::MAX_WS_MESSAGE). */
export const MAX_CONTROL_TEXT = 1 << 20;

/**
 * Parse a server text message. Checks size, JSON and the `op` tag only; field-level validation
 * is the server's contract (schema-checked in tests).
 */
export function parseServerMsg(text: string): ServerMsg | null {
  if (text.length > MAX_CONTROL_TEXT) return null;
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return null;
  const op = (v as { op?: unknown }).op;
  return typeof op === "string" && SERVER_OPS.has(op) ? (v as ServerMsg) : null;
}

export function encodeClientMsg(msg: ClientMsg): string {
  return JSON.stringify(msg);
}
