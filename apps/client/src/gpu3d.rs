//! 3D views (Mesh3d, Tunnel) drawn by sa-render inside an iced `shader` widget. sa-render shares
//! iced's wgpu device/queue (both on wgpu 27), so frames go straight to GPU ring textures with no
//! image copies. One `sa_render::Renderer` per pane, created lazily in `prepare`.

use crate::model::ViewKind;
use iced::widget::shader::{self, Pipeline, Viewport as IcedViewport};
use iced::{Rectangle, mouse};
use sa_core::{SpectrumFrame, ViewSpec};
use sa_render::wgpu;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Frames queued per pane between two redraws (older ones are dropped: the ring only needs
/// the recent rows).
const FEED_CAP: usize = 512;

/// Frames waiting for a pane's renderer. Filled by the app, drained in `prepare`.
#[derive(Debug, Default)]
pub struct Feed {
    pending: Mutex<Vec<Arc<SpectrumFrame>>>,
}

impl Feed {
    pub fn push(&self, f: Arc<SpectrumFrame>) {
        if let Ok(mut v) = self.pending.lock() {
            if v.len() >= FEED_CAP {
                v.remove(0);
            }
            v.push(f);
        }
    }

    pub fn drain(&self) -> Vec<Arc<SpectrumFrame>> {
        self.pending
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.pending.lock().map(|v| v.len()).unwrap_or(0)
    }
}

/// The shader-widget program for one 3D pane.
pub struct View3d {
    pub pane_id: u64,
    pub spec: ViewSpec,
    pub feed: Arc<Feed>,
    pub db_range: (f32, f32),
}

impl View3d {
    pub fn new(
        pane_id: u64,
        kind: ViewKind,
        stream_id: u16,
        palette: &str,
        feed: Arc<Feed>,
    ) -> Self {
        Self {
            pane_id,
            spec: kind.spec(stream_id, palette),
            feed,
            db_range: (-110.0, 0.0),
        }
    }
}

impl<Message> shader::Program<Message> for View3d {
    type State = ();
    type Primitive = Prim;

    fn draw(&self, _state: &(), _cursor: mouse::Cursor, _bounds: Rectangle) -> Prim {
        Prim {
            pane_id: self.pane_id,
            spec: self.spec.clone(),
            feed: self.feed.clone(),
            db_range: self.db_range,
        }
    }
}

#[derive(Debug)]
pub struct Prim {
    pane_id: u64,
    spec: ViewSpec,
    feed: Arc<Feed>,
    db_range: (f32, f32),
}

struct Slot {
    renderer: Mutex<sa_render::Renderer>,
    spec: ViewSpec,
    db_range: (f32, f32),
    last: Instant,
    viewport: sa_render::Viewport,
    used: bool,
}

/// Shared by all 3D primitives: the iced target format and one renderer per pane.
pub struct Pipe {
    format: wgpu::TextureFormat,
    slots: HashMap<u64, Slot>,
}

impl Pipeline for Pipe {
    fn new(_device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self {
            format,
            slots: HashMap::new(),
        }
    }

    /// Drop renderers of panes that were not drawn this frame (closed panes).
    fn trim(&mut self) {
        self.slots.retain(|_, s| std::mem::take(&mut s.used));
    }
}

fn scene_for(spec: &ViewSpec, db_range: (f32, f32)) -> sa_render::Scene {
    sa_render::Scene {
        views: vec![(spec.clone(), sa_render::Rect::FULL)],
        db_range,
        ..sa_render::Scene::default()
    }
}

/// Physical-pixel viewport of `bounds`, clamped to the target (wgpu rejects viewports that
/// leave the render target).
pub fn pixel_viewport(bounds: &Rectangle, scale: f32, target: (u32, u32)) -> sa_render::Viewport {
    let x0 = (bounds.x * scale).round().clamp(0.0, target.0 as f32);
    let y0 = (bounds.y * scale).round().clamp(0.0, target.1 as f32);
    let x1 = ((bounds.x + bounds.width) * scale)
        .round()
        .clamp(x0, target.0 as f32);
    let y1 = ((bounds.y + bounds.height) * scale)
        .round()
        .clamp(y0, target.1 as f32);
    sa_render::Viewport {
        x: x0 as u32,
        y: y0 as u32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    }
}

impl shader::Primitive for Prim {
    type Pipeline = Pipe;

    fn prepare(
        &self,
        pipe: &mut Pipe,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &IcedViewport,
    ) {
        let format = pipe.format;
        let slot = pipe.slots.entry(self.pane_id).or_insert_with(|| {
            let mut r = sa_render::Renderer::with_device(device.clone(), queue.clone(), format);
            r.set_scene(scene_for(&self.spec, self.db_range));
            Slot {
                renderer: Mutex::new(r),
                spec: self.spec.clone(),
                db_range: self.db_range,
                last: Instant::now(),
                viewport: sa_render::Viewport {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                used: true,
            }
        });
        slot.used = true;
        let Ok(r) = slot.renderer.get_mut() else {
            return;
        };
        if slot.spec != self.spec || slot.db_range != self.db_range {
            r.set_scene(scene_for(&self.spec, self.db_range));
            slot.spec = self.spec.clone();
            slot.db_range = self.db_range;
        }
        for f in self.feed.drain() {
            r.push(&f);
        }
        let now = Instant::now();
        r.advance(now.duration_since(slot.last).as_secs_f32());
        slot.last = now;
        let phys = viewport.physical_size();
        let vp = pixel_viewport(bounds, viewport.scale_factor(), (phys.width, phys.height));
        slot.viewport = vp;
        r.prepare(queue, (vp.width, vp.height));
    }

    fn render(
        &self,
        pipe: &Pipe,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        _clip_bounds: &Rectangle<u32>,
    ) {
        let Some(slot) = pipe.slots.get(&self.pane_id) else {
            return;
        };
        if slot.viewport.width == 0 || slot.viewport.height == 0 {
            return;
        }
        if let Ok(mut r) = slot.renderer.lock() {
            r.render_into(encoder, target, slot.viewport);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c01_feed_caps_and_drains() {
        let feed = Feed::default();
        let f = Arc::new(SpectrumFrame {
            seq: 0,
            t_ns: 0,
            stream_id: 0,
            kind: sa_core::FrameKind::PowerDb,
            f_start_hz: 0.0,
            f_step_hz: 1.0,
            data: vec![0.0],
            complex_source: false,
            fftshifted: false,
            band_edges_hz: None,
            overload: false,
        });
        for _ in 0..FEED_CAP + 10 {
            feed.push(f.clone());
        }
        assert_eq!(feed.len(), FEED_CAP);
        assert_eq!(feed.drain().len(), FEED_CAP);
        assert_eq!(feed.len(), 0);
    }

    #[test]
    fn c01_pixel_viewport_scales_and_clamps() {
        let b = Rectangle {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 50.0,
        };
        let v = pixel_viewport(&b, 2.0, (1000, 1000));
        assert_eq!((v.x, v.y, v.width, v.height), (20, 40, 200, 100));
        let v = pixel_viewport(&b, 2.0, (100, 60));
        assert_eq!((v.x, v.y, v.width, v.height), (20, 40, 80, 20));
        let v = pixel_viewport(&b, 1.0, (5, 5));
        assert_eq!((v.width, v.height), (0, 0));
    }
}
