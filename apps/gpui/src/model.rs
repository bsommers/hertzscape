//! View models: everything the 2D views draw, updated from `SpectrumFrame`s. No GPUI types,
//! so the whole data path is testable headless.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use sa_core::{FrameKind, SourceInfo, SpectrumFrame};
use sa_proto::StreamState;

use crate::axis::FreqAxis;
use crate::data::Event;
use crate::ring::RingBuffer;

/// Widest waterfall image (columns).
pub const WATERFALL_MAX_W: usize = 1024;
pub const WATERFALL_ROWS: usize = 256;
/// Strip history in columns (frames).
pub const STRIP_COLS: usize = 360;
/// Max bins kept for the spectrum trace.
pub const TRACE_MAX_BINS: usize = 2048;
pub const CONSTELLATION_POINTS: usize = 6144;
/// Peak-hold decay after the hold time.
pub const PEAK_DECAY_DB_S: f32 = 12.0;
pub const PEAK_HOLD_S: f32 = 1.0;

/// Events per second over a sliding one-second window.
#[derive(Debug, Default)]
pub struct RateMeter {
    stamps: VecDeque<Instant>,
}

impl RateMeter {
    pub fn tick(&mut self, now: Instant) {
        self.stamps.push_back(now);
        self.trim(now);
    }

    fn trim(&mut self, now: Instant) {
        while self
            .stamps
            .front()
            .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(1))
        {
            self.stamps.pop_front();
        }
        while self.stamps.len() > 10_000 {
            self.stamps.pop_front();
        }
    }

    pub fn rate(&mut self, now: Instant) -> f32 {
        self.trim(now);
        self.stamps.len() as f32
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Stats {
    /// All frames ingested.
    pub frames: u64,
    pub power_frames: u64,
    /// PowerDb sequence gaps (frames lost upstream: server queue, socket, or analyzer).
    pub seq_gaps: u64,
    pub last_seq: Option<u64>,
    pub overload: bool,
}

/// Latest spectrum with peak hold.
#[derive(Debug, Default, Clone)]
pub struct Trace {
    pub db: Vec<f32>,
    pub peak: Vec<f32>,
    /// Seconds each bin has held its peak.
    pub peak_age: Vec<f32>,
    pub f_start: f64,
    pub f_step: f64,
}

impl Trace {
    pub fn freq_at(&self, bin: f32) -> f64 {
        self.f_start + self.f_step * bin as f64
    }

    pub fn f_end(&self) -> f64 {
        self.freq_at(self.db.len().saturating_sub(1) as f32)
    }

    fn update(&mut self, db: Vec<f32>, f_start: f64, f_step: f64) {
        if db.len() != self.peak.len() || f_start != self.f_start || f_step != self.f_step {
            self.peak = db.clone();
            self.peak_age = vec![0.0; db.len()];
        } else {
            for ((p, a), v) in self.peak.iter_mut().zip(&mut self.peak_age).zip(&db) {
                if *v >= *p || p.is_nan() {
                    *p = *v;
                    *a = 0.0;
                }
            }
        }
        self.db = db;
        self.f_start = f_start;
        self.f_step = f_step;
    }

    /// Advance the peak-hold decay by `dt` seconds.
    pub fn decay(&mut self, dt: f32) {
        for ((p, a), v) in self.peak.iter_mut().zip(&mut self.peak_age).zip(&self.db) {
            *a += dt;
            if *a > PEAK_HOLD_S {
                *p = (*p - PEAK_DECAY_DB_S * dt).max(*v);
            }
        }
    }
}

#[derive(Debug)]
pub struct Model {
    pub info: Option<SourceInfo>,
    pub state: StreamState,
    pub message: Option<String>,
    pub last_error: Option<String>,
    pub stats: Stats,
    pub trace: Trace,
    /// Peaks: (hz, db), strongest first.
    pub peaks: Vec<(f64, f32)>,
    pub waterfall: RingBuffer<Vec<f32>>,
    pub waterfall_w: usize,
    pub waterfall_dirty: bool,
    /// Frequency axis shared by the spectrum and waterfall views.
    pub axis: FreqAxis,
    pub strip: RingBuffer<Vec<f32>>,
    pub strip_bands: usize,
    pub strip_dirty: bool,
    /// Band centre frequencies (for labels), when known.
    pub band_hz: Vec<f64>,
    pub scope: Vec<f32>,
    pub scope_rate: f64,
    pub iq: RingBuffer<[f32; 2]>,
    /// Whether `iq` holds true IQ points (else an x[n] / x[n+tau] phase portrait).
    pub iq_is_complex: bool,
    pub fps_in: RateMeter,
    pub eof: bool,
    /// The producer sends BandsDb frames (else the strip is derived from PowerDb).
    pub server_bands: bool,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    pub fn new() -> Self {
        Self {
            info: None,
            state: StreamState::Running,
            message: None,
            last_error: None,
            stats: Stats::default(),
            trace: Trace::default(),
            peaks: Vec::new(),
            waterfall: RingBuffer::new(WATERFALL_ROWS),
            waterfall_w: 0,
            waterfall_dirty: false,
            axis: FreqAxis::default(),
            strip: RingBuffer::new(STRIP_COLS),
            strip_bands: 0,
            strip_dirty: false,
            band_hz: Vec::new(),
            scope: Vec::new(),
            scope_rate: 0.0,
            iq: RingBuffer::new(CONSTELLATION_POINTS),
            iq_is_complex: false,
            fps_in: RateMeter::default(),
            eof: false,
            server_bands: false,
        }
    }

    /// Apply one data-path event. Returns true if anything visible changed.
    pub fn apply(&mut self, ev: Event, now: Instant) -> bool {
        match ev {
            Event::Opened(info) => {
                self.reset_views();
                self.scope_rate = info.sample_rate;
                self.iq_is_complex = info.complex;
                self.info = Some(info);
                self.eof = false;
                self.state = StreamState::Running;
            }
            Event::Frame(f) => self.ingest(f, now),
            Event::Status { state, message } => {
                self.state = state;
                self.message = message;
            }
            Event::Error(e) => self.last_error = Some(e),
            Event::Eof => {
                self.eof = true;
                self.state = StreamState::Eof;
            }
        }
        true
    }

    pub fn reset_views(&mut self) {
        self.trace = Trace::default();
        self.peaks.clear();
        self.waterfall.clear();
        self.waterfall_w = 0;
        self.waterfall_dirty = true;
        self.strip.clear();
        self.strip_bands = 0;
        self.strip_dirty = true;
        self.band_hz.clear();
        self.server_bands = false;
        self.scope.clear();
        self.iq.clear();
        self.stats.last_seq = None;
    }

    pub fn ingest(&mut self, f: SpectrumFrame, now: Instant) {
        self.stats.frames += 1;
        self.stats.overload = f.overload;
        // Only stream 0 is drawn by the 2D views.
        if f.stream_id != 0 {
            return;
        }
        match f.kind {
            FrameKind::PowerDb => self.ingest_power(f, now),
            FrameKind::BandsDb => {
                let bands = f.data.len();
                if bands == 0 {
                    return;
                }
                if !self.server_bands {
                    self.server_bands = true;
                    self.strip.clear();
                }
                if bands != self.strip_bands {
                    self.strip.clear();
                    self.strip_bands = bands;
                }
                self.band_hz = match &f.band_edges_hz {
                    Some(e) if e.len() == bands + 1 => {
                        e.windows(2).map(|w| (w[0] * w[1]).abs().sqrt()).collect()
                    }
                    _ => (0..bands)
                        .map(|i| f.f_start_hz + f.f_step_hz * (i as f64 + 0.5))
                        .collect(),
                };
                self.strip.push(f.data);
                self.strip_dirty = true;
            }
            FrameKind::Peaks => {
                // `peak_hz` prefers the exact f64 TLV 4 (wire v1.1) over the f32 copy in `data`.
                self.peaks = (0..f.peak_count())
                    .filter_map(|i| Some((f.peak_hz(i)?, f.data[2 * i + 1])))
                    .filter(|(hz, db)| hz.is_finite() && db.is_finite())
                    .collect();
                self.peaks
                    .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            }
            FrameKind::TimeSamples => {
                if !self.iq_is_complex {
                    // Phase portrait x[n] vs x[n + tau] for real sources.
                    let tau = 6usize;
                    for w in f.data.windows(tau + 1).step_by(2) {
                        self.iq.push([w[0], w[tau]]);
                    }
                }
                self.scope = f.data;
            }
            FrameKind::IqPoints => {
                for p in f.data.as_chunks::<2>().0 {
                    self.iq.push(*p);
                }
            }
        }
    }

    fn ingest_power(&mut self, f: SpectrumFrame, now: Instant) {
        self.stats.power_frames += 1;
        self.fps_in.tick(now);
        if let Some(last) = self.stats.last_seq
            && f.seq > last + 1
        {
            self.stats.seq_gaps += f.seq - last - 1;
        }
        self.stats.last_seq = Some(f.seq);
        if f.data.is_empty() {
            return;
        }
        // Trace: max-hold decimation to at most TRACE_MAX_BINS, keeping the frequency axis.
        let n = f.data.len();
        let (db, step) = if n > TRACE_MAX_BINS {
            (
                sa_dsp::decimate_max(&f.data, TRACE_MAX_BINS),
                f.f_step_hz * n as f64 / TRACE_MAX_BINS as f64,
            )
        } else {
            (f.data.clone(), f.f_step_hz)
        };
        self.trace.update(db, f.f_start_hz, step);
        // Waterfall row on the display axis (log for real spectra from DC).
        let axis = FreqAxis::for_spectrum(f.f_start_hz, f.f_step_hz, n, f.complex_source);
        let w = if axis.log {
            WATERFALL_MAX_W
        } else {
            n.min(WATERFALL_MAX_W)
        };
        if w != self.waterfall_w || axis != self.axis {
            self.waterfall.clear();
            self.waterfall_w = w;
            self.axis = axis;
        }
        self.waterfall
            .push(axis.columns(&f.data, f.f_start_hz, f.f_step_hz, w));
        // No BandsDb from the producer (a server not configured for bands): derive the strip
        // from the power spectrum after a short grace period.
        if !self.server_bands && self.stats.power_frames > DERIVE_BANDS_AFTER {
            let (centers, edges) = band_plan(&f);
            let bands = bands_from_power(&f.data, f.f_start_hz, f.f_step_hz, &edges);
            if !bands.is_empty() {
                if bands.len() != self.strip_bands {
                    self.strip.clear();
                    self.strip_bands = bands.len();
                }
                self.band_hz = centers;
                self.strip.push(bands);
                self.strip_dirty = true;
            }
        }
        self.waterfall_dirty = true;
    }

    /// Per-UI-frame time step (peak-hold decay).
    pub fn tick(&mut self, dt: f32) {
        self.trace.decay(dt.clamp(0.0, 0.5));
    }

    /// Scope samples aligned on the first rising zero crossing in the first half.
    pub fn scope_triggered(&self) -> &[f32] {
        let s = &self.scope;
        let half = s.len() / 2;
        let start = (1..half)
            .find(|&i| s[i - 1] < 0.0 && s[i] >= 0.0)
            .unwrap_or(0);
        &s[start..]
    }
}

/// PowerDb frames to wait for BandsDb before deriving bands client-side.
pub const DERIVE_BANDS_AFTER: u64 = 30;

/// Band centres and edges for a spectrum: third octaves (20 Hz..) for real spectra from DC,
/// 64 linear bands otherwise.
pub fn band_plan(f: &SpectrumFrame) -> (Vec<f64>, Vec<f64>) {
    let n = f.data.len();
    let hi = f.f_start_hz + f.f_step_hz * n.saturating_sub(1) as f64;
    let mut edges = Vec::new();
    if !f.complex_source && f.f_start_hz <= 0.0 && hi > 200.0 {
        let r = 2f64.powf(1.0 / 6.0);
        let mut c = 20.0;
        while c * r <= hi && edges.len() < 1025 {
            if edges.is_empty() {
                edges.push(c / r);
            }
            edges.push(c * r);
            c *= 2f64.powf(1.0 / 3.0);
        }
    } else if hi > f.f_start_hz {
        let k = 64;
        edges = (0..=k)
            .map(|i| f.f_start_hz + (hi - f.f_start_hz) * i as f64 / k as f64)
            .collect();
    }
    let centers = edges
        .windows(2)
        .map(|w| {
            if w[0] > 0.0 {
                (w[0] * w[1]).sqrt()
            } else {
                (w[0] + w[1]) * 0.5
            }
        })
        .collect();
    (centers, edges)
}

/// Band power in dB (power sum of the bins whose centre falls in each band; nearest bin for
/// bands narrower than a bin).
pub fn bands_from_power(db: &[f32], f_start: f64, f_step: f64, edges: &[f64]) -> Vec<f32> {
    if db.is_empty() || f_step <= 0.0 || edges.len() < 2 {
        return Vec::new();
    }
    let last = db.len() - 1;
    edges
        .windows(2)
        .map(|w| {
            let a = ((w[0] - f_start) / f_step).ceil().max(0.0) as usize;
            let b = (((w[1] - f_start) / f_step).ceil().max(0.0) as usize).min(db.len());
            let p: f64 = if a < b {
                db[a..b]
                    .iter()
                    .filter(|v| v.is_finite())
                    .map(|v| 10f64.powf(f64::from(*v) / 10.0))
                    .sum()
            } else {
                let mid = (((w[0] + w[1]) * 0.5 - f_start) / f_step).round().max(0.0) as usize;
                10f64.powf(f64::from(db[mid.min(last)]) / 10.0)
            };
            if p > 0.0 {
                (10.0 * p.log10()) as f32
            } else {
                -160.0
            }
        })
        .collect()
}

/// Engineering frequency label: 950 Hz, 12.5 kHz, 433.92 MHz.
pub fn fmt_hz(hz: f64) -> String {
    let a = hz.abs();
    let (v, u) = if a >= 1e9 {
        (hz / 1e9, "GHz")
    } else if a >= 1e6 {
        (hz / 1e6, "MHz")
    } else if a >= 1e3 {
        (hz / 1e3, "kHz")
    } else {
        (hz, "Hz")
    };
    let s = if v.abs() >= 100.0 {
        format!("{v:.0}")
    } else {
        let s = if v.abs() >= 10.0 {
            format!("{v:.1}")
        } else {
            format!("{v:.2}")
        };
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    format!("{s} {u}")
}

/// Like [`fmt_hz`], but with enough decimals to resolve `res` Hz (the frame's bin step for
/// readouts, the tick spacing for axis labels), so a zoomed band shows sub-Hz digits when the
/// step is < 1 Hz and 100.1 MHz ± 1 kHz ticks stay distinct.
pub fn fmt_hz_step(hz: f64, res: f64) -> String {
    let a = hz.abs();
    let (div, u) = if a >= 1e9 {
        (1e9, "GHz")
    } else if a >= 1e6 {
        (1e6, "MHz")
    } else if a >= 1e3 {
        (1e3, "kHz")
    } else {
        (1.0, "Hz")
    };
    let v = hz / div;
    let default_dp = if v.abs() >= 100.0 {
        0
    } else if v.abs() >= 10.0 {
        1
    } else {
        2
    };
    if !(res.is_finite() && res > 0.0) {
        return fmt_hz(hz);
    }
    let need = (-(res / div).log10()).ceil().clamp(0.0, 12.0) as usize;
    if need <= default_dp {
        fmt_hz(hz)
    } else {
        format!("{v:.need$} {u}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u64, kind: FrameKind, data: Vec<f32>) -> SpectrumFrame {
        SpectrumFrame::new(kind, data)
            .with_seq(seq)
            .with_freq(0.0, 10.0)
    }

    #[test]
    fn g01_model_power_trace_waterfall_and_gaps() {
        let mut m = Model::new();
        let now = Instant::now();
        m.ingest(frame(0, FrameKind::PowerDb, vec![-50.0; 8]), now);
        m.ingest(frame(1, FrameKind::PowerDb, vec![-40.0; 8]), now);
        m.ingest(frame(5, FrameKind::PowerDb, vec![-60.0; 8]), now);
        assert_eq!(m.stats.seq_gaps, 3);
        assert_eq!(m.stats.power_frames, 3);
        assert_eq!(m.waterfall.len(), 3);
        assert_eq!(m.waterfall_w, 8);
        assert!(m.waterfall_dirty);
        assert_eq!(m.trace.db, vec![-60.0; 8]);
        assert_eq!(m.trace.peak, vec![-40.0; 8], "peak hold keeps the max");
        assert_eq!(m.trace.f_end(), 70.0);
        // Bin-count change resets the waterfall.
        m.ingest(frame(6, FrameKind::PowerDb, vec![-60.0; 4]), now);
        assert_eq!((m.waterfall.len(), m.waterfall_w), (1, 4));
        assert_eq!(m.fps_in.rate(now), 4.0);
    }

    #[test]
    fn g01_model_trace_decimates_wide_spectra() {
        let mut m = Model::new();
        let mut d = vec![-100.0; 8192];
        d[4000] = -3.0;
        let mut f = frame(0, FrameKind::PowerDb, d);
        f.f_step_hz = 1.0;
        m.ingest(f, Instant::now());
        assert_eq!(m.trace.db.len(), TRACE_MAX_BINS);
        assert_eq!(m.trace.f_step, 4.0);
        assert!(m.trace.db.contains(&-3.0), "max-hold keeps the peak");
        assert_eq!(m.waterfall_w, WATERFALL_MAX_W);
        assert!(m.axis.log, "real spectrum from DC uses a log axis");
    }

    #[test]
    fn g01_peak_hold_decays_after_hold_time() {
        let mut t = Trace::default();
        t.update(vec![-10.0], 0.0, 1.0);
        t.update(vec![-50.0], 0.0, 1.0);
        t.decay(0.5);
        assert_eq!(t.peak[0], -10.0, "held");
        t.decay(0.6);
        assert!(t.peak[0] < -10.0 && t.peak[0] > -50.0, "{}", t.peak[0]);
        for _ in 0..100 {
            t.decay(0.1);
        }
        assert_eq!(t.peak[0], -50.0, "never below the live trace");
    }

    #[test]
    fn pr03_peak_readout_prefers_tlv4_f64() {
        let mut m = Model::new();
        let now = Instant::now();
        let exact = [100_000_001.5, 433_920_000.25];
        let data = vec![exact[0] as f32, -10.0, exact[1] as f32, -20.0];
        m.ingest(
            frame(0, FrameKind::Peaks, data.clone()).with_peak_hz_f64(Some(exact.to_vec())),
            now,
        );
        assert_eq!(m.peaks, vec![(exact[0], -10.0), (exact[1], -20.0)]);
        // v1.0 frame (no TLV 4): falls back to the f32 hz in `data`.
        m.ingest(frame(1, FrameKind::Peaks, data), now);
        assert_eq!(
            m.peaks,
            vec![
                (f64::from(exact[0] as f32), -10.0),
                (f64::from(exact[1] as f32), -20.0)
            ]
        );
    }

    #[test]
    fn g01_model_bands_peaks_scope_iq() {
        let mut m = Model::new();
        let now = Instant::now();
        let mut b = frame(0, FrameKind::BandsDb, vec![-1.0, -2.0, -3.0]);
        b.band_edges_hz = Some(vec![10.0, 20.0, 40.0, 80.0]);
        m.ingest(b, now);
        assert_eq!(m.strip_bands, 3);
        assert_eq!(m.band_hz.len(), 3);
        assert!((m.band_hz[0] - 200f64.sqrt()).abs() < 1e-9);
        m.ingest(
            frame(
                0,
                FrameKind::Peaks,
                vec![100.0, -30.0, 200.0, -10.0, f32::NAN, 0.0],
            ),
            now,
        );
        assert_eq!(m.peaks, vec![(200.0, -10.0), (100.0, -30.0)]);
        let sine: Vec<f32> = (0..64).map(|i| ((i as f32) * 0.3 + 1.0).sin()).collect();
        m.ingest(frame(0, FrameKind::TimeSamples, sine), now);
        let s = m.scope_triggered();
        assert!(s[0] >= 0.0 && s.len() < 64);
        assert!(!m.iq.is_empty(), "real source -> phase portrait points");
        m.iq_is_complex = true;
        m.iq.clear();
        m.ingest(
            frame(0, FrameKind::IqPoints, vec![0.5, -0.5, 1.0, 1.0]),
            now,
        );
        assert_eq!(
            m.iq.iter().copied().collect::<Vec<_>>(),
            vec![[0.5, -0.5], [1.0, 1.0]]
        );
        // Other streams are ignored by the 2D views.
        let mut o = frame(9, FrameKind::PowerDb, vec![0.0]);
        o.stream_id = 1;
        m.ingest(o, now);
        assert_eq!(m.stats.power_frames, 0);
    }

    #[test]
    fn g01_strip_derived_when_producer_sends_no_bands() {
        let mut m = Model::new();
        let now = Instant::now();
        let mut d = vec![-120.0; 2049];
        d[100] = -10.0; // 1 kHz at 10 Hz/bin
        for s in 0..=DERIVE_BANDS_AFTER {
            m.ingest(frame(s, FrameKind::PowerDb, d.clone()), now);
        }
        assert!(!m.server_bands);
        assert_eq!(m.strip.len(), 1);
        assert!(m.strip_bands > 25 && m.band_hz.len() == m.strip_bands);
        let col = m.strip.newest().unwrap();
        let (i, v) = col
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert!((m.band_hz[i] - 1000.0).abs() < 120.0, "{}", m.band_hz[i]);
        assert!((v + 10.0).abs() < 0.5, "{v}");
        // Real BandsDb frames take over.
        m.ingest(frame(99, FrameKind::BandsDb, vec![-1.0, -2.0]), now);
        assert!(m.server_bands);
        assert_eq!((m.strip.len(), m.strip_bands), (1, 2));
        m.ingest(frame(100, FrameKind::PowerDb, d), now);
        assert_eq!(m.strip.len(), 1, "no more derived columns");
    }

    #[test]
    fn g01_band_plan_linear_for_iq() {
        let mut f = frame(0, FrameKind::PowerDb, vec![-50.0; 128]);
        f.complex_source = true;
        f.f_start_hz = -640.0;
        let (c, e) = band_plan(&f);
        assert_eq!((c.len(), e.len()), (64, 65));
        let b = bands_from_power(&f.data, f.f_start_hz, f.f_step_hz, &e);
        assert_eq!(b.len(), 64);
        assert!(b.iter().all(|v| v.is_finite() && *v >= -50.0));
        assert!(bands_from_power(&[], 0.0, 1.0, &e).is_empty());
    }

    #[test]
    fn g01_model_events() {
        let mut m = Model::new();
        let now = Instant::now();
        let info = sa_ingest::list_sources().remove(0);
        m.apply(Event::Opened(info.clone()), now);
        assert_eq!(m.info.as_ref(), Some(&info));
        m.apply(Event::Error("boom".into()), now);
        assert_eq!(m.last_error.as_deref(), Some("boom"));
        m.apply(Event::Eof, now);
        assert!(m.eof && m.state == StreamState::Eof);
    }

    #[test]
    fn g01_fmt_hz() {
        assert_eq!(fmt_hz(950.0), "950 Hz");
        assert_eq!(fmt_hz(12_500.0), "12.5 kHz");
        assert_eq!(fmt_hz(1_000.0), "1 kHz");
        assert_eq!(fmt_hz(433_920_000.0), "434 MHz");
        assert_eq!(fmt_hz(2.4e9), "2.4 GHz");
        assert_eq!(fmt_hz(2000.0000001), "2 kHz");
        assert_eq!(fmt_hz(0.0), "0 Hz");
        assert_eq!(fmt_hz(-5_000.0), "-5 kHz");
        // cap:zoom (T14): sub-Hz digits when the step is < 1 Hz
        assert_eq!(fmt_hz_step(10_005.5, 0.24), "10.0055 kHz");
        assert_eq!(fmt_hz_step(440.5, 0.5), "440.5 Hz");
        assert_eq!(fmt_hz_step(0.244, 0.00244), "0.244 Hz");
        assert_eq!(fmt_hz_step(100.101e6, 1000.0), "100.101 MHz");
        assert_eq!(
            fmt_hz_step(12_500.0, 47.0),
            "12.50 kHz",
            "47 Hz needs 0.01 kHz"
        );
        assert_eq!(
            fmt_hz_step(12_500.0, 500.0),
            "12.5 kHz",
            "coarse: unchanged"
        );
        assert_eq!(fmt_hz_step(950.0, f64::NAN), "950 Hz");
    }
}
