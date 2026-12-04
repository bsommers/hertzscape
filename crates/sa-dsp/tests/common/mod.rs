#![allow(dead_code)]
use sa_core::*;
use std::f64::consts::PI;

pub fn info_real(fs: f64, channels: u16) -> SourceInfo {
    SourceInfo {
        id: "test".into(),
        kind: SourceKind::Generator,
        sample_rate: fs,
        center_hz: 0.0,
        channels,
        complex: false,
        seekable: false,
        duration_s: None,
    }
}

pub fn info_complex(fs: f64, center: f64) -> SourceInfo {
    SourceInfo {
        complex: true,
        center_hz: center,
        ..info_real(fs, 1)
    }
}

/// Config that emits only PowerDb, no averaging, no rate limiting concerns.
pub fn plain(n: u32, window: Window) -> AnalyzerConfig {
    AnalyzerConfig {
        fft_size: n,
        window,
        overlap: 0.0,
        averaging: Averaging::None,
        peaks: 0,
        emit_time: false,
        emit_iq: false,
        output_rate_hz: 240.0,
        ..AnalyzerConfig::default()
    }
}

pub fn sine(freq: f64, fs: f64, amp: f64, len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (amp * (2.0 * PI * freq * i as f64 / fs).sin()) as f32)
        .collect()
}

pub fn real_block(seq: u64, start_sample: u64, fs: f64, channels: u16, data: Vec<f32>) -> Block {
    Block {
        seq,
        t0_ns: (start_sample as f64 * 1e9 / fs) as u64,
        sample_rate: fs,
        center_hz: 0.0,
        samples: Samples::Real { channels, data },
    }
}

pub fn of_kind(frames: &[SpectrumFrame], kind: FrameKind) -> Vec<&SpectrumFrame> {
    frames.iter().filter(|f| f.kind == kind).collect()
}

pub fn argmax(v: &[f32]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x > v[best] {
            best = i;
        }
    }
    best
}

pub fn lin(db: f32) -> f64 {
    10f64.powf(db as f64 / 10.0)
}
