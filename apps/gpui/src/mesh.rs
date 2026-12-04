//! Stage B: 3D panels. GPUI cannot host a foreign wgpu surface, so each 3D panel owns a
//! worker thread with an offscreen `sa_render::Renderer`; the worker renders, reads back
//! RGBA, swizzles to BGRA and publishes the newest frame into a one-slot mailbox. The UI
//! takes whatever is newest on its own tick (double-buffered: worker writes the back
//! buffer while the UI shows the front one; an unconsumed frame is overwritten and counted
//! as stale). If the worker cannot hold 30 fps at full resolution it drops to 50%.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
use sa_render::{Rect, Renderer, Scene};

use crate::heatmap::rgba_to_bgra;

pub const TARGET_FPS: f32 = 60.0;
pub const MIN_FPS: f32 = 30.0;
/// Largest offscreen target (per side).
pub const MAX_SIDE: u32 = 2560;
const FRAME_QUEUE: usize = 128;

#[derive(Debug)]
pub struct MeshImage {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
    pub seq: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshStats {
    /// Images produced per second (render + readback), last second.
    pub fps: f32,
    pub render_ms: f32,
    pub readback_ms: f32,
    /// 1.0 or 0.5 (fallback).
    pub scale: f32,
    pub produced: u64,
    /// Produced but overwritten before the UI took them.
    pub stale: u64,
    pub size: (u32, u32),
    pub adapter: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Shared {
    latest: Mutex<Option<MeshImage>>,
    /// Requested size in device pixels, packed `w << 32 | h`.
    want: AtomicU64,
    stop: AtomicBool,
    stats: Mutex<MeshStats>,
}

#[derive(Debug, Clone)]
pub enum Ctl {
    Spec(ViewSpec),
    DbRange(f32, f32),
}

pub struct MeshWorker {
    shared: Arc<Shared>,
    frames: SyncSender<SpectrumFrame>,
    ctl: mpsc::Sender<Ctl>,
    thread: Option<JoinHandle<()>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn mesh_spec(palette: &str) -> ViewSpec {
    ViewSpec::Mesh3d {
        stream_id: 0,
        history: 192,
        height_scale: 4.5,
        palette: palette.into(),
        wire_density: 1.0,
    }
}

pub fn tunnel_spec() -> ViewSpec {
    ViewSpec::Tunnel {
        stream_id: 0,
        history: 192,
    }
}

impl MeshWorker {
    /// Spawn a worker for one 3D view. `force_scale` pins the resolution scale.
    pub fn spawn(spec: ViewSpec, w: u32, h: u32, force_scale: Option<f32>) -> Self {
        let shared = Arc::new(Shared::default());
        shared.want.store(pack(w, h), Ordering::Relaxed);
        let (frames, frx) = mpsc::sync_channel(FRAME_QUEUE);
        let (ctl, crx) = mpsc::channel();
        let s2 = shared.clone();
        let thread = std::thread::Builder::new()
            .name("hertzscape-mesh".into())
            .spawn(move || {
                if let Err(e) = worker(spec, s2.clone(), frx, crx, force_scale) {
                    lock(&s2.stats).error = Some(e);
                }
            })
            .ok();
        Self {
            shared,
            frames,
            ctl,
            thread,
        }
    }

    /// Forward a frame (dropped if the worker is behind; it only needs the newest rows).
    pub fn push(&self, f: &SpectrumFrame) {
        if matches!(f.kind, FrameKind::PowerDb | FrameKind::BandsDb) {
            let _ = self.frames.try_send(f.clone());
        }
    }

    pub fn control(&self, c: Ctl) {
        let _ = self.ctl.send(c);
    }

    /// Ask for a new target size in device pixels.
    pub fn request_size(&self, w: u32, h: u32) {
        self.shared.want.store(pack(w, h), Ordering::Relaxed);
    }

    /// Take the newest finished image, if any.
    pub fn take(&self) -> Option<MeshImage> {
        lock(&self.shared.latest).take()
    }

    pub fn stats(&self) -> MeshStats {
        lock(&self.shared.stats).clone()
    }

    pub fn size_handle(&self) -> SizeHandle {
        SizeHandle(self.shared.clone())
    }
}

/// Cheap clonable handle the paint closure uses to report the panel size.
#[derive(Clone)]
pub struct SizeHandle(Arc<Shared>);

impl SizeHandle {
    pub fn request(&self, w: u32, h: u32) {
        self.0.want.store(pack(w, h), Ordering::Relaxed);
    }
}

impl Drop for MeshWorker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

fn pack(w: u32, h: u32) -> u64 {
    (u64::from(w) << 32) | u64::from(h)
}

fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

/// Offscreen target size for a requested panel size and resolution scale.
pub fn target_size(want: (u32, u32), scale: f32) -> (u32, u32) {
    let f = |v: u32| (((v as f32) * scale).round() as u32).clamp(16, MAX_SIDE);
    (f(want.0), f(want.1))
}

/// Resolution scale policy: drop to 50% once measured fps (after warm-up) is below 30.
pub fn next_scale(current: f32, measured_fps: f32, warm: bool, forced: Option<f32>) -> f32 {
    if let Some(s) = forced {
        return s;
    }
    if warm && current > 0.5 && measured_fps < MIN_FPS {
        0.5
    } else {
        current
    }
}

fn worker(
    spec: ViewSpec,
    shared: Arc<Shared>,
    frx: Receiver<SpectrumFrame>,
    crx: Receiver<Ctl>,
    force_scale: Option<f32>,
) -> Result<(), String> {
    let mut scale = force_scale.unwrap_or(1.0);
    let mut size = target_size(unpack(shared.want.load(Ordering::Relaxed)), scale);
    let mut r = pollster::block_on(Renderer::new_headless(size.0, size.1))
        .map_err(|e| format!("sa-render: {e}"))?;
    r.install_error_collector();
    let mut scene = Scene {
        views: vec![(spec, Rect::FULL)],
        ..Scene::default()
    };
    r.set_scene(scene.clone());
    {
        let mut st = lock(&shared.stats);
        st.scale = scale;
        st.size = size;
        st.adapter = r
            .adapter_info()
            .map(|i| format!("{} ({:?})", i.name, i.backend))
            .unwrap_or_default();
    }
    let period = Duration::from_secs_f32(1.0 / TARGET_FPS);
    let started = Instant::now();
    let mut last = Instant::now();
    let mut window_start = Instant::now();
    let mut window_frames = 0u32;
    let mut seq = 0u64;
    let (mut render_acc, mut read_acc) = (0f32, 0f32);
    while !shared.stop.load(Ordering::Relaxed) {
        let tick = Instant::now();
        for c in crx.try_iter() {
            match c {
                Ctl::Spec(s) => scene.views = vec![(s, Rect::FULL)],
                Ctl::DbRange(lo, hi) => scene.db_range = (lo, hi),
            }
            r.set_scene(scene.clone());
        }
        for f in frx.try_iter() {
            r.push(&f);
        }
        let want = target_size(unpack(shared.want.load(Ordering::Relaxed)), scale);
        if want != size {
            size = want;
            r.resize(size.0, size.1);
        }
        let dt = last.elapsed().as_secs_f32();
        last = Instant::now();
        let t0 = Instant::now();
        r.render(dt).map_err(|e| e.to_string())?;
        let t1 = Instant::now();
        let mut rgba = r.read_rgba().map_err(|e| e.to_string())?;
        rgba_to_bgra(&mut rgba);
        let t2 = Instant::now();
        let errs = r.take_errors();
        if !errs.is_empty() {
            lock(&shared.stats).error = Some(errs.join("; "));
        }
        seq += 1;
        let stale = lock(&shared.latest)
            .replace(MeshImage {
                w: size.0,
                h: size.1,
                bgra: rgba,
                seq,
            })
            .is_some();
        render_acc += (t1 - t0).as_secs_f32() * 1e3;
        read_acc += (t2 - t1).as_secs_f32() * 1e3;
        window_frames += 1;
        {
            let mut st = lock(&shared.stats);
            st.produced += 1;
            st.stale += u64::from(stale);
            st.size = size;
        }
        let win = window_start.elapsed().as_secs_f32();
        if win >= 1.0 {
            let fps = window_frames as f32 / win;
            let warm = started.elapsed() > Duration::from_secs(2);
            let ns = next_scale(scale, fps, warm, force_scale);
            let mut st = lock(&shared.stats);
            st.fps = fps;
            st.render_ms = render_acc / window_frames as f32;
            st.readback_ms = read_acc / window_frames as f32;
            if ns != scale {
                scale = ns;
                st.scale = scale;
            }
            window_start = Instant::now();
            window_frames = 0;
            render_acc = 0.0;
            read_acc = 0.0;
        }
        if let Some(rest) = period.checked_sub(tick.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g01_mesh_size_and_scale_policy() {
        assert_eq!(target_size((1280, 720), 1.0), (1280, 720));
        assert_eq!(target_size((1280, 720), 0.5), (640, 360));
        assert_eq!(target_size((0, 99_999), 1.0), (16, MAX_SIDE));
        assert_eq!(next_scale(1.0, 20.0, false, None), 1.0, "not warm yet");
        assert_eq!(next_scale(1.0, 20.0, true, None), 0.5);
        assert_eq!(next_scale(1.0, 45.0, true, None), 1.0);
        assert_eq!(next_scale(0.5, 10.0, true, None), 0.5);
        assert_eq!(next_scale(1.0, 10.0, true, Some(1.0)), 1.0);
        assert_eq!(unpack(pack(1280, 720)), (1280, 720));
    }

    #[test]
    fn g01_mesh_specs() {
        assert!(
            matches!(mesh_spec("synthwave"), ViewSpec::Mesh3d { palette, .. } if palette == "synthwave")
        );
        assert!(matches!(tunnel_spec(), ViewSpec::Tunnel { .. }));
    }
}
