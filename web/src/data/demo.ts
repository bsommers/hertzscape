// Built-in demo signals (spec §Inputs "Synthetic"): the page is alive with no server and no mic.
// Everything is a pure function of the seed and the sample index, so `?deterministic=1` runs are
// bit-stable.

/** mulberry32: small, fast, seedable PRNG returning [0, 1). */
export function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const TAU = Math.PI * 2;

/**
 * Audio demo @ fs: a log chirp sweeping 150 Hz → 9 kHz and back (8 s period), a harmonic
 * multitone (A4 + overtones, a 3 kHz tone with slow AM), a kick + noise burst every 0.75 s
 * (transients pulse the grid) and a low white-noise floor.
 */
export class DemoAudio {
  readonly fs: number;
  private n = 0;
  private chirpPhase = 0;
  private rnd: () => number;

  constructor(fs = 48_000, seed = 1) {
    this.fs = fs;
    this.rnd = mulberry32(seed);
  }

  /** Chirp instantaneous frequency at time t (s). */
  static chirpHz(t: number): number {
    const period = 8;
    const p = (t % period) / period;
    const tri = p < 0.5 ? p * 2 : 2 - p * 2;
    return 150 * Math.pow(9000 / 150, tri);
  }

  fill(out: Float32Array): void {
    const fs = this.fs;
    for (let i = 0; i < out.length; i++) {
      const t = this.n / fs;
      const f = DemoAudio.chirpHz(t);
      this.chirpPhase += (TAU * f) / fs;
      if (this.chirpPhase > TAU) this.chirpPhase -= TAU;
      let s = 0.22 * Math.sin(this.chirpPhase);
      s += 0.1 * Math.sin(TAU * 440 * t);
      s += 0.045 * Math.sin(TAU * 880 * t + 0.3);
      s += 0.025 * Math.sin(TAU * 1320 * t + 1.1);
      s += 0.012 * Math.sin(TAU * 2200 * t + 0.7);
      s += 0.07 * (0.5 + 0.5 * Math.sin(TAU * 0.35 * t)) * Math.sin(TAU * 3000 * t);
      s += 0.018 * Math.sin(TAU * 6500 * t + 2 * Math.sin(TAU * 5 * t));
      s += 0.01 * Math.sin(TAU * 12_000 * t);
      // Kick: decaying 55 Hz thump + broadband click every 0.75 s.
      const beat = t % 0.75;
      const env = Math.exp(-beat * 18);
      s += 0.35 * env * Math.sin(TAU * (55 + 90 * Math.exp(-beat * 40)) * beat);
      s += 0.12 * Math.exp(-beat * 70) * (this.rnd() * 2 - 1);
      s += 0.004 * (this.rnd() * 2 - 1);
      out[i] = s;
      this.n++;
    }
  }
}

/**
 * Complex IQ demo @ fs (default 250 kS/s around 433.92 MHz): a 16-QAM carrier at baseband
 * (16 samples / symbol with short transitions) for the constellation, two CW carriers, a slow
 * FM sweep and a noise floor. `fill` writes interleaved [i, q].
 */
export class DemoIq {
  readonly fs: number;
  readonly centerHz: number;
  private n = 0;
  private rnd: () => number;
  private symI = 0.5;
  private symQ = 0.5;
  private prevI = 0.5;
  private prevQ = 0.5;
  private fmPhase = 0;

  constructor(fs = 250_000, centerHz = 433.92e6, seed = 7) {
    this.fs = fs;
    this.centerHz = centerHz;
    this.rnd = mulberry32(seed);
  }

  fill(out: Float32Array): void {
    const fs = this.fs;
    const sps = 16;
    const levels = [-0.75, -0.25, 0.25, 0.75];
    for (let k = 0; k + 1 < out.length; k += 2) {
      const pos = this.n % sps;
      if (pos === 0) {
        this.prevI = this.symI;
        this.prevQ = this.symQ;
        this.symI = levels[Math.floor(this.rnd() * 4)]!;
        this.symQ = levels[Math.floor(this.rnd() * 4)]!;
      }
      const w = Math.min(pos / 3, 1);
      const ease = w * w * (3 - 2 * w);
      let i = this.prevI + (this.symI - this.prevI) * ease;
      let q = this.prevQ + (this.symQ - this.prevQ) * ease;
      i *= 0.62;
      q *= 0.62;
      const t = this.n / fs;
      // CW carriers at +62.5 kHz and -85 kHz.
      i += 0.05 * Math.cos(TAU * 62_500 * t);
      q += 0.05 * Math.sin(TAU * 62_500 * t);
      i += 0.03 * Math.cos(TAU * -85_000 * t);
      q += 0.03 * Math.sin(TAU * -85_000 * t);
      // FM sweep between -110 kHz and -40 kHz.
      const fm = -75_000 + 35_000 * Math.sin(TAU * 0.2 * t);
      this.fmPhase += (TAU * fm) / fs;
      i += 0.04 * Math.cos(this.fmPhase);
      q += 0.04 * Math.sin(this.fmPhase);
      i += 0.012 * (this.rnd() * 2 - 1);
      q += 0.012 * (this.rnd() * 2 - 1);
      out[k] = i;
      out[k + 1] = q;
      this.n++;
    }
  }
}
