//! Hertzscape native client (Iced 0.14): live spectrum views from a `hertzscape serve` hub
//! (`--connect`) or a local source analyzed in-process (`--source`).

// Workspace MSRV is 1.85: `as_chunks` (1.88) and `is_multiple_of` (1.87) are not available there.
#![allow(clippy::chunks_exact_to_as_chunks, clippy::manual_is_multiple_of)]

mod app;
mod cli;
mod data;
mod gpu3d;
mod keymap;
mod model;
mod ring;
mod style;
mod views;

use futures::StreamExt;
use std::time::{Duration, Instant};

/// User-visible product name (window title, logo). Rename here only.
pub const APP_NAME: &str = "Hertzscape";
/// Binary name used in help text and snapshot file names.
pub const BIN_NAME: &str = "hertzscape-client";

fn main() {
    let args = match cli::parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(msg) => {
            let help = msg.starts_with(BIN_NAME);
            eprintln!("{msg}");
            std::process::exit(if help { 0 } else { 2 });
        }
    };
    if args.headless_check {
        std::process::exit(match headless_check(&args) {
            Ok(summary) => {
                println!("{summary}");
                0
            }
            Err(e) => {
                eprintln!("headless check failed: {e}");
                1
            }
        });
    }
    let result = iced::application(
        move || app::App::new(args.clone()),
        app::App::update,
        app::App::view,
    )
    .title(app::App::title)
    .subscription(app::App::subscription)
    .theme(|_: &app::App| style::theme())
    .default_font(iced::Font::MONOSPACE)
    .antialiasing(true)
    .window_size((1440.0, 900.0))
    .run();
    if let Err(e) = result {
        eprintln!("{APP_NAME}: {e}");
        std::process::exit(1);
    }
}

/// C-01: run the data path and every 2D view model for `--frames` spectrum frames without a
/// window. Fails on a source/transport error, a stall, or an empty view model.
fn headless_check(args: &cli::Args) -> Result<String, String> {
    let want = if args.frames == 0 { 300 } else { args.frames };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let mut model = model::Model::new(&args.palette);
    let started = Instant::now();
    let mut kinds = std::collections::BTreeSet::new();
    rt.block_on(async {
        let mut s = data::session(&args.session);
        let mut cmd = None;
        while model.stats.frames < want {
            let ev = tokio::time::timeout(Duration::from_secs(20), s.next())
                .await
                .map_err(|_| format!("stalled after {} frames", model.stats.frames))?
                .ok_or("data stream ended")?;
            match ev {
                data::DataEvent::Ready(tx) => {
                    // Same first command the GUI sends: the client's analyzer config.
                    let _ = tx.unbounded_send(data::Command::Configure(sa_core::AnalyzerConfig {
                        zoom: args.zoom,
                        ..data::default_config()
                    }));
                    cmd = Some(tx);
                }
                data::DataEvent::Opened(_, ids) => {
                    model.reset();
                    model.stream_id = ids.first().copied().unwrap_or(0);
                }
                data::DataEvent::Frame(f) => {
                    kinds.insert(format!("{:?}", f.kind));
                    model.ingest(&f, Instant::now());
                    if f.kind == sa_core::FrameKind::PowerDb && f.stream_id == model.stream_id {
                        // Exercise every view model at a typical pane width.
                        let w = 900;
                        if model.spectrum_trace(w).is_empty() || model.waterfall_image().is_empty()
                        {
                            return Err("empty spectrum view model".to_string());
                        }
                        let _ = model.peak_hold_trace(w);
                        let _ = model.scope_trace(w);
                        let _ = model.strip_image();
                        let _ = model.constellation_image();
                    }
                }
                data::DataEvent::Dropped(n) => model.add_drops(n),
                data::DataEvent::Error(e) => return Err(e),
                data::DataEvent::Eof if model.stats.frames < want => {
                    return Err(format!("source ended after {} frames", model.stats.frames));
                }
                data::DataEvent::Disconnected { reason, .. } => {
                    eprintln!("disconnected: {reason} (retrying)")
                }
                _ => {}
            }
        }
        drop(cmd);
        Ok(())
    })?;
    if matches!(args.session, data::SessionCfg::Local { .. }) && model.stats.drops > 0 {
        return Err(format!(
            "{} frames dropped in local mode",
            model.stats.drops
        ));
    }
    Ok(format!(
        "{APP_NAME} headless check OK: {} spectrum frames ({} total, kinds {:?}) in {:.2}s, drops {}",
        model.stats.frames,
        model.stats.frames_all,
        kinds,
        started.elapsed().as_secs_f32(),
        model.stats.drops
    ))
}
