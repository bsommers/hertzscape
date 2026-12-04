//! R-02: boundary inputs render without wgpu validation errors.
mod common;

use common::*;
use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
use sa_render::{Rect, Renderer};

fn mesh(history: u16) -> ViewSpec {
    ViewSpec::Mesh3d {
        stream_id: 0,
        history,
        height_scale: 3.0,
        palette: "synthwave".into(),
        wire_density: 1.0,
    }
}

fn all_views(history: u16) -> Vec<(ViewSpec, Rect)> {
    vec![
        (mesh(history), Rect::new(0.0, 0.0, 0.5, 0.5)),
        (
            ViewSpec::Waterfall {
                stream_id: 0,
                history,
                palette: "tron-ice".into(),
            },
            Rect::new(0.5, 0.0, 0.5, 0.5),
        ),
        (
            ViewSpec::Spectrum2d {
                stream_id: 0,
                peak_hold: true,
            },
            Rect::new(0.0, 0.5, 0.25, 0.5),
        ),
        (
            ViewSpec::Strip {
                stream_id: 0,
                seconds: 1.0,
            },
            Rect::new(0.25, 0.5, 0.25, 0.5),
        ),
        (
            ViewSpec::Scope {
                stream_id: 0,
                seconds: 1.0,
                trigger: Some(0.1),
            },
            Rect::new(0.5, 0.5, 0.25, 0.5),
        ),
        (
            ViewSpec::Constellation {
                stream_id: 0,
                persistence: 0.9,
            },
            Rect::new(0.75, 0.5, 0.25, 0.5),
        ),
    ]
}

fn ramp(n: usize, seq: u64) -> Vec<f32> {
    (0..n)
        .map(|i| -100.0 + 90.0 * ((i as f32 * 0.37 + seq as f32 * 0.21).sin() * 0.5 + 0.5))
        .collect()
}

fn kind_frame(kind: FrameKind, seq: u64, data: Vec<f32>) -> SpectrumFrame {
    SpectrumFrame {
        kind,
        ..power_frame(seq, data)
    }
}

fn run(r: &mut Renderer, bins: usize, frames: u64) {
    for seq in 0..frames {
        r.push(&power_frame(seq, ramp(bins, seq)));
        r.push(&kind_frame(
            FrameKind::BandsDb,
            seq,
            ramp(bins.min(31), seq),
        ));
        r.push(&kind_frame(
            FrameKind::TimeSamples,
            seq,
            ramp(bins, seq).iter().map(|v| v / 100.0).collect(),
        ));
        r.push(&kind_frame(
            FrameKind::IqPoints,
            seq,
            ramp(bins * 2, seq).iter().map(|v| v / 100.0).collect(),
        ));
    }
    r.render(1.0 / 60.0).unwrap();
    r.render(1.0 / 60.0).unwrap();
}

fn assert_clean(r: &mut Renderer) -> Vec<u8> {
    let rgba = r.read_rgba().unwrap();
    let errs = r.take_errors();
    assert!(errs.is_empty(), "wgpu errors: {errs:#?}");
    rgba
}

#[test]
fn r02_bins_1_2_65536() {
    for bins in [1usize, 2, 65_536] {
        let mut r = renderer(320, 180);
        r.set_scene(scene(all_views(32)));
        run(&mut r, bins, 4);
        let rgba = assert_clean(&mut r);
        assert!(mean(&rgba) > 1.0, "bins {bins}: black frame");
    }
}

#[test]
fn r02_history_1_and_4096() {
    for history in [1u16, 4096] {
        let mut r = renderer(320, 180);
        r.set_scene(scene(all_views(history)));
        run(&mut r, 512, 3);
        assert_clean(&mut r);
    }
}

#[test]
fn r02_history_above_cap_is_clamped() {
    let mut r = renderer(160, 90);
    r.set_scene(scene(vec![(mesh(u16::MAX), Rect::FULL)]));
    run(&mut r, 64, 2);
    assert_clean(&mut r);
}

#[test]
fn r02_no_frames_draws_floor_only() {
    let mut r = renderer(320, 180);
    r.set_scene(scene(all_views(64)));
    r.render(1.0 / 60.0).unwrap();
    let rgba = assert_clean(&mut r);
    // The floor grid of the mesh view (top-left quadrant) is visible.
    assert!(mean(&rgba) > 2.0);
}

#[test]
fn r02_empty_and_nonfinite_frames() {
    let mut r = renderer(320, 180);
    r.set_scene(scene(all_views(16)));
    r.push(&power_frame(0, Vec::new()));
    r.push(&power_frame(
        1,
        vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -50.0],
    ));
    r.push(&kind_frame(
        FrameKind::IqPoints,
        2,
        vec![f32::NAN, 1.0, 0.5],
    ));
    r.push(&kind_frame(FrameKind::TimeSamples, 3, vec![f32::NAN; 8]));
    r.render(f32::NAN).unwrap();
    r.render(-1.0).unwrap();
    assert_clean(&mut r);
}

#[test]
fn r02_zero_size_viewport_skipped() {
    // Zero-size view rect inside a normal target.
    let mut r = renderer(160, 90);
    r.set_scene(scene(vec![
        (mesh(16), Rect::new(0.0, 0.0, 0.0, 0.5)),
        (mesh(16), Rect::new(0.5, 0.5, 0.5, 0.0)),
        (mesh(16), Rect::new(f32::NAN, 0.0, 1.0, 1.0)),
    ]));
    run(&mut r, 64, 2);
    assert_clean(&mut r);

    // Zero-size output.
    let mut r = renderer(0, 0);
    r.set_scene(scene(all_views(16)));
    run(&mut r, 64, 2);
    assert!(r.read_rgba().unwrap().is_empty());
    assert!(r.take_errors().is_empty());
}

#[test]
fn r02_bins_change_restarts_ring() {
    let mut r = renderer(160, 90);
    r.set_scene(scene(all_views(8)));
    run(&mut r, 256, 2);
    run(&mut r, 1024, 2);
    assert_clean(&mut r);
}

#[test]
fn multiple_meshes_distinct_streams() {
    let mut r = renderer(320, 180);
    let mut views = Vec::new();
    for id in 0..4u16 {
        views.push((
            ViewSpec::Mesh3d {
                stream_id: id,
                history: 32,
                height_scale: 3.0,
                palette: "tron-ice".into(),
                wire_density: 1.0,
            },
            Rect::new(0.25 * f32::from(id), 0.0, 0.25, 1.0),
        ));
    }
    r.set_scene(scene(views));
    for id in 0..4u16 {
        for seq in 0..3 {
            let mut f = power_frame(seq, ramp(128, seq + u64::from(id)));
            f.stream_id = id;
            r.push(&f);
        }
    }
    r.render(1.0 / 60.0).unwrap();
    let rgba = assert_clean(&mut r);
    assert!(mean(&rgba) > 2.0);
}

#[test]
fn scroll_frac_moves_when_not_deterministic() {
    let mut r = renderer(160, 90);
    let mut s = scene(vec![(mesh(16), Rect::FULL)]);
    s.deterministic = false;
    r.set_scene(s);
    run(&mut r, 64, 3);
    let a = assert_clean(&mut r);
    r.render(0.008).unwrap();
    let b = assert_clean(&mut r);
    assert_ne!(
        a, b,
        "time-based motion expected outside deterministic mode"
    );
}
