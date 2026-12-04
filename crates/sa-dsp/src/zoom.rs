//! Zoom FFT front end (T14): NCO mix → multistage polyphase FIR decimation.
//!
//! Signal path per stream: `x[n]` (real or IQ) is multiplied by `e^{-j·2π·f_off·n/fs}` from a
//! u64 fixed-point NCO, then decimated by `D' = m · 2^k` through `k` decimate-by-2 FIR stages
//! followed by one decimate-by-`m` FIR stage (`m ≤ 64`). The analyzer then runs its normal
//! complex FFT on the decimated stream at `fs / D'`.
//!
//! Why multistage polyphase FIR rather than CIC + compensation FIR:
//! * CIC integrators must run in wrapping integer arithmetic (floating-point integrators drift
//!   without bound). Hertzscape's real "data" sources carry raw, unbounded units, so a fixed
//!   integer scale either clips them or needs > 128-bit registers at the decimations we allow
//!   (`limits::MAX_ZOOM_DECIMATION` = 2^24, i.e. `N·log2(R)` ≈ 96 bits of growth for N = 4).
//! * Floating-point FIR stages have no word growth, need no droop compensation, and the
//!   polyphase form only computes kept outputs, so the cost per input sample is bounded:
//!   the early /2 stages have wide transition bands (≈ 12 taps → 6 MACs per input sample) and
//!   the sharp final stage costs `taps / m` ≈ 50 MACs per *its* input sample, which runs at
//!   `fs / 2^k`. Measured (`cargo bench -p sa-dsp --bench fft -- zoom`, one x86-64 core,
//!   release, includes the FFT): 2.4 MS/s IQ at span 200 kHz (/12) runs at ~25 M input
//!   samples/s, span 10 kHz (/240) ~38 MS/s, span 1 kHz (/2368) ~72 MS/s: 10–30× real time.
//!
//! `D'` equals `floor(fs / span)` whenever that is ≤ 64 or of the form `m · 2^k` with
//! 32 < m ≤ 64; otherwise it is rounded down to that form (at most 3 % smaller), so the
//! decimated band `fs / D'` is never narrower than the requested span.
//!
//! Every stage is a Kaiser-windowed sinc designed for [`STOPBAND_DB`] of attenuation. The final
//! stage passes `±0.4·fs_out` and stops at `±0.5·fs_out`, so anything that can alias into the
//! displayed band `±0.5·fs_out` is ≥ 70 dB down (Z-03); the outer 10 % on each side of the
//! display is the filter's transition band. Each /2 stage passes `±0.5·fs_out` and stops at
//! `stage_out_rate − 0.5·fs_out`, so its aliases only land where later stages already reject.

use num_complex::{Complex32, Complex64};
use std::f64::consts::TAU;
use std::sync::Arc;

/// Design stopband attenuation of every decimation stage (dB). Z-03 requires ≥ 70 dB.
pub const STOPBAND_DB: f64 = 85.0;
/// Largest factor handled by the final (sharp) stage.
pub const MAX_FINAL_FACTOR: usize = 64;
/// Final-stage passband edge as a fraction of the decimated rate (flat display region ±40 %).
pub const PASSBAND_FRACTION: f64 = 0.4;
/// The mixer re-derives its rotator from the exact u64 phase this often (samples).
const RESEED_EVERY: u32 = 256;

const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;

/// Numerically controlled oscillator with a u64 fixed-point phase (1 LSB = 2π / 2^64 rad).
///
/// Phase accumulation is exact modular integer arithmetic, so there is no drift no matter how
/// long it runs; the only error is the frequency quantization of `inc` (≤ 2^-65 cycles per
/// sample, i.e. ≤ 1.7e-10 rad after 1e9 samples). Z-02 checks this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nco {
    phase: u64,
    inc: u64,
}

impl Nco {
    /// NCO at `freq_hz` (may be negative) for sample rate `fs`. Non-finite inputs give 0 Hz.
    pub fn new(freq_hz: f64, fs: f64) -> Self {
        Self {
            phase: 0,
            inc: phase_increment(freq_hz, fs),
        }
    }

    /// Phase increment per sample, in 2^-64 cycles.
    pub fn increment(&self) -> u64 {
        self.inc
    }

    /// Current phase in 2^-64 cycles.
    pub fn phase(&self) -> u64 {
        self.phase
    }

    /// Current phase in radians, in [0, 2π).
    pub fn phase_rad(&self) -> f64 {
        self.phase as f64 / TWO_POW_64 * TAU
    }

    /// Advances one sample; returns the phase before the step.
    #[inline]
    pub fn step(&mut self) -> u64 {
        let p = self.phase;
        self.phase = self.phase.wrapping_add(self.inc);
        p
    }

    /// Advances `n` samples at once (identical to calling `step` `n` times).
    pub fn advance(&mut self, n: u64) {
        self.phase = self.phase.wrapping_add(self.inc.wrapping_mul(n));
    }
}

/// `round(frac(freq / fs) · 2^64)` with ~100 bits of intermediate precision: the f64 quotient
/// plus an FMA-exact remainder term, so the increment is correct to the last u64 bit.
fn phase_increment(freq_hz: f64, fs: f64) -> u64 {
    if !(freq_hz.is_finite() && fs.is_finite() && fs > 0.0) {
        return 0;
    }
    let neg = freq_hz < 0.0;
    let f = freq_hz.abs() % fs; // exact
    let q = f / fs;
    let r = f64::mul_add(-q, fs, f) / fs; // f/fs - q, to ~2^-53 relative
    let hi = q * TWO_POW_64; // exact power-of-two scale; < 2^64
    let hi_int = hi.floor();
    let lo = (hi - hi_int) + r * TWO_POW_64;
    let inc = (hi_int as u128 as i128 + lo.round() as i128) as u64; // wraps mod 2^64
    if neg { inc.wrapping_neg() } else { inc }
}

/// Complex mixer driven by an [`Nco`]: `y = gain · x · e^{-jφ}`. A complex64 rotator is
/// stepped per sample and re-derived from the exact NCO phase every [`RESEED_EVERY`] samples,
/// so the rotator's rounding never accumulates.
#[derive(Clone, Debug)]
pub struct Mixer {
    nco: Nco,
    rot: Complex64,
    step_rot: Complex64,
    count: u32,
    gain: f64,
}

impl Mixer {
    pub fn new(freq_hz: f64, fs: f64, gain: f64) -> Self {
        let nco = Nco::new(freq_hz, fs);
        let w = -(nco.increment() as f64 / TWO_POW_64 * TAU);
        Self {
            nco,
            rot: Complex64::new(1.0, 0.0),
            step_rot: Complex64::from_polar(1.0, w),
            count: 0,
            gain,
        }
    }

    pub fn nco(&self) -> &Nco {
        &self.nco
    }

    #[inline]
    pub fn mix(&mut self, x: Complex32) -> Complex32 {
        if self.count == 0 {
            self.rot = Complex64::from_polar(self.gain, -self.nco.phase_rad());
        }
        self.count = (self.count + 1) % RESEED_EVERY;
        let y = Complex64::new(f64::from(x.re), f64::from(x.im)) * self.rot;
        self.rot *= self.step_rot;
        self.nco.step();
        Complex32::new(y.re as f32, y.im as f32)
    }
}

/// Kaiser-windowed-sinc lowpass, odd length, unity DC gain. Edges are fractions of the input
/// rate (0..0.5). Length from Kaiser's estimate for `atten_db` across the transition band.
pub fn design_lowpass(pass: f64, stop: f64, atten_db: f64) -> Vec<f32> {
    let dw = (stop - pass).max(1e-6);
    let len = (((atten_db - 7.95) / (14.36 * dw)).ceil() as usize + 1) | 1;
    let beta = if atten_db > 50.0 {
        0.1102 * (atten_db - 8.7)
    } else {
        0.5842 * (atten_db - 21.0).max(0.0).powf(0.4) + 0.07886 * (atten_db - 21.0).max(0.0)
    };
    let fc = 0.5 * (pass + stop);
    let mid = (len / 2) as f64;
    let i0b = crate::bessel_i0(beta);
    let h: Vec<f64> = (0..len)
        .map(|i| {
            let t = i as f64 - mid;
            let sinc = if t == 0.0 {
                2.0 * fc
            } else {
                (TAU * fc * t).sin() / (std::f64::consts::PI * t)
            };
            let r = t / mid.max(1.0);
            let w = crate::bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / i0b;
            sinc * w
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter().map(|x| (x / sum) as f32).collect()
}

/// Polyphase decimating FIR: keeps the last `L` inputs in a doubled ring (so the window is
/// always contiguous) and evaluates the dot product only for kept outputs.
#[derive(Clone, Debug)]
pub struct FirDecimator {
    taps: Arc<[f32]>,
    factor: usize,
    buf: Vec<Complex32>,
    pos: usize,
    phase: usize,
}

impl FirDecimator {
    pub fn new(taps: Arc<[f32]>, factor: usize) -> Self {
        let l = taps.len().max(1);
        Self {
            taps,
            factor: factor.max(1),
            buf: vec![Complex32::new(0.0, 0.0); 2 * l],
            pos: 0,
            phase: 0,
        }
    }

    #[inline]
    pub fn push(&mut self, x: Complex32) -> Option<Complex32> {
        let l = self.taps.len();
        self.buf[self.pos] = x;
        self.buf[self.pos + l] = x;
        self.pos += 1;
        if self.pos == l {
            self.pos = 0;
        }
        self.phase += 1;
        if self.phase < self.factor {
            return None;
        }
        self.phase = 0;
        // Taps are symmetric (linear phase), so window orientation does not matter.
        let w = &self.buf[self.pos..self.pos + l];
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (h, z) in self.taps.iter().zip(w) {
            re += h * z.re;
            im += h * z.im;
        }
        Some(Complex32::new(re, im))
    }
}

/// Immutable zoom design for one source configuration; shared by every channel's chain.
#[derive(Clone, Debug)]
pub struct ZoomPlan {
    /// Absolute zoom centre (Hz): the decimated spectrum is centred here.
    pub center_hz: f64,
    /// Effective decimation `D'` (see module docs).
    pub decimation: usize,
    /// Decimated sample rate `fs / D'`.
    pub fs_out: f64,
    /// NCO frequency relative to the source's own centre.
    offset_hz: f64,
    fs_in: f64,
    /// 2 for real input (one-sided → complex keeps a full-scale sine at 0 dBFS), else 1.
    gain: f64,
    stages: Vec<(Arc<[f32]>, usize)>,
}

/// Splits `d` into `(m, k)` with `m · 2^k ≤ d`, `m ≤ MAX_FINAL_FACTOR`.
pub fn split_decimation(d: usize) -> (usize, u32) {
    let d = d.max(1);
    let mut k = 0;
    while (d >> k) > MAX_FINAL_FACTOR {
        k += 1;
    }
    (d >> k, k)
}

impl ZoomPlan {
    /// `fs`/`source_center_hz`/`complex` describe the source; the zoom must already have passed
    /// `Zoom::validate_for_source`.
    pub fn new(
        center_hz: f64,
        span_hz: f64,
        fs: f64,
        source_center_hz: f64,
        complex: bool,
    ) -> Self {
        let d = (fs / span_hz)
            .floor()
            .clamp(1.0, sa_core::limits::MAX_ZOOM_DECIMATION) as usize;
        let (m, k) = split_decimation(d);
        let decimation = m << k;
        let fs_out = fs / decimation as f64;
        let mut stages = Vec::new();
        let mut rate = fs;
        for _ in 0..k {
            let out = rate / 2.0;
            let pass = 0.5 * fs_out / rate;
            let stop = (out - 0.5 * fs_out) / rate;
            stages.push((Arc::from(design_lowpass(pass, stop, STOPBAND_DB)), 2));
            rate = out;
        }
        if m > 1 {
            let pass = PASSBAND_FRACTION * fs_out / rate;
            let stop = 0.5 * fs_out / rate;
            stages.push((Arc::from(design_lowpass(pass, stop, STOPBAND_DB)), m));
        }
        let offset_hz = if complex {
            center_hz - source_center_hz
        } else {
            center_hz
        };
        Self {
            center_hz,
            decimation,
            fs_out,
            offset_hz,
            fs_in: fs,
            gain: if complex { 1.0 } else { 2.0 },
            stages,
        }
    }

    /// Per-stage `(taps, factor)`, first stage first.
    pub fn stage_lengths(&self) -> Vec<(usize, usize)> {
        self.stages.iter().map(|(t, f)| (t.len(), *f)).collect()
    }

    /// Fresh per-channel state (NCO phase 0, empty filter history).
    pub fn chain(&self) -> ZoomChain {
        ZoomChain {
            mixer: Mixer::new(self.offset_hz, self.fs_in, self.gain),
            stages: self
                .stages
                .iter()
                .map(|(t, f)| FirDecimator::new(t.clone(), *f))
                .collect(),
        }
    }

    /// Identity used to decide whether a reconfigure must discard per-stream state.
    pub fn key(&self) -> (u64, u64, usize, u64) {
        (
            self.center_hz.to_bits(),
            self.fs_in.to_bits(),
            self.decimation,
            self.gain.to_bits(),
        )
    }
}

/// Per-channel zoom state.
#[derive(Clone, Debug)]
pub struct ZoomChain {
    mixer: Mixer,
    stages: Vec<FirDecimator>,
}

impl ZoomChain {
    /// One input sample in; a decimated output sample when one is due.
    #[inline]
    pub fn push(&mut self, x: Complex32) -> Option<Complex32> {
        let mut y = self.mixer.mix(x);
        for s in &mut self.stages {
            y = s.push(y)?;
        }
        Some(y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_is_bounded() {
        assert_eq!(split_decimation(1), (1, 0));
        assert_eq!(split_decimation(48), (48, 0));
        assert_eq!(split_decimation(64), (64, 0));
        assert_eq!(split_decimation(240), (60, 2));
        assert_eq!(split_decimation(480), (60, 3));
        let (m, k) = split_decimation(1_000_003);
        assert!(m <= 64 && m > 32);
        assert!(((m << k) as f64) >= 1_000_003.0 * (1.0 - 1.0 / 32.0));
    }

    #[test]
    fn increment_matches_exact_rational() {
        // 12000 / 48000 = 1/4 cycle exactly
        assert_eq!(phase_increment(12_000.0, 48_000.0), 1u64 << 62);
        assert_eq!(
            phase_increment(-12_000.0, 48_000.0),
            (1u64 << 62).wrapping_neg()
        );
        assert_eq!(phase_increment(f64::NAN, 48_000.0), 0);
        // 1/3 cycle: round(2^64 / 3)
        let exact = ((1u128 << 64) + 1) / 3;
        assert_eq!(phase_increment(16_000.0, 48_000.0) as u128, exact);
    }

    #[test]
    fn decimator_passes_dc() {
        let taps: Arc<[f32]> = Arc::from(design_lowpass(0.05, 0.1, 80.0));
        let mut d = FirDecimator::new(taps.clone(), 4);
        let mut last = None;
        for _ in 0..taps.len() * 4 {
            if let Some(y) = d.push(Complex32::new(1.0, 0.0)) {
                last = Some(y);
            }
        }
        let y = last.unwrap();
        assert!((y.re - 1.0).abs() < 1e-4 && y.im.abs() < 1e-6, "{y}");
    }
}
