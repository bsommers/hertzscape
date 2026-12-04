//! Deterministic demo signals run through `sa_dsp::Analyzer`, used by the golden tests, the
//! benchmark and the `showcase` example. Same inputs always give the same frames.

use sa_core::{
    AnalyzerConfig, Averaging, BandSpec, Block, Complex32, FrameKind, Samples, SourceInfo,
    SourceKind, SpectrumFrame,
};
use std::f64::consts::TAU;

/// xorshift64* noise in [-1, 1).
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d);
        (v >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }

    /// Approximately Gaussian (sum of four uniforms), unit variance.
    fn gauss(&mut self) -> f64 {
        (self.next() + self.next() + self.next() + self.next()) * 0.866
    }
}

/// Which audio test signal to synthesize.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSignal {
    /// Log sine sweep 80 Hz -> 16 kHz (repeating every 3 s) over a quiet multitone bed.
    Chirp,
    /// Multitone with slow AM and a pulsing bass line.
    Multitone,
}

/// Stateful mono 48 kHz generator (phase-continuous across blocks).
pub struct AudioGen {
    pub fs: f64,
    signal: AudioSignal,
    n: u64,
    chirp_phase: f64,
    noise: Noise,
}

impl AudioGen {
    pub fn new(signal: AudioSignal) -> Self {
        Self {
            fs: 48_000.0,
            signal,
            n: 0,
            chirp_phase: 0.0,
            noise: Noise(0x9e37_79b9_7f4a_7c15),
        }
    }

    pub fn block(&mut self, len: usize) -> Block {
        let start = self.n;
        let mut data = Vec::with_capacity(len);
        for _ in 0..len {
            let t = self.n as f64 / self.fs;
            let tone = |f: f64, a: f64| a * (TAU * f * t).sin();
            let s = match self.signal {
                AudioSignal::Chirp => {
                    let period = 3.0;
                    let u = (t / period).fract();
                    let f = 80.0 * (16_000.0f64 / 80.0).powf(u);
                    self.chirp_phase = (self.chirp_phase + TAU * f / self.fs) % TAU;
                    0.45 * self.chirp_phase.sin()
                        + tone(220.0, 0.02)
                        + tone(1_760.0, 0.01)
                        + tone(5_000.0, 0.004 * (1.0 + (TAU * 0.5 * t).sin()))
                }
                AudioSignal::Multitone => {
                    let am = |rate: f64, ph: f64| 0.5 + 0.5 * (TAU * rate * t + ph).sin();
                    let pulse = (-((t * 2.0).fract() * 9.0)).exp();
                    tone(110.0, 0.35 * pulse)
                        + tone(440.0, 0.12 * am(0.4, 0.0))
                        + tone(1_000.0, 0.10 * am(0.7, 1.0))
                        + tone(2_500.0, 0.05 * am(0.3, 2.0))
                        + tone(6_300.0, 0.03 * am(1.1, 0.5))
                        + tone(11_000.0, 0.015 * am(0.2, 3.0))
                }
            };
            data.push((s + 1e-3 * self.noise.next()) as f32);
            self.n += 1;
        }
        Block {
            seq: start / len.max(1) as u64,
            t0_ns: (start as f64 * 1e9 / self.fs) as u64,
            sample_rate: self.fs,
            center_hz: 0.0,
            samples: Samples::Real { channels: 1, data },
        }
    }
}

/// Analyzer config used by the demos: Hann, 50% overlap, light smoothing, 60 frames/s,
/// third-octave bands, scope samples.
pub fn audio_config(fft_size: u32) -> AnalyzerConfig {
    AnalyzerConfig {
        fft_size,
        overlap: 0.5,
        averaging: Averaging::Exponential { alpha: 0.6 },
        bands: Some(BandSpec::ThirdOctave),
        peaks: 0,
        output_rate_hz: 60.0,
        emit_time: true,
        emit_iq: false,
        ..AnalyzerConfig::default()
    }
}

fn source_info(fs: f64, complex: bool) -> SourceInfo {
    SourceInfo {
        id: "demo".into(),
        kind: SourceKind::Generator,
        sample_rate: fs,
        center_hz: if complex { 100e6 } else { 0.0 },
        channels: 1,
        complex,
        seekable: false,
        duration_s: None,
    }
}

/// Run `signal` through an analyzer until `rows` PowerDb frames came out; every frame kind is
/// returned in order with `stream_id` rewritten to `stream_id`.
pub fn audio_frames(
    signal: AudioSignal,
    cfg: AnalyzerConfig,
    rows: usize,
    stream_id: u16,
) -> Vec<SpectrumFrame> {
    let mut gen_ = AudioGen::new(signal);
    let mut an =
        sa_dsp::Analyzer::new(cfg, &source_info(gen_.fs, false)).expect("valid demo config");
    collect(rows, stream_id, || an.push(&gen_.block(400)))
}

/// QPSK baseband (8 samples/symbol, short moving-average pulse, light noise) at 1 MS/s with
/// IQ points emitted for the constellation.
pub fn qpsk_frames(rows: usize, stream_id: u16) -> Vec<SpectrumFrame> {
    let fs = 1.0e6;
    let cfg = AnalyzerConfig {
        fft_size: 1024,
        overlap: 0.5,
        averaging: Averaging::Exponential { alpha: 0.5 },
        bands: None,
        peaks: 0,
        output_rate_hz: 60.0,
        emit_time: false,
        emit_iq: true,
        ..AnalyzerConfig::default()
    };
    let mut an = sa_dsp::Analyzer::new(cfg, &source_info(fs, true)).expect("valid qpsk config");
    let mut noise = Noise(0x0123_4567_89ab_cdef);
    let mut sym = Noise(0xdead_beef_cafe_f00d);
    let sps = 8u64;
    let mut prev = Complex32::new(0.7, 0.7);
    let mut cur = prev;
    let mut n: u64 = 0;
    let mut seq = 0;
    collect(rows, stream_id, || {
        let len = 16_384;
        let mut v = Vec::with_capacity(len);
        for _ in 0..len {
            if n.is_multiple_of(sps) {
                let r = sym.next();
                let b0 = if r > 0.0 { 0.7 } else { -0.7 };
                let b1 = if (r * 7919.0).fract().abs() > 0.5 {
                    0.7
                } else {
                    -0.7
                };
                prev = cur;
                cur = Complex32::new(b0, b1);
            }
            // Raised-cosine transition over the first half of each symbol (visible trails).
            let p = (n % sps) as f32 / sps as f32;
            let w = if p < 0.5 {
                0.5 - 0.5 * (std::f32::consts::PI * p / 0.5).cos()
            } else {
                1.0
            };
            let z = prev + (cur - prev) * w;
            v.push(z + Complex32::new(0.045 * noise.gauss() as f32, 0.045 * noise.gauss() as f32));
            n += 1;
        }
        let b = Block {
            seq,
            t0_ns: ((n - len as u64) as f64 * 1e9 / fs) as u64,
            sample_rate: fs,
            center_hz: 100e6,
            samples: Samples::Complex(v),
        };
        seq += 1;
        an.push(&b)
    })
}

fn collect(
    rows: usize,
    stream_id: u16,
    mut step: impl FnMut() -> Vec<SpectrumFrame>,
) -> Vec<SpectrumFrame> {
    let mut out = Vec::new();
    let mut power = 0;
    // Hard bound so a misconfigured analyzer cannot loop forever.
    for _ in 0..rows.saturating_mul(64).max(64) {
        for mut f in step() {
            if f.kind == FrameKind::PowerDb {
                power += 1;
            }
            f.stream_id = stream_id;
            out.push(f);
        }
        if power >= rows {
            break;
        }
    }
    out
}

/// Split a frame list into ticks: each starts at a PowerDb frame and carries the frames that
/// follow it (bands, scope, IQ) until the next PowerDb.
pub fn ticks(frames: Vec<SpectrumFrame>) -> Vec<Vec<SpectrumFrame>> {
    let mut out: Vec<Vec<SpectrumFrame>> = Vec::new();
    for f in frames {
        if f.kind == FrameKind::PowerDb || out.is_empty() {
            out.push(Vec::new());
        }
        out.last_mut().expect("pushed above").push(f);
    }
    out
}
