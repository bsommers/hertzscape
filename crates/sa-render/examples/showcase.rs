//! Composed Hertzscape dashboard rendered headless to a PNG:
//! `cargo run -p sa-render --example showcase --release -- out.png [--software] [WxH]`
use sa_core::ViewSpec;
use sa_render::demo::{self, AudioSignal};
use sa_render::{Rect, Renderer, Scene};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args
        .iter()
        .find(|a| a.ends_with(".png"))
        .cloned()
        .unwrap_or_else(|| "showcase.png".into());
    let software = args.iter().any(|a| a == "--software");
    let (w, h) = args
        .iter()
        .find_map(|a| {
            let (w, h) = a.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((1920u32, 1080u32));

    let mut r = pollster::block_on(Renderer::new_headless_with(
        w,
        h,
        sa_render::HeadlessOptions {
            software,
            gpu_timing: false,
        },
    ))?;
    if let Some(info) = r.adapter_info() {
        eprintln!("adapter: {} ({:?})", info.name, info.backend);
    }

    let history = 256;
    let mut scene = Scene::default();
    let (mx, my) = (0.004, 0.007);
    scene.views = vec![
        (
            ViewSpec::Mesh3d {
                stream_id: 0,
                history,
                height_scale: 4.5,
                palette: "tron-ice".into(),
                wire_density: 1.0,
            },
            Rect::new(0.0, 0.0, 0.62, 0.62).inset(mx, my),
        ),
        (
            ViewSpec::Mesh3d {
                stream_id: 1,
                history,
                height_scale: 4.5,
                palette: "synthwave".into(),
                wire_density: 1.0,
            },
            Rect::new(0.62, 0.0, 0.38, 0.62).inset(mx, my),
        ),
        (
            ViewSpec::Waterfall {
                stream_id: 0,
                history,
                palette: "tron-ice".into(),
            },
            Rect::new(0.0, 0.62, 0.26, 0.38).inset(mx, my),
        ),
        (
            ViewSpec::Strip {
                stream_id: 1,
                seconds: 4.0,
            },
            Rect::new(0.26, 0.62, 0.24, 0.38).inset(mx, my),
        ),
        (
            ViewSpec::Spectrum2d {
                stream_id: 0,
                peak_hold: true,
            },
            Rect::new(0.50, 0.62, 0.30, 0.38).inset(mx, my),
        ),
        (
            ViewSpec::Constellation {
                stream_id: 2,
                persistence: 0.9,
            },
            Rect::new(0.80, 0.62, 0.20, 0.38).inset(mx, my),
        ),
    ];
    if let Ok(sel) = std::env::var("SHOWCASE_VIEWS") {
        let keep: Vec<usize> = sel.split(',').filter_map(|v| v.parse().ok()).collect();
        let views = std::mem::take(&mut scene.views);
        scene.views = views
            .into_iter()
            .enumerate()
            .filter(|(i, _)| keep.contains(i))
            .map(|(_, v)| v)
            .collect();
    }
    r.set_scene(scene);

    let rows = 300;
    let a = demo::ticks(demo::audio_frames(
        AudioSignal::Chirp,
        demo::audio_config(4096),
        rows,
        0,
    ));
    let b = demo::ticks(demo::audio_frames(
        AudioSignal::Multitone,
        demo::audio_config(4096),
        rows,
        1,
    ));
    let c = demo::ticks(demo::qpsk_frames(rows, 2));
    let n = a.len().min(b.len()).min(c.len());
    for i in 0..n {
        for f in a[i].iter().chain(&b[i]).chain(&c[i]) {
            r.push(f);
        }
        if i + 40 >= n {
            r.render(1.0 / 60.0)?;
        } else {
            r.advance(1.0 / 60.0);
        }
    }
    r.save_png(&out)?;
    let errs = r.take_errors();
    if !errs.is_empty() {
        eprintln!("wgpu errors: {errs:#?}");
    }
    eprintln!("wrote {out} ({w}x{h}, {n} rows)");
    Ok(())
}
