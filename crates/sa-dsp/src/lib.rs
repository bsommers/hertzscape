//! sa-dsp — STFT spectrum analyzer for Hertzscape (see specs/001-neon-spectrum/plan.md).
//!
//! `Analyzer` turns source `Block`s of any size into rate-limited `SpectrumFrame`s:
//! windowed FFT with overlap, coherent-gain-corrected dB (a full-scale sine reads 0 dBFS),
//! averaging, bands, peaks, and optional time / IQ frames. It never panics on hostile input.
//!
//! Precision (T13): every frequency (bin centres, parabolic peak offset, band edges,
//! centre ± fs/2) is computed in f64; power and dB stay f32. Peaks frames carry the exact f64
//! frequencies in `peak_hz_f64` (wire TLV 4) next to the f32 copies in `data`.
//!
//! Zoom (T14): with `AnalyzerConfig::zoom` set, each stream first goes through [`zoom`]'s
//! NCO mixer and decimation chain, and the FFT runs on the decimated complex stream. Frames then
//! describe the zoomed band: `complex_source` and `fftshifted` are true, `f_start_hz` is
//! `center − fs_out/2` and `f_step_hz` is `fs_out / fft_size`.

pub mod zoom;

use num_complex::Complex32;
use rustfft::{Fft, FftPlanner, FftPlannerScalar};
use sa_core::{
    AnalyzerConfig, AnalyzerStats, Averaging, BandSpec, Block, ConfigError, FrameKind, Samples,
    SourceInfo, SpectrumFrame, Window,
};
use std::collections::VecDeque;
use std::sync::Arc;

/// Maximum values carried by TimeSamples frames and points carried by IqPoints frames.
pub const MAX_SCOPE_POINTS: usize = 2048;

/// Display decimation: max-hold per output bin (never mean).
pub fn decimate_max(db: &[f32], out_bins: usize) -> Vec<f32> {
    if out_bins == 0 || db.is_empty() {
        return Vec::new();
    }
    if out_bins >= db.len() {
        return db.to_vec();
    }
    let len = db.len();
    (0..out_bins)
        .map(|o| {
            let a = o * len / out_bins;
            let b = ((o + 1) * len / out_bins).max(a + 1);
            db[a..b].iter().copied().fold(f32::NEG_INFINITY, f32::max)
        })
        .collect()
}

/// Window coefficients (periodic form, length `n`).
pub fn window_coefficients(window: Window, n: usize) -> Vec<f32> {
    use std::f64::consts::PI;
    let cos_sum = |a: &[f64], i: usize| -> f64 {
        let x = 2.0 * PI * i as f64 / n as f64;
        a.iter()
            .enumerate()
            .map(|(k, c)| {
                let s = if k % 2 == 0 { 1.0 } else { -1.0 };
                s * c * (k as f64 * x).cos()
            })
            .sum()
    };
    let coeffs: &[f64] = match window {
        Window::Rect => &[1.0],
        Window::Hann => &[0.5, 0.5],
        Window::Hamming => &[0.54, 0.46],
        Window::Blackman => &[0.42, 0.5, 0.08],
        Window::BlackmanHarris => &[0.35875, 0.48829, 0.14128, 0.01168],
        Window::FlatTop => &[
            0.215_578_95,
            0.416_631_58,
            0.277_263_158,
            0.083_578_947,
            0.006_947_368,
        ],
        Window::Kaiser { beta } => {
            let beta = if beta.is_finite() {
                (beta.abs() as f64).min(50.0)
            } else {
                0.0
            };
            let denom = bessel_i0(beta);
            return (0..n)
                .map(|i| {
                    let r = 2.0 * i as f64 / n as f64 - 1.0;
                    (bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / denom) as f32
                })
                .collect();
        }
    };
    (0..n).map(|i| cos_sum(coeffs, i) as f32).collect()
}

pub(crate) fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..200 {
        term *= q / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Real,
    Complex,
}

#[derive(Default)]
struct Stream {
    ring: VecDeque<Complex32>,
    /// Source time (ns) of the last sample in `ring`.
    end_t: f64,
    /// Averaging state: linear power (Exponential/PeakHold) or dB (MaxDecay).
    avg: Option<Vec<f32>>,
    last_frame_t: Option<f64>,
    next_due: Option<f64>,
    last_emit_t: Option<f64>,
    seq: u64,
    /// Zoom front end (mixer + decimators) when zoom is active.
    chain: Option<zoom::ZoomChain>,
    /// Zoom: overload seen on the raw input of the latest block (the ring holds decimated data).
    in_overload: bool,
}

struct BandPlan {
    /// Bin index ranges per band.
    ranges: Vec<(usize, usize)>,
    f_start: f64,
    f_step: f64,
    edges: Option<Vec<f64>>,
}

/// FFT implementation choice. `Auto` lets rustfft pick SIMD (AVX/SSE/NEON) at runtime;
/// `Scalar` forces the portable path, which is what wasm32 always runs. Use `Scalar` natively
/// when results must match the browser build bit-for-bit-ish (D-11 parity).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FftBackend {
    #[default]
    Auto,
    Scalar,
}

/// Streaming spectrum analyzer. One stream per real channel, or one stream for complex IQ.
pub struct Analyzer {
    cfg: AnalyzerConfig,
    backend: FftBackend,
    info_rate: f64,
    info_center: f64,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    /// Power scale for DC/Nyquist (real) or every bin (complex), and interior one-sided bins.
    scale_edge: f32,
    scale_mid: f32,
    db_ref: f32,
    db_floor: f32,
    mode: Mode,
    fs: f64,
    center: f64,
    streams: Vec<Stream>,
    /// Active zoom design (config zoom valid for the current source), else full band.
    zoom: Option<zoom::ZoomPlan>,
    bands: Option<BandPlan>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
    power: Vec<f32>,
    stats: AnalyzerStats,
    last_block_seq: Option<u64>,
}

impl Analyzer {
    /// Errors on an invalid config, including a zoom that does not fit `info` (Z-04) when the
    /// source rate is known.
    pub fn new(cfg: AnalyzerConfig, info: &SourceInfo) -> Result<Self, ConfigError> {
        let valid = |x: f64| x.is_finite() && x > 0.0;
        let info_rate = if valid(info.sample_rate) {
            info.sample_rate
        } else {
            0.0
        };
        let info_center = if info.center_hz.is_finite() {
            info.center_hz
        } else {
            0.0
        };
        if info_rate > 0.0 {
            cfg.validate_for_source(info_rate, info_center, info.complex)?;
        } else {
            cfg.validate()?;
        }
        let mut a = Self {
            cfg,
            info_rate,
            info_center,
            backend: FftBackend::Auto,
            fft: FftPlannerScalar::new().plan_fft_forward(64),
            window: Vec::new(),
            scale_edge: 1.0,
            scale_mid: 1.0,
            db_ref: 0.0,
            db_floor: -160.0,
            mode: if info.complex {
                Mode::Complex
            } else {
                Mode::Real
            },
            fs: info_rate,
            center: info_center,
            streams: Vec::new(),
            zoom: None,
            bands: None,
            buf: Vec::new(),
            scratch: Vec::new(),
            power: Vec::new(),
            stats: AnalyzerStats::default(),
            last_block_seq: None,
        };
        a.rebuild_zoom();
        a.rebuild();
        Ok(a)
    }

    /// Selects the FFT implementation (kept across `reconfigure`). Buffered samples and
    /// averaging state are kept; only the transform is re-planned.
    pub fn set_fft_backend(&mut self, backend: FftBackend) {
        if self.backend != backend {
            self.backend = backend;
            self.rebuild();
        }
    }

    pub fn fft_backend(&self) -> FftBackend {
        self.backend
    }

    /// Applies a new config. Buffered samples, stats and frame sequence numbers are kept;
    /// averaging state restarts. Entering, leaving or moving the zoom discards buffered samples
    /// and the mixer/filter state, so no pre-change data leaks into the new band.
    pub fn reconfigure(&mut self, cfg: AnalyzerConfig) -> Result<(), ConfigError> {
        if self.fs > 0.0 {
            let complex = self.mode == Mode::Complex;
            cfg.validate_for_source(self.fs, self.center, complex)?;
        } else {
            cfg.validate()?;
        }
        let old_key = self.zoom.as_ref().map(zoom::ZoomPlan::key);
        self.cfg = cfg;
        self.rebuild_zoom();
        self.rebuild();
        let zoom_changed = old_key != self.zoom.as_ref().map(zoom::ZoomPlan::key);
        for s in &mut self.streams {
            s.avg = None;
            s.last_frame_t = None;
            if zoom_changed {
                s.ring.clear();
                s.chain = self.zoom.as_ref().map(zoom::ZoomPlan::chain);
                s.in_overload = false;
            }
        }
        Ok(())
    }

    /// True when frames describe a zoomed band (config zoom set and valid for the source).
    pub fn zoom_active(&self) -> bool {
        self.zoom.is_some()
    }

    /// The active zoom design (effective decimation, output rate, stages).
    pub fn zoom_plan(&self) -> Option<&zoom::ZoomPlan> {
        self.zoom.as_ref()
    }

    /// Recomputes the zoom design for the current source. A zoom that does not fit the source
    /// (e.g. the block rate changed mid-stream) is ignored and the full band is analyzed.
    fn rebuild_zoom(&mut self) {
        let complex = self.mode == Mode::Complex;
        self.zoom = match self.cfg.zoom {
            Some(z)
                if self.fs > 0.0
                    && z.validate_for_source(self.fs, self.center, complex).is_ok() =>
            {
                Some(zoom::ZoomPlan::new(
                    z.center_hz,
                    z.span_hz,
                    self.fs,
                    self.center,
                    complex,
                ))
            }
            _ => None,
        };
    }

    /// Mode / rate / centre of the stream the FFT sees (post-zoom).
    fn eff_mode(&self) -> Mode {
        if self.zoom.is_some() {
            Mode::Complex
        } else {
            self.mode
        }
    }

    fn eff_fs(&self) -> f64 {
        self.zoom.as_ref().map_or(self.fs, |z| z.fs_out)
    }

    fn eff_center(&self) -> f64 {
        self.zoom.as_ref().map_or(self.center, |z| z.center_hz)
    }

    pub fn stats(&self) -> AnalyzerStats {
        self.stats.clone()
    }

    fn n(&self) -> usize {
        self.cfg.fft_size as usize
    }

    fn nbins(&self) -> usize {
        match self.eff_mode() {
            Mode::Real => self.n() / 2 + 1,
            Mode::Complex => self.n(),
        }
    }

    fn f_start(&self) -> f64 {
        match self.eff_mode() {
            Mode::Real => 0.0,
            Mode::Complex => self.eff_center() - self.eff_fs() / 2.0,
        }
    }

    fn f_step(&self) -> f64 {
        self.eff_fs() / self.n() as f64
    }

    fn hop(&self) -> usize {
        let n = self.n();
        ((n as f64 * (1.0 - self.cfg.overlap as f64)).round() as usize).clamp(1, n)
    }

    fn rebuild(&mut self) {
        let n = self.n();
        self.fft = match self.backend {
            FftBackend::Auto => FftPlanner::new().plan_fft_forward(n),
            FftBackend::Scalar => FftPlannerScalar::new().plan_fft_forward(n),
        };
        self.window = window_coefficients(self.cfg.window, n);
        let s: f64 = self.window.iter().map(|w| *w as f64).sum();
        let s2 = if s > 0.0 { s * s } else { 1.0 };
        self.scale_edge = (1.0 / s2) as f32;
        self.scale_mid = (4.0 / s2) as f32;
        self.db_ref = if self.cfg.db_ref.is_finite() {
            self.cfg.db_ref
        } else {
            0.0
        };
        self.db_floor = if self.cfg.db_floor.is_finite() {
            self.cfg.db_floor
        } else {
            -160.0
        };
        self.buf = vec![Complex32::new(0.0, 0.0); n];
        self.scratch = vec![Complex32::new(0.0, 0.0); self.fft.get_inplace_scratch_len()];
        self.rebuild_bands();
    }

    fn rebuild_bands(&mut self) {
        let nb = self.nbins();
        let f0 = self.f_start();
        let step = self.f_step();
        let bin_f = |i: usize| f0 + i as f64 * step;
        let ranges_for = |edges: &[f64]| -> Vec<(usize, usize)> {
            edges
                .windows(2)
                .map(|w| {
                    let a = (0..nb).position(|i| bin_f(i) >= w[0]).unwrap_or(nb);
                    let b = (a..nb).position(|i| bin_f(i) >= w[1]).map_or(nb, |p| a + p);
                    (a, b)
                })
                .collect()
        };
        let span_lo = f0;
        let span_hi = f0 + nb as f64 * step;
        let iec = |per_octave: i32, kmin: i32, kmax: i32| -> Vec<f64> {
            // IEC 61260 base-10: G = 10^(3/10); centres 1000 * G^(k/b), edges at G^(+-1/2b).
            let g = 10f64.powf(0.3);
            let b = per_octave as f64;
            let mut edges: Vec<f64> = (kmin..=kmax)
                .map(|k| 1000.0 * g.powf((k as f64 - 0.5) / b))
                .collect();
            edges.push(1000.0 * g.powf((kmax as f64 + 0.5) / b));
            // keep only bands overlapping the spectrum span
            let first = edges.windows(2).position(|w| w[1] > span_lo);
            let last = edges.windows(2).rposition(|w| w[0] < span_hi);
            match (first, last) {
                (Some(f), Some(l)) if f <= l => edges[f..=l + 1].to_vec(),
                _ => Vec::new(),
            }
        };
        self.bands = match &self.cfg.bands {
            None => None,
            Some(BandSpec::Linear { count }) => {
                let count = (*count).max(1) as usize;
                let width = (span_hi - span_lo) / count as f64;
                let edges: Vec<f64> = (0..=count).map(|k| f0 + k as f64 * width).collect();
                Some(BandPlan {
                    ranges: ranges_for(&edges),
                    f_start: f0,
                    f_step: width,
                    edges: None,
                })
            }
            Some(spec) => {
                let edges = match spec {
                    BandSpec::Octave => iec(1, -5, 4),
                    BandSpec::ThirdOctave => iec(3, -17, 13),
                    BandSpec::Edges { hz } => hz.clone(),
                    BandSpec::Linear { .. } => unreachable!(),
                };
                if edges.len() < 2 {
                    None
                } else {
                    Some(BandPlan {
                        ranges: ranges_for(&edges),
                        f_start: edges[0],
                        f_step: 0.0,
                        edges: Some(edges),
                    })
                }
            }
        };
    }

    fn reset_streams(&mut self, mode: Mode, count: usize, fs: f64, center: f64) {
        let seqs: Vec<u64> = self.streams.iter().map(|s| s.seq).collect();
        self.mode = mode;
        self.fs = fs;
        self.center = center;
        self.rebuild_zoom();
        self.streams = (0..count)
            .map(|i| Stream {
                seq: seqs.get(i).copied().unwrap_or(0),
                chain: self.zoom.as_ref().map(zoom::ZoomPlan::chain),
                ..Stream::default()
            })
            .collect();
        self.rebuild_bands();
    }

    /// Push any-size block; returns 0..n frames, rate-limited to output_rate_hz on the
    /// source clock. Never panics on NaN/Inf.
    pub fn push(&mut self, block: &Block) -> Vec<SpectrumFrame> {
        if let Some(last) = self.last_block_seq
            && let Some(expect) = last.checked_add(1)
            && block.seq > expect
        {
            self.stats.dropped_blocks =
                self.stats.dropped_blocks.saturating_add(block.seq - expect);
        }
        self.last_block_seq = Some(block.seq);

        let fs = if block.sample_rate.is_finite() && block.sample_rate > 0.0 {
            block.sample_rate
        } else if self.info_rate > 0.0 {
            self.info_rate
        } else {
            return Vec::new();
        };
        let (mode, count) = match &block.samples {
            Samples::Real { channels, .. } => (Mode::Real, (*channels).max(1) as usize),
            Samples::Complex(_) => (Mode::Complex, 1),
        };
        let center = match mode {
            Mode::Real => 0.0,
            Mode::Complex if block.center_hz.is_finite() => block.center_hz,
            Mode::Complex => self.info_center,
        };
        if mode != self.mode
            || count != self.streams.len()
            || fs != self.fs
            || center != self.center
        {
            self.reset_streams(mode, count, fs, center);
        }

        let frames = block.samples.frames();
        let dt = 1e9 / fs;
        let t0 = block.t0_ns as f64;
        let end_t = t0 + frames.saturating_sub(1) as f64 * dt;
        let mut sanitized = 0u64;
        let clean = |x: f32, n: &mut u64| {
            if x.is_finite() {
                x
            } else {
                *n += 1;
                0.0
            }
        };
        // Sanitized samples of channel `c` (complex sources have one channel).
        let channel = |c: usize, n: &mut u64| -> Vec<Complex32> {
            match &block.samples {
                Samples::Real { data, .. } => data
                    .iter()
                    .skip(c)
                    .step_by(count)
                    .take(frames)
                    .map(|x| Complex32::new(clean(*x, n), 0.0))
                    .collect(),
                Samples::Complex(v) => {
                    *n += v
                        .iter()
                        .filter(|z| !(z.re.is_finite() && z.im.is_finite()))
                        .count() as u64;
                    let mut dummy = 0;
                    v.iter()
                        .map(|z| Complex32::new(clean(z.re, &mut dummy), clean(z.im, &mut dummy)))
                        .collect()
                }
            }
        };
        for (c, s) in self.streams.iter_mut().enumerate() {
            let xs = channel(c, &mut sanitized);
            match &mut s.chain {
                None => {
                    s.ring.extend(xs);
                    if frames > 0 {
                        s.end_t = end_t;
                    }
                }
                Some(chain) => {
                    // The ring holds decimated samples; end_t is the input time of the last
                    // input sample that produced one (filter group delay is not removed).
                    let mut last = None;
                    for (i, x) in xs.into_iter().enumerate() {
                        if let Some(y) = chain.push(x) {
                            s.ring.push_back(y);
                            last = Some(i);
                        }
                    }
                    if let Some(i) = last {
                        s.end_t = t0 + i as f64 * dt;
                    }
                    if frames > 0 {
                        s.in_overload = match &block.samples {
                            Samples::Real { data, .. } => {
                                data.iter().skip(c).step_by(count).any(|x| x.abs() >= 1.0)
                            }
                            Samples::Complex(v) => v.iter().any(|z| z.norm_sqr() >= 1.0),
                        };
                    }
                }
            }
        }
        self.stats.sanitized_samples = self.stats.sanitized_samples.saturating_add(sanitized);
        let dt = self.zoom.as_ref().map_or(dt, |z| 1e9 / z.fs_out);

        let mut out = Vec::new();
        for idx in 0..self.streams.len() {
            self.process_stream(idx, dt, &mut out);
        }
        self.stats.frames_out = self.stats.frames_out.saturating_add(out.len() as u64);
        out
    }

    fn process_stream(&mut self, idx: usize, dt: f64, out: &mut Vec<SpectrumFrame>) {
        let n = self.n();
        let hop = self.hop();
        let period = 1e9 / self.cfg.output_rate_hz as f64;
        let mut stream = std::mem::take(&mut self.streams[idx]);
        while stream.ring.len() >= n {
            let t = stream.end_t - (stream.ring.len() - n) as f64 * dt;
            let backwards = stream.last_emit_t.is_some_and(|l| t < l);
            let due = backwards || stream.next_due.is_none_or(|d| t >= d);
            let needs_fft = due || !matches!(self.cfg.averaging, Averaging::None);
            if needs_fft {
                self.spectrum(&stream.ring);
                self.average(&mut stream, t);
            }
            if due {
                stream.next_due = Some(match stream.next_due {
                    Some(d) if !backwards && t < d + period => d + period,
                    _ => t + period,
                });
                stream.last_emit_t = Some(t);
                self.emit(&stream, idx as u16, t, out);
                stream.seq = stream.seq.wrapping_add(1);
            }
            stream.ring.drain(..hop.min(stream.ring.len()));
        }
        self.streams[idx] = stream;
    }

    /// Windowed FFT of the first N ring samples into `self.power` (linear, scaled).
    fn spectrum(&mut self, ring: &VecDeque<Complex32>) {
        let n = self.n();
        for ((b, x), w) in self.buf.iter_mut().zip(ring.iter()).zip(&self.window) {
            *b = x * *w;
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);
        let nb = self.nbins();
        self.power.clear();
        match self.eff_mode() {
            Mode::Real => {
                for k in 0..nb {
                    let s = if k == 0 || k == n / 2 {
                        self.scale_edge
                    } else {
                        self.scale_mid
                    };
                    self.power.push(self.buf[k].norm_sqr() * s);
                }
            }
            Mode::Complex => {
                for i in 0..n {
                    self.power
                        .push(self.buf[(i + n / 2) % n].norm_sqr() * self.scale_edge);
                }
            }
        }
    }

    fn to_db(&self, p: f32) -> f32 {
        let d = 10.0 * p.log10() - self.db_ref;
        if d.is_finite() && d >= self.db_floor {
            d
        } else {
            self.db_floor
        }
    }

    fn average(&self, stream: &mut Stream, t: f64) {
        let dt_s = stream
            .last_frame_t
            .map_or(0.0, |l| ((t - l) / 1e9).max(0.0));
        stream.last_frame_t = Some(t);
        let p = &self.power;
        let fresh = stream.avg.as_ref().is_none_or(|a| a.len() != p.len());
        match self.cfg.averaging {
            Averaging::None => {}
            Averaging::Exponential { alpha } => match &mut stream.avg {
                Some(a) if !fresh => {
                    for (a, x) in a.iter_mut().zip(p) {
                        *a = alpha * x + (1.0 - alpha) * *a;
                    }
                }
                _ => stream.avg = Some(p.clone()),
            },
            Averaging::PeakHold => match &mut stream.avg {
                Some(a) if !fresh => {
                    for (a, x) in a.iter_mut().zip(p) {
                        *a = a.max(*x);
                    }
                }
                _ => stream.avg = Some(p.clone()),
            },
            Averaging::MaxDecay { db_per_s } => {
                let decay = (db_per_s as f64 * dt_s) as f32;
                match &mut stream.avg {
                    Some(a) if !fresh => {
                        for (a, x) in a.iter_mut().zip(p) {
                            *a = self.to_db(*x).max((*a - decay).max(self.db_floor));
                        }
                    }
                    _ => stream.avg = Some(p.iter().map(|x| self.to_db(*x)).collect()),
                }
            }
        }
    }

    fn frame(&self, seq: u64, t: f64, stream_id: u16, kind: FrameKind) -> SpectrumFrame {
        SpectrumFrame::new(kind, Vec::new())
            .with_seq(seq)
            .with_t_ns(t.max(0.0) as u64)
            .with_stream_id(stream_id)
            .with_complex_source(self.eff_mode() == Mode::Complex)
    }

    fn emit(&self, stream: &Stream, stream_id: u16, t: f64, out: &mut Vec<SpectrumFrame>) {
        let n = self.n();
        let complex = self.eff_mode() == Mode::Complex;
        // Linear power after averaging (MaxDecay state is already dB).
        let (lin, db): (Vec<f32>, Vec<f32>) = match (&self.cfg.averaging, &stream.avg) {
            (Averaging::MaxDecay { .. }, Some(d)) => (
                d.iter()
                    .map(|x| 10f32.powf((x + self.db_ref) / 10.0))
                    .collect(),
                d.clone(),
            ),
            (Averaging::Exponential { .. } | Averaging::PeakHold, Some(a)) => {
                (a.clone(), a.iter().map(|p| self.to_db(*p)).collect())
            }
            _ => (
                self.power.clone(),
                self.power.iter().map(|p| self.to_db(*p)).collect(),
            ),
        };
        let overload = if self.zoom.is_some() {
            stream.in_overload
        } else {
            stream.ring.iter().take(n).any(|z| {
                if complex {
                    z.norm_sqr() >= 1.0
                } else {
                    z.re.abs() >= 1.0
                }
            })
        };
        let f0 = self.f_start();
        let step = self.f_step();

        let mut p = self.frame(stream.seq, t, stream_id, FrameKind::PowerDb);
        p.f_start_hz = f0;
        p.f_step_hz = step;
        p.fftshifted = complex;
        p.overload = overload;
        p.data = db.clone();
        out.push(p);

        if let Some(plan) = &self.bands {
            let mut b = self.frame(stream.seq, t, stream_id, FrameKind::BandsDb);
            b.f_start_hz = plan.f_start;
            b.f_step_hz = plan.f_step;
            b.band_edges_hz = plan.edges.clone();
            b.fftshifted = complex;
            b.overload = overload;
            b.data = plan
                .ranges
                .iter()
                .map(|&(a, z)| {
                    let s: f64 = lin[a..z].iter().map(|x| *x as f64).sum();
                    self.to_db(s as f32)
                })
                .collect();
            out.push(b);
        }

        if self.cfg.peaks > 0 {
            let mut pk = self.frame(stream.seq, t, stream_id, FrameKind::Peaks);
            pk.overload = overload;
            let peaks = find_peaks(&db, self.cfg.peaks as usize, self.db_floor);
            let hz: Vec<f64> = peaks.iter().map(|(bin, _)| f0 + bin * step).collect();
            pk.data = hz
                .iter()
                .zip(&peaks)
                .flat_map(|(h, (_, level))| [*h as f32, *level])
                .collect();
            pk.peak_hz_f64 = Some(hz);
            out.push(pk);
        }

        let stride = n.div_ceil(MAX_SCOPE_POINTS).max(1);
        if self.cfg.emit_time {
            let mut ts = self.frame(stream.seq, t, stream_id, FrameKind::TimeSamples);
            ts.f_step_hz = self.eff_fs() / stride as f64;
            ts.overload = overload;
            ts.data = stream
                .ring
                .iter()
                .take(n)
                .step_by(stride)
                .map(|z| z.re)
                .collect();
            out.push(ts);
        }
        if self.cfg.emit_iq && complex {
            let mut iq = self.frame(stream.seq, t, stream_id, FrameKind::IqPoints);
            iq.f_step_hz = self.eff_fs() / stride as f64;
            iq.overload = overload;
            iq.data = stream
                .ring
                .iter()
                .take(n)
                .step_by(stride)
                .flat_map(|z| [z.re, z.im])
                .collect();
            out.push(iq);
        }
    }
}

/// Top `k` local maxima above `floor`, as (fractional bin, dB) via parabolic interpolation,
/// strongest first. The bin offset is computed in f64 (the dB inputs are f32).
fn find_peaks(db: &[f32], k: usize, floor: f32) -> Vec<(f64, f32)> {
    if db.len() < 3 {
        return Vec::new();
    }
    let mut cand: Vec<usize> = (1..db.len() - 1)
        .filter(|&i| db[i] > floor && db[i] > db[i - 1] && db[i] >= db[i + 1])
        .collect();
    cand.sort_by(|a, b| db[*b].total_cmp(&db[*a]).then(a.cmp(b)));
    cand.truncate(k);
    cand.into_iter()
        .map(|i| {
            let (a, b, c) = (f64::from(db[i - 1]), f64::from(db[i]), f64::from(db[i + 1]));
            let denom = a - 2.0 * b + c;
            let p = if denom.abs() > 1e-12 {
                (0.5 * (a - c) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            (i as f64 + p, (b - 0.25 * (a - c) * p) as f32)
        })
        .collect()
}
