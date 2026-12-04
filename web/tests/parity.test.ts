// D-11: the WASM build of sa-dsp (via crates/sa-wasm) matches native sa-dsp.
// Expected output: tests/fixtures/parity/*.json, written by `cargo run -p sa-wasm --bin gen-parity`
// (native rustfft, SIMD). Here the same signals are regenerated in TS, pushed through the wasm
// WasmAnalyzer (scalar rustfft), decoded with src/proto/decode.ts and compared: max |diff| <= 1e-3 dB.
// Build the wasm first with `scripts/build_wasm.sh`; without it this suite is skipped with a message.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { beforeAll, describe, expect, it } from "vitest";
import { decode, splitLengthPrefixed } from "../src/proto/decode";

const HERE = dirname(fileURLToPath(import.meta.url));
const PARITY_DIR = join(HERE, "../../tests/fixtures/parity");
const PKG_DIR = join(HERE, "../src/wasm/pkg");
const PKG_JS = join(PKG_DIR, "sa_wasm.js");
const PKG_WASM = join(PKG_DIR, "sa_wasm_bg.wasm");
const TOL_DB = 1e-3;

interface Tone {
  hz: number;
  amp: number;
}
interface ParityCase {
  name: string;
  sample_rate: number;
  center_hz: number;
  channels: number;
  complex: boolean;
  tones: Tone[][];
  noise_amp: number;
  seed: number;
  samples: number;
  chunk: number;
  config: Record<string, unknown>;
}
interface ParityFrame {
  stream_id: number;
  seq: string;
  t_ns: string;
  f_start_hz: number;
  f_step_hz: number;
  data: number[];
}
interface ParityFixture {
  case: ParityCase;
  input_sum: number;
  input_abs_sum: number;
  frames: ParityFrame[];
}

/** Subset of the wasm-bindgen API (src/wasm/pkg/sa_wasm.d.ts), typed locally so typecheck
 *  works before the wasm is built. */
interface WasmAnalyzerApi {
  push_real(samples: Float32Array, t0_ns: bigint): Uint8Array;
  push_iq(iq: Float32Array, t0_ns: bigint): Uint8Array;
  reconfigure(config_json: string): void;
  stats_json(): string;
  free(): void;
}
interface WasmModule {
  initSync(opts: { module: BufferSource }): unknown;
  WasmAnalyzer: new (
    config_json: string,
    sample_rate: number,
    center_hz: number,
    channels: number,
    complex: boolean,
  ) => WasmAnalyzerApi;
}

/** Same recipe as `gen_signal` in crates/sa-wasm/src/parity.rs: f64 math, one cast to f32. */
function genSignal(c: ParityCase): Float32Array {
  let x = c.seed >>> 0;
  const noise = () => {
    x ^= x << 13;
    x >>>= 0;
    x ^= x >>> 17;
    x ^= x << 5;
    x >>>= 0;
    return ((x >>> 8) / 16_777_216 - 0.5) * 2 * c.noise_amp;
  };
  const twoPi = 2 * Math.PI;
  const per = c.complex ? 2 : c.channels;
  const out = new Float32Array(c.samples * per);
  let k = 0;
  for (let n = 0; n < c.samples; n++) {
    if (c.complex) {
      let i = 0;
      let q = 0;
      for (const t of c.tones[0] ?? []) {
        const p = (twoPi * t.hz * n) / c.sample_rate;
        i += t.amp * Math.cos(p);
        q += t.amp * Math.sin(p);
      }
      i += noise();
      q += noise();
      out[k++] = i;
      out[k++] = q;
    } else {
      for (let ch = 0; ch < c.channels; ch++) {
        let v = 0;
        for (const t of c.tones[ch] ?? []) v += t.amp * Math.sin((twoPi * t.hz * n) / c.sample_rate);
        v += noise();
        out[k++] = v;
      }
    }
  }
  return out;
}

function runWasm(mod: WasmModule, c: ParityCase, sig: Float32Array): ParityFrame[] {
  const a = new mod.WasmAnalyzer(JSON.stringify(c.config), c.sample_rate, c.center_hz, c.channels, c.complex);
  const per = c.complex ? 2 : c.channels;
  const frames: ParityFrame[] = [];
  try {
    for (let start = 0; start < c.samples; start += c.chunk) {
      const end = Math.min(start + c.chunk, c.samples);
      const t0 = BigInt(Math.round((start * 1e9) / c.sample_rate));
      const slice = sig.subarray(start * per, end * per);
      const out = c.complex ? a.push_iq(slice, t0) : a.push_real(slice, t0);
      for (const b of splitLengthPrefixed(out)) {
        const r = decode(b, { copy: true });
        if (!r.ok) throw new Error(`wasm emitted an undecodable frame: ${r.error.kind}`);
        if (r.frame.kind !== "power_db") continue;
        frames.push({
          stream_id: r.frame.stream_id,
          seq: r.frame.seq.toString(),
          t_ns: r.frame.t_ns.toString(),
          f_start_hz: r.frame.f_start_hz,
          f_step_hz: r.frame.f_step_hz,
          data: Array.from(r.frame.data),
        });
      }
    }
  } finally {
    a.free();
  }
  return frames;
}

const fixtures: ParityFixture[] = existsSync(PARITY_DIR)
  ? readdirSync(PARITY_DIR)
      .filter((f) => f.endsWith(".json"))
      .sort()
      .map((f) => JSON.parse(readFileSync(join(PARITY_DIR, f), "utf8")) as ParityFixture)
  : [];

const wasmBuilt = existsSync(PKG_JS) && existsSync(PKG_WASM);
if (!wasmBuilt) {
  console.warn(`D-11 parity SKIPPED: wasm build not found at ${PKG_DIR}; run scripts/build_wasm.sh`);
}

describe("D-11 signal generator matches Rust", () => {
  it("has the sine, two_tone and iq fixtures", () => {
    expect(fixtures.map((f) => f.case.name).sort()).toEqual(["iq", "sine", "two_tone"]);
  });
  it.each(fixtures.map((f) => [f.case.name, f] as const))("%s input checksum", (_n, fx) => {
    const sig = genSignal(fx.case);
    let sum = 0;
    let abs = 0;
    for (const v of sig) {
      sum += v;
      abs += Math.abs(v);
    }
    expect(Math.abs(abs - fx.input_abs_sum)).toBeLessThan(1e-6 * fx.input_abs_sum);
    expect(Math.abs(sum - fx.input_sum)).toBeLessThan(1e-6 * fx.input_abs_sum);
  });
});

describe.skipIf(!wasmBuilt)("D-11 wasm vs native parity", () => {
  let mod: WasmModule;
  beforeAll(async () => {
    mod = (await import(/* @vite-ignore */ pathToFileURL(PKG_JS).href)) as WasmModule;
    mod.initSync({ module: readFileSync(PKG_WASM) });
  });

  it.each(fixtures.map((f) => [f.case.name, f] as const))(
    "d11_parity_%s max abs diff <= 1e-3 dB",
    (_n, fx) => {
      const got = runWasm(mod, fx.case, genSignal(fx.case));
      expect(got.length).toBe(fx.frames.length);
      expect(got.length).toBeGreaterThan(0);
      let worst = 0;
      got.forEach((g, i) => {
        const e = fx.frames[i]!;
        expect([g.stream_id, g.seq, g.t_ns, g.f_start_hz, g.f_step_hz, g.data.length]).toEqual([
          e.stream_id,
          e.seq,
          e.t_ns,
          e.f_start_hz,
          e.f_step_hz,
          e.data.length,
        ]);
        g.data.forEach((v, j) => {
          worst = Math.max(worst, Math.abs(v - e.data[j]!));
        });
      });
      console.info(`D-11 ${fx.case.name}: ${got.length} frames, max |diff| = ${worst.toExponential(3)} dB`);
      expect(worst).toBeLessThanOrEqual(TOL_DB);
    },
  );

  it("errors surface as exceptions with the Rust message", () => {
    expect(() => new mod.WasmAnalyzer('{"fft_size":100}', 48000, 0, 1, false)).toThrow(/fft_size/);
    const a = new mod.WasmAnalyzer("{}", 48000, 0, 2, false);
    try {
      expect(() => a.push_real(new Float32Array(3), 0n)).toThrow(/multiple of 2 channels/);
      expect(() => a.push_iq(new Float32Array(4), 0n)).toThrow(/push_real/);
      expect(() => a.reconfigure("{")).toThrow(/JSON/);
      a.reconfigure('{"fft_size":256}');
      expect(JSON.parse(a.stats_json())).toEqual({ frames_out: 0, sanitized_samples: 0, dropped_blocks: 0 });
    } finally {
      a.free();
    }
  });
});
