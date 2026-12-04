//! R-04: 4 meshes x 2048 bins x 256 history rows at 1280x720 (headless).
//! Reports p95 GPU frame time from timestamp queries when the adapter supports them, and
//! always the CPU wall time per frame including push + queue.submit + poll(wait).
//! Uses the default adapter (`WGPU_ADAPTER_NAME` / `HERTZSCAPE_SOFTWARE=1` to override).
use criterion::{Criterion, criterion_group, criterion_main};
use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
use sa_render::{HeadlessOptions, Rect, Renderer, Scene};
use std::time::Instant;

const BINS: usize = 2048;
const ROWS: u16 = 256;

fn frame(stream_id: u16, seq: u64) -> SpectrumFrame {
    let data = (0..BINS)
        .map(|i| {
            let x = i as f32 / BINS as f32;
            -90.0
                + 80.0
                    * (0.5 + 0.5 * (x * 40.0 + seq as f32 * 0.1 + f32::from(stream_id)).sin())
                        .powi(8)
        })
        .collect();
    SpectrumFrame {
        seq,
        t_ns: seq * 16_666_667,
        stream_id,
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

fn setup() -> Renderer {
    let software = std::env::var("HERTZSCAPE_SOFTWARE").is_ok_and(|v| v == "1");
    let mut r = pollster::block_on(Renderer::new_headless_with(
        1280,
        720,
        HeadlessOptions {
            software,
            gpu_timing: true,
        },
    ))
    .expect("adapter");
    let views = (0..4u16)
        .map(|id| {
            (
                ViewSpec::Mesh3d {
                    stream_id: id,
                    history: ROWS,
                    height_scale: 4.0,
                    palette: "tron-ice".into(),
                    wire_density: 1.0,
                },
                Rect::new(0.5 * f32::from(id % 2), 0.5 * f32::from(id / 2), 0.5, 0.5),
            )
        })
        .collect();
    r.set_scene(Scene {
        views,
        ..Scene::default()
    });
    for seq in 0..u64::from(ROWS) {
        for id in 0..4 {
            r.push(&frame(id, seq));
        }
    }
    r
}

fn p95(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() as f64 * 0.95) as usize).min(v.len() - 1)]
}

fn bench(c: &mut Criterion) {
    let mut r = setup();
    let name = r.adapter_info().map(|i| i.name.clone()).unwrap_or_default();
    let mut seq = u64::from(ROWS);
    let mut step = |r: &mut Renderer| {
        for id in 0..4 {
            r.push(&frame(id, seq));
        }
        seq += 1;
        r.render(1.0 / 60.0).unwrap();
        r.wait_idle().unwrap();
    };
    // Warm up, then an explicit p95 over 300 frames.
    for _ in 0..20 {
        step(&mut r);
    }
    let (mut cpu, mut gpu) = (Vec::new(), Vec::new());
    for _ in 0..300 {
        let t = Instant::now();
        step(&mut r);
        cpu.push(t.elapsed().as_secs_f64() * 1e3);
        if let Some(ms) = r.last_gpu_time_ms() {
            gpu.push(ms);
        }
    }
    let gpu_txt = if gpu.is_empty() {
        "n/a (no TIMESTAMP_QUERY)".to_string()
    } else {
        format!("{:.3} ms", p95(gpu))
    };
    eprintln!(
        "R-04 [{name}] 4 meshes x {BINS} bins x {ROWS} rows @1280x720: p95 GPU {gpu_txt}, p95 CPU wall (push+submit+poll) {:.3} ms",
        p95(cpu)
    );
    assert!(r.take_errors().is_empty());
    c.bench_function("r04_4_meshes_2048x256", |b| b.iter(|| step(&mut r)));
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(30);
    targets = bench
}
criterion_main!(benches);
