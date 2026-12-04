//! `--headless-check`: G-01 logic test. Runs the data path and every view model (trace,
//! peak hold, waterfall + strip images, scope, constellation) with no window, and with
//! `--mesh-bench` also times the offscreen sa-render → BGRA → GPUI image path.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use sa_core::FrameKind;

use crate::cli::Args;
use crate::data::{self, DataLink, Event};
use crate::heatmap::{build_strip_bgra, build_waterfall_bgra, palette};
use crate::mesh::{MIN_FPS, MeshWorker, mesh_spec};
use crate::model::Model;

pub const DB_RANGE: (f32, f32) = (-110.0, 0.0);

/// GUI: paced and lossy. Headless check: unpaced and lossless (local mode).
pub fn open_link(a: &Args, interactive: bool) -> Result<DataLink, String> {
    match (&a.connect, &a.source) {
        (Some(url), _) => Ok(data::spawn_ws(url, a.token.clone())),
        (None, Some(src)) => data::spawn_local_with(src, a.analyzer(), interactive, !interactive),
        (None, None) => Err("no source".into()),
    }
}

pub fn run(a: &Args) -> Result<String, String> {
    let link = open_link(a, false)?;
    let pal = palette(&a.palette);
    let mut m = Model::new();
    let mut kinds = BTreeSet::new();
    let mut images = 0u32;
    let t0 = Instant::now();
    let deadline = t0 + Duration::from_secs(120);
    while m.stats.power_frames < a.frames {
        if Instant::now() > deadline {
            return Err(format!("timed out after {} frames", m.stats.power_frames));
        }
        let ev = link
            .rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| format!("stalled after {} frames", m.stats.power_frames))?;
        match &ev {
            Event::Frame(f) => {
                kinds.insert(format!("{:?}", f.kind));
            }
            Event::Error(e) => return Err(e.clone()),
            Event::Eof => {
                return Err(format!(
                    "source ended after {} frames",
                    m.stats.power_frames
                ));
            }
            _ => {}
        }
        let power = matches!(&ev, Event::Frame(f) if f.kind == FrameKind::PowerDb);
        m.apply(ev, Instant::now());
        m.tick(1.0 / 60.0);
        if power && m.stats.power_frames.is_multiple_of(10) {
            let w = m.waterfall_w;
            let wf = build_waterfall_bgra(&m.waterfall, w, m.waterfall.capacity(), &pal, DB_RANGE);
            crate::gfx::render_image(w as u32, m.waterfall.capacity() as u32, wf)
                .ok_or("waterfall image size mismatch")?;
            if m.strip_bands > 0 {
                let cols = m.strip.capacity();
                let st = build_strip_bgra(&m.strip, m.strip_bands, cols, &pal, DB_RANGE);
                crate::gfx::render_image(cols as u32, m.strip_bands as u32, st)
                    .ok_or("strip image size mismatch")?;
            }
            images += 1;
        }
    }
    let elapsed = t0.elapsed().as_secs_f32();
    // A server that is not configured for bands sends none; the strip is derived then.
    let needed: &[&str] = if a.connect.is_some() {
        &["PowerDb"]
    } else {
        &["PowerDb", "BandsDb", "Peaks", "TimeSamples"]
    };
    if m.strip_bands == 0 {
        return Err("strip view model stayed empty".into());
    }
    for need in needed {
        if !kinds.contains(*need) {
            return Err(format!("no {need} frames (saw {kinds:?})"));
        }
    }
    if m.trace.db.is_empty() || m.waterfall.is_empty() {
        return Err("spectrum/waterfall view model stayed empty".into());
    }
    if a.connect.is_none() && (m.scope.is_empty() || m.iq.is_empty() || m.peaks.is_empty()) {
        return Err("scope/constellation/peaks view model stayed empty".into());
    }
    let dropped = link.counters.dropped.load(Ordering::Relaxed);
    if a.connect.is_none() && (dropped > 0 || m.stats.seq_gaps > 0) {
        return Err(format!(
            "local mode lost frames: {dropped} queue drops, {} seq gaps",
            m.stats.seq_gaps
        ));
    }
    let mut report = format!(
        "G-01 headless ok: {} power frames ({} total) in {:.2}s, kinds {:?}, trace {} bins, \
         waterfall {}x{}, strip {} bands, {} image builds, queue drops {}, seq gaps {}, top peak {}",
        m.stats.power_frames,
        m.stats.frames,
        elapsed,
        kinds,
        m.trace.db.len(),
        m.waterfall_w,
        m.waterfall.len(),
        m.strip_bands,
        images,
        dropped,
        m.stats.seq_gaps,
        m.peaks
            .first()
            .map(|(hz, db)| format!(
                "{} @ {db:.1} dB",
                crate::model::fmt_hz_step(*hz, m.trace.f_step)
            ))
            .unwrap_or_default(),
    );
    if let Some(secs) = a.mesh_bench {
        report.push('\n');
        report.push_str(&mesh_bench(a, &link, secs)?);
    }
    Ok(report)
}

/// Time the offscreen image path at the window's 3D panel size (1280×720 by default).
fn mesh_bench(a: &Args, link: &DataLink, secs: f32) -> Result<String, String> {
    let (w, h) = (1280, 720);
    let mesh = MeshWorker::spawn(mesh_spec(&a.palette), w, h, a.mesh_scale);
    let t0 = Instant::now();
    let warm = Duration::from_secs(1);
    let mut consumed = 0u32;
    let mut measuring_since = None;
    let mut upload_ms = 0f32;
    while t0.elapsed() < warm + Duration::from_secs_f32(secs) {
        for ev in link.drain() {
            if let Event::Frame(f) = ev {
                mesh.push(&f);
            }
        }
        if let Some(e) = mesh.stats().error {
            return Err(format!("mesh: {e}"));
        }
        if let Some(img) = mesh.take() {
            let u = Instant::now();
            crate::gfx::render_image(img.w, img.h, img.bgra).ok_or("mesh image size")?;
            if t0.elapsed() >= warm {
                measuring_since.get_or_insert_with(Instant::now);
                consumed += 1;
                upload_ms += u.elapsed().as_secs_f32() * 1e3;
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let span = measuring_since
        .map(|s| s.elapsed().as_secs_f32())
        .unwrap_or(f32::INFINITY);
    let fps = consumed as f32 / span;
    let st = mesh.stats();
    let line = format!(
        "G-01 mesh image path: {fps:.1} fps delivered at {}x{} (scale {}), worker {:.1} fps, \
         render {:.2} ms, readback+swizzle {:.2} ms, wrap {:.2} ms, stale {}, adapter {}",
        st.size.0,
        st.size.1,
        st.scale,
        st.fps,
        st.render_ms,
        st.readback_ms,
        upload_ms / consumed.max(1) as f32,
        st.stale,
        st.adapter
    );
    if fps < MIN_FPS {
        return Err(format!("{line}\nbelow {MIN_FPS} fps"));
    }
    Ok(line)
}
