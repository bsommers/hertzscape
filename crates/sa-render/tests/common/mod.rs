#![allow(dead_code)]
use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
use sa_render::{HeadlessOptions, Rect, Renderer, Scene};
use std::path::PathBuf;

/// Software rasterizer (lavapipe) so goldens are stable across machines.
pub fn renderer(w: u32, h: u32) -> Renderer {
    pollster::block_on(Renderer::new_headless_with(
        w,
        h,
        HeadlessOptions {
            software: true,
            gpu_timing: false,
        },
    ))
    .expect("software adapter (lavapipe) available")
}

pub fn assert_software(r: &Renderer) {
    let info = r.adapter_info().expect("headless has adapter info");
    assert_eq!(
        info.device_type,
        sa_render::wgpu::DeviceType::Cpu,
        "goldens need the software adapter, got {}",
        info.name
    );
}

pub fn scene(views: Vec<(ViewSpec, Rect)>) -> Scene {
    Scene {
        views,
        deterministic: true,
        ..Scene::default()
    }
}

pub fn power_frame(seq: u64, data: Vec<f32>) -> SpectrumFrame {
    SpectrumFrame {
        seq,
        t_ns: seq * 16_666_667,
        stream_id: 0,
        kind: FrameKind::PowerDb,
        f_start_hz: 0.0,
        f_step_hz: 1.0,
        data,
        complex_source: false,
        fftshifted: false,
        band_edges_hz: None,
        overload: false,
    }
}

pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/golden")
}

fn bless() -> bool {
    ["HERTZSCAPE_BLESS", "GRIDLINE_BLESS"]
        .iter()
        .any(|k| std::env::var(k).is_ok_and(|v| v == "1"))
}

/// Fraction of pixels where any channel differs by more than 8/255.
pub fn diff_fraction(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let bad = a
        .chunks(4)
        .zip(b.chunks(4))
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 8))
        .count();
    bad as f64 / (a.len() / 4).max(1) as f64
}

/// Compare against `tests/fixtures/golden/<name>.png` (R-01: <= 2% pixels off by > 8/255).
pub fn check_golden(name: &str, w: u32, h: u32, rgba: &[u8]) {
    let path = golden_dir().join(format!("{name}.png"));
    if bless() || !path.exists() {
        std::fs::create_dir_all(golden_dir()).unwrap();
        sa_render::write_png(&path, w, h, rgba).unwrap();
        if !bless() {
            panic!("golden created, re-run: {}", path.display());
        }
        return;
    }
    let (gw, gh, gold) = sa_render::read_png(&path).unwrap();
    assert_eq!((gw, gh), (w, h), "golden size mismatch for {name}");
    let frac = diff_fraction(rgba, &gold);
    if frac > 0.02 {
        let actual = path.with_extension("actual.png");
        sa_render::write_png(&actual, w, h, rgba).unwrap();
        panic!(
            "{name}: {:.2}% pixels differ (> 2%); actual written to {}",
            frac * 100.0,
            actual.display()
        );
    }
}

/// Mean luminance-ish value (0..255) of an RGBA buffer.
pub fn mean(rgba: &[u8]) -> f64 {
    let s: u64 = rgba
        .chunks(4)
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum();
    s as f64 / (rgba.len() / 4 * 3).max(1) as f64
}
