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
        Ok(())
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

    #[test]
    fn frame_kind_u8() {
        for k in 1..=5u8 {
            assert_eq!(FrameKind::from_u8(k).unwrap() as u8, k);
        }
        assert!(FrameKind::from_u8(0).is_none() && FrameKind::from_u8(6).is_none());
    }
}
