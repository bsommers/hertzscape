//! D-11 parity fixtures: deterministic test signals run through [`AnalyzerCore`] natively.
//! `web/tests/parity.test.ts` regenerates the same signals in TypeScript, runs them through the
//! WASM build and compares PowerDb output (max abs diff <= 1e-3 dB).
//!
//! The signal recipe must stay identical to `genSignal` in `web/tests/parity.test.ts`:
//! every value is computed in f64 (tone sum in listed order, then noise) and cast to f32 once.
//! Native rustfft uses SIMD (AVX/NEON) while the wasm32 build runs the scalar FFT, so results
//! differ by FFT rounding (~1e-7 of the strongest bin). A noise floor ~35 dB below the tones keeps
//! every bin within ~75 dB of the frame peak, which holds that difference under 1e-3 dB.

use crate::{AnalyzerCore, split_length_prefixed};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PARITY_TOL_DB: f32 = 1e-3;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Tone {
    pub hz: f64,
    pub amp: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParityCase {
    pub name: String,
    pub sample_rate: f64,
    pub center_hz: f64,
    pub channels: u16,
    pub complex: bool,
    /// Per channel (one entry for complex). Complex tones are `amp * exp(j 2 pi hz t)`.
    pub tones: Vec<Vec<Tone>>,
    pub noise_amp: f64,
    pub seed: u32,
    /// Samples per channel in total.
    pub samples: usize,
    /// Samples per channel per push.
    pub chunk: usize,
    pub config: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParityFrame {
    pub stream_id: u16,
    /// Decimal strings, as in the frame fixtures.
    pub seq: String,
    pub t_ns: String,
    pub f_start_hz: f64,
    pub f_step_hz: f64,
    pub data: Vec<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ParityFixture {
    #[serde(rename = "$comment")]
    pub comment: String,
    pub case: ParityCase,
    /// Sum of all generated f32 input values (as f64), to check the TS generator matches.
    pub input_sum: f64,
    pub input_abs_sum: f64,
    pub frames: Vec<ParityFrame>,
}

fn cfg(fft: u32, window: &str, overlap: f32, averaging: Value) -> Value {
    serde_json::json!({
        "fft_size": fft,
        "window": window,
        "overlap": overlap,
        "averaging": averaging,
        "peaks": 0,
        "emit_time": false,
        "emit_iq": false,
        "output_rate_hz": 240.0,
    })
}

pub fn cases() -> Vec<ParityCase> {
    let t = |hz: f64, amp: f64| Tone { hz, amp };
    vec![
        ParityCase {
            name: "sine".into(),
            sample_rate: 48_000.0,
            center_hz: 0.0,
            channels: 1,
            complex: false,
            tones: vec![vec![t(1234.5, 0.5)]],
            noise_amp: 0.2,
            seed: 0x1234_5678,
            samples: 6000,
            chunk: 700,
            config: cfg(1024, "hann", 0.5, serde_json::json!({"mode": "none"})),
        },
        ParityCase {
            name: "two_tone".into(),
            sample_rate: 44_100.0,
            center_hz: 0.0,
            channels: 2,
            complex: false,
            tones: vec![vec![t(1000.0, 0.3), t(1100.7, 0.03)], vec![t(5000.3, 0.8)]],
            noise_amp: 0.2,
            seed: 0xdead_beef,
            samples: 8192,
            chunk: 1024,
            config: cfg(
                2048,
                "blackman_harris",
                0.75,
                serde_json::json!({"mode": "exponential", "alpha": 0.3}),
            ),
        },
        ParityCase {
            name: "iq".into(),
            sample_rate: 256_000.0,
            center_hz: 100e6,
            channels: 1,
            complex: true,
            tones: vec![vec![t(12_345.6, 0.6), t(-40_000.2, 0.05)]],
            noise_amp: 0.2,
            seed: 0x0bad_f00d,
            samples: 8192,
            chunk: 2000,
            config: cfg(1024, "hann", 0.5, serde_json::json!({"mode": "none"})),
        },
    ]
}

/// xorshift32 noise in [-amp, amp), exact in f64.
struct Noise {
    x: u32,
    amp: f64,
}

impl Noise {
    fn next(&mut self) -> f64 {
        let mut x = self.x;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.x = x;
        ((x >> 8) as f64 / 16_777_216.0 - 0.5) * 2.0 * self.amp
    }
}

/// Interleaved samples: real `[c0, c1, ..]` per frame, complex `[i, q]` per frame.
pub fn gen_signal(c: &ParityCase) -> Vec<f32> {
    let mut noise = Noise {
        x: c.seed,
        amp: c.noise_amp,
    };
    let two_pi = 2.0 * std::f64::consts::PI;
    let mut out = Vec::new();
    for n in 0..c.samples {
        if c.complex {
            let mut i = 0.0f64;
            let mut q = 0.0f64;
            for t in &c.tones[0] {
                let p = two_pi * t.hz * n as f64 / c.sample_rate;
                i += t.amp * p.cos();
                q += t.amp * p.sin();
            }
            i += noise.next();
            q += noise.next();
            out.push(i as f32);
            out.push(q as f32);
        } else {
            for ch in 0..c.channels as usize {
                let mut v = 0.0f64;
                for t in &c.tones[ch] {
                    v += t.amp * (two_pi * t.hz * n as f64 / c.sample_rate).sin();
                }
                v += noise.next();
                out.push(v as f32);
            }
        }
    }
    out
}

/// Runs a case through [`AnalyzerCore`] and returns the PowerDb frames.
pub fn run_case(c: &ParityCase) -> Result<ParityFixture, String> {
    let sig = gen_signal(c);
    let per = if c.complex { 2 } else { c.channels as usize };
    let mut a = AnalyzerCore::new(
        &c.config.to_string(),
        c.sample_rate,
        c.center_hz,
        c.channels,
        c.complex,
    )?;
    let mut frames = Vec::new();
    let mut start = 0usize;
    while start < c.samples {
        let end = (start + c.chunk).min(c.samples);
        let t0 = (start as f64 * 1e9 / c.sample_rate).round() as u64;
        let slice = &sig[start * per..end * per];
        let out = if c.complex {
            a.push_iq(slice, t0)?
        } else {
            a.push_real(slice, t0)?
        };
        for b in split_length_prefixed(&out)? {
            let f = sa_proto::decode(b).map_err(|e| e.to_string())?;
            if f.kind == sa_core::FrameKind::PowerDb {
                frames.push(ParityFrame {
                    stream_id: f.stream_id,
                    seq: f.seq.to_string(),
                    t_ns: f.t_ns.to_string(),
                    f_start_hz: f.f_start_hz,
                    f_step_hz: f.f_step_hz,
                    data: f.data,
                });
            }
        }
        start = end;
    }
    Ok(ParityFixture {
        comment: "GENERATED by `cargo run -p sa-wasm --bin gen-parity`; do not edit.".into(),
        case: c.clone(),
        input_sum: sig.iter().map(|x| *x as f64).sum(),
        input_abs_sum: sig.iter().map(|x| x.abs() as f64).sum(),
        frames,
    })
}

/// Max abs dB difference between two fixtures, or an error if their shape differs.
pub fn max_abs_diff(a: &ParityFixture, b: &ParityFixture) -> Result<f32, String> {
    if a.frames.len() != b.frames.len() {
        return Err(format!("{} vs {} frames", a.frames.len(), b.frames.len()));
    }
    let mut worst = 0f32;
    for (x, y) in a.frames.iter().zip(&b.frames) {
        if (x.stream_id, &x.seq, &x.t_ns, x.data.len())
            != (y.stream_id, &y.seq, &y.t_ns, y.data.len())
            || x.f_start_hz != y.f_start_hz
            || x.f_step_hz != y.f_step_hz
        {
            return Err(format!("frame header mismatch: seq {} vs {}", x.seq, y.seq));
        }
        for (p, q) in x.data.iter().zip(&y.data) {
            worst = worst.max((p - q).abs());
        }
    }
    Ok(worst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/parity")
    }

    #[test]
    fn d11_parity_fixtures_match_native() {
        for c in cases() {
            let path = fixture_dir().join(format!("{}.json", c.name));
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                panic!(
                    "{}: {e}; run `cargo run -p sa-wasm --bin gen-parity`",
                    path.display()
                )
            });
            let stored: ParityFixture = serde_json::from_str(&text).unwrap();
            let fresh = run_case(&c).unwrap();
            assert_eq!(stored.case, fresh.case, "{}: case drifted", c.name);
            assert!(!fresh.frames.is_empty(), "{}: no frames", c.name);
            let d = max_abs_diff(&stored, &fresh).unwrap();
            assert!(d <= PARITY_TOL_DB, "{}: max diff {d} dB", c.name);
        }
    }

    #[test]
    fn d11_frames_stay_well_conditioned() {
        // FFT rounding error scales with the strongest bin, so the SIMD-vs-scalar difference of
        // a bin grows as it sits further below the frame peak. Measured (x86_64 AVX vs wasm32):
        // noise_amp 1e-3 (bins 100+ dB down) gave max diffs of ~4e-2 dB; noise_amp 0.2 (every
        // bin within ~75 dB, the low end being deep noise nulls) gives ~2.6e-4 dB.
        for c in cases() {
            let fx = run_case(&c).unwrap();
            for f in &fx.frames {
                let max = f.data.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let min = f.data.iter().copied().fold(f32::INFINITY, f32::min);
                assert!(
                    max - min < 80.0,
                    "{} seq {}: range {} dB",
                    c.name,
                    f.seq,
                    max - min
                );
            }
        }
    }
}
