#![allow(dead_code)]
//! Shared test helpers: fixture writers and source draining.

use std::path::{Path, PathBuf};

use sa_ingest::{Block, Samples, Source, SourceError};

/// Temp dir under $TMPDIR (set TMPDIR=/datanapps/claude-tmp when running).
pub fn tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("sa-ingest-")
        .tempdir()
        .expect("tempdir")
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/ingest")
        .join(name)
}

/// WAV sample encodings for [`wav_bytes`].
#[derive(Clone, Copy)]
pub enum WavFmt {
    S16,
    S24,
    F32,
}

/// Builds a WAV image from interleaved f32 samples in [-1, 1].
pub fn wav_bytes(fmt: WavFmt, channels: u16, fs: u32, samples: &[f32]) -> Vec<u8> {
    let (tag, bits): (u16, u16) = match fmt {
        WavFmt::S16 => (1, 16),
        WavFmt::S24 => (1, 24),
        WavFmt::F32 => (3, 32),
    };
    let mut data = Vec::new();
    for &s in samples {
        match fmt {
            WavFmt::S16 => data.extend(((s * 32767.0).round() as i16).to_le_bytes()),
            WavFmt::S24 => {
                let v = (s * 8_388_607.0).round() as i32;
                data.extend(&v.to_le_bytes()[..3]);
            }
            WavFmt::F32 => data.extend(s.to_le_bytes()),
        }
    }
    let align = channels * bits / 8;
    let mut w = Vec::new();
    w.extend(b"RIFF");
    w.extend((36 + data.len() as u32).to_le_bytes());
    w.extend(b"WAVE");
    w.extend(b"fmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(tag.to_le_bytes());
    w.extend(channels.to_le_bytes());
    w.extend(fs.to_le_bytes());
    w.extend((fs * align as u32).to_le_bytes());
    w.extend(align.to_le_bytes());
    w.extend(bits.to_le_bytes());
    w.extend(b"data");
    w.extend((data.len() as u32).to_le_bytes());
    w.extend(data);
    w
}

/// Reads blocks until `Ok(None)`, asserting seq/t0 contiguity; returns all blocks.
pub fn drain(src: &mut dyn Source, max: usize) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let fs = src.info().sample_rate;
    let mut pos = 0u64;
    while let Some(b) = src.read(max).expect("read") {
        assert_eq!(b.seq, out.len() as u64, "seq must be +1 per block");
        assert_eq!(b.t0_ns, (pos as f64 * 1e9 / fs) as u64, "t0 contiguous");
        assert!(b.samples.frames() <= max, "block exceeds max_samples");
        assert!(b.samples.frames() > 0, "empty block");
        pos += b.samples.frames() as u64;
        out.push(b);
        assert!(out.len() < 1_000_000, "runaway source");
    }
    out
}

pub fn real_data(blocks: &[Block]) -> (u16, Vec<f32>) {
    let mut ch = 0;
    let mut v = Vec::new();
    for b in blocks {
        match &b.samples {
            Samples::Real { channels, data } => {
                ch = *channels;
                v.extend_from_slice(data);
            }
            Samples::Complex(_) => panic!("expected real samples"),
        }
    }
    (ch, v)
}

pub fn complex_data(blocks: &[Block]) -> Vec<sa_core::Complex32> {
    blocks
        .iter()
        .flat_map(|b| match &b.samples {
            Samples::Complex(v) => v.clone(),
            Samples::Real { .. } => panic!("expected complex samples"),
        })
        .collect()
}

pub fn is_malformed<T>(r: &Result<T, SourceError>) -> bool {
    matches!(r, Err(SourceError::Malformed(_)))
}

pub fn err_msg<T>(r: Result<T, SourceError>) -> String {
    match r {
        Err(e) => e.to_string(),
        Ok(_) => panic!("expected an error"),
    }
}
