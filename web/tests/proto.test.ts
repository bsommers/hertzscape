// P-05: the TS decoder decodes the Rust-encoded golden frames to identical numbers.
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  HEADER_LEN,
  MAX_FRAME_VALUES,
  MAX_WS_MESSAGE,
  decode,
  describeDecodeError,
  splitLengthPrefixed,
  type DecodeError,
  type DecodeResult,
} from "../src/proto/decode";

const FRAMES = join(dirname(fileURLToPath(import.meta.url)), "../../tests/fixtures/frames");

interface Sidecar {
  file: string;
  byte_len: number;
  kind: string;
  kind_u8: number;
  seq: string;
  t_ns: string;
  stream_id: number;
  f_start_hz: number;
  f_step_hz: number;
  data: number[];
  complex_source: boolean;
  fftshifted: boolean;
  band_edges_hz: number[] | null;
  overload: boolean;
  peak_hz_f64: number[] | null;
  ver_minor: number;
  stats_json: string | null;
}

const fixtures = readdirSync(FRAMES)
  .filter((f) => f.endsWith(".glf"))
  .sort()
  .map((f) => {
    const bytes = new Uint8Array(readFileSync(join(FRAMES, f)));
    const side = JSON.parse(readFileSync(join(FRAMES, f.replace(/\.glf$/, ".json")), "utf8")) as Sidecar;
    return { name: f, bytes, side };
  });

function ok(r: DecodeResult) {
  if (!r.ok) throw new Error(`decode failed: ${describeDecodeError(r.error)}`);
  return r;
}
function err(r: DecodeResult): DecodeError {
  if (r.ok) throw new Error("expected a decode error");
  return r.error;
}
function golden(name: string): Uint8Array {
  const f = fixtures.find((x) => x.name === name);
  if (!f) throw new Error(`missing fixture ${name}`);
  return f.bytes.slice();
}
function setU32(b: Uint8Array, off: number, v: number) {
  new DataView(b.buffer, b.byteOffset, b.byteLength).setUint32(off, v, true);
}
function withTlvs(base: Uint8Array, tlvs: Uint8Array): Uint8Array {
  const out = new Uint8Array(base.length + tlvs.length);
  out.set(base);
  out.set(tlvs, base.length);
  out[7] = (out[7] ?? 0) | 0b100;
  return out;
}
function tlv(type: number, body: number[]): Uint8Array {
  const b = new Uint8Array(4 + body.length);
  const dv = new DataView(b.buffer);
  dv.setUint16(0, type, true);
  dv.setUint16(2, body.length, true);
  b.set(body, 4);
  return b;
}

describe("P-05 golden frames", () => {
  it("has every expected fixture", () => {
    expect(fixtures.map((f) => f.name)).toEqual(
      expect.arrayContaining([
        "bands_db.glf",
        "bands_db_edges.glf",
        "iq_points.glf",
        "peaks.glf",
        "peaks_f64.glf",
        "peaks_v1_0.glf",
        "power_db.glf",
        "time_samples.glf",
        "unknown_tlv.glf",
      ]),
    );
  });

  for (const { name, bytes, side } of fixtures) {
    for (const copy of [false, true]) {
      it(`p05_decodes_${name} (copy=${copy})`, () => {
        expect(bytes.length).toBe(side.byte_len);
        const { frame, stats_json } = ok(decode(bytes, { copy }));
        expect(frame.seq).toBe(BigInt(side.seq));
        expect(frame.t_ns).toBe(BigInt(side.t_ns));
        expect(frame.stream_id).toBe(side.stream_id);
        expect(frame.kind).toBe(side.kind);
        expect(frame.kind_u8).toBe(side.kind_u8);
        expect(Object.is(frame.f_start_hz, side.f_start_hz)).toBe(true);
        expect(Object.is(frame.f_step_hz, side.f_step_hz)).toBe(true);
        expect(frame.data).toBeInstanceOf(Float32Array);
        // Sidecar numbers are the f32 values printed exactly; compare after f32 rounding.
        expect(Array.from(frame.data)).toEqual(side.data.map(Math.fround));
        expect(frame.complex_source).toBe(side.complex_source);
        expect(frame.fftshifted).toBe(side.fftshifted);
        expect(frame.band_edges_hz === null ? null : Array.from(frame.band_edges_hz)).toEqual(
          side.band_edges_hz,
        );
        expect(frame.overload).toBe(side.overload);
        expect(frame.peak_hz_f64 === null ? null : Array.from(frame.peak_hz_f64)).toEqual(side.peak_hz_f64);
        expect(bytes[5]).toBe(side.ver_minor);
        expect(stats_json).toBe(side.stats_json);
      });
    }
  }

  it("copy=true detaches data from the input buffer", () => {
    const b = golden("power_db.glf");
    const view = ok(decode(b)).frame.data;
    const copy = ok(decode(b, { copy: true })).frame.data;
    expect(copy.buffer).not.toBe(b.buffer);
    expect(view.buffer).toBe(b.buffer); // aligned + LE host → zero-copy view
  });

  it("decodes from an unaligned offset (falls back to a copy)", () => {
    const b = golden("power_db.glf");
    const shifted = new Uint8Array(b.length + 1);
    shifted.set(b, 1);
    const r = ok(decode(shifted.subarray(1)));
    expect(Array.from(r.frame.data)).toEqual(Array.from(ok(decode(b)).frame.data));
  });

  it("accepts ArrayBuffer and DataView input", () => {
    const b = golden("peaks.glf");
    expect(ok(decode(b.buffer)).frame.kind).toBe("peaks");
    expect(ok(decode(new DataView(b.buffer))).frame.kind).toBe("peaks");
  });
});

describe("P-05 decode errors", () => {
  it("short", () => {
    expect(err(decode(new Uint8Array(0)))).toEqual({ kind: "short" });
    expect(err(decode(golden("power_db.glf").subarray(0, HEADER_LEN - 1)))).toEqual({ kind: "short" });
  });

  it("bad magic", () => {
    const b = golden("power_db.glf");
    b[3] = 0x32; // "GLF2"
    expect(err(decode(b))).toEqual({ kind: "magic" });
  });

  it("version 2 is rejected, higher minor is accepted", () => {
    const b = golden("power_db.glf");
    b[4] = 2;
    expect(err(decode(b))).toEqual({ kind: "version", major: 2 });
    const m = golden("power_db.glf");
    m[5] = 9;
    expect(decode(m).ok).toBe(true);
  });

  it("unknown kind", () => {
    for (const k of [0, 6, 255]) {
      const b = golden("power_db.glf");
      b[6] = k;
      expect(err(decode(b))).toEqual({ kind: "kind", value: k });
    }
  });

  it("n too large is rejected before allocating", () => {
    const b = golden("power_db.glf");
    setU32(b, 44, MAX_FRAME_VALUES + 1);
    expect(err(decode(b))).toEqual({ kind: "too_large", n: MAX_FRAME_VALUES + 1 });
    setU32(b, 44, 0xffff_ffff);
    expect(err(decode(b))).toEqual({ kind: "too_large", n: 0xffff_ffff });
  });

  it("whole message over 1 MiB is too_large", () => {
    const b = new Uint8Array(MAX_WS_MESSAGE + 1);
    b.set(golden("power_db.glf"));
    expect(err(decode(b))).toEqual({ kind: "too_large", n: MAX_WS_MESSAGE + 1 });
  });

  it("truncated payload and trailing bytes are length_mismatch", () => {
    const b = golden("power_db.glf");
    expect(err(decode(b.subarray(0, b.length - 1)))).toEqual({ kind: "length_mismatch" });
    const longer = new Uint8Array(b.length + 4);
    longer.set(b);
    expect(err(decode(longer))).toEqual({ kind: "length_mismatch" });
    // n claims MAX_FRAME_VALUES but the message is tiny
    setU32(b, 44, MAX_FRAME_VALUES);
    expect(err(decode(b))).toEqual({ kind: "length_mismatch" });
  });

  it("bad TLVs", () => {
    const base = golden("bands_db.glf");
    const bad = (t: Uint8Array) => err(decode(withTlvs(base, t)));
    expect(bad(Uint8Array.of(1, 0))).toEqual({ kind: "bad_tlv" }); // truncated TLV header
    expect(bad(Uint8Array.of(9, 0, 8, 0, 1))).toEqual({ kind: "bad_tlv" }); // body past end
    expect(bad(tlv(1, [0, 0, 0, 0]))).toEqual({ kind: "bad_tlv" }); // edges not multiple of 8
    expect(bad(tlv(3, [1, 1]))).toEqual({ kind: "bad_tlv" }); // overload len != 1
    expect(bad(new Uint8Array([...tlv(3, [1]), ...tlv(3, [0])]))).toEqual({ kind: "bad_tlv" }); // repeated
    expect(bad(new Uint8Array([...tlv(1, []), ...tlv(1, [])]))).toEqual({ kind: "bad_tlv" });
    expect(bad(tlv(2, [0xff, 0xfe]))).toEqual({ kind: "bad_tlv" }); // invalid UTF-8
    expect(bad(tlv(2, new Array<number>(4097).fill(0x20)))).toEqual({ kind: "bad_tlv" }); // > 4 KiB
    expect(bad(new Uint8Array([...tlv(2, [0x7b, 0x7d]), ...tlv(2, [0x7b, 0x7d])]))).toEqual({
      kind: "bad_tlv",
    });
  });

  it("valid TLVs: unknown skipped, BOM kept, empty edges, overload zero", () => {
    const base = golden("bands_db.glf");
    const r = ok(
      decode(
        withTlvs(
          base,
          new Uint8Array([
            ...tlv(77, [1, 2, 3]),
            ...tlv(2, [0xef, 0xbb, 0xbf, 0x7b, 0x7d]),
            ...tlv(1, []),
            ...tlv(3, [0]),
          ]),
        ),
      ),
    );
    expect(r.stats_json).toBe("﻿{}");
    expect(Array.from(r.frame.band_edges_hz ?? [9])).toEqual([]);
    expect(r.frame.overload).toBe(false);
  });

  it("describes every error kind", () => {
    const all: DecodeError[] = [
      { kind: "short" },
      { kind: "magic" },
      { kind: "version", major: 2 },
      { kind: "kind", value: 9 },
      { kind: "too_large", n: 5 },
      { kind: "length_mismatch" },
      { kind: "bad_tlv" },
    ];
    for (const e of all) expect(describeDecodeError(e).length).toBeGreaterThan(0);
  });
});

describe("splitLengthPrefixed", () => {
  it("splits concatenated frames and round-trips through decode", () => {
    const parts = fixtures.map((f) => f.bytes);
    const total = parts.reduce((n, p) => n + 4 + p.length, 0);
    const buf = new Uint8Array(total);
    const dv = new DataView(buf.buffer);
    let o = 0;
    for (const p of parts) {
      dv.setUint32(o, p.length, true);
      buf.set(p, o + 4);
      o += 4 + p.length;
    }
    const split = splitLengthPrefixed(buf);
    expect(split.map((s) => s.length)).toEqual(parts.map((p) => p.length));
    for (const s of split) expect(decode(s).ok).toBe(true);
  });

  it("empty input and zero-length frames", () => {
    expect(splitLengthPrefixed(new Uint8Array(0))).toEqual([]);
    expect(splitLengthPrefixed(Uint8Array.of(0, 0, 0, 0)).map((s) => s.length)).toEqual([0]);
  });

  it("rejects truncation and oversized lengths", () => {
    expect(() => splitLengthPrefixed(Uint8Array.of(1, 0))).toThrow(RangeError);
    expect(() => splitLengthPrefixed(Uint8Array.of(4, 0, 0, 0, 1))).toThrow(RangeError);
    expect(() => splitLengthPrefixed(Uint8Array.of(0xff, 0xff, 0xff, 0xff))).toThrow(/exceeds/);
  });
});
