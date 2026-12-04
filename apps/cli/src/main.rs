//! `hertzscape`: serve, analyze, sources, record, pipeline, schema.
//! Exit codes: 0 ok, 1 runtime error, 2 usage error or security refusal.

mod analyze;
mod record;

use std::io::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use sa_core::{AnalyzerConfig, Window, Zoom};
use sa_proto::StreamState;
use sa_server::{Hub, HubOptions, Pacing, PipelineDesc, ServerConfig, ServerError, SourceDesc};

#[derive(Parser)]
#[command(
    name = "hertzscape",
    version,
    about = "Hertzscape neon spectrum analyzer"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the hub: WebSocket + REST + web viewer.
    Serve(Serve),
    /// Analyze a source offline and export JSON/CSV (PNG when built with a renderer).
    Analyze(analyze::AnalyzeArgs),
    /// List offerable sources (generator presets, audio devices when built with `audio`).
    Sources {
        #[arg(long)]
        json: bool,
    },
    /// Record raw samples to .cf32 or .wav (32-bit float).
    Record(record::RecordArgs),
    /// Emit the pipeline diagram.
    Pipeline(PipelineArgs),
    /// Print the control-channel JSON Schema.
    Schema,
}

/// Analyzer flags shared by `serve`, `analyze` and `pipeline`.
#[derive(Args, Clone, Debug)]
pub struct DspArgs {
    /// FFT size (power of two, 64..=65536).
    #[arg(long, default_value_t = 4096)]
    pub fft: u32,
    /// rect | hann | hamming | blackman | blackman_harris | flat_top | kaiser:<beta>
    #[arg(long, default_value = "hann", value_parser = parse_window)]
    pub window: Window,
    /// Overlap fraction 0..=0.95.
    #[arg(long, default_value_t = 0.5)]
    pub overlap: f32,
    /// Zoom FFT band CENTER:SPAN in Hz, k/M/G suffixes (e.g. 10k:1k, 100.1M:10k).
    /// Decimates by floor(fs/span) for span/fft_size resolution.
    #[arg(long, value_parser = parse_zoom)]
    pub zoom: Option<Zoom>,
}

impl DspArgs {
    pub fn config(&self) -> Result<AnalyzerConfig, CliError> {
        let c = AnalyzerConfig {
            fft_size: self.fft,
            window: self.window,
            overlap: self.overlap,
            zoom: self.zoom,
            ..AnalyzerConfig::default()
        };
        c.validate().map_err(|e| CliError::Usage(e.to_string()))?;
        Ok(c)
    }
}

pub fn parse_zoom(s: &str) -> Result<Zoom, String> {
    Zoom::parse(s).map_err(|e| e.to_string())
}

pub fn parse_window(s: &str) -> Result<Window, String> {
    let s = s.to_ascii_lowercase().replace('-', "_");
    Ok(match s.as_str() {
        "rect" | "rectangular" => Window::Rect,
        "hann" => Window::Hann,
        "hamming" => Window::Hamming,
        "blackman" => Window::Blackman,
        "blackman_harris" | "blackmanharris" => Window::BlackmanHarris,
        "flat_top" | "flattop" => Window::FlatTop,
        k if k.starts_with("kaiser") => {
            let beta = match k.split_once(':') {
                Some((_, b)) => b.parse::<f32>().map_err(|e| format!("kaiser beta: {e}"))?,
                None => 8.6,
            };
            if !(beta.is_finite() && (0.0..=50.0).contains(&beta)) {
                return Err(format!("kaiser beta {beta} not in 0..=50"));
            }
            Window::Kaiser { beta }
        }
        other => return Err(format!("unknown window {other:?}")),
    })
}

#[derive(Args)]
struct Serve {
    /// Source URI to open at start (repeatable), e.g. gen:sine?f=1000
    #[arg(long = "source")]
    sources: Vec<String>,
    #[arg(long, default_value = "127.0.0.1")]
    bind: IpAddr,
    #[arg(long, default_value_t = 7878)]
    port: u16,
    /// Token required by clients (prefer the HERTZSCAPE_TOKEN env var: argv is visible to other users).
    #[arg(long, env = "HERTZSCAPE_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// Allow a non-loopback bind without a token.
    #[arg(long)]
    insecure_lan: bool,
    /// Directory with the web viewer (default: web/dist when present).
    #[arg(long)]
    web_dir: Option<PathBuf>,
    /// Extra allowed CORS / WebSocket origin, e.g. http://localhost:5173
    #[arg(long)]
    cors: Option<String>,
    /// Playback speed for file and generator sources (1 = real time).
    #[arg(long, default_value_t = 1.0)]
    speed: f64,
    /// Read file and generator sources as fast as possible.
    #[arg(long, conflicts_with = "speed")]
    unpaced: bool,
    #[command(flatten)]
    dsp: DspArgs,
}

#[derive(Clone, Copy, ValueEnum)]
enum Emit {
    D2,
}

#[derive(Args)]
struct PipelineArgs {
    #[arg(long, value_enum)]
    emit: Emit,
    /// Source URI to include (repeatable).
    #[arg(long = "source")]
    sources: Vec<String>,
    /// Also render to SVG with the `d2` CLI (must be on PATH).
    #[arg(long)]
    svg: Option<PathBuf>,
    #[command(flatten)]
    dsp: DspArgs,
}

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Runtime(String),
}

impl CliError {
    pub fn rt(e: impl std::fmt::Display) -> Self {
        CliError::Runtime(e.to_string())
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::Serve(a) => serve(a),
        Cmd::Analyze(a) => analyze::run(a),
        Cmd::Sources { json } => sources(json),
        Cmd::Record(a) => record::run(a),
        Cmd::Pipeline(a) => pipeline(a),
        Cmd::Schema => {
            print!("{}", sa_proto::control_schema_json());
            Ok(())
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Usage(m)) => {
            eprintln!("hertzscape: {m}");
            ExitCode::from(2)
        }
        Err(CliError::Runtime(m)) => {
            eprintln!("hertzscape: error: {m}");
            ExitCode::from(1)
        }
    }
}

fn serve(a: Serve) -> Result<(), CliError> {
    let web_dir = a.web_dir.clone().or_else(|| {
        let d = PathBuf::from("web/dist");
        d.is_dir().then_some(d)
    });
    if let Some(d) = &web_dir
        && !d.is_dir()
    {
        return Err(CliError::Usage(format!(
            "--web-dir {} is not a directory",
            d.display()
        )));
    }
    let cfg = ServerConfig {
        bind: SocketAddr::new(a.bind, a.port),
        token: a.token.clone(),
        insecure_lan: a.insecure_lan,
        web_dir,
        cors: a.cors.clone(),
        ..ServerConfig::default()
    };
    // S-03: refuse before touching any source.
    cfg.check_security()
        .map_err(|e| CliError::Usage(e.to_string()))?;
    if !(a.speed.is_finite() && a.speed > 0.0) {
        return Err(CliError::Usage(format!("--speed {} must be > 0", a.speed)));
    }
    let hub = Hub::new(HubOptions {
        pacing: if a.unpaced {
            Pacing::Unpaced
        } else {
            Pacing::RealTime { speed: a.speed }
        },
        default_config: a.dsp.config()?,
        ..HubOptions::default()
    });
    for uri in &a.sources {
        let o = hub
            .open(uri)
            .map_err(|e| CliError::rt(format!("{uri}: {e}")))?;
        eprintln!("hertzscape: opened {uri} -> streams {:?}", o.stream_ids);
    }
    let rt = tokio::runtime::Runtime::new().map_err(CliError::rt)?;
    rt.block_on(async move {
        let srv = sa_server::start(cfg, hub).await.map_err(|e| match e {
            ServerError::InsecureBind(_) | ServerError::EmptyToken | ServerError::BadCors(_) => {
                CliError::Usage(e.to_string())
            }
            e => CliError::rt(e),
        })?;
        eprintln!(
            "hertzscape: serving http://{0}/ (WebSocket ws://{0}/ws); Ctrl-C to stop",
            srv.addr
        );
        tokio::signal::ctrl_c().await.map_err(CliError::rt)?;
        eprintln!("hertzscape: shutting down");
        let mut srv = srv;
        srv.shutdown();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), srv.wait()).await;
        Ok(())
    })
}

fn sources(json: bool) -> Result<(), CliError> {
    let items = sa_ingest::list_sources();
    let mut out = std::io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, &items).map_err(CliError::rt)?;
        writeln!(out).map_err(CliError::rt)?;
    } else {
        for s in items {
            let shape = if s.complex {
                "iq".to_string()
            } else {
                format!("{}ch", s.channels)
            };
            writeln!(
                out,
                "{}\t{:?}\t{} Hz\t{}",
                s.id, s.kind, s.sample_rate, shape
            )
            .map_err(CliError::rt)?;
        }
        writeln!(
            out,
            "# also: file:, csv:, iq:, sigmf:, stdin:, tcp:, rtl_tcp: (see `hertzscape analyze --help`)"
        )
        .map_err(CliError::rt)?;
    }
    Ok(())
}

fn pipeline(a: PipelineArgs) -> Result<(), CliError> {
    let Emit::D2 = a.emit;
    let config = a.dsp.config()?;
    let mut desc = PipelineDesc::default();
    let mut next: u32 = 0;
    for uri in &a.sources {
        let src = sa_ingest::open_source(uri).map_err(|e| CliError::rt(format!("{uri}: {e}")))?;
        let info = src.info().clone();
        let n = if info.complex {
            1
        } else {
            info.channels.max(1) as u32
        };
        let stream_ids = (next..next + n).map(|i| i as u16).collect();
        next += n;
        desc.sources.push(SourceDesc {
            uri: uri.clone(),
            info,
            stream_ids,
            config: config.clone(),
            state: StreamState::Running,
        });
    }
    let text = sa_server::pipeline_d2(&desc);
    print!("{text}");
    if let Some(svg) = &a.svg {
        render_svg(&text, svg)?;
    }
    Ok(())
}

fn find_on_path(exe: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| {
        std::env::split_paths(&p)
            .map(|d| d.join(exe))
            .find(|f| f.is_file())
    })
}

fn render_svg(text: &str, svg: &Path) -> Result<(), CliError> {
    let d2 = find_on_path("d2").ok_or_else(|| {
        CliError::rt(
            "--svg needs the `d2` CLI on PATH (https://d2lang.com); the D2 text was printed",
        )
    })?;
    let mut child = std::process::Command::new(d2)
        .arg("-")
        .arg(svg)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .map_err(CliError::rt)?;
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(text.as_bytes())
        .map_err(CliError::rt)?;
    let st = child.wait().map_err(CliError::rt)?;
    if !st.success() {
        return Err(CliError::rt(format!("d2 failed ({st})")));
    }
    eprintln!("hertzscape: wrote {}", svg.display());
    Ok(())
}
