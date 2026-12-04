//! Command-line arguments (hand-rolled: a handful of flags, no extra dependency).

use crate::data::SessionCfg;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub session: SessionCfg,
    /// Stop after this many spectrum frames (headless check) — 0 = unlimited.
    pub frames: u64,
    pub headless_check: bool,
    pub palette: String,
    /// Save a window screenshot to this path after `screenshot_after`, then exit.
    pub screenshot: Option<PathBuf>,
    pub screenshot_after: Duration,
    /// Quit after this long (GUI smoke runs).
    pub exit_after: Option<Duration>,
}

pub fn usage() -> String {
    format!(
        "{name} — {app} native client\n\n\
         USAGE:\n  {name} --connect ws://HOST:PORT/ws [--token T] [--source URI]\n  \
         {name} --source URI            (local mode: analyze in-process)\n\n\
         OPTIONS:\n  --connect URL         stream from a `hertzscape serve` hub\n  \
         --token T             shared token for non-loopback servers\n  \
         --source URI          source to open (e.g. gen:multitone, file:/x.wav, rtl_tcp:host:1234)\n  \
         --palette NAME        tron-ice | tron-ember | synthwave\n  \
         --frames N            stop after N spectrum frames (with --headless-check)\n  \
         --headless-check      run data path + view models without a window, exit 0 on success\n  \
         --screenshot PATH     save a PNG of the window after --screenshot-after secs, then exit\n  \
         --screenshot-after S  default 6\n  \
         --exit-after S        quit after S seconds\n",
        name = crate::BIN_NAME,
        app = crate::APP_NAME
    )
}

fn secs(v: &str) -> Result<Duration, String> {
    v.parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0 && *s < 1e7)
        .map(Duration::from_secs_f64)
        .ok_or_else(|| format!("bad seconds value {v:?}"))
}

pub fn parse<I: IntoIterator<Item = String>>(it: I) -> Result<Args, String> {
    let mut connect = None;
    let mut token = None;
    let mut source = None;
    let mut frames = 0;
    let mut headless_check = false;
    let mut palette = "tron-ice".to_string();
    let mut screenshot = None;
    let mut screenshot_after = Duration::from_secs(6);
    let mut exit_after = None;
    let mut it = it.into_iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let mut val = |name: &str| {
            inline
                .clone()
                .or_else(|| it.next())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match flag.as_str() {
            "--connect" => connect = Some(val("--connect")?),
            "--token" => token = Some(val("--token")?),
            "--source" => source = Some(val("--source")?),
            "--palette" => palette = val("--palette")?,
            "--frames" => {
                let v = val("--frames")?;
                frames = v.parse().map_err(|_| format!("bad --frames {v:?}"))?;
            }
            "--headless-check" => headless_check = true,
            "--screenshot" => screenshot = Some(PathBuf::from(val("--screenshot")?)),
            "--screenshot-after" => screenshot_after = secs(&val("--screenshot-after")?)?,
            "--exit-after" => exit_after = Some(secs(&val("--exit-after")?)?),
            "-h" | "--help" => return Err(usage()),
            other => return Err(format!("unknown argument {other:?}\n\n{}", usage())),
        }
    }
    let session = match (connect, source) {
        (Some(url), source) => {
            if !(url.starts_with("ws://") || url.starts_with("wss://")) {
                return Err(format!("--connect wants ws://… or wss://…, got {url:?}"));
            }
            SessionCfg::Ws { url, token, source }
        }
        (None, source) => {
            if token.is_some() {
                return Err("--token only applies with --connect".into());
            }
            SessionCfg::Local {
                uri: source.unwrap_or_else(|| "gen:multitone".into()),
                realtime: !headless_check,
            }
        }
    };
    Ok(Args {
        session,
        frames,
        headless_check,
        palette,
        screenshot,
        screenshot_after,
        exit_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from))
    }

    // cap:open-source
    #[test]
    fn c01_cli_modes() {
        let a = p("--source gen:chirp --frames 300 --headless-check").unwrap();
        assert_eq!(
            a.session,
            SessionCfg::Local {
                uri: "gen:chirp".into(),
                realtime: false
            }
        );
        assert_eq!(a.frames, 300);
        assert!(a.headless_check);
        let a = p("--connect=ws://127.0.0.1:8787/ws --token abc --source gen:sine").unwrap();
        assert_eq!(
            a.session,
            SessionCfg::Ws {
                url: "ws://127.0.0.1:8787/ws".into(),
                token: Some("abc".into()),
                source: Some("gen:sine".into())
            }
        );
        let a = p("").unwrap();
        assert!(matches!(
            a.session,
            SessionCfg::Local { realtime: true, .. }
        ));
        assert!(p("--connect http://x").is_err());
        assert!(p("--token t").is_err());
        assert!(p("--frames").is_err());
        assert!(p("--frames x").is_err());
        assert!(p("--bogus").is_err());
        assert!(p("--exit-after -1").is_err());
        assert_eq!(
            p("--exit-after 2.5").unwrap().exit_after,
            Some(Duration::from_millis(2500))
        );
    }
}
