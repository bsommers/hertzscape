//! `hertzscape record`: raw samples to .cf32 (interleaved f32 I/Q) or .wav (IEEE float).
//! The writer is `sa_ingest::record::SampleWriter`, shared with the server's `POST /api/record`.

use std::path::PathBuf;

use clap::Args;
use sa_ingest::record::{RecordFormat, SampleWriter, WAV_MAX_DATA, check_format};

use crate::CliError;
use crate::transport::Span;

#[derive(Args)]
pub struct RecordArgs {
    pub uri: String,
    /// Output path ending in .cf32 or .wav.
    #[arg(long)]
    pub out: PathBuf,
    /// Seconds to record (default with --end: up to --end).
    #[arg(long)]
    pub seconds: Option<f64>,
    #[command(flatten)]
    pub span: Span,
}

pub fn run(a: RecordArgs) -> Result<(), CliError> {
    let Some(fmt) = RecordFormat::from_path(&a.out) else {
        return Err(CliError::Usage(format!(
            "--out {}: extension must be .cf32 or .wav",
            a.out.display()
        )));
    };
    if let Some(s) = a.seconds
        && !(s.is_finite() && s > 0.0 && s <= 86_400.0)
    {
        return Err(CliError::Usage(format!(
            "--seconds {s} must be in (0, 86400]"
        )));
    }
    if a.seconds.is_none() && a.span.end.is_none() {
        return Err(CliError::Usage("record needs --seconds or --end".into()));
    }
    let mut src =
        sa_ingest::open_source(&a.uri).map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?;
    let info = src.info().clone();
    let fs = info.sample_rate;
    let window = a.span.apply(src.as_mut(), &a.uri)?;
    let seconds = match (a.seconds, window) {
        (Some(s), Some(w)) => s.min(w),
        (Some(s), None) => s,
        (None, Some(w)) => w,
        (None, None) => unreachable!("checked above"),
    };
    let total = (seconds * fs).round() as u64;
    let bpf = check_format(fmt, &info).map_err(|e| CliError::Usage(e.to_string()))?;
    if fmt == RecordFormat::Wav && total.saturating_mul(bpf) > WAV_MAX_DATA {
        return Err(CliError::Usage(
            "recording too large for WAV; use .cf32".into(),
        ));
    }
    let err = |e: std::io::Error| CliError::rt(format!("{}: {e}", a.out.display()));
    let mut w = SampleWriter::create(&a.out, &info).map_err(err)?;
    while w.frames() < total {
        let want = (total - w.frames()).min(65_536) as usize;
        let Some(block) = src
            .read(want)
            .map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?
        else {
            break;
        };
        w.write(&block.samples, want as u64).map_err(err)?;
    }
    let done = w.finish().map_err(err)?;
    eprintln!(
        "hertzscape: recorded {done} samples ({:.3} s) to {}",
        done as f64 / fs,
        a.out.display()
    );
    Ok(())
}
