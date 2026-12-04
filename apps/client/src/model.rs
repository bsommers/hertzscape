//! View models: everything the 2D views draw, derived from incoming frames. Pure logic (no
//! iced types) so the headless check and unit tests run it without a window.

use crate::ring::RingBuffer;
use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
use sa_shaders::PALETTE_LEN;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Waterfall texture width cap (bins are max-hold decimated to this).
pub const WF_WIDTH: usize = 512;
/// Waterfall history rows.
pub const WF_HISTORY: usize = 256;
/// Strip history columns (band frames).
pub const STRIP_HISTORY: usize = 300;
/// Constellation density image size (square).
pub const CONST_SIZE: usize = 192;
/// Peak labels drawn on the spectrum view.
pub const MAX_PEAK_LABELS: usize = 6;

/// The seven view kinds, in keyboard order (`1`..`7`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Mesh3d,
    Spectrum,
    Waterfall,
    Strip,
    Scope,
    Constellation,
    Tunnel,
}

impl ViewKind {
    pub const ALL: [ViewKind; 7] = [
        ViewKind::Mesh3d,
        ViewKind::Spectrum,
        ViewKind::Waterfall,
        ViewKind::Strip,
        ViewKind::Scope,
        ViewKind::Constellation,
        ViewKind::Tunnel,
    ];

    /// `1`..=`7` → view kind.
    pub fn from_digit(d: u32) -> Option<Self> {
        Self::ALL.get((d as usize).checked_sub(1)?).copied()
    }

    pub fn label(self) -> &'static str {
        match self {
            ViewKind::Mesh3d => "MESH 3D",
            ViewKind::Spectrum => "SPECTRUM",
            ViewKind::Waterfall => "WATERFALL",
            ViewKind::Strip => "BAND STRIP",
            ViewKind::Scope => "SCOPE",
            ViewKind::Constellation => "CONSTELLATION",
            ViewKind::Tunnel => "TUNNEL",
        }
    }

    pub fn is_3d(self) -> bool {
        matches!(self, ViewKind::Mesh3d | ViewKind::Tunnel)
    }

    /// The shared view declaration (what sa-render and the other front-ends consume).
    pub fn spec(self, stream_id: u16, palette: &str) -> ViewSpec {
        match self {
            ViewKind::Mesh3d => ViewSpec::Mesh3d {
                stream_id,
                history: 160,
                height_scale: 4.0,
                palette: palette.into(),
                wire_density: 1.0,
            },
            ViewKind::Spectrum => ViewSpec::Spectrum2d {
                stream_id,
                peak_hold: true,
            },
            ViewKind::Waterfall => ViewSpec::Waterfall {
                stream_id,
                history: WF_HISTORY as u16,
                palette: palette.into(),
            },
            ViewKind::Strip => ViewSpec::Strip {
                stream_id,
                seconds: 10.0,
            },
            ViewKind::Scope => ViewSpec::Scope {
                stream_id,
                seconds: 0.05,
                trigger: Some(0.0),
            },
            ViewKind::Constellation => ViewSpec::Constellation {
                stream_id,
                persistence: 0.85,
            },
            ViewKind::Tunnel => ViewSpec::Tunnel {
                stream_id,
                history: 160,
            },
        }
    }
}

/// Events per second over a sliding ~1 s window.
#[derive(Clone, Debug)]
pub struct RateMeter {
    start: Instant,
    count: u64,
    rate: f32,
}

impl Default for RateMeter {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            count: 0,
            rate: 0.0,
        }
    }
}

impl RateMeter {
    pub fn tick(&mut self, now: Instant) {
        self.count += 1;
        let dt = now.saturating_duration_since(self.start);
        if dt >= Duration::from_secs(1) {
            self.rate = self.count as f32 / dt.as_secs_f32();
            self.count = 0;
            self.start = now;
        }
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    /// Spectrum (PowerDb) frames received.
    pub frames: u64,
    /// All frames received (any kind).
    pub frames_all: u64,
    pub frame_rate: RateMeter,
    /// Seq gaps on PowerDb frames plus local channel overflow.
    pub drops: u64,
    pub overload: bool,
}

/// A color look-up table built from a theme palette.
#[derive(Clone)]
pub struct Lut {
    pub name: String,
    rgba: Box<[u8; PALETTE_LEN * 4]>,
}

impl std::fmt::Debug for Lut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lut({})", self.name)
    }
}

impl Lut {
    /// Unknown names fall back to `tron-ice`.
    pub fn new(name: &str) -> Self {
        let (name, rgba) = match sa_shaders::palette_rgba(name) {
            Some(p) => (name.to_string(), p),
            None => (
                "tron-ice".to_string(),
                sa_shaders::palette_rgba("tron-ice").unwrap_or([0; PALETTE_LEN * 4]),
            ),
        };
        Self {
            name,
            rgba: Box::new(rgba),
        }
    }

    /// `t` in 0..=1 (clamped; NaN → 0).
    pub fn color(&self, t: f32) -> [u8; 4] {
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let i = (t * (PALETTE_LEN - 1) as f32).round() as usize * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }
}

/// Latest spectrum of the selected stream.
#[derive(Clone, Debug, Default)]
pub struct Trace {
    pub f_start: f64,
    pub f_step: f64,
    pub db: Vec<f32>,
}

impl Trace {
    pub fn f_end(&self) -> f64 {
        self.f_start + self.f_step * self.db.len().saturating_sub(1) as f64
    }
}

/// An RGBA image (row-major, top row first).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Rgba {
    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

#[derive(Debug)]
pub struct Model {
    /// Stream drawn by the 2D views.
    pub stream_id: u16,
    pub db_range: (f32, f32),
    pub spectrum: Option<Trace>,
    /// Peak hold (dB per bin), decaying by `hold_decay_db` per frame.
    pub peak_hold: Vec<f32>,
    pub hold_decay_db: f32,
    /// (Hz, dB), strongest first.
    pub peaks: Vec<(f64, f32)>,
    pub waterfall: RingBuffer<Vec<u8>>,
    wf_width: usize,
    pub lut: Lut,
    strip_lut: Lut,
    /// Band levels per frame (dB).
    pub bands: RingBuffer<Vec<f32>>,
    pub band_edges: Option<Vec<f64>>,
    pub scope: Vec<f32>,
    /// Scope sample rate (Hz) after the analyzer's stride.
    pub scope_rate: f64,
    iq_density: Vec<f32>,
    pub iq_seen: bool,
    /// Decay applied to the constellation density per IQ frame.
    pub persistence: f32,
    last_seq: HashMap<u16, u64>,
    pub stats: Stats,
    /// Source time of the latest spectrum (seconds).
    pub t_s: f64,
    /// Bumped on every ingested frame; image caches compare against it.
    pub version: u64,
}

impl Model {
    pub fn new(palette: &str) -> Self {
        Self {
            stream_id: 0,
            db_range: (-110.0, 0.0),
            spectrum: None,
            peak_hold: Vec::new(),
            hold_decay_db: 0.25,
            peaks: Vec::new(),
            waterfall: RingBuffer::new(WF_HISTORY),
            wf_width: 0,
            lut: Lut::new(palette),
            strip_lut: Lut::new("synthwave"),
            bands: RingBuffer::new(STRIP_HISTORY),
            band_edges: None,
            scope: Vec::new(),
            scope_rate: 0.0,
            iq_density: vec![0.0; CONST_SIZE * CONST_SIZE],
            iq_seen: false,
            persistence: 0.85,
            last_seq: HashMap::new(),
            stats: Stats::default(),
            t_s: 0.0,
            version: 0,
        }
    }

    /// Change the waterfall/mesh palette (history is recolored from now on).
    pub fn set_palette(&mut self, name: &str) {
        self.lut = Lut::new(name);
    }

    /// Forget all history (new source, FFT size change).
    pub fn reset(&mut self) {
        self.spectrum = None;
        self.peak_hold.clear();
        self.peaks.clear();
        self.waterfall.clear();
        self.bands.clear();
        self.band_edges = None;
        self.scope.clear();
        self.iq_density.iter_mut().for_each(|v| *v = 0.0);
        self.iq_seen = false;
        self.last_seq.clear();
        self.version += 1;
    }

    /// Count frames lost upstream (local channel overflow).
    pub fn add_drops(&mut self, n: u64) {
        self.stats.drops = self.stats.drops.saturating_add(n);
    }

    pub fn ingest(&mut self, f: &SpectrumFrame, now: Instant) {
        self.stats.frames_all += 1;
        if f.stream_id != self.stream_id {
            return;
        }
        self.version += 1;
        match f.kind {
            FrameKind::PowerDb => self.ingest_power(f, now),
            FrameKind::BandsDb => {
                if self.bands.newest().is_some_and(|b| b.len() != f.data.len()) {
                    self.bands.clear();
                }
                self.band_edges = f.band_edges_hz.clone();
                self.bands
                    .push(f.data.iter().map(|v| sanitize(*v)).collect());
            }
            FrameKind::Peaks => {
                // `peak_hz` prefers the exact f64 TLV 4 (wire v1.1) over the f32 copy in `data`.
                let mut p: Vec<(f64, f32)> = (0..f.peak_count())
                    .filter_map(|i| Some((f.peak_hz(i)?, f.data[2 * i + 1])))
                    .filter(|(hz, db)| hz.is_finite() && db.is_finite())
                    .collect();
                p.sort_by(|a, b| b.1.total_cmp(&a.1));
                p.truncate(MAX_PEAK_LABELS);
                self.peaks = p;
            }
            FrameKind::TimeSamples => {
                self.scope = f.data.iter().map(|v| sanitize_lin(*v)).collect();
                self.scope_rate = f.f_step_hz;
            }
            FrameKind::IqPoints => self.ingest_iq(&f.data),
        }
    }

    fn ingest_power(&mut self, f: &SpectrumFrame, now: Instant) {
        self.stats.frames += 1;
        self.stats.frame_rate.tick(now);
        self.stats.overload = f.overload;
        self.t_s = f.t_ns as f64 * 1e-9;
        if let Some(last) = self.last_seq.insert(f.kind as u8 as u16, f.seq)
            && f.seq > last.saturating_add(1)
        {
            self.stats.drops += f.seq - last - 1;
        }
        let db: Vec<f32> = f.data.iter().map(|v| sanitize(*v)).collect();
        if self.peak_hold.len() != db.len() {
            self.peak_hold = db.clone();
        } else {
            for (h, v) in self.peak_hold.iter_mut().zip(&db) {
                *h = (*h - self.hold_decay_db).max(*v);
            }
        }
        // Waterfall row (max-hold decimated, palette mapped).
        let row = sa_dsp::decimate_max(&db, WF_WIDTH);
        if row.len() != self.wf_width {
            self.waterfall.clear();
            self.wf_width = row.len();
        }
        let (lo, hi) = self.db_range;
        let span = (hi - lo).max(1e-3);
        let mut px = Vec::with_capacity(row.len() * 4);
        for v in &row {
            px.extend_from_slice(&self.lut.color((v - lo) / span));
        }
        self.waterfall.push(px);
        self.spectrum = Some(Trace {
            f_start: f.f_start_hz,
            f_step: f.f_step_hz,
            db,
        });
    }

    fn ingest_iq(&mut self, data: &[f32]) {
        self.iq_seen = true;
        let k = self.persistence.clamp(0.0, 0.999);
        self.iq_density.iter_mut().for_each(|v| *v *= k);
        let n = CONST_SIZE as f32;
        // Unit circle maps to 80% of the half-size.
        let scale = 0.4 * n;
        for c in data.chunks_exact(2) {
            let (i, q) = (c[0], c[1]);
            if !(i.is_finite() && q.is_finite()) {
                continue;
            }
            let x = (n / 2.0 + i * scale).floor();
            let y = (n / 2.0 - q * scale).floor();
            if x >= 0.0 && y >= 0.0 && x < n && y < n {
                self.iq_density[y as usize * CONST_SIZE + x as usize] += 1.0;
            }
        }
    }

    /// Spectrum decimated (max-hold) to at most `width` points.
    pub fn spectrum_trace(&self, width: usize) -> Vec<f32> {
        self.spectrum
            .as_ref()
            .map(|t| sa_dsp::decimate_max(&t.db, width))
            .unwrap_or_default()
    }

    pub fn peak_hold_trace(&self, width: usize) -> Vec<f32> {
        sa_dsp::decimate_max(&self.peak_hold, width)
    }

    /// Scope window: starts at the first rising zero crossing (trigger) and holds at most
    /// `width / 2` samples (≥ 2 px per sample keeps the trace readable).
    pub fn scope_trace(&self, width: usize) -> Vec<f32> {
        let s = &self.scope;
        let n = (width / 2).max(16);
        let half = s.len() / 2;
        let start = s
            .windows(2)
            .take(half)
            .position(|w| w[0] <= 0.0 && w[1] > 0.0)
            .unwrap_or(0);
        s[start..].iter().take(n).copied().collect()
    }

    /// Waterfall image, newest row on top.
    pub fn waterfall_image(&self) -> Rgba {
        let h = self.waterfall.len();
        if h == 0 || self.wf_width == 0 {
            return Rgba::default();
        }
        let mut pixels = Vec::with_capacity(self.wf_width * WF_HISTORY * 4);
        for row in self.waterfall.iter_newest() {
            pixels.extend_from_slice(row);
        }
        // Pad to full history so the image scrolls in from the top at a fixed scale.
        let bg = self.lut.color(0.0);
        for _ in h..WF_HISTORY {
            for _ in 0..self.wf_width {
                pixels.extend_from_slice(&bg);
            }
        }
        Rgba {
            width: self.wf_width as u32,
            height: WF_HISTORY as u32,
            pixels,
        }
    }

    /// Band strip: x = time (newest at right), y = band (lowest at bottom).
    pub fn strip_image(&self) -> Rgba {
        let Some(nb) = self.bands.newest().map(Vec::len).filter(|n| *n > 0) else {
            return Rgba::default();
        };
        let w = STRIP_HISTORY;
        let (lo, hi) = self.db_range;
        let span = (hi - lo).max(1e-3);
        let bg = self.strip_lut.color(0.0);
        let mut pixels = vec![0u8; w * nb * 4];
        for px in pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&bg);
        }
        let pad = w - self.bands.len();
        for (col, bands) in self.bands.iter().enumerate() {
            let x = pad + col;
            for (b, v) in bands.iter().enumerate().take(nb) {
                let y = nb - 1 - b;
                let i = (y * w + x) * 4;
                pixels[i..i + 4].copy_from_slice(&self.strip_lut.color((v - lo) / span));
            }
        }
        Rgba {
            width: w as u32,
            height: nb as u32,
            pixels,
        }
    }

    /// Constellation density image (log-scaled), or empty if no IQ frames arrived.
    pub fn constellation_image(&self) -> Rgba {
        if !self.iq_seen {
            return Rgba::default();
        }
        let max = self.iq_density.iter().copied().fold(0.0f32, f32::max);
        let norm = (1.0 + max).ln().max(1e-6);
        let mut pixels = Vec::with_capacity(CONST_SIZE * CONST_SIZE * 4);
        for v in &self.iq_density {
            let t = (1.0 + v).ln() / norm;
            let mut c = self.lut.color(t);
            // Transparent where empty so the grid shows through.
            c[3] = (t.sqrt() * 255.0) as u8;
            pixels.extend_from_slice(&c);
        }
        Rgba {
            width: CONST_SIZE as u32,
            height: CONST_SIZE as u32,
            pixels,
        }
    }
}

fn sanitize(v: f32) -> f32 {
    if v.is_finite() { v } else { -160.0 }
}

fn sanitize_lin(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: FrameKind, seq: u64, data: Vec<f32>) -> SpectrumFrame {
        SpectrumFrame::new(kind, data)
            .with_seq(seq)
            .with_freq(0.0, 10.0)
    }

    #[test]
    fn c01_power_frames_feed_trace_hold_waterfall_and_drops() {
        let mut m = Model::new("tron-ice");
        let now = Instant::now();
        m.ingest(&frame(FrameKind::PowerDb, 0, vec![-50.0; 2048]), now);
        let mut hot = vec![-90.0; 2048];
        hot[100] = -3.0;
        hot[5] = f32::NAN;
        m.ingest(&frame(FrameKind::PowerDb, 3, hot), now);
        assert_eq!(m.stats.frames, 2);
        assert_eq!(m.stats.drops, 2, "seq 0 -> 3 loses two frames");
        let t = m.spectrum_trace(256);
        assert_eq!(t.len(), 256);
        assert_eq!(t[100 * 256 / 2048], -3.0);
        assert!(t.iter().all(|v| v.is_finite()));
        // Hold keeps the older -50 dB level minus decay.
        assert!(m.peak_hold_trace(2048)[0] > -51.0);
        let wf = m.waterfall_image();
        assert_eq!((wf.width, wf.height), (WF_WIDTH as u32, WF_HISTORY as u32));
        assert_eq!(wf.pixels.len(), WF_WIDTH * WF_HISTORY * 4);
    }

    #[test]
    fn c01_bands_scope_iq_and_peaks() {
        let mut m = Model::new("nope-falls-back");
        assert_eq!(m.lut.name, "tron-ice");
        let now = Instant::now();
        m.ingest(&frame(FrameKind::BandsDb, 0, vec![-20.0; 10]), now);
        let s = m.strip_image();
        assert_eq!((s.width, s.height), (STRIP_HISTORY as u32, 10));
        m.ingest(
            &frame(
                FrameKind::TimeSamples,
                0,
                (0..5000).map(|i| (i as f32).sin()).collect(),
            ),
            now,
        );
        let tr = m.scope_trace(200);
        assert_eq!(tr.len(), 100);
        assert!(tr[0] <= 0.0 && tr[1] > 0.0, "triggered on a rising edge");
        assert!(m.constellation_image().is_empty());
        m.ingest(
            &frame(FrameKind::IqPoints, 0, vec![0.7, 0.7, -0.7, 0.7, 9.0, 9.0]),
            now,
        );
        assert_eq!(
            m.constellation_image().pixels.len(),
            CONST_SIZE * CONST_SIZE * 4
        );
        m.ingest(
            &frame(
                FrameKind::Peaks,
                0,
                vec![100.0, -40.0, 200.0, -10.0, f32::NAN, 0.0],
            ),
            now,
        );
        assert_eq!(m.peaks, vec![(200.0, -10.0), (100.0, -40.0)]);
        m.reset();
        assert!(m.spectrum.is_none() && m.bands.is_empty() && m.peaks.is_empty());
    }

    #[test]
    fn pr03_peak_readout_prefers_tlv4_f64() {
        let mut m = Model::new("tron-ice");
        let now = Instant::now();
        let exact = [100_000_001.5, 433_920_000.25];
        let data = vec![exact[0] as f32, -10.0, exact[1] as f32, -20.0];
        m.ingest(
            &frame(FrameKind::Peaks, 0, data.clone()).with_peak_hz_f64(Some(exact.to_vec())),
            now,
        );
        assert_eq!(m.peaks, vec![(exact[0], -10.0), (exact[1], -20.0)]);
        // v1.0 frame (no TLV 4): falls back to the f32 hz in `data`.
        m.ingest(&frame(FrameKind::Peaks, 1, data), now);
        assert_eq!(
            m.peaks,
            vec![
                (f64::from(exact[0] as f32), -10.0),
                (f64::from(exact[1] as f32), -20.0)
            ]
        );
    }

    #[test]
    fn c01_other_streams_are_ignored_by_2d_views() {
        let mut m = Model::new("tron-ice");
        let mut f = frame(FrameKind::PowerDb, 0, vec![0.0; 8]);
        f.stream_id = 3;
        m.ingest(&f, Instant::now());
        assert!(m.spectrum.is_none());
        assert_eq!(m.stats.frames_all, 1);
    }

    #[test]
    fn c01_view_kind_digits() {
        assert_eq!(ViewKind::from_digit(1), Some(ViewKind::Mesh3d));
        assert_eq!(ViewKind::from_digit(7), Some(ViewKind::Tunnel));
        assert_eq!(ViewKind::from_digit(0), None);
        assert_eq!(ViewKind::from_digit(8), None);
        for k in ViewKind::ALL {
            assert!(!k.label().is_empty());
            let _ = k.spec(0, "tron-ice");
        }
    }
}
