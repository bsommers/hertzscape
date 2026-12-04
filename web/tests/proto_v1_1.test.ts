// PR-02 / PR-03 (web): wire v1.1 TLV 4 (exact f64 peak frequencies) in the TS decoder.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { TLV_PEAK_HZ_F64, VER_MINOR, decode, peakHz, type DecodeResult } from "../src/proto/decode";
import { GridlineStore } from "../src/data/store";
import { decode as decodeV10 } from "./support/decode_v1_0";

const FRAMES = join(dirname(fileURLToPath(import.meta.url)), "../../tests/fixtures/frames");
const glf = (name: string) => new Uint8Array(readFileSync(join(FRAMES, name)));
/** Same values as `sa_proto::fixtures::PEAKS_F64_HZ`. */
const PEAKS_F64_HZ = [100_000_001.5, 433_920_000.25, 1_575_420_000.125];

function ok(r: DecodeResult) {
  if (!r.ok) throw new Error(`decode failed: ${JSON.stringify(r.error)}`);
  return r.frame;
}
function withTlv(base: Uint8Array, type: number, body: Uint8Array): Uint8Array {
  const out = new Uint8Array(base.length + 4 + body.length);
  out.set(base);
  const dv = new DataView(out.buffer);
  dv.setUint16(base.length, type, true);
  dv.setUint16(base.length + 2, body.length, true);
  out.set(body, base.length + 4);
  out[7] = (out[7] ?? 0) | 0b100;
  return out;
}
const f64s = (v: number[]) => new Uint8Array(Float64Array.from(v).buffer);

describe("PR-02 pinned v1.0 TS decoder on v1.1 frames", () => {
  it("pr02_v1_0_decoder_decodes_v1_1_frames", () => {
    expect(VER_MINOR).toBe(1);
    for (const name of ["peaks_f64.glf", "peaks.glf", "unknown_tlv.glf", "bands_db_edges.glf"]) {
      const b = glf(name);
      expect(b[5]).toBe(1);
      const old = decodeV10(b);
      if (!old.ok) throw new Error(`${name}: ${JSON.stringify(old.error)}`);
      expect(Array.from(old.frame.data)).toEqual(Array.from(ok(decode(b)).data));
    }
    const old = decodeV10(glf("peaks_f64.glf"));
    if (!old.ok) throw new Error("decode");
    PEAKS_F64_HZ.forEach((h, i) => expect(old.frame.data[2 * i]).toBe(Math.fround(h)));
  });
});

describe("PR-03 v1.1 TS decoder", () => {
  it("pr03_prefers_tlv4_when_present", () => {
    const f = ok(decode(glf("peaks_f64.glf")));
    expect(Array.from(f.peak_hz_f64 ?? [])).toEqual(PEAKS_F64_HZ);
    PEAKS_F64_HZ.forEach((h, i) => {
      expect(peakHz(f, i)).toBe(h);
      expect(f.data[2 * i]).not.toBe(h); // fixture is not f32-exact
    });
    expect(peakHz(f, 3)).toBeUndefined();
  });

  it("pr03_v1_0_frame_falls_back_to_f32", () => {
    const b = glf("peaks_v1_0.glf");
    expect(b[5]).toBe(0);
    const f = ok(decode(b));
    expect(f.peak_hz_f64).toBeNull();
    PEAKS_F64_HZ.forEach((h, i) => expect(peakHz(f, i)).toBe(Math.fround(h)));
  });

  it("pr03_store_peak_readout_prefers_tlv4", () => {
    const store = new GridlineStore();
    store.ingest(ok(decode(glf("peaks_f64.glf"))));
    expect(store.stream(2)!.peaks.map((p) => p.hz)).toEqual(PEAKS_F64_HZ);
    const old = new GridlineStore();
    old.ingest(ok(decode(glf("peaks_v1_0.glf"))));
    expect(old.stream(2)!.peaks.map((p) => p.hz)).toEqual(PEAKS_F64_HZ.map(Math.fround));
  });

  it("pr03_malformed_tlv4_is_bad_tlv", () => {
    const base = glf("peaks_v1_0.glf"); // 3 pairs, no TLVs
    expect(ok(decode(withTlv(base, TLV_PEAK_HZ_F64, f64s([1, 2, 3])))).peak_hz_f64).toEqual(
      Float64Array.from([1, 2, 3]),
    );
    const bad = [
      withTlv(base, TLV_PEAK_HZ_F64, f64s([1, 2])), // wrong count
      withTlv(base, TLV_PEAK_HZ_F64, f64s([1, 2, 3]).subarray(0, 23)), // not a multiple of 8
      withTlv(withTlv(base, TLV_PEAK_HZ_F64, f64s([1, 2, 3])), TLV_PEAK_HZ_F64, f64s([1, 2, 3])), // twice
    ];
    const power = base.slice();
    power[6] = 1; // PowerDb
    bad.push(withTlv(power, TLV_PEAK_HZ_F64, f64s([1, 2, 3])));
    for (const b of bad) expect(decode(b)).toEqual({ ok: false, error: { kind: "bad_tlv" } });
    // The pinned v1.0 decoder skips all of them (unknown TLV).
    for (const b of bad) expect(decodeV10(b).ok).toBe(true);
  });
});
