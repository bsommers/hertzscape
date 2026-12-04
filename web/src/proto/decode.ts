// GLF1 frame decoder. Mirrors crates/sa-proto/src/frame.rs (`decode_ext`) exactly:
// same check order, same caps, same error kinds. Layout: specs/001-neon-spectrum/contracts/wire-frame.md.
//
// Field names are snake_case to match the Rust `SpectrumFrame` and the fixture sidecars.
// `seq` and `t_ns` are u64 on the wire and decode to bigint.

export const MAGIC = Uint8Array.of(0x47, 0x4c, 0x46, 0x31); // "GLF1"
export const VER_MAJOR = 1;
/** v1.1 added TLV 4 (exact f64 peak frequencies). Any minor version is accepted. */
export const VER_MINOR = 1;
export const HEADER_LEN = 48;
export const FLAG_COMPLEX = 1 << 0;
export const FLAG_FFTSHIFTED = 1 << 1;
export const FLAG_TLVS = 1 << 2;
export const TLV_BAND_EDGES = 1;
export const TLV_STATS = 2;
export const TLV_OVERLOAD = 3;
/** v1.1: exact f64 peak frequencies, Peaks frames only, one per [hz, db] data pair. */
export const TLV_PEAK_HZ_F64 = 4;
export const MAX_STATS_JSON = 4096;
/** sa_core::limits::MAX_FRAME_VALUES */
export const MAX_FRAME_VALUES = 262_144;
/** sa_core::limits::MAX_WS_MESSAGE */
export const MAX_WS_MESSAGE = 1 << 20;

export type FrameKindName = "power_db" | "bands_db" | "peaks" | "time_samples" | "iq_points";

/** Wire value (u8) → name, index = wire value. */
const KIND_NAMES: readonly (FrameKindName | undefined)[] = [
  undefined,
  "power_db",
  "bands_db",
  "peaks",
  "time_samples",
  "iq_points",
];

export const FrameKind = {
  PowerDb: 1,
  BandsDb: 2,
  Peaks: 3,
  TimeSamples: 4,
  IqPoints: 5,
} as const;

export interface SpectrumFrame {
  seq: bigint;
  t_ns: bigint;
  stream_id: number;
  kind: FrameKindName;
  /** Wire value of `kind` (1..=5). */
  kind_u8: number;
  /** PowerDb/BandsDb: absolute frequency of bin 0. */
  f_start_hz: number;
  /** 0 for non-uniform bands (edges in `band_edges_hz`). */
  f_step_hz: number;
  /** PowerDb: dB/bin. BandsDb: dB/band. Peaks: [hz, db]*. TimeSamples: samples. IqPoints: [i, q]*. */
  data: Float32Array;
  complex_source: boolean;
  fftshifted: boolean;
  /** TLV 1. */
  band_edges_hz: Float64Array | null;
  /** TLV 3. */
  overload: boolean;
  /** TLV 4 (wire v1.1, Peaks only): exact peak frequencies, one per `[hz, db]` pair. Prefer via `peakHz`. */
  peak_hz_f64: Float64Array | null;
}

export type DecodeError =
  | { kind: "short" }
  | { kind: "magic" }
  | { kind: "version"; major: number }
  | { kind: "kind"; value: number }
  /** `n` is the header value count, or the message byte length when it exceeds MAX_WS_MESSAGE. */
  | { kind: "too_large"; n: number }
  | { kind: "length_mismatch" }
  | { kind: "bad_tlv" };

export type DecodeResult =
  | { ok: true; frame: SpectrumFrame; stats_json: string | null }
  | { ok: false; error: DecodeError };

export interface DecodeOptions {
  /**
   * `true`: `data` is always a fresh copy. `false` (default): `data` is a zero-copy view into
   * the input buffer when the payload is 4-byte aligned and the host is little-endian, else a copy.
   * Use `copy: true` if the input buffer will be reused.
   */
  copy?: boolean;
}

const HOST_LE = new Uint8Array(Uint16Array.of(1).buffer)[0] === 1;
const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

function fail(error: DecodeError): DecodeResult {
  return { ok: false, error };
}

function asBytes(input: ArrayBufferLike | ArrayBufferView): Uint8Array {
  if (input instanceof Uint8Array) return input;
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  return new Uint8Array(input);
}

/** Decode one GLF1 message. Never throws; every size is checked before allocating. */
export function decode(input: ArrayBufferLike | ArrayBufferView, opts: DecodeOptions = {}): DecodeResult {
  const b = asBytes(input);
  const len = b.byteLength;
  if (len < HEADER_LEN) return fail({ kind: "short" });
  if (len > MAX_WS_MESSAGE) return fail({ kind: "too_large", n: len });
  if (b[0] !== MAGIC[0] || b[1] !== MAGIC[1] || b[2] !== MAGIC[2] || b[3] !== MAGIC[3]) {
    return fail({ kind: "magic" });
  }
  const dv = new DataView(b.buffer, b.byteOffset, len);
  const major = dv.getUint8(4);
  if (major !== VER_MAJOR) return fail({ kind: "version", major });
  const kindU8 = dv.getUint8(6);
  const kind = KIND_NAMES[kindU8];
  if (kind === undefined) return fail({ kind: "kind", value: kindU8 });
  const flags = dv.getUint8(7);
  const n = dv.getUint32(44, true);
  if (n > MAX_FRAME_VALUES) return fail({ kind: "too_large", n });
  const dataEnd = HEADER_LEN + 4 * n;
  if (len < dataEnd) return fail({ kind: "length_mismatch" });
  const hasTlvs = (flags & FLAG_TLVS) !== 0;
  if (!hasTlvs && len !== dataEnd) return fail({ kind: "length_mismatch" });

  let data: Float32Array;
  const absOff = b.byteOffset + HEADER_LEN;
  if (!opts.copy && HOST_LE && absOff % 4 === 0) {
    data = new Float32Array(b.buffer, absOff, n);
  } else {
    data = new Float32Array(n);
    for (let i = 0; i < n; i++) data[i] = dv.getFloat32(HEADER_LEN + 4 * i, true);
  }

  const frame: SpectrumFrame = {
    seq: dv.getBigUint64(12, true),
    t_ns: dv.getBigUint64(20, true),
    stream_id: dv.getUint16(8, true),
    kind,
    kind_u8: kindU8,
    f_start_hz: dv.getFloat64(28, true),
    f_step_hz: dv.getFloat64(36, true),
    data,
    complex_source: (flags & FLAG_COMPLEX) !== 0,
    fftshifted: (flags & FLAG_FFTSHIFTED) !== 0,
    band_edges_hz: null,
    overload: false,
    peak_hz_f64: null,
  };
  let statsJson: string | null = null;
  let seenOverload = false;

  let o = dataEnd;
  while (o < len) {
    if (len - o < 4) return fail({ kind: "bad_tlv" });
    const t = dv.getUint16(o, true);
    const tlen = dv.getUint16(o + 2, true);
    o += 4;
    if (len - o < tlen) return fail({ kind: "bad_tlv" });
    const bodyOff = o;
    o += tlen;
    switch (t) {
      case TLV_BAND_EDGES: {
        if (tlen % 8 !== 0 || frame.band_edges_hz !== null) return fail({ kind: "bad_tlv" });
        const edges = new Float64Array(tlen / 8);
        for (let i = 0; i < edges.length; i++) edges[i] = dv.getFloat64(bodyOff + 8 * i, true);
        frame.band_edges_hz = edges;
        break;
      }
      case TLV_STATS: {
        if (tlen > MAX_STATS_JSON || statsJson !== null) return fail({ kind: "bad_tlv" });
        try {
          statsJson = utf8.decode(b.subarray(bodyOff, bodyOff + tlen));
        } catch {
          return fail({ kind: "bad_tlv" });
        }
        break;
      }
      case TLV_OVERLOAD: {
        if (tlen !== 1 || seenOverload) return fail({ kind: "bad_tlv" });
        seenOverload = true;
        frame.overload = dv.getUint8(bodyOff) !== 0;
        break;
      }
      case TLV_PEAK_HZ_F64: {
        // Strict like the other known TLVs: Peaks only, one f64 per data pair, once.
        if (kindU8 !== FrameKind.Peaks || tlen !== 8 * Math.floor(n / 2) || frame.peak_hz_f64 !== null) {
          return fail({ kind: "bad_tlv" });
        }
        const hz = new Float64Array(tlen / 8);
        for (let i = 0; i < hz.length; i++) hz[i] = dv.getFloat64(bodyOff + 8 * i, true);
        frame.peak_hz_f64 = hz;
        break;
      }
      default:
        break; // unknown: skip (forward compatible)
    }
  }
  return { ok: true, frame, stats_json: statsJson };
}

/**
 * Frequency of peak `i` in a Peaks frame: the exact f64 from TLV 4 when present (wire v1.1),
 * else the f32 `hz` in `data` (v1.0 frames). `undefined` when `i` is out of range.
 * Mirrors `SpectrumFrame::peak_hz` in sa-core.
 */
export function peakHz(f: SpectrumFrame, i: number): number | undefined {
  const count = Math.floor(f.data.length / 2);
  if (i < 0 || i >= count) return undefined;
  const exact = f.peak_hz_f64;
  return exact !== null && exact.length === count ? exact[i] : f.data[2 * i];
}

/** Human-readable message for a DecodeError (same wording as the Rust `Display`). */
export function describeDecodeError(e: DecodeError): string {
  switch (e.kind) {
    case "short":
      return "message shorter than the 48-byte header";
    case "magic":
      return "bad magic (expected GLF1)";
    case "version":
      return `unsupported major version ${e.major}`;
    case "kind":
      return `unknown frame kind ${e.value}`;
    case "too_large":
      return `too large: ${e.n}`;
    case "length_mismatch":
      return "message length does not match the header";
    case "bad_tlv":
      return "malformed TLV";
  }
}

/**
 * Split the output of `WasmAnalyzer.push_real/push_iq` (`u32 LE length + frame bytes`, repeated)
 * into frame views (no copies). Throws RangeError on truncation or an oversized length.
 */
export function splitLengthPrefixed(input: ArrayBufferLike | ArrayBufferView): Uint8Array[] {
  const b = asBytes(input);
  const dv = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const out: Uint8Array[] = [];
  let o = 0;
  while (o < b.byteLength) {
    if (b.byteLength - o < 4) throw new RangeError("truncated length prefix");
    const n = dv.getUint32(o, true);
    o += 4;
    if (n > MAX_WS_MESSAGE) throw new RangeError(`frame length ${n} exceeds ${MAX_WS_MESSAGE}`);
    if (b.byteLength - o < n) throw new RangeError("truncated frame");
    out.push(b.subarray(o, o + n));
    o += n;
  }
  return out;
}
