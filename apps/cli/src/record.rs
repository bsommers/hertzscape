//! `hertzscape record`: raw samples to .cf32 (interleaved f32 I/Q) or .wav (IEEE float).

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;

use clap::Args;
use sa_core::Samples;

use crate::CliError;

#[derive(Args)]
pub struct RecordArgs {
    pub uri: String,
    /// Output path ending in .cf32 or .wav.
    #[arg(long)]
    pub out: PathBuf,
    #[arg(long)]
    pub seconds: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Fmt {
    Cf32,
    Wav,
}

const WAV_HEADER: usize = 44;

fn wav_header(channels: u16, rate: u32, data_bytes: u32) -> [u8; WAV_HEADER] {
    let mut h = [0u8; WAV_HEADER];
    let block_align = channels as u32 * 4;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // IEEE float
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * block_align).to_le_bytes());
    h[32..34].copy_from_slice(&(block_align as u16).to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    h
}

pub fn run(a: RecordArgs) -> Result<(), CliError> {
    let fmt = match a
        .out
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
    {
        Some(e) if e == "cf32" => Fmt::Cf32,
        Some(e) if e == "wav" => Fmt::Wav,
        _ => {
            return Err(CliError::Usage(format!(
                "--out {}: extension must be .cf32 or .wav",
                a.out.display()
            )));
        }
    };
    if !(a.seconds.is_finite() && a.seconds > 0.0 && a.seconds <= 86_400.0) {
        return Err(CliError::Usage(format!(
            "--seconds {} must be in (0, 86400]",
            a.seconds
        )));
    }
    let mut src =
        sa_ingest::open_source(&a.uri).map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?;
    let info = src.info().clone();
    let fs = info.sample_rate;
    let total = (a.seconds * fs).round() as u64;
    let channels: u16 = if info.complex {
        2
    } else {
        info.channels.max(1)
    };
    let bytes_per_frame = if fmt == Fmt::Cf32 {
        8
    } else {
        channels as u64 * 4
    };
    if fmt == Fmt::Wav && (fs.fract() != 0.0 || fs > u32::MAX as f64) {
        return Err(CliError::Usage(format!(
            "WAV needs an integer sample rate, got {fs}"
        )));
    }
    if fmt == Fmt::Wav && total.saturating_mul(bytes_per_frame) > (u32::MAX as u64 - 36) {
        return Err(CliError::Usage(
            "recording too large for WAV; use .cf32".into(),
        ));
    }
    if fmt == Fmt::Cf32 && !info.complex && info.channels > 1 {
        return Err(CliError::Usage(
            "multi-channel real sources must be recorded to .wav".into(),
        ));
    }
    let err = |e: std::io::Error| CliError::rt(format!("{}: {e}", a.out.display()));
    let mut w = BufWriter::new(File::create(&a.out).map_err(err)?);
    if fmt == Fmt::Wav {
        w.write_all(&wav_header(channels, fs as u32, 0))
            .map_err(err)?;
    }
    let mut done = 0u64;
    while done < total {
        let want = (total - done).min(65_536) as usize;
        let Some(block) = src
            .read(want)
            .map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?
        else {
            break;
        };
        let n = block.samples.frames().min(want);
        match &block.samples {
            Samples::Complex(v) => {
                for z in &v[..n] {
                    w.write_all(&z.re.to_le_bytes()).map_err(err)?;
                    w.write_all(&z.im.to_le_bytes()).map_err(err)?;
                }
            }
            Samples::Real { channels: ch, data } => {
                let ch = (*ch).max(1) as usize;
                for x in &data[..n * ch] {
                    w.write_all(&x.to_le_bytes()).map_err(err)?;
                    if fmt == Fmt::Cf32 {
                        w.write_all(&0f32.to_le_bytes()).map_err(err)?;
                    }
                }
            }
        }
        done += n as u64;
    }
    if fmt == Fmt::Wav {
        let data_bytes = (done * bytes_per_frame) as u32;
        w.seek(SeekFrom::Start(0)).map_err(err)?;
        w.write_all(&wav_header(channels, fs as u32, data_bytes))
            .map_err(err)?;
    }
    w.flush().map_err(err)?;
    eprintln!(
        "hertzscape: recorded {done} samples ({:.3} s) to {}",
        done as f64 / fs,
        a.out.display()
    );
    Ok(())
}
