//! sa-wasm — `wasm-bindgen` wrapper over [`sa_dsp::Analyzer`] for the web viewer
//! (specs/001-neon-spectrum/plan.md, task T6).
//!
//! Output of every `push_*` call is zero or more `GLF1` frames (encoded by `sa_proto`), each
//! prefixed by its byte length as a little-endian `u32`. The web side splits them with
//! `splitLengthPrefixed` from `web/src/proto/decode.ts`.
//!
//! All logic lives in [`AnalyzerCore`], which returns `Result<_, String>` so it can be unit
//! tested natively; [`WasmAnalyzer`] only maps errors to `JsError`.

// Workspace MSRV is 1.85: `as_chunks` (1.88) and `is_multiple_of` (1.87) are not available there.
#![allow(clippy::chunks_exact_to_as_chunks, clippy::manual_is_multiple_of)]

use sa_core::{AnalyzerConfig, Block, Complex32, Samples, SourceInfo, SourceKind};
use sa_dsp::Analyzer;
use wasm_bindgen::prelude::*;

pub mod parity;

/// Upper bound on samples (f32 values) accepted by one `push_*` call: 16 Mi values (64 MiB).
pub const MAX_PUSH_VALUES: usize = 1 << 24;

/// Platform-independent analyzer wrapper. Errors are human-readable strings.
pub struct AnalyzerCore {
    analyzer: Analyzer,
    sample_rate: f64,
    center_hz: f64,
    channels: u16,
    complex: bool,
    block_seq: u64,
}

fn parse_config(config_json: &str) -> Result<AnalyzerConfig, String> {
    let cfg: AnalyzerConfig =
        serde_json::from_str(config_json).map_err(|e| format!("invalid config JSON: {e}"))?;
    cfg.validate().map_err(|e| format!("invalid config: {e}"))?;
    Ok(cfg)
}

impl AnalyzerCore {
    pub fn new(
        config_json: &str,
        sample_rate: f64,
        center_hz: f64,
        channels: u16,
        complex: bool,
    ) -> Result<Self, String> {
        if !(sample_rate.is_finite()
            && sample_rate > 0.0
            && sample_rate <= sa_core::limits::MAX_SAMPLE_RATE)
        {
            return Err(format!(
                "sample_rate {sample_rate} must be in (0, {}]",
                sa_core::limits::MAX_SAMPLE_RATE
            ));
        }
        if !center_hz.is_finite() {
            return Err(format!("center_hz {center_hz} must be finite"));
        }
        if complex && channels != 1 {
            return Err(format!("complex input has 1 channel, got {channels}"));
        }
        if channels == 0 {
            return Err("channels must be >= 1".into());
        }
        let cfg = parse_config(config_json)?;
        let info = SourceInfo {
            id: "wasm".into(),
            kind: SourceKind::Audio,
            sample_rate,
            center_hz: if complex { center_hz } else { 0.0 },
            channels,
            complex,
            seekable: false,
            duration_s: None,
        };
        let mut analyzer = Analyzer::new(cfg, &info).map_err(|e| format!("invalid config: {e}"))?;
        // wasm32 always runs rustfft's scalar path; force it natively too so the native
        // reference used for D-11 parity fixtures matches the browser build.
        analyzer.set_fft_backend(sa_dsp::FftBackend::Scalar);
        Ok(Self {
            analyzer,
            sample_rate,
            center_hz: if complex { center_hz } else { 0.0 },
            channels,
            complex,
            block_seq: 0,
        })
    }

    pub fn reconfigure(&mut self, config_json: &str) -> Result<(), String> {
        let cfg = parse_config(config_json)?;
        self.analyzer
            .reconfigure(cfg)
            .map_err(|e| format!("invalid config: {e}"))
    }

    pub fn stats_json(&self) -> String {
        serde_json::to_string(&self.analyzer.stats()).expect("AnalyzerStats serializes")
    }

    /// Interleaved real samples (`channels` per frame).
    pub fn push_real(&mut self, samples: &[f32], t0_ns: u64) -> Result<Vec<u8>, String> {
        if self.complex {
            return Err("analyzer was created for complex input; use push_iq".into());
        }
        check_len(samples.len())?;
        if samples.len() % self.channels as usize != 0 {
            return Err(format!(
                "{} samples is not a multiple of {} channels",
                samples.len(),
                self.channels
            ));
        }
        self.run(
            Samples::Real {
                channels: self.channels,
                data: samples.to_vec(),
            },
            t0_ns,
        )
    }

    /// Interleaved `[i0, q0, i1, q1, ...]`.
    pub fn push_iq(&mut self, interleaved_iq: &[f32], t0_ns: u64) -> Result<Vec<u8>, String> {
        if !self.complex {
            return Err("analyzer was created for real input; use push_real".into());
        }
        check_len(interleaved_iq.len())?;
        if interleaved_iq.len() % 2 != 0 {
            return Err(format!(
                "interleaved IQ needs an even length, got {}",
                interleaved_iq.len()
            ));
        }
        let iq = interleaved_iq
            .chunks_exact(2)
            .map(|c| Complex32::new(c[0], c[1]))
            .collect();
        self.run(Samples::Complex(iq), t0_ns)
    }

    fn run(&mut self, samples: Samples, t0_ns: u64) -> Result<Vec<u8>, String> {
        let block = Block {
            seq: self.block_seq,
            t0_ns,
            sample_rate: self.sample_rate,
            center_hz: self.center_hz,
            samples,
        };
        self.block_seq = self.block_seq.wrapping_add(1);
        let frames = self.analyzer.push(&block);
        let mut out = Vec::new();
        for f in &frames {
            let bytes = sa_proto::try_encode(f).map_err(|e| format!("encode: {e}"))?;
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    }
}

fn check_len(n: usize) -> Result<(), String> {
    if n > MAX_PUSH_VALUES {
        return Err(format!(
            "{n} values in one push exceeds the {MAX_PUSH_VALUES} limit"
        ));
    }
    Ok(())
}

/// Split the output of `push_*` back into frames (native helper, mirrors the TS one).
pub fn split_length_prefixed(mut b: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 4 {
            return Err("truncated length prefix".into());
        }
        let len = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        b = &b[4..];
        if b.len() < len {
            return Err("truncated frame".into());
        }
        out.push(&b[..len]);
        b = &b[len..];
    }
    Ok(out)
}

/// JavaScript-facing analyzer. See the crate docs for the output format.
#[wasm_bindgen]
pub struct WasmAnalyzer {
    inner: AnalyzerCore,
}

fn js_err(e: String) -> JsError {
    JsError::new(&e)
}

#[wasm_bindgen]
impl WasmAnalyzer {
    /// `config_json` is an `AnalyzerConfig` (missing fields take defaults; `"{}"` is valid).
    #[wasm_bindgen(constructor)]
    pub fn new(
        config_json: &str,
        sample_rate: f64,
        center_hz: f64,
        channels: u16,
        complex: bool,
    ) -> Result<WasmAnalyzer, JsError> {
        AnalyzerCore::new(config_json, sample_rate, center_hz, channels, complex)
            .map(|inner| WasmAnalyzer { inner })
            .map_err(js_err)
    }

    /// Interleaved real samples; returns length-prefixed `GLF1` frames.
    pub fn push_real(&mut self, samples: &[f32], t0_ns: u64) -> Result<Vec<u8>, JsError> {
        self.inner.push_real(samples, t0_ns).map_err(js_err)
    }

    /// Interleaved IQ samples; returns length-prefixed `GLF1` frames.
    pub fn push_iq(&mut self, interleaved_iq: &[f32], t0_ns: u64) -> Result<Vec<u8>, JsError> {
        self.inner.push_iq(interleaved_iq, t0_ns).map_err(js_err)
    }

    pub fn reconfigure(&mut self, config_json: &str) -> Result<(), JsError> {
        self.inner.reconfigure(config_json).map_err(js_err)
    }

    /// `AnalyzerStats` as JSON.
    pub fn stats_json(&self) -> String {
        self.inner.stats_json()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_core::FrameKind;

    const CFG: &str = r#"{"fft_size":256,"overlap":0.5,"averaging":{"mode":"none"},"peaks":0,"emit_time":false,"output_rate_hz":240}"#;

    fn sine(n: usize, f: f64, fs: f64) -> Vec<f32> {
        (0..n)
            .map(|i| (0.5 * (2.0 * std::f64::consts::PI * f * i as f64 / fs).sin()) as f32)
            .collect()
    }

    #[test]
    fn d11_push_real_emits_length_prefixed_power_frames() {
        let mut a = AnalyzerCore::new(CFG, 48_000.0, 0.0, 1, false).unwrap();
        let out = a.push_real(&sine(2048, 3000.0, 48_000.0), 0).unwrap();
        let frames = split_length_prefixed(&out).unwrap();
        assert!(frames.len() >= 7, "got {} frames", frames.len());
        for (i, b) in frames.iter().enumerate() {
            let f = sa_proto::decode(b).unwrap();
            assert_eq!(f.kind, FrameKind::PowerDb);
            assert_eq!(f.data.len(), 129);
            assert_eq!(f.seq, i as u64);
            let (k, _) = f
                .data
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            assert_eq!(k, 16); // 3000 / (48000/256)
        }
        let stats: serde_json::Value = serde_json::from_str(&a.stats_json()).unwrap();
        assert_eq!(stats["frames_out"], frames.len() as u64);
    }

    #[test]
    fn d11_push_iq_matches_native_analyzer() {
        let cfg: AnalyzerConfig = serde_json::from_str(CFG).unwrap();
        let fs = 1.0e6;
        let iq: Vec<f32> = (0..1024)
            .flat_map(|i| {
                let p = 2.0 * std::f64::consts::PI * 1.0e5 * i as f64 / fs;
                [(0.7 * p.cos()) as f32, (0.7 * p.sin()) as f32]
            })
            .collect();
        let mut w = AnalyzerCore::new(CFG, fs, 100e6, 1, true).unwrap();
        let out = w.push_iq(&iq, 5).unwrap();
        let info = SourceInfo {
            id: "x".into(),
            kind: SourceKind::Generator,
            sample_rate: fs,
            center_hz: 100e6,
            channels: 1,
            complex: true,
            seekable: false,
            duration_s: None,
        };
        let mut native = Analyzer::new(cfg, &info).unwrap();
        native.set_fft_backend(sa_dsp::FftBackend::Scalar);
        let expect = native.push(&Block {
            seq: 0,
            t0_ns: 5,
            sample_rate: fs,
            center_hz: 100e6,
            samples: Samples::Complex(
                iq.chunks_exact(2)
                    .map(|c| Complex32::new(c[0], c[1]))
                    .collect(),
            ),
        });
        let got: Vec<_> = split_length_prefixed(&out)
            .unwrap()
            .into_iter()
            .map(|b| sa_proto::decode(b).unwrap())
            .collect();
        assert_eq!(got, expect);
        assert!(got[0].complex_source);
    }

    #[test]
    fn multichannel_and_empty_push() {
        let mut a = AnalyzerCore::new(CFG, 48_000.0, 0.0, 2, false).unwrap();
        assert!(a.push_real(&[], 0).unwrap().is_empty());
        let s = sine(1024, 1000.0, 48_000.0);
        let inter: Vec<f32> = s.iter().flat_map(|x| [*x, -*x]).collect();
        let frames: Vec<_> = split_length_prefixed(&a.push_real(&inter, 0).unwrap())
            .unwrap()
            .into_iter()
            .map(|b| sa_proto::decode(b).unwrap())
            .collect();
        assert!(frames.iter().any(|f| f.stream_id == 0));
        assert!(frames.iter().any(|f| f.stream_id == 1));
    }

    #[test]
    fn errors_are_reported() {
        let e = |r: Result<AnalyzerCore, String>| r.err().unwrap();
        assert!(e(AnalyzerCore::new("not json", 48e3, 0.0, 1, false)).contains("JSON"));
        assert!(
            e(AnalyzerCore::new(
                r#"{"fft_size":100}"#,
                48e3,
                0.0,
                1,
                false
            ))
            .contains("fft_size")
        );
        assert!(e(AnalyzerCore::new("{}", 0.0, 0.0, 1, false)).contains("sample_rate"));
        assert!(e(AnalyzerCore::new("{}", f64::NAN, 0.0, 1, false)).contains("sample_rate"));
        assert!(e(AnalyzerCore::new("{}", 48e3, 0.0, 0, false)).contains("channels"));
        assert!(e(AnalyzerCore::new("{}", 48e3, 0.0, 2, true)).contains("complex"));
        assert!(e(AnalyzerCore::new("{}", 48e3, f64::INFINITY, 1, true)).contains("center_hz"));

        let mut real = AnalyzerCore::new(CFG, 48e3, 0.0, 2, false).unwrap();
        assert!(
            real.push_real(&[0.0; 3], 0)
                .unwrap_err()
                .contains("multiple")
        );
        assert!(
            real.push_iq(&[0.0; 4], 0)
                .unwrap_err()
                .contains("push_real")
        );
        assert!(
            real.reconfigure(r#"{"overlap":0.99}"#)
                .unwrap_err()
                .contains("overlap")
        );
        assert!(real.reconfigure("[").unwrap_err().contains("JSON"));
        real.reconfigure(r#"{"fft_size":512}"#).unwrap();

        let mut iq = AnalyzerCore::new(CFG, 48e3, 1e6, 1, true).unwrap();
        assert!(iq.push_iq(&[0.0; 3], 0).unwrap_err().contains("even"));
        assert!(iq.push_real(&[0.0; 4], 0).unwrap_err().contains("push_iq"));
    }

    #[test]
    fn non_finite_samples_are_sanitized() {
        let mut a = AnalyzerCore::new(CFG, 48e3, 0.0, 1, false).unwrap();
        let mut s = sine(512, 1000.0, 48e3);
        s[3] = f32::NAN;
        s[9] = f32::INFINITY;
        let out = a.push_real(&s, 0).unwrap();
        for b in split_length_prefixed(&out).unwrap() {
            assert!(
                sa_proto::decode(b)
                    .unwrap()
                    .data
                    .iter()
                    .all(|x| x.is_finite())
            );
        }
        let stats: serde_json::Value = serde_json::from_str(&a.stats_json()).unwrap();
        assert_eq!(stats["sanitized_samples"], 2);
    }

    #[test]
    fn split_rejects_truncation() {
        assert!(split_length_prefixed(&[1, 0]).is_err());
        assert!(split_length_prefixed(&[4, 0, 0, 0, 1]).is_err());
        assert_eq!(split_length_prefixed(&[]).unwrap().len(), 0);
        assert_eq!(
            split_length_prefixed(&[0, 0, 0, 0, 1, 0, 0, 0, 9]).unwrap(),
            vec![&[][..], &[9][..]]
        );
    }
}
