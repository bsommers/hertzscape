//! Command line: `hertzscape-gpui [--source URI | --connect ws://host:port/ws [--token T]] ...`

use sa_core::{AnalyzerConfig, Window, Zoom};

pub const DEFAULT_SOURCE: &str = "gen:multitone";

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub source: Option<String>,
    pub connect: Option<String>,
    pub token: Option<String>,
    pub fft: u32,
    pub window: Window,
    /// Zoom FFT band (`--zoom CENTER:SPAN`, T14); also `z` / `shift-z` at run time.
    pub zoom: Option<Zoom>,
    pub palette: String,
    pub frames: u64,
    pub headless_check: bool,
    /// Seconds of offscreen mesh rendering to measure in `--headless-check`.
    pub mesh_bench: Option<f32>,
    pub no_mesh: bool,
    /// Force the 3D resolution scale (e.g. 0.5).
    pub mesh_scale: Option<f32>,
    /// Close the window after this many seconds (screenshots, smoke runs).
    pub exit_after: Option<f32>,
    pub width: f32,
    pub height: f32,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            source: None,
            connect: None,
            token: None,
            fft: 4096,
            window: Window::Hann,
            zoom: None,
            palette: "tron-ice".into(),
            frames: 300,
            headless_check: false,
            mesh_bench: None,
            no_mesh: false,
            mesh_scale: None,
            exit_after: None,
            width: 1440.0,
            height: 900.0,
        }
    }
}

pub const USAGE: &str = "\
hertzscape-gpui — Hertzscape native desktop app (GPUI)

USAGE:
  hertzscape-gpui [--source URI]                      local: sa-ingest + sa-dsp in-process
  hertzscape-gpui --connect ws://HOST:PORT/ws [--token T]   attach to `hertzscape serve`

OPTIONS:
  --source URI        gen:multitone (default), gen:chirp, file:x.wav, iq:..., rtl_tcp://...
  --connect URL       WebSocket endpoint of a running server
  --token T           shared token (or env HERTZSCAPE_TOKEN)
  --fft N             FFT size, power of two 64..65536 (default 4096)
  --zoom C:S          zoom FFT band CENTER:SPAN in Hz, k/M suffixes (e.g. 1k:2k); keys z / Z
  --window NAME       rect|hann|hamming|blackman|blackman_harris|flat_top (default hann)
  --palette NAME      tron-ice|tron-ember|synthwave (default tron-ice)
  --no-mesh           do not start the offscreen 3D renderer
  --mesh-scale S      force 3D resolution scale (1.0 or 0.5)
  --size WxH          window size in logical pixels (default 1440x900)
  --exit-after SECS   close after SECS seconds
  --headless-check    no window: run the data path + view models for --frames frames
  --frames N          frames for --headless-check (default 300)
  --mesh-bench SECS   with --headless-check: also time the offscreen 3D image path
";

pub fn parse_window(s: &str) -> Option<Window> {
    Some(match s.to_ascii_lowercase().replace('-', "_").as_str() {
        "rect" => Window::Rect,
        "hann" => Window::Hann,
        "hamming" => Window::Hamming,
        "blackman" => Window::Blackman,
        "blackman_harris" => Window::BlackmanHarris,
        "flat_top" | "flattop" => Window::FlatTop,
        _ => return None,
    })
}

pub fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = argv.iter();
    while let Some(k) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match k.as_str() {
            "--source" => a.source = Some(val(k)?),
            "--connect" => a.connect = Some(val(k)?),
            "--token" => a.token = Some(val(k)?),
            "--fft" => {
                let v = val(k)?;
                a.fft = v.parse().map_err(|_| format!("--fft {v}: not a number"))?;
            }
            "--window" => {
                let v = val(k)?;
                a.window = parse_window(&v).ok_or_else(|| format!("--window {v}: unknown"))?;
            }
            "--zoom" => {
                let v = val(k)?;
                a.zoom = Some(Zoom::parse(&v).map_err(|e| format!("--zoom {v}: {e}"))?);
            }
            "--palette" => {
                let v = val(k)?;
                if sa_shaders::palette_rgba(&v).is_none() {
                    return Err(format!("--palette {v}: unknown"));
                }
                a.palette = v;
            }
            "--frames" => {
                let v = val(k)?;
                a.frames = v
                    .parse()
                    .map_err(|_| format!("--frames {v}: not a number"))?;
            }
            "--mesh-bench" => {
                let v = val(k)?;
                a.mesh_bench = Some(
                    v.parse()
                        .map_err(|_| format!("--mesh-bench {v}: not a number"))?,
                );
            }
            "--mesh-scale" => {
                let v: f32 = val(k)?.parse().map_err(|_| "--mesh-scale: not a number")?;
                if !(0.1..=1.0).contains(&v) {
                    return Err("--mesh-scale must be in 0.1..=1".into());
                }
                a.mesh_scale = Some(v);
            }
            "--exit-after" => {
                let v: f32 = val(k)?.parse().map_err(|_| "--exit-after: not a number")?;
                a.exit_after = Some(v.max(0.0));
            }
            "--size" => {
                let v = val(k)?;
                let (w, h) = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
                    .ok_or_else(|| format!("--size {v}: expected WxH"))?;
                a.width = w.clamp(640.0, 7680.0);
                a.height = h.clamp(400.0, 4320.0);
            }
            "--headless-check" => a.headless_check = true,
            "--no-mesh" => a.no_mesh = true,
            "-h" | "--help" => return Err(String::new()),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    if a.source.is_some() && a.connect.is_some() {
        return Err("use either --source or --connect, not both".into());
    }
    if a.connect.is_none() && a.source.is_none() {
        a.source = Some(DEFAULT_SOURCE.into());
    }
    if a.token.is_none() {
        a.token = std::env::var("HERTZSCAPE_TOKEN")
            .ok()
            .filter(|t| !t.is_empty());
    }
    a.analyzer().validate().map_err(|e| e.to_string())?;
    Ok(a)
}

impl Args {
    pub fn analyzer(&self) -> AnalyzerConfig {
        AnalyzerConfig {
            fft_size: self.fft,
            window: self.window,
            // 75% overlap: ~47 spectra/s at 48 kHz with a 4096 FFT, smooth scrolling.
            overlap: 0.75,
            zoom: self.zoom,
            ..AnalyzerConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn g01_cli_defaults_and_flags() {
        let a = p("").unwrap();
        assert_eq!(a.source.as_deref(), Some(DEFAULT_SOURCE));
        assert_eq!(a.fft, 4096);
        let a = p(
            "--source gen:chirp --frames 300 --headless-check --fft 1024 --window blackman-harris",
        )
        .unwrap();
        assert!(a.headless_check);
        assert_eq!(a.frames, 300);
        assert_eq!(a.analyzer().fft_size, 1024);
        assert_eq!(a.window, Window::BlackmanHarris);
        let a = p("--connect ws://127.0.0.1:8080/ws --token abc --size 1280x720").unwrap();
        assert_eq!(a.source, None);
        assert_eq!(a.token.as_deref(), Some("abc"));
        assert_eq!((a.width, a.height), (1280.0, 720.0));
    }

    #[test]
    fn g01_cli_rejects_bad_input() {
        assert!(p("--fft 1000").is_err());
        assert!(p("--fft").is_err());
        assert!(p("--window nope").is_err());
        assert!(p("--palette nope").is_err());
        assert!(p("--source a --connect b").is_err());
        assert!(p("--bogus").is_err());
        assert!(p("--mesh-scale 3").is_err());
        assert_eq!(p("--help"), Err(String::new()));
    }
}
