//! AUTHORITATIVE cross-crate contract. Implementations must match these names and shapes.
//! Crates: sa-core (types), sa-dsp (Analyzer), sa-ingest (Source), sa-proto (codec), sa-render (Renderer).
use num_complex::Complex32;

// ---------- sa-core ----------
#[derive(Clone, Debug, PartialEq)]
pub enum Samples {
    /// Interleaved f32 in [-1, 1] (audio) or raw units (data streams).
    Real { channels: u16, data: Vec<f32> },
    /// Baseband IQ, normalized to |z| <= ~1.
    Complex(Vec<Complex32>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub seq: u64,          // strictly +1 per block per source; gaps = dropped blocks
    pub t0_ns: u64,        // source clock (sample index * 1e9 / rate), NOT wall clock
    pub sample_rate: f64,  // > 0, <= 61.44e6
    pub center_hz: f64,    // 0 for real/audio
    pub samples: Samples,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct SourceInfo {
    pub id: String,            // "gen", "wav:path", "rtl_tcp:host:port", ...
    pub kind: SourceKind,
    pub sample_rate: f64,
    pub center_hz: f64,
    pub channels: u16,
    pub complex: bool,
    pub seekable: bool,
    pub duration_s: Option<f64>,
}
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind { Generator, Audio, File, Stdin, Tcp, RtlTcp, Soapy, WebSocket }

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Window { Rect, Hann, Hamming, Blackman, BlackmanHarris, FlatTop, Kaiser { beta: f32 } }

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Averaging { None, Exponential { alpha: f32 }, PeakHold, MaxDecay { db_per_s: f32 } }

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BandSpec { Octave, ThirdOctave, Linear { count: u16 }, Edges { hz: Vec<f64> } }

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AnalyzerConfig {
    pub fft_size: u32,          // power of two, 64..=65536
    pub window: Window,
    pub overlap: f32,           // 0.0..=0.95
    pub averaging: Averaging,
    pub db_ref: f32,            // dBFS reference, default 0.0
    pub db_floor: f32,          // default -160.0; replaces -inf
    pub bands: Option<BandSpec>,
    pub peaks: u8,              // 0..=32 peaks emitted per frame
    pub output_rate_hz: f32,    // 1.0..=240.0 max frames/s per stream
    pub emit_time: bool,        // also emit TimeSamples (scope)
    pub emit_iq: bool,          // also emit IqPoints (constellation), complex only
    pub zoom: Option<Zoom>,     // T14 zoom FFT; serde default None (backward compatible)
}
impl Default for AnalyzerConfig { fn default() -> Self { unimplemented!("fft 4096, Hann, 0.5, Exponential{0.3}, 0, -160, None, 8, 60, true, false, None") } }
impl AnalyzerConfig {
    pub fn validate(&self) -> Result<(), ConfigError> { unimplemented!() } // includes Zoom::validate
    /// validate() + Zoom::validate_for_source (Z-04). Analyzer::new/reconfigure call this when fs is known.
    pub fn validate_for_source(&self, sample_rate: f64, source_center_hz: f64, complex: bool) -> Result<(), ConfigError> { unimplemented!() }
}

/// As-built (T14). Mix `center_hz` (absolute) to DC, decimate by floor(fs/span_hz), FFT.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct Zoom { pub center_hz: f64, pub span_hz: f64 }
impl Zoom {
    /// "CENTER:SPAN" with k/M/G suffixes, e.g. "100.1M:10k". Shared by CLI and native clients.
    pub fn parse(s: &str) -> Result<Self, ConfigError> { unimplemented!() }
    /// finite center, finite span > 0
    pub fn validate(&self) -> Result<(), ConfigError> { unimplemented!() }
    /// span <= fs, fs/span <= limits::MAX_ZOOM_DECIMATION (2^24), center within [0, fs/2] (real)
    /// or source_center ± fs/2 (complex).
    pub fn validate_for_source(&self, sample_rate: f64, source_center_hz: f64, complex: bool) -> Result<(), ConfigError> { unimplemented!() }
}
/// "1.5k" -> 1500.0 (k/K, M, G, optional "Hz").
pub fn parse_hz(s: &str) -> Result<f64, ConfigError> { unimplemented!() }

#[derive(thiserror::Error, Debug, PartialEq)]
pub enum ConfigError {
    #[error("fft_size {0} must be a power of two in 64..=65536")] FftSize(u32),
    #[error("overlap {0} must be in 0..=0.95")] Overlap(f32),
    #[error("output_rate_hz {0} must be in 1..=240")] OutputRate(f32),
    #[error("invalid band spec: {0}")] Bands(String),
    #[error("invalid zoom: {0}")] Zoom(String),   // T14
}

// ---------- frames (sa-core types, encoded by sa-proto) ----------
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind { PowerDb = 1, BandsDb = 2, Peaks = 3, TimeSamples = 4, IqPoints = 5 }

/// As-built (T13): `#[non_exhaustive]`; build with `SpectrumFrame::new(kind, data)` + `with_*`.
/// Struct literals (including `..base` update syntax) are not allowed outside sa-core, so adding
/// a field is not a breaking change. Fields stay `pub` for reads and in-place mutation.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SpectrumFrame {
    pub seq: u64,
    pub t_ns: u64,
    pub stream_id: u16,
    pub kind: FrameKind,
    pub f_start_hz: f64,   // PowerDb/BandsDb: absolute freq of bin 0 (fftshifted for complex)
    pub f_step_hz: f64,    // 0 for non-uniform bands (edges carried in BandsDb TLV)
    /// PowerDb: dB per bin. BandsDb: dB per band. Peaks: [hz, db]*. TimeSamples: samples. IqPoints: [i, q]*.
    pub data: Vec<f32>,
    pub complex_source: bool,             // flags bit0
    pub fftshifted: bool,                 // flags bit1
    pub band_edges_hz: Option<Vec<f64>>,  // TLV 1
    pub overload: bool,                   // TLV 3
    /// Wire v1.1 (T13), TLV 4: exact peak frequencies, Peaks only, one per [hz, db] pair in `data`.
    pub peak_hz_f64: Option<Vec<f64>>,
}
impl SpectrumFrame {
    /// Every other field zero / false / None.
    pub fn new(kind: FrameKind, data: Vec<f32>) -> Self { unimplemented!() }
    pub fn with_seq(self, seq: u64) -> Self { unimplemented!() }
    pub fn with_t_ns(self, t_ns: u64) -> Self { unimplemented!() }
    pub fn with_stream_id(self, id: u16) -> Self { unimplemented!() }
    pub fn with_kind(self, kind: FrameKind) -> Self { unimplemented!() }
    pub fn with_freq(self, f_start_hz: f64, f_step_hz: f64) -> Self { unimplemented!() }
    pub fn with_data(self, data: Vec<f32>) -> Self { unimplemented!() }
    pub fn with_complex_source(self, b: bool) -> Self { unimplemented!() }
    pub fn with_fftshifted(self, b: bool) -> Self { unimplemented!() }
    pub fn with_band_edges(self, e: Option<Vec<f64>>) -> Self { unimplemented!() }
    pub fn with_overload(self, b: bool) -> Self { unimplemented!() }
    pub fn with_peak_hz_f64(self, hz: Option<Vec<f64>>) -> Self { unimplemented!() }
    /// data.len() / 2
    pub fn peak_count(&self) -> usize { unimplemented!() }
    /// Peak i's frequency: `peak_hz_f64[i]` when present with the right length, else data[2i] as f64.
    pub fn peak_hz(&self, i: usize) -> Option<f64> { unimplemented!() }
}

// ---------- sa-dsp ----------
pub struct Analyzer { /* private */ }
impl Analyzer {
    pub fn new(cfg: AnalyzerConfig, info: &SourceInfo) -> Result<Self, ConfigError> { unimplemented!() }
    /// Changing zoom (in, out, or to another band) discards buffered samples and mixer/filter state.
    pub fn reconfigure(&mut self, cfg: AnalyzerConfig) -> Result<(), ConfigError> { unimplemented!() }
    /// T14: zoom set and valid for the current source (a zoom that stops fitting after a
    /// mid-stream rate change is ignored → full band). Zoomed frames: complex_source and
    /// fftshifted true, f_start_hz = center - fs_out/2, f_step_hz = fs_out / fft_size.
    pub fn zoom_active(&self) -> bool { unimplemented!() }
    /// decimation (effective D'), fs_out, center_hz, stage_lengths()
    pub fn zoom_plan(&self) -> Option<&sa_dsp::zoom::ZoomPlan> { unimplemented!() }
    /// Push any-size block; returns 0..n frames, rate-limited to output_rate_hz. Never panics on NaN/Inf.
    pub fn push(&mut self, block: &Block) -> Vec<SpectrumFrame> { unimplemented!() }
    pub fn stats(&self) -> AnalyzerStats { unimplemented!() }
}
#[derive(Clone, Debug, Default, serde::Serialize, schemars::JsonSchema)]
pub struct AnalyzerStats { pub frames_out: u64, pub sanitized_samples: u64, pub dropped_blocks: u64 }

/// FFT implementation (runtime). Auto = rustfft SIMD detection; Scalar = portable path wasm32 runs.
pub enum FftBackend { Auto, Scalar }
impl Analyzer {
    pub fn set_fft_backend(&mut self, b: FftBackend) { unimplemented!() } // re-plans, keeps buffers
    pub fn fft_backend(&self) -> FftBackend { unimplemented!() }
}

/// Display decimation: max-hold per output bin (never mean).
pub fn decimate_max(db: &[f32], out_bins: usize) -> Vec<f32> { unimplemented!() }

// ---------- sa-ingest ----------
#[derive(thiserror::Error, Debug)]
pub enum SourceError {
    #[error("malformed input: {0}")] Malformed(String),
    #[error("limit exceeded: {what} {got} > {max}")] Limit { what: &'static str, got: u64, max: u64 },
    #[error("disconnected")] Disconnected,
    #[error("timeout")] Timeout,
    #[error("unsupported: {0}")] Unsupported(String),
    #[error(transparent)] Io(#[from] std::io::Error),
}
pub trait Source: Send {
    fn info(&self) -> &SourceInfo;
    /// Ok(None) = clean end of stream. `max_samples` bounds the block size (per channel).
    fn read(&mut self, max_samples: usize) -> Result<Option<Block>, SourceError>;
    fn seek(&mut self, _t_s: f64) -> Result<(), SourceError> { Err(SourceError::Unsupported("seek".into())) }
}
/// URI grammar: gen:sine?f=1000&fs=48000 | file:/x.wav | iq:/x.cu8?fs=2.4e6&fc=100e6 | sigmf:/x.sigmf-meta
/// | csv:/x.csv?col=2&fs=1000 | stdin:f32le?fs=48000&ch=1 | tcp:host:port?fmt=cs16&fs=… | rtl_tcp:host:port?fc=…&fs=…&gain=…
/// | audio:default | soapy:driver=rtlsdr?fc=…
pub fn open_source(uri: &str) -> Result<Box<dyn Source>, SourceError> { unimplemented!() }

// ---------- sa-render ----------
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum ViewSpec {
    Mesh3d { stream_id: u16, history: u16, height_scale: f32, palette: String, wire_density: f32 },
    Spectrum2d { stream_id: u16, peak_hold: bool },
    Waterfall { stream_id: u16, history: u16, palette: String },
    Strip { stream_id: u16, seconds: f32 },         // x=time, y=band slices (BandsDb)
    Scope { stream_id: u16, seconds: f32, trigger: Option<f32> },
    Constellation { stream_id: u16, persistence: f32 },
    Tunnel { stream_id: u16, history: u16 },        // spectrum wrapped on a cylinder flying toward camera
}
pub struct Scene { pub views: Vec<(ViewSpec, Rect)>, pub theme: Theme, pub bloom: f32, pub camera: Camera }
pub trait FrameSink { fn push(&mut self, frame: &SpectrumFrame); }
pub struct Renderer { /* wgpu */ }
impl Renderer {
    pub async fn new_headless(w: u32, h: u32) -> Result<Self, RenderError> { unimplemented!() }
    pub fn new_for_surface(/* wgpu::Surface */) -> Result<Self, RenderError> { unimplemented!() }
    pub fn set_scene(&mut self, scene: Scene) { unimplemented!() }
    pub fn render(&mut self, dt_s: f32) -> Result<(), RenderError> { unimplemented!() }
    pub fn read_rgba(&mut self) -> Result<Vec<u8>, RenderError> { unimplemented!() } // for GPUI + golden tests
}
impl FrameSink for Renderer { fn push(&mut self, _f: &SpectrumFrame) { unimplemented!() } }
