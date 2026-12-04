//! sa-core: shared types for Hertzscape. No I/O, no DSP.
//! Authoritative contract: specs/001-neon-spectrum/contracts/rust-api.rs
//! (Source trait and SourceError live here, not in sa-ingest, so the server and front-ends
//! can depend on the contract without pulling in decoders.)

pub use num_complex::Complex32;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Hard caps on untrusted sizes (plan §5 constraint 3).
pub mod limits {
    pub const FFT_MIN: u32 = 64;
    pub const FFT_MAX: u32 = 65_536;
    pub const OVERLAP_MAX: f32 = 0.95;
    pub const MAX_SAMPLE_RATE: f64 = 61.44e6;
    pub const MAX_FRAME_VALUES: u32 = 262_144;
    pub const MAX_WS_MESSAGE: usize = 1 << 20;
    pub const MAX_SIGMF_META: usize = 1 << 20;
    pub const MAX_HISTORY_ROWS: u16 = 4096;
    pub const MAX_CLIENTS: usize = 32;
    pub const MAX_PEAKS: u8 = 32;
    /// Largest zoom decimation `fs / span` (T14): bounds the filter chain and the time needed
    /// to fill one zoomed FFT.
    pub const MAX_ZOOM_DECIMATION: f64 = 16_777_216.0;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    /// Interleaved f32. Audio is in [-1, 1]; data streams are in raw units.
    Real { channels: u16, data: Vec<f32> },
    /// Baseband IQ, normalized to |z| <= ~1.
    Complex(Vec<Complex32>),
}

impl Samples {
    /// Samples per channel.
    pub fn frames(&self) -> usize {
        match self {
            Samples::Real { channels, data } => data.len() / (*channels).max(1) as usize,
            Samples::Complex(v) => v.len(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// Strictly +1 per block per source; gaps mean dropped blocks.
    pub seq: u64,
    /// Source clock (sample index * 1e9 / rate), not wall clock.
    pub t0_ns: u64,
    pub sample_rate: f64,
    /// 0 for real/audio sources.
    pub center_hz: f64,
    pub samples: Samples,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Generator,
    Audio,
    File,
    Stdin,
    Tcp,
    RtlTcp,
    Soapy,
    WebSocket,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceInfo {
    pub id: String,
    pub kind: SourceKind,
    pub sample_rate: f64,
    pub center_hz: f64,
    pub channels: u16,
    pub complex: bool,
    pub seekable: bool,
    pub duration_s: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Window {
    Rect,
    Hann,
    Hamming,
    Blackman,
    BlackmanHarris,
    FlatTop,
    Kaiser { beta: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Averaging {
    None,
    Exponential { alpha: f32 },
    PeakHold,
    MaxDecay { db_per_s: f32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BandSpec {
    Octave,
    ThirdOctave,
    Linear { count: u16 },
    Edges { hz: Vec<f64> },
}

/// Zoom FFT band (T14): the analyzer mixes `center_hz` to DC, decimates by `floor(fs / span_hz)`
/// and runs the FFT on the decimated stream, so bins are `(fs / D) / fft_size` wide instead of
/// `fs / fft_size`. `center_hz` is absolute (same axis as `SourceInfo::center_hz`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Zoom {
    pub center_hz: f64,
    pub span_hz: f64,
}

impl Zoom {
    /// Parses `CENTER:SPAN` with optional `k`/`M`/`G` suffixes (e.g. `10k:1k`, `100.1M:200k`).
    pub fn parse(s: &str) -> Result<Self, ConfigError> {
        let (c, sp) = s
            .split_once(':')
            .ok_or_else(|| ConfigError::Zoom(format!("{s:?}: expected CENTER:SPAN")))?;
        let z = Zoom {
            center_hz: parse_hz(c)?,
            span_hz: parse_hz(sp)?,
        };
        z.validate()?;
        Ok(z)
    }

    /// Source-independent checks: finite centre, finite span > 0.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.center_hz.is_finite() {
            return Err(ConfigError::Zoom(format!("center_hz {}", self.center_hz)));
        }
        if !(self.span_hz.is_finite() && self.span_hz > 0.0) {
            return Err(ConfigError::Zoom(format!(
                "span_hz {} must be finite and > 0",
                self.span_hz
            )));
        }
        Ok(())
    }

    /// Checks the zoom against a source: `span_hz <= sample_rate`, `fs / span` within
    /// [`limits::MAX_ZOOM_DECIMATION`], and `center_hz` inside the source band
    /// (`[0, fs/2]` for real sources, `source_center ± fs/2` for complex IQ).
    pub fn validate_for_source(
        &self,
        sample_rate: f64,
        source_center_hz: f64,
        complex: bool,
    ) -> Result<(), ConfigError> {
        self.validate()?;
        if !(sample_rate.is_finite() && sample_rate > 0.0) {
            return Err(ConfigError::Zoom(format!(
                "source sample rate {sample_rate}"
            )));
        }
        if self.span_hz > sample_rate {
            return Err(ConfigError::Zoom(format!(
                "span_hz {} exceeds the sample rate {sample_rate}",
                self.span_hz
            )));
        }
        if sample_rate / self.span_hz > limits::MAX_ZOOM_DECIMATION {
            return Err(ConfigError::Zoom(format!(
                "span_hz {} is below sample_rate / {}",
                self.span_hz,
                limits::MAX_ZOOM_DECIMATION
            )));
        }
        let (lo, hi) = if complex {
            let c = if source_center_hz.is_finite() {
                source_center_hz
            } else {
                0.0
            };
            (c - sample_rate / 2.0, c + sample_rate / 2.0)
        } else {
            (0.0, sample_rate / 2.0)
        };
        if !(lo..=hi).contains(&self.center_hz) {
            return Err(ConfigError::Zoom(format!(
                "center_hz {} outside the source band {lo}..={hi}",
                self.center_hz
            )));
        }
        Ok(())
    }
}

impl Zoom {
    /// Keyboard zoom policy shared by the native clients (`z` in, `Z` out). Zooming in from
    /// the full band starts at `fs / 8` centred on `focus_hz` (e.g. the strongest peak, clamped
    /// into the source band; band middle when `None`), then halves the span keeping the centre.
    /// Zooming out doubles the span and returns `None` (full band) once it would reach `fs`.
    /// A step that would fail [`Zoom::validate_for_source`] leaves `current` unchanged.
    pub fn stepped(
        current: Option<Zoom>,
        sample_rate: f64,
        source_center_hz: f64,
        complex: bool,
        focus_hz: Option<f64>,
        zoom_in: bool,
    ) -> Option<Zoom> {
        if !(sample_rate.is_finite() && sample_rate > 0.0) {
            return current;
        }
        let (lo, hi) = if complex {
            (
                source_center_hz - sample_rate / 2.0,
                source_center_hz + sample_rate / 2.0,
            )
        } else {
            (0.0, sample_rate / 2.0)
        };
        let next = match (current, zoom_in) {
            (None, true) => Zoom {
                center_hz: focus_hz
                    .filter(|f| f.is_finite())
                    .unwrap_or((lo + hi) / 2.0)
                    .clamp(lo, hi),
                span_hz: sample_rate / 8.0,
            },
            (Some(z), true) => Zoom {
                span_hz: z.span_hz / 2.0,
                ..z
            },
            (None, false) => return None,
            (Some(z), false) if z.span_hz * 2.0 >= sample_rate => return None,
            (Some(z), false) => Zoom {
                span_hz: z.span_hz * 2.0,
                ..z
            },
        };
        match next.validate_for_source(sample_rate, source_center_hz, complex) {
            Ok(()) => Some(next),
            Err(_) => current,
        }
    }
}

/// `"1.5k"` → 1500.0. Suffixes `k`/`K`, `M`, `G`, optional trailing `Hz`.
pub fn parse_hz(s: &str) -> Result<f64, ConfigError> {
    let t = s.trim();
    let t = t
        .strip_suffix("Hz")
        .or_else(|| t.strip_suffix("hz"))
        .unwrap_or(t)
        .trim_end();
    let (num, mul) = match t.chars().last() {
        Some('k' | 'K') => (&t[..t.len() - 1], 1e3),
        Some('M') => (&t[..t.len() - 1], 1e6),
        Some('G') => (&t[..t.len() - 1], 1e9),
        _ => (t, 1.0),
    };
    let v: f64 = num
        .trim()
        .parse()
        .map_err(|_| ConfigError::Zoom(format!("{s:?} is not a frequency")))?;
    let v = v * mul;
    if v.is_finite() {
        Ok(v)
    } else {
        Err(ConfigError::Zoom(format!("{s:?} is not finite")))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AnalyzerConfig {
    /// Power of two, 64..=65536.
    pub fft_size: u32,
    pub window: Window,
    /// 0.0..=0.95
    pub overlap: f32,
    pub averaging: Averaging,
    pub db_ref: f32,
    /// Replaces -inf. Default -160.
    pub db_floor: f32,
    pub bands: Option<BandSpec>,
    /// 0..=32 peaks per frame.
    pub peaks: u8,
    /// 1..=240 max frames/s per stream.
    pub output_rate_hz: f32,
    pub emit_time: bool,
    pub emit_iq: bool,
    /// Zoom FFT band (T14). `None` (the default, and what older clients send) = full band.
    pub zoom: Option<Zoom>,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        Self {
            fft_size: 4096,
            window: Window::Hann,
            overlap: 0.5,
            averaging: Averaging::Exponential { alpha: 0.3 },
            db_ref: 0.0,
            db_floor: -160.0,
            bands: None,
            peaks: 8,
            output_rate_hz: 60.0,
            emit_time: true,
            emit_iq: false,
            zoom: None,
        }
    }
}

#[derive(thiserror::Error, Debug, PartialEq)]
pub enum ConfigError {
    #[error("fft_size {0} must be a power of two in 64..=65536")]
    FftSize(u32),
    #[error("overlap {0} must be in 0..=0.95")]
    Overlap(f32),
    #[error("output_rate_hz {0} must be in 1..=240")]
    OutputRate(f32),
    #[error("peaks {0} must be <= 32")]
    Peaks(u8),
    #[error("invalid band spec: {0}")]
    Bands(String),
    #[error("invalid averaging: {0}")]
    Averaging(String),
    #[error("invalid zoom: {0}")]
    Zoom(String),
}

impl AnalyzerConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let n = self.fft_size;
        if !(limits::FFT_MIN..=limits::FFT_MAX).contains(&n) || !n.is_power_of_two() {
            return Err(ConfigError::FftSize(n));
        }
        if !(0.0..=limits::OVERLAP_MAX).contains(&self.overlap) {
            return Err(ConfigError::Overlap(self.overlap)); // NaN fails `contains`
        }
        if !(1.0..=240.0).contains(&self.output_rate_hz) {
            return Err(ConfigError::OutputRate(self.output_rate_hz));
        }
        if self.peaks > limits::MAX_PEAKS {
            return Err(ConfigError::Peaks(self.peaks));
        }
        match self.averaging {
            Averaging::Exponential { alpha } if !(alpha > 0.0 && alpha <= 1.0) => {
                return Err(ConfigError::Averaging(format!(
                    "alpha {alpha} not in (0,1]"
                )));
            }
            Averaging::MaxDecay { db_per_s } if !(db_per_s.is_finite() && db_per_s > 0.0) => {
                return Err(ConfigError::Averaging(format!("db_per_s {db_per_s}")));
            }
            _ => {}
        }
        match &self.bands {
            Some(BandSpec::Linear { count }) if *count == 0 || *count > 1024 => {
                return Err(ConfigError::Bands(format!(
                    "linear count {count} not in 1..=1024"
                )));
            }
            Some(BandSpec::Edges { hz }) => {
                if hz.len() < 2 || hz.len() > 1025 {
                    return Err(ConfigError::Bands("edges needs 2..=1025 values".into()));
                }
                if !hz
                    .windows(2)
                    .all(|w| w[0].is_finite() && w[1].is_finite() && w[0] < w[1])
                {
                    return Err(ConfigError::Bands(
                        "edges must be finite and strictly increasing".into(),
                    ));
                }
            }
            _ => {}
        }
        if let Some(z) = &self.zoom {
            z.validate()?;
        }
        Ok(())
    }

    /// [`validate`](Self::validate) plus the source-dependent zoom checks
    /// ([`Zoom::validate_for_source`]). The analyzer runs this whenever the source rate is known.
    pub fn validate_for_source(
        &self,
        sample_rate: f64,
        source_center_hz: f64,
        complex: bool,
    ) -> Result<(), ConfigError> {
        self.validate()?;
        match &self.zoom {
            Some(z) => z.validate_for_source(sample_rate, source_center_hz, complex),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum FrameKind {
    PowerDb = 1,
    BandsDb = 2,
    Peaks = 3,
    TimeSamples = 4,
    IqPoints = 5,
}

impl FrameKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::PowerDb,
            2 => Self::BandsDb,
            3 => Self::Peaks,
            4 => Self::TimeSamples,
            5 => Self::IqPoints,
            _ => return None,
        })
    }
}

/// One analyzer output frame (one GLF1 message on the wire).
///
/// `#[non_exhaustive]`: construct with [`SpectrumFrame::new`] plus the `with_*` builder methods,
/// so adding a field (as wire v1.1 did with `peak_hz_f64`) does not break callers. Fields stay
/// public for reading and in-place mutation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SpectrumFrame {
    pub seq: u64,
    pub t_ns: u64,
    pub stream_id: u16,
    pub kind: FrameKind,
    /// PowerDb/BandsDb: absolute frequency of bin 0 (fftshifted for complex sources).
    pub f_start_hz: f64,
    /// 0 for non-uniform bands (edges carried in `band_edges_hz`).
    pub f_step_hz: f64,
    /// PowerDb: dB/bin. BandsDb: dB/band. Peaks: [hz, db]*. TimeSamples: samples. IqPoints: [i, q]*.
    pub data: Vec<f32>,
    pub complex_source: bool,
    pub fftshifted: bool,
    /// BandsDb with non-uniform edges (TLV 1 on the wire).
    pub band_edges_hz: Option<Vec<f64>>,
    pub overload: bool,
    /// Peaks only (wire v1.1, TLV 4): exact f64 peak frequencies, one per `[hz, db]` pair in
    /// `data`, same order. `data` keeps the f32 copies so v1.0 consumers still work.
    pub peak_hz_f64: Option<Vec<f64>>,
}

impl SpectrumFrame {
    /// A frame of `kind` carrying `data`; every other field is zero / false / `None`.
    pub fn new(kind: FrameKind, data: Vec<f32>) -> Self {
        Self {
            seq: 0,
            t_ns: 0,
            stream_id: 0,
            kind,
            f_start_hz: 0.0,
            f_step_hz: 0.0,
            data,
            complex_source: false,
            fftshifted: false,
            band_edges_hz: None,
            overload: false,
            peak_hz_f64: None,
        }
    }
    #[must_use]
    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = seq;
        self
    }
    #[must_use]
    pub fn with_t_ns(mut self, t_ns: u64) -> Self {
        self.t_ns = t_ns;
        self
    }
    #[must_use]
    pub fn with_stream_id(mut self, stream_id: u16) -> Self {
        self.stream_id = stream_id;
        self
    }
    #[must_use]
    pub fn with_kind(mut self, kind: FrameKind) -> Self {
        self.kind = kind;
        self
    }
    /// Sets `f_start_hz` and `f_step_hz`.
    #[must_use]
    pub fn with_freq(mut self, f_start_hz: f64, f_step_hz: f64) -> Self {
        self.f_start_hz = f_start_hz;
        self.f_step_hz = f_step_hz;
        self
    }
    #[must_use]
    pub fn with_data(mut self, data: Vec<f32>) -> Self {
        self.data = data;
        self
    }
    #[must_use]
    pub fn with_complex_source(mut self, complex_source: bool) -> Self {
        self.complex_source = complex_source;
        self
    }
    #[must_use]
    pub fn with_fftshifted(mut self, fftshifted: bool) -> Self {
        self.fftshifted = fftshifted;
        self
    }
    #[must_use]
    pub fn with_band_edges(mut self, band_edges_hz: Option<Vec<f64>>) -> Self {
        self.band_edges_hz = band_edges_hz;
        self
    }
    #[must_use]
    pub fn with_overload(mut self, overload: bool) -> Self {
        self.overload = overload;
        self
    }
    /// Exact peak frequencies (Peaks frames; TLV 4). One entry per `[hz, db]` pair in `data`.
    #[must_use]
    pub fn with_peak_hz_f64(mut self, peak_hz_f64: Option<Vec<f64>>) -> Self {
        self.peak_hz_f64 = peak_hz_f64;
        self
    }
    /// Number of `[hz, db]` pairs (Peaks frames).
    pub fn peak_count(&self) -> usize {
        self.data.len() / 2
    }
    /// Frequency of peak `i`: the exact f64 from TLV 4 when present and consistent, else the
    /// f32 value in `data` widened to f64 (v1.0 frames). `None` if `i` is out of range.
    pub fn peak_hz(&self, i: usize) -> Option<f64> {
        if i >= self.peak_count() {
            return None;
        }
        match &self.peak_hz_f64 {
            Some(v) if v.len() == self.peak_count() => Some(v[i]),
            _ => Some(f64::from(self.data[2 * i])),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AnalyzerStats {
    pub frames_out: u64,
    pub sanitized_samples: u64,
    pub dropped_blocks: u64,
}

#[derive(thiserror::Error, Debug)]
pub enum SourceError {
    #[error("malformed input: {0}")]
    Malformed(String),
    #[error("limit exceeded: {what} {got} > {max}")]
    Limit {
        what: &'static str,
        got: u64,
        max: u64,
    },
    #[error("disconnected")]
    Disconnected,
    #[error("timeout")]
    Timeout,
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub trait Source: Send {
    fn info(&self) -> &SourceInfo;
    /// `Ok(None)` is a clean end of stream. `max_samples` bounds the block size per channel.
    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError>;
    fn seek(&mut self, _t_s: f64) -> Result<(), SourceError> {
        Err(SourceError::Unsupported("seek".into()))
    }
}

/// Client-side view declaration shared by every renderer (wgpu, three.js, GPUI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum ViewSpec {
    Mesh3d {
        stream_id: u16,
        history: u16,
        height_scale: f32,
        palette: String,
        wire_density: f32,
    },
    Spectrum2d {
        stream_id: u16,
        peak_hold: bool,
    },
    Waterfall {
        stream_id: u16,
        history: u16,
        palette: String,
    },
    /// x = time, y = band slices (BandsDb).
    Strip {
        stream_id: u16,
        seconds: f32,
    },
    Scope {
        stream_id: u16,
        seconds: f32,
        trigger: Option<f32>,
    },
    Constellation {
        stream_id: u16,
        persistence: f32,
    },
    /// Spectrum wrapped on a cylinder flying toward the camera.
    Tunnel {
        stream_id: u16,
        history: u16,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(f: impl FnOnce(&mut AnalyzerConfig)) -> AnalyzerConfig {
        let mut c = AnalyzerConfig::default();
        f(&mut c);
        c
    }

    #[test]
    fn d03_fft_size_bounds() {
        assert!(cfg(|c| c.fft_size = 64).validate().is_ok());
        assert!(cfg(|c| c.fft_size = 65536).validate().is_ok());
        for bad in [0, 63, 65537, 131072, 1000] {
            assert_eq!(
                cfg(|c| c.fft_size = bad).validate(),
                Err(ConfigError::FftSize(bad))
            );
        }
    }

    #[test]
    fn d04_overlap_bounds() {
        assert!(cfg(|c| c.overlap = 0.0).validate().is_ok());
        assert!(cfg(|c| c.overlap = 0.95).validate().is_ok());
        assert!(matches!(
            cfg(|c| c.overlap = 0.96).validate(),
            Err(ConfigError::Overlap(_))
        ));
        assert!(matches!(
            cfg(|c| c.overlap = f32::NAN).validate(),
            Err(ConfigError::Overlap(_))
        ));
    }

    #[test]
    fn bands_edges_validation() {
        assert!(
            cfg(|c| c.bands = Some(BandSpec::Edges {
                hz: vec![10.0, 100.0, 1000.0]
            }))
            .validate()
            .is_ok()
        );
        assert!(
            cfg(|c| c.bands = Some(BandSpec::Edges {
                hz: vec![10.0, 10.0]
            }))
            .validate()
            .is_err()
        );
        assert!(
            cfg(|c| c.bands = Some(BandSpec::Linear { count: 0 }))
                .validate()
                .is_err()
        );
    }

    #[test]
    fn config_json_roundtrip_and_defaults() {
        let c = AnalyzerConfig::default();
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<AnalyzerConfig>(&s).unwrap(), c);
        let partial: AnalyzerConfig = serde_json::from_str(r#"{"fft_size":1024}"#).unwrap();
        assert_eq!(partial.fft_size, 1024);
        assert_eq!(partial.window, Window::Hann);
    }

    fn zoom(center_hz: f64, span_hz: f64) -> Zoom {
        Zoom { center_hz, span_hz }
    }

    #[test]
    fn z04_zoom_boundaries() {
        // source-independent: span <= 0, NaN/inf rejected
        for span in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(matches!(
                cfg(|c| c.zoom = Some(zoom(1000.0, span))).validate(),
                Err(ConfigError::Zoom(_))
            ));
        }
        assert!(
            cfg(|c| c.zoom = Some(zoom(f64::NAN, 10.0)))
                .validate()
                .is_err()
        );
        assert!(
            cfg(|c| c.zoom = Some(zoom(1000.0, 1e-3)))
                .validate()
                .is_ok()
        );
        // real 48 kHz source: band [0, 24k], span <= fs
        let fs = 48_000.0;
        let real = |z: Zoom| cfg(|c| c.zoom = Some(z)).validate_for_source(fs, 0.0, false);
        assert!(real(zoom(10_000.0, 1_000.0)).is_ok());
        assert!(real(zoom(0.0, fs)).is_ok(), "span == fs is allowed");
        assert!(real(zoom(24_000.0, 1.0)).is_ok(), "band edge inclusive");
        let rejected = |r: Result<(), ConfigError>| matches!(r, Err(ConfigError::Zoom(_)));
        assert!(rejected(real(zoom(10_000.0, fs + 1.0))), "span > fs");
        assert!(rejected(real(zoom(24_000.1, 100.0))), "centre above fs/2");
        assert!(rejected(real(zoom(-1.0, 100.0))), "negative centre (real)");
        assert!(rejected(real(zoom(1000.0, 0.0))), "span 0");
        assert!(rejected(real(zoom(1000.0, -10.0))), "span < 0");
        assert!(rejected(real(zoom(
            1000.0,
            fs / limits::MAX_ZOOM_DECIMATION / 2.0
        ))));
        // complex 2.4 MS/s at 100 MHz: band 98.8..=101.2 MHz
        let cx = |z: Zoom| cfg(|c| c.zoom = Some(z)).validate_for_source(2.4e6, 100e6, true);
        assert!(cx(zoom(100.5e6, 10e3)).is_ok());
        assert!(cx(zoom(98.8e6, 10e3)).is_ok());
        assert!(rejected(cx(zoom(101.3e6, 10e3))));
        assert!(rejected(cx(zoom(100e6, 2.5e6))));
        assert!(
            cfg(|c| c.zoom = Some(zoom(1.0, 1.0)))
                .validate_for_source(0.0, 0.0, false)
                .is_err()
        );
        // no zoom: source checks are a no-op
        assert!(
            AnalyzerConfig::default()
                .validate_for_source(48_000.0, 0.0, false)
                .is_ok()
        );
    }

    #[test]
    fn zoom_parse_suffixes() {
        assert_eq!(Zoom::parse("10k:1k").unwrap(), zoom(10_000.0, 1_000.0));
        assert_eq!(Zoom::parse("100.1M:200k").unwrap(), zoom(100.1e6, 200e3));
        assert_eq!(Zoom::parse("1500:2.5").unwrap(), zoom(1500.0, 2.5));
        assert_eq!(Zoom::parse(" 1kHz : 10Hz ").unwrap(), zoom(1000.0, 10.0));
        for bad in ["10k", "a:1", "1k:0", "1k:-5", "1k:inf", ":", "1k:1x"] {
            assert!(Zoom::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn zoom_stepped_keyboard_policy() {
        let fs = 48_000.0;
        let z1 = Zoom::stepped(None, fs, 0.0, false, Some(1000.0), true).unwrap();
        assert_eq!(z1, zoom(1000.0, 6000.0));
        let z2 = Zoom::stepped(Some(z1), fs, 0.0, false, Some(5.0), true).unwrap();
        assert_eq!(z2, zoom(1000.0, 3000.0), "centre kept once zoomed");
        assert_eq!(
            Zoom::stepped(Some(z2), fs, 0.0, false, None, false),
            Some(z1)
        );
        let wide = zoom(1000.0, 24_000.0);
        assert_eq!(Zoom::stepped(Some(wide), fs, 0.0, false, None, false), None);
        assert_eq!(Zoom::stepped(None, fs, 0.0, false, None, false), None);
        // focus outside the band is clamped; no focus → band middle
        let z = Zoom::stepped(None, fs, 0.0, false, Some(99_000.0), true).unwrap();
        assert_eq!(z.center_hz, 24_000.0);
        let z = Zoom::stepped(None, 2.4e6, 100e6, true, None, true).unwrap();
        assert_eq!(z.center_hz, 100e6);
        // cannot zoom past MAX_ZOOM_DECIMATION
        let tiny = zoom(1000.0, fs / limits::MAX_ZOOM_DECIMATION);
        assert_eq!(
            Zoom::stepped(Some(tiny), fs, 0.0, false, None, true),
            Some(tiny)
        );
        assert_eq!(
            Zoom::stepped(Some(z1), 0.0, 0.0, false, None, true),
            Some(z1)
        );
    }

    #[test]
    fn zoom_serde_default_none() {
        let c: AnalyzerConfig = serde_json::from_str(r#"{"fft_size":1024}"#).unwrap();
        assert_eq!(c.zoom, None);
        let c: AnalyzerConfig =
            serde_json::from_str(r#"{"zoom":{"center_hz":1000.0,"span_hz":100.0}}"#).unwrap();
        assert_eq!(c.zoom, Some(zoom(1000.0, 100.0)));
    }

    #[test]
    fn frame_kind_u8() {
        for k in 1..=5u8 {
            assert_eq!(FrameKind::from_u8(k).unwrap() as u8, k);
        }
        assert!(FrameKind::from_u8(0).is_none() && FrameKind::from_u8(6).is_none());
    }
}
