//! `hertzscape analyze`: run a source through the analyzer (unpaced) and export results.

use std::io::Write as _;
use std::path::PathBuf;

use clap::{Args, ValueEnum};
use sa_core::{FrameKind, SourceKind};
use sa_dsp::Analyzer;
use serde::Serialize;

use crate::{CliError, DspArgs};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum View {
    Mesh3d,
    Waterfall,
    Spectrum,
    Strip,
}

#[derive(Args)]
pub struct AnalyzeArgs {
    /// Source URI, e.g. file:/x.wav, stdin:f32le?fs=48000, gen:sine?f=1000
    pub uri: String,
    #[command(flatten)]
    pub dsp: DspArgs,
    /// Stop after this many seconds of samples (default: whole source; 1 s for endless generators).
    #[arg(long)]
    pub seconds: Option<f64>,
    /// Write the analysis as JSON ("-" for stdout).
    #[arg(long)]
    pub json: Option<PathBuf>,
    /// Write per-bin spectra as CSV.
    #[arg(long)]
    pub csv: Option<PathBuf>,
    /// Render a PNG of --view (needs a build with the renderer).
    #[arg(long)]
    pub png: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "spectrum")]
    pub view: View,
}

#[derive(Serialize)]
struct StreamOut {
    stream_id: u16,
    frames: u64,
    f_start_hz: f64,
    f_step_hz: f64,
    peak_hz: f64,
    peak_db: f32,
    /// Analyzer peak list from the last Peaks frame: [hz, db] pairs.
    peaks: Vec<[f32; 2]>,
    last_db: Vec<f32>,
    max_hold_db: Vec<f32>,
}

#[derive(Serialize)]
struct Report {
    tool: &'static str,
    version: &'static str,
    source: sa_core::SourceInfo,
    config: sa_core::AnalyzerConfig,
    samples: u64,
    seconds: f64,
    stats: sa_core::AnalyzerStats,
    streams: Vec<StreamOut>,
}

/// Argmax with parabolic interpolation (in dB) → (Hz, dB).
fn peak_of(db: &[f32], f0: f64, step: f64) -> (f64, f32) {
    let Some((k, &v)) = db.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)) else {
        return (f64::NAN, f32::NAN);
    };
    let mut off = 0.0;
    if k > 0 && k + 1 < db.len() {
        let (a, b, c) = (db[k - 1] as f64, v as f64, db[k + 1] as f64);
        let den = a - 2.0 * b + c;
        if den.abs() > 1e-12 {
            off = (0.5 * (a - c) / den).clamp(-0.5, 0.5);
        }
    }
    (f0 + (k as f64 + off) * step, v)
}

pub fn run(a: AnalyzeArgs) -> Result<(), CliError> {
    if a.png.is_some() {
        // sa-render has no public headless API yet (task T5); refuse before doing any work.
        return Err(CliError::Usage(format!(
            "--png (view {:?}): this build has no renderer (sa-render's headless PNG API is not available yet); use --json/--csv",
            a.view
        )));
    }
    if let Some(s) = a.seconds
        && !(s.is_finite() && s > 0.0)
    {
        return Err(CliError::Usage(format!("--seconds {s} must be > 0")));
    }
    let cfg = a.dsp.config()?;
    let mut src =
        sa_ingest::open_source(&a.uri).map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?;
    let info = src.info().clone();
    let mut an = Analyzer::new(cfg.clone(), &info).map_err(|e| CliError::Usage(e.to_string()))?;
    let fs = if info.sample_rate > 0.0 {
        info.sample_rate
    } else {
        48_000.0
    };
    let limit_s = a
        .seconds
        .or((info.kind == SourceKind::Generator && info.duration_s.is_none()).then_some(1.0));
    let limit = limit_s.map(|s| (s * fs).ceil() as u64);

    let mut streams: Vec<StreamOut> = Vec::new();
    let mut samples = 0u64;
    loop {
        let want = limit.map_or(65_536, |l| l.saturating_sub(samples).min(65_536) as usize);
        if want == 0 {
            break;
        }
        let Some(mut block) = src
            .read(want)
            .map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?
        else {
            break;
        };
        let n = block.samples.frames();
        if n > want {
            truncate(&mut block.samples, want);
        }
        samples += block.samples.frames() as u64;
        for f in an.push(&block) {
            let i = match streams.iter().position(|s| s.stream_id == f.stream_id) {
                Some(i) => i,
                None => {
                    streams.push(StreamOut {
                        stream_id: f.stream_id,
                        frames: 0,
                        f_start_hz: 0.0,
                        f_step_hz: 0.0,
                        peak_hz: f64::NAN,
                        peak_db: f32::NAN,
                        peaks: Vec::new(),
                        last_db: Vec::new(),
                        max_hold_db: Vec::new(),
                    });
                    streams.len() - 1
                }
            };
            let s = &mut streams[i];
            match f.kind {
                FrameKind::PowerDb => {
                    s.frames += 1;
                    s.f_start_hz = f.f_start_hz;
                    s.f_step_hz = f.f_step_hz;
                    if s.max_hold_db.len() == f.data.len() {
                        for (m, v) in s.max_hold_db.iter_mut().zip(&f.data) {
                            *m = m.max(*v);
                        }
                    } else {
                        s.max_hold_db = f.data.clone();
                    }
                    s.last_db = f.data;
                }
                FrameKind::Peaks => {
                    s.peaks = (0..f.data.len() / 2)
                        .map(|i| [f.data[2 * i], f.data[2 * i + 1]])
                        .collect();
                }
                _ => {}
            }
        }
    }
    for s in &mut streams {
        (s.peak_hz, s.peak_db) = peak_of(&s.last_db, s.f_start_hz, s.f_step_hz);
    }
    streams.sort_by_key(|s| s.stream_id);
    if streams.iter().all(|s| s.frames == 0) {
        return Err(CliError::rt(format!(
            "{}: {samples} samples were not enough for one {}-point frame",
            a.uri, cfg.fft_size
        )));
    }
    let report = Report {
        tool: "hertzscape",
        version: env!("CARGO_PKG_VERSION"),
        source: info,
        config: cfg,
        samples,
        seconds: samples as f64 / fs,
        stats: an.stats(),
        streams,
    };

    if let Some(p) = &a.json {
        let s = serde_json::to_string_pretty(&report).map_err(CliError::rt)?;
        if p.as_os_str() == "-" {
            println!("{s}");
        } else {
            std::fs::write(p, s + "\n")
                .map_err(|e| CliError::rt(format!("{}: {e}", p.display())))?;
        }
    }
    if let Some(p) = &a.csv {
        let mut out = String::from("stream_id,f_hz,last_db,max_hold_db\n");
        for s in &report.streams {
            for (k, (l, m)) in s.last_db.iter().zip(&s.max_hold_db).enumerate() {
                out.push_str(&format!(
                    "{},{},{},{}\n",
                    s.stream_id,
                    s.f_start_hz + k as f64 * s.f_step_hz,
                    l,
                    m
                ));
            }
        }
        std::fs::write(p, out).map_err(|e| CliError::rt(format!("{}: {e}", p.display())))?;
    }
    if a.json.as_deref().is_none_or(|p| p.as_os_str() != "-") {
        let mut o = std::io::stdout().lock();
        for s in &report.streams {
            let _ = writeln!(
                o,
                "stream {}: peak {:.2} Hz at {:.2} dB ({} frames, {:.3} s)",
                s.stream_id, s.peak_hz, s.peak_db, s.frames, report.seconds
            );
        }
    }
    Ok(())
}

fn truncate(s: &mut sa_core::Samples, frames: usize) {
    match s {
        sa_core::Samples::Real { channels, data } => {
            data.truncate(frames * (*channels).max(1) as usize)
        }
        sa_core::Samples::Complex(v) => v.truncate(frames),
    }
}
