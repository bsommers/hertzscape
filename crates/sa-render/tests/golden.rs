//! R-01: headless golden renders per view kind (software adapter, deterministic scene).
//! Missing goldens are written and the test fails with "golden created, re-run";
//! `HERTZSCAPE_BLESS=1` rewrites them.
mod common;

use common::*;
use sa_core::{SpectrumFrame, ViewSpec};
use sa_render::Rect;
use sa_render::demo::{self, AudioSignal};

const W: u32 = 1280;
const H: u32 = 720;

fn render_golden(name: &str, view: ViewSpec, frames: &[SpectrumFrame]) {
    let mut r = renderer(W, H);
    assert_software(&r);
    r.set_scene(scene(vec![(view, Rect::FULL)]));
    let ticks = demo::ticks(frames.to_vec());
    let n = ticks.len();
    for (i, tick) in ticks.iter().enumerate() {
        for f in tick {
            r.push(f);
        }
        // Several renders at the end so phosphor persistence builds up deterministically.
        if i + 4 >= n {
            r.render(1.0 / 60.0).unwrap();
        }
    }
    let rgba = r.read_rgba().unwrap();
    assert_eq!(r.take_errors(), Vec::<String>::new());
    assert!(mean(&rgba) > 2.0, "{name} rendered black");
    check_golden(name, W, H, &rgba);
}

fn chirp(rows: usize) -> Vec<SpectrumFrame> {
    demo::audio_frames(AudioSignal::Chirp, demo::audio_config(2048), rows, 0)
}

fn multitone(rows: usize) -> Vec<SpectrumFrame> {
    demo::audio_frames(AudioSignal::Multitone, demo::audio_config(2048), rows, 0)
}

#[test]
fn r01_golden_mesh() {
    let view = ViewSpec::Mesh3d {
        stream_id: 0,
        history: 128,
        height_scale: 4.5,
        palette: "tron-ice".into(),
        wire_density: 1.0,
    };
    render_golden("mesh", view, &chirp(140));
}

#[test]
fn r01_golden_spectrum() {
    let view = ViewSpec::Spectrum2d {
        stream_id: 0,
        peak_hold: true,
    };
    render_golden("spectrum", view, &chirp(90));
}

#[test]
fn r01_golden_waterfall() {
    let view = ViewSpec::Waterfall {
        stream_id: 0,
        history: 200,
        palette: "tron-ice".into(),
    };
    render_golden("waterfall", view, &chirp(220));
}

#[test]
fn r01_golden_strip() {
    let view = ViewSpec::Strip {
        stream_id: 0,
        seconds: 3.0,
    };
    render_golden("strip", view, &multitone(200));
}

#[test]
fn r01_golden_scope() {
    let view = ViewSpec::Scope {
        stream_id: 0,
        seconds: 0.05,
        trigger: Some(0.0),
    };
    render_golden("scope", view, &multitone(30));
}

#[test]
fn r01_golden_constellation() {
    let view = ViewSpec::Constellation {
        stream_id: 0,
        persistence: 0.85,
    };
    render_golden("constellation", view, &demo::qpsk_frames(20, 0));
}

#[test]
fn r01_golden_tunnel() {
    let view = ViewSpec::Tunnel {
        stream_id: 0,
        history: 96,
    };
    render_golden("tunnel", view, &multitone(110));
}
