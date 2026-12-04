//! `hertzscape analyze`: run a source through the analyzer (unpaced) and export results.

use std::io::Write as _;
use std::path::PathBuf;

use clap::{Args, ValueEnum};
use sa_core::{FrameKind, SourceKind};
use sa_dsp::Analyzer;
use serde::Serialize;

use crate::transport::Span;
use crate::{CliError, DspArgs};

#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
pub enum View {
    Mesh3d,
    Waterfall,
    Spectrum,
    Strip,
}

/// One `--view KIND[:stream=N]` pane (surfaces.md "Multiple meshes bound to streams").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewArg {
    pub kind: View,
    pub stream: u16,
}

/// Most panes one `--png` may hold.
pub const MAX_VIEWS: usize = 16;

pub fn parse_view(s: &str) -> Result<ViewArg, String> {
    let (kind, rest) = match s.split_once(':') {
        Some((k, r)) => (k, Some(r)),
        None => (s, None),
    };
    let kind = View::from_str(kind, true)
        .map_err(|_| format!("unknown view {kind:?} (mesh3d | waterfall | spectrum | strip)"))?;
    let stream = match rest {
        None => 0,
        Some(r) => {
            let v = r
                .strip_prefix("stream=")
                .ok_or_else(|| format!("expected KIND:stream=N, got {s:?}"))?;
            v.parse::<u16>()
                .map_err(|_| format!("bad stream index {v:?} in {s:?}"))?
        }
    };
    Ok(ViewArg { kind, stream })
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
    /// Render a PNG of --view (needs a build with the `render` feature, on by default).
    #[arg(long)]
    pub png: Option<PathBuf>,
    /// PNG size as WxH.
    #[arg(long, default_value = "1600x900", value_parser = parse_size)]
    pub png_size: (u32, u32),
    /// Use the software (CPU) GPU adapter for --png (stable, slower).
    #[arg(long)]
    pub software: bool,
    /// View for --png: KIND[:stream=N] with KIND mesh3d | waterfall | spectrum | strip
    /// (default spectrum:stream=0). Repeat to render several panes in a grid, e.g.
    /// `--view mesh3d:stream=0 --view mesh3d:stream=1`.
    #[arg(long = "view", value_parser = parse_view)]
    pub views: Vec<ViewArg>,
    #[command(flatten)]
    pub span: Span,
}

#[derive(Serialize)]
struct StreamOut {
    stream_id: u16,
    frames: u64,
    f_start_hz: f64,
    f_step_hz: f64,
    peak_hz: f64,
    peak_db: f32,
    /// Analyzer peak list from the last Peaks frame: [hz, db] pairs (hz exact f64 via TLV 4).
    peaks: Vec<(f64, f32)>,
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

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WxH, e.g. 1600x900")?;
    let (w, h): (u32, u32) = (
        w.parse().map_err(|_| "bad width")?,
        h.parse().map_err(|_| "bad height")?,
    );
    if !(16..=8192).contains(&w) || !(16..=8192).contains(&h) {
        return Err("size must be 16..=8192 on each side".into());
    }
    Ok((w, h))
}

/// Frames kept for --png (the renderer's history ring is at most 4096 rows; 512 is plenty for a still).
const PNG_KEEP: usize = 2048;

pub fn run(mut a: AnalyzeArgs) -> Result<(), CliError> {
    if a.views.is_empty() {
        a.views.push(ViewArg {
            kind: View::Spectrum,
            stream: 0,
        });
    }
    if a.views.len() > MAX_VIEWS {
        return Err(CliError::Usage(format!(
            "at most {MAX_VIEWS} --view panes, got {}",
            a.views.len()
        )));
    }
    #[cfg(not(feature = "render"))]
    if a.png.is_some() {
        return Err(CliError::Usage(format!(
            "--png (view {:?}): this build has no renderer (built without the `render` feature); use --json/--csv",
            a.views
        )));
    }
    a.span.validate()?;
    if let Some(s) = a.seconds
        && !(s.is_finite() && s > 0.0)
    {
        return Err(CliError::Usage(format!("--seconds {s} must be > 0")));
    }
    let mut cfg = a.dsp.config()?;
    if a.png.is_some() && a.views.iter().any(|v| v.kind == View::Strip) && cfg.bands.is_none() {
        cfg.bands = Some(sa_core::BandSpec::ThirdOctave); // strip plots draw band slices
    }
    let mut keep: std::collections::VecDeque<sa_core::SpectrumFrame> = Default::default();
    let mut src =
        sa_ingest::open_source(&a.uri).map_err(|e| CliError::rt(format!("{}: {e}", a.uri)))?;
    let info = src.info().clone();
    let n_streams: u16 = if info.complex {
        1
    } else {
        info.channels.max(1)
    };
    if a.png.is_some()
        && let Some(v) = a.views.iter().find(|v| v.stream >= n_streams)
    {
        return Err(CliError::Usage(format!(
            "--view {:?}:stream={}: {} has {n_streams} stream(s) (0..={})",
            v.kind,
            v.stream,
            a.uri,
            n_streams - 1
        )));
    }
    let window_s = a.span.apply(src.as_mut(), &a.uri)?;
    let mut an = Analyzer::new(cfg.clone(), &info).map_err(|e| CliError::Usage(e.to_string()))?;
    let fs = if info.sample_rate > 0.0 {
        info.sample_rate
    } else {
        48_000.0
    };
    let limit_s = match (a.seconds, window_s) {
        (Some(s), Some(w)) => Some(s.min(w)),
        (s, w) => s.or(w),
    }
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
            if a.png.is_some() && matches!(f.kind, FrameKind::PowerDb | FrameKind::BandsDb) {
                if keep.len() == PNG_KEEP {
                    keep.pop_front();
                }
                keep.push_back(f.clone());
            }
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
                    // Exact f64 frequency (TLV 4 / `peak_hz_f64`) when the frame has it.
                    s.peaks = (0..f.peak_count())
                        .filter_map(|i| Some((f.peak_hz(i)?, f.data[2 * i + 1])))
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
    #[cfg(feature = "render")]
    if let Some(p) = &a.png {
        render_png(p, &a.views, a.png_size, a.software, keep.make_contiguous())?;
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

#[cfg(feature = "render")]
fn render_png(
    path: &std::path::Path,
    views: &[ViewArg],
    (w, h): (u32, u32),
    software: bool,
    frames: &[sa_core::SpectrumFrame],
) -> Result<(), CliError> {
    use sa_core::ViewSpec;
    use sa_render::{HeadlessOptions, Renderer, Scene};
    let history = 256u16;
    let spec_for = |v: &ViewArg| match v.kind {
        View::Mesh3d => ViewSpec::Mesh3d {
            stream_id: v.stream,
            history,
            height_scale: 4.5,
            palette: "tron-ice".into(),
            wire_density: 1.0,
        },
        View::Waterfall => ViewSpec::Waterfall {
            stream_id: v.stream,
            history: 512,
            palette: "tron-ice".into(),
        },
        View::Spectrum => ViewSpec::Spectrum2d {
            stream_id: v.stream,
            peak_hold: true,
        },
        View::Strip => ViewSpec::Strip {
            stream_id: v.stream,
            seconds: 10.0,
        },
    };
    let mut r = pollster::block_on(Renderer::new_headless_with(
        w,
        h,
        HeadlessOptions {
            software,
            gpu_timing: false,
        },
    ))
    .map_err(|e| CliError::rt(format!("--png: no GPU adapter ({e}); try --software")))?;
    let scene = Scene {
        views: views
            .iter()
            .enumerate()
            .map(|(i, v)| (spec_for(v), pane(i, views.len()).inset(0.01, 0.015)))
            .collect(),
        deterministic: true,
        ..Scene::default()
    };
    r.set_scene(scene);
    // Feed frames in display-rate ticks so the history ring and peak-hold build up as they would live.
    for chunk in frames.chunks(4) {
        for f in chunk {
            r.push(f);
        }
        r.render(1.0 / 60.0)
            .map_err(|e| CliError::rt(format!("--png render: {e}")))?;
    }
    r.render(1.0 / 60.0)
        .map_err(|e| CliError::rt(format!("--png render: {e}")))?;
    let errs = r.take_errors();
    if !errs.is_empty() {
        return Err(CliError::rt(format!(
            "--png: GPU validation errors: {}",
            errs.join("; ")
        )));
    }
    r.save_png(path)
        .map_err(|e| CliError::rt(format!("{}: {e}", path.display())))
}

/// Pane `i` of `n` in a near-square grid (row-major), normalized coordinates.
#[cfg(feature = "render")]
fn pane(i: usize, n: usize) -> sa_render::Rect {
    let cols = (n as f64).sqrt().ceil().max(1.0) as usize;
    let rows = n.div_ceil(cols).max(1);
    let (w, h) = (1.0 / cols as f32, 1.0 / rows as f32);
    sa_render::Rect::new((i % cols) as f32 * w, (i / cols) as f32 * h, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    // cap:multi-mesh
    #[test]
    fn multi_mesh_parse_view_specs() {
        assert_eq!(
            parse_view("mesh3d:stream=1").unwrap(),
            ViewArg {
                kind: View::Mesh3d,
                stream: 1
            }
        );
        assert_eq!(parse_view("Spectrum").unwrap().stream, 0);
        assert!(parse_view("mesh3d:1").is_err());
        assert!(parse_view("mesh3d:stream=x").is_err());
        assert!(parse_view("cube").is_err());
    }

    #[cfg(feature = "render")]
    #[test]
    fn multi_mesh_panes_tile_without_overlap() {
        for n in 1..=MAX_VIEWS {
            let r: Vec<_> = (0..n).map(|i| pane(i, n)).collect();
            for (i, a) in r.iter().enumerate() {
                assert!(a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= 1.0001 && a.y + a.h <= 1.0001);
                for b in &r[i + 1..] {
                    let overlap = a.x < b.x + b.w - 1e-6
                        && b.x < a.x + a.w - 1e-6
                        && a.y < b.y + b.h - 1e-6
                        && b.y < a.y + a.h - 1e-6;
                    assert!(!overlap, "n={n}: {a:?} overlaps {b:?}");
                }
            }
        }
    }
}
