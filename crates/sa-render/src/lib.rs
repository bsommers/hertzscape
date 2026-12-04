//! sa-render — Hertzscape wgpu renderer (see specs/001-neon-spectrum/plan.md, task T5).
//!
//! Draws [`ViewSpec`] views (neon height-field meshes over a Tron floor, 2D spectrum / scope
//! traces, waterfall, band strip, constellation) into an HDR scene, then bloom (bright pass +
//! dual-kawase) and an ACES composite with scanlines and grain into the output format.
//!
//! * Headless: [`Renderer::new_headless`] + [`Renderer::render`] + [`Renderer::read_rgba`] /
//!   [`Renderer::save_png`] (golden tests, the CLI `analyze --png`, GPUI).
//! * Embedded (Iced `shader` widget, windowed apps that own the device):
//!   [`Renderer::with_device`], then per frame [`Renderer::advance`], [`Renderer::prepare`],
//!   [`Renderer::render_into`] with the host's encoder and target view.
//!
//! Data arrives through [`FrameSink::push`]: each PowerDb / BandsDb frame writes exactly one row
//! into a GPU ring texture (`queue.write_texture`, no copies); the head index and a sub-row scroll
//! phase derived from the source frame interval keep motion smooth between rows.
//!
//! `Tunnel` views are rendered as a `Mesh3d` (ember palette): `mesh_surface.wgsl` has no
//! cylindrical mapping, and shaders are shared with the web viewer.

mod gpu;
mod post;
mod stream;
mod uniforms;
mod views;

pub mod demo;

use gpu::Pipelines;
use post::Targets;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use stream::StreamState;
use views::{MeshGeom, ViewRes};

pub use sa_core::{FrameKind, SpectrumFrame, ViewSpec};
pub use sa_shaders::Theme;
pub use wgpu;

/// Ring texture width cap: wider spectra are max-hold decimated (`sa_dsp::decimate_max`).
pub const MAX_TEXTURE_BINS: usize = 4096;
/// Ring texture height cap (history rows).
pub const MAX_HISTORY: u32 = sa_core::limits::MAX_HISTORY_ROWS as u32;

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("no suitable GPU adapter: {0}")]
    NoAdapter(String),
    #[error("device request failed: {0}")]
    Device(String),
    #[error("readback failed: {0}")]
    Readback(String),
    #[error("operation needs a headless renderer")]
    NotHeadless,
    #[error("png: {0}")]
    Png(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Receives analyzer output.
pub trait FrameSink {
    fn push(&mut self, frame: &SpectrumFrame);
}

/// A view rectangle in normalized scene coordinates: origin top-left, 0..1 on both axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Shrink by `m` (normalized) on every side.
    pub fn inset(self, mx: f32, my: f32) -> Self {
        Self::new(
            self.x + mx,
            self.y + my,
            (self.w - 2.0 * mx).max(0.0),
            (self.h - 2.0 * my).max(0.0),
        )
    }

    /// Pixel viewport `[x, y, w, h]` inside a `size` target, or `None` when empty.
    pub fn to_pixels(self, size: (u32, u32)) -> Option<[u32; 4]> {
        let fin = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        let (sw, sh) = (size.0 as f32, size.1 as f32);
        let x0 = (fin(self.x) * sw).round();
        let y0 = (fin(self.y) * sh).round();
        let x1 = (fin(self.x + self.w.max(0.0)) * sw).round();
        let y1 = (fin(self.y + self.h.max(0.0)) * sh).round();
        let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
        (w > 0 && h > 0).then_some([x0 as u32, y0 as u32, w, h])
    }
}

/// Pixel rectangle of a host render target (for [`Renderer::render_into`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Orbit camera around `target` (world units; the mesh spans x in ±8, z in 0..-24).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Radians around +Y; 0 looks down -Z from the front of the mesh.
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    pub distance: f32,
    pub target: [f32; 3],
    pub fov_y_deg: f32,
    /// Slow sinusoidal orbit drift (disabled by `Scene::deterministic`).
    pub auto_drift: bool,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.26,
            distance: 24.0,
            target: [0.0, 1.0, -11.0],
            fov_y_deg: 50.0,
            auto_drift: true,
        }
    }
}

impl Camera {
    /// Eye position at `time` seconds.
    pub fn eye(&self, time: f32) -> glam::Vec3 {
        let (dy, dp) = if self.auto_drift {
            (0.22 * (time * 0.09).sin(), 0.05 * (time * 0.063).sin())
        } else {
            (0.0, 0.0)
        };
        let fin = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let yaw = fin(self.yaw, 0.0) + dy;
        let pitch = (fin(self.pitch, 0.24) + dp).clamp(-1.45, 1.45);
        let d = fin(self.distance, 17.0).clamp(0.5, 500.0);
        let t = glam::Vec3::from(self.target.map(|v| fin(v, 0.0)));
        t + d * glam::Vec3::new(
            pitch.cos() * yaw.sin(),
            pitch.sin(),
            pitch.cos() * yaw.cos(),
        )
    }
}

/// Everything that is drawn, and how.
#[derive(Clone, Debug)]
pub struct Scene {
    pub views: Vec<(ViewSpec, Rect)>,
    pub theme: Theme,
    /// Bloom strength multiplier on `theme.bloom.intensity` (0 = off).
    pub bloom: f32,
    pub camera: Camera,
    /// Freeze time-based effects (drift, grid pulse, grain seed, sub-row scroll) for goldens.
    pub deterministic: bool,
    /// dB mapped to palette 0..1 and mesh height 0..height_scale.
    pub db_range: (f32, f32),
    pub exposure: f32,
    /// Multiplier on `theme.fog.density`.
    pub fog_scale: f32,
    /// Horizon glow gain behind 3D views.
    pub horizon_glow: f32,
    /// How much of the mesh palette accent is mixed into the fog colour (distance haze).
    pub fog_tint: f32,
    /// Palette of strip views (`ViewSpec::Strip` carries none).
    pub strip_palette: String,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            views: Vec::new(),
            theme: sa_shaders::theme(),
            bloom: 1.0,
            camera: Camera::default(),
            deterministic: false,
            db_range: (-100.0, 0.0),
            exposure: 1.0,
            fog_scale: 1.0,
            horizon_glow: 0.10,
            fog_tint: 0.05,
            strip_palette: "synthwave".into(),
        }
    }
}

struct Headless {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
    period_ns: f32,
    pending: bool,
}

/// Options for [`Renderer::new_headless_with`].
#[derive(Clone, Copy, Debug, Default)]
pub struct HeadlessOptions {
    /// Use the software rasterizer (lavapipe / WARP) for stable goldens.
    pub software: bool,
    /// Request TIMESTAMP_QUERY and record GPU time per [`Renderer::render`].
    pub gpu_timing: bool,
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipes: Pipelines,
    scene: Scene,
    streams: HashMap<u16, StreamState>,
    views: Vec<ViewRes>,
    geoms: HashMap<(u32, u32), Arc<MeshGeom>>,
    targets: Option<Targets>,
    size: (u32, u32),
    post_globals: wgpu::Buffer,
    post_globals_bg: wgpu::BindGroup,
    headless: Option<Headless>,
    time: f32,
    frame: u64,
    errors: Arc<Mutex<Vec<String>>>,
    timer: Option<GpuTimer>,
    adapter_info: Option<wgpu::AdapterInfo>,
}

impl Renderer {
    /// Headless renderer on the default adapter (honours `WGPU_ADAPTER_NAME`, and
    /// `HERTZSCAPE_SOFTWARE=1` forces the software rasterizer).
    pub async fn new_headless(w: u32, h: u32) -> Result<Self, RenderError> {
        let software = ["HERTZSCAPE_SOFTWARE", "Hertzscape_SOFTWARE"]
            .iter()
            .any(|k| std::env::var(k).is_ok_and(|v| v == "1"));
        Self::new_headless_with(
            w,
            h,
            HeadlessOptions {
                software,
                gpu_timing: false,
            },
        )
        .await
    }

    pub async fn new_headless_with(
        w: u32,
        h: u32,
        opts: HeadlessOptions,
    ) -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = if opts.software {
            match instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    force_fallback_adapter: true,
                    ..Default::default()
                })
                .await
            {
                Ok(a) => a,
                Err(_) => instance
                    .enumerate_adapters(wgpu::Backends::all())
                    .into_iter()
                    .find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
                    .ok_or_else(|| RenderError::NoAdapter("no software adapter".into()))?,
            }
        } else {
            wgpu::util::initialize_adapter_from_env_or_default(&instance, None)
                .await
                .map_err(|e| RenderError::NoAdapter(e.to_string()))?
        };
        let timing =
            opts.gpu_timing && adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("hertzscape"),
                required_features: if timing {
                    wgpu::Features::TIMESTAMP_QUERY
                } else {
                    wgpu::Features::empty()
                },
                required_limits: adapter.limits(),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::Device(e.to_string()))?;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut r = Self::with_device(device, queue, format);
        r.adapter_info = Some(adapter.get_info());
        r.install_error_collector();
        if timing {
            r.timer = Some(GpuTimer::new(&r.device, &r.queue));
        }
        r.resize(w, h);
        Ok(r)
    }

    /// Build on a host-owned device (Iced `shader` widget, windowed apps). The final composite
    /// writes `target_format`; non-sRGB formats get the sRGB OETF in the shader.
    pub fn with_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let pipes = Pipelines::new(&device, &queue, target_format);
        let post_globals = Pipelines::uniform_buffer(&device, "post_globals", 128);
        let post_globals_bg = pipes.uniform_group(&device, &pipes.globals_bgl, &post_globals);
        Self {
            device,
            queue,
            pipes,
            scene: Scene::default(),
            streams: HashMap::new(),
            views: Vec::new(),
            geoms: HashMap::new(),
            targets: None,
            size: (0, 0),
            post_globals,
            post_globals_bg,
            headless: None,
            time: 0.0,
            frame: 0,
            errors: Arc::new(Mutex::new(Vec::new())),
            timer: None,
            adapter_info: None,
        }
    }

    /// Route uncaptured wgpu errors (validation, OOM) into [`Renderer::take_errors`].
    /// Called automatically for headless renderers; hosts that own the device decide themselves.
    pub fn install_error_collector(&self) {
        let sink = self.errors.clone();
        self.device
            .on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
                if let Ok(mut v) = sink.lock() {
                    v.push(e.to_string());
                }
            }));
    }

    /// Drain collected wgpu errors.
    pub fn take_errors(&self) -> Vec<String> {
        self.errors
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn adapter_info(&self) -> Option<&wgpu::AdapterInfo> {
        self.adapter_info.as_ref()
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// Current scene size in px (headless output size, or the last `prepare` size).
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Resize the headless output (0 is allowed: rendering is then skipped).
    pub fn resize(&mut self, w: u32, h: u32) {
        let format = self.pipes.target_format;
        let texture = gpu::texture(
            &self.device,
            "headless_output",
            w,
            h,
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        self.headless = Some(Headless {
            view: texture.create_view(&Default::default()),
            texture,
        });
        self.size = (w, h);
    }

    /// Replace the scene. GPU resources of views are rebuilt; stream history is kept.
    pub fn set_scene(&mut self, scene: Scene) {
        for s in self.streams.values_mut() {
            s.power.wanted.clear();
            s.bands.wanted.clear();
        }
        for (spec, _) in &scene.views {
            let s = self.streams.entry(views::stream_of(spec)).or_default();
            if let Some(rows) = views::power_rows(spec) {
                s.power.want(rows);
            }
            if let ViewSpec::Strip { seconds, .. } = spec {
                s.bands.want(views::strip_rows(*seconds));
            }
        }
        for s in self.streams.values_mut() {
            s.power.retain_wanted();
            s.bands.retain_wanted();
        }
        self.views = scene
            .views
            .iter()
            .map(|(spec, rect)| ViewRes::new(&self.device, &self.pipes, spec.clone(), *rect))
            .collect();
        self.scene = scene;
    }

    /// Feed one analyzer frame (PowerDb/BandsDb rows go straight to the GPU rings).
    pub fn push(&mut self, frame: &SpectrumFrame) {
        let range = self.scene.db_range;
        self.streams.entry(frame.stream_id).or_default().push(
            &self.device,
            &self.queue,
            frame,
            range,
        );
    }

    /// Advance animation time by `dt_s` seconds (wall clock of the host).
    pub fn advance(&mut self, dt_s: f32) {
        let dt = if dt_s.is_finite() {
            dt_s.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.frame += 1;
        if !self.scene.deterministic {
            self.time += dt;
        }
        for s in self.streams.values_mut() {
            s.advance(dt);
        }
    }

    fn shader_time(&self) -> f32 {
        if self.scene.deterministic {
            0.0
        } else {
            self.time
        }
    }

    /// Upload per-frame uniforms and (re)size scene targets for a `scene_size` px scene.
    pub fn prepare(&mut self, queue: &wgpu::Queue, scene_size: (u32, u32)) {
        self.size = scene_size;
        if scene_size.0 == 0 || scene_size.1 == 0 {
            return;
        }
        if self.targets.as_ref().is_none_or(|t| t.size != scene_size) {
            self.targets = Some(Targets::new(&self.device, &self.pipes, scene_size));
        }
        let time = self.shader_time();
        let theme = &self.scene.theme;
        let post = uniforms::Globals {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0; 4],
            fog_color: [0.0; 3],
            fog_density: 0.0,
            resolution: [scene_size.0 as f32, scene_size.1 as f32],
            time,
            glow: 1.0,
            energy: 0.0,
            exposure: self.scene.exposure,
            uv_flip: 1.0,
            _pad0: 0.0,
        };
        queue.write_buffer(&self.post_globals, 0, bytemuck::bytes_of(&post));
        let bloom = if self.scene.bloom.is_finite() {
            self.scene.bloom.max(0.0)
        } else {
            1.0
        };
        let base = uniforms::BloomParams {
            texel: [0.0; 2],
            threshold: theme.bloom.threshold as f32,
            knee: 0.25,
            intensity: theme.bloom.intensity as f32 * bloom,
            radius: theme.bloom.radius as f32,
            scanline: theme.scanline.opacity as f32,
            grain: theme.scanline.grain as f32,
            aberration: 1.2,
            vignette: 0.22,
            encode_srgb: if self.pipes.target_format.is_srgb() {
                0.0
            } else {
                1.0
            },
            _pad0: 0.0,
        };
        if let Some(t) = &self.targets {
            // The up chain sums every level, so normalise by the level count.
            let base = uniforms::BloomParams {
                intensity: base.intensity / (t.levels.len().max(1) as f32).sqrt(),
                ..base
            };
            t.write_params(queue, base);
        }
        for v in &mut self.views {
            v.prepare(
                &self.device,
                queue,
                &self.pipes,
                &self.scene,
                &self.streams,
                &mut self.geoms,
                scene_size,
                time,
            );
        }
    }

    /// Encode the whole frame into `target` (format = `target_format`) within `viewport`.
    /// Call [`Renderer::prepare`] first in the same frame.
    pub fn render_into(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        viewport: Viewport,
    ) {
        let Some(targets) = &self.targets else { return };
        if viewport.width == 0 || viewport.height == 0 || self.size.0 == 0 || self.size.1 == 0 {
            return;
        }
        for v in &mut self.views {
            v.encode_accum(encoder, &self.pipes);
        }
        let ts = |idx: u32, begin: bool| {
            self.timer
                .as_ref()
                .map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: &t.set,
                    beginning_of_pass_write_index: begin.then_some(idx),
                    end_of_pass_write_index: (!begin).then_some(idx),
                })
        };
        let bg = sa_shaders::hex_to_linear(&self.scene.theme.background).unwrap_or([0.0; 3]);
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.hdr_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(bg[0]),
                            g: f64::from(bg[1]),
                            b: f64::from(bg[2]),
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: ts(0, true),
                occlusion_query_set: None,
            });
            for v in &self.views {
                v.draw(&mut rp, &self.pipes);
            }
        }
        targets.encode_bloom(encoder, &self.pipes, &self.post_globals_bg);
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: ts(1, false),
                occlusion_query_set: None,
            });
            rp.set_viewport(
                viewport.x as f32,
                viewport.y as f32,
                viewport.width as f32,
                viewport.height as f32,
                0.0,
                1.0,
            );
            rp.set_pipeline(&self.pipes.composite);
            rp.set_bind_group(0, &self.post_globals_bg, &[]);
            rp.set_bind_group(1, &targets.composite.1, &[]);
            rp.set_vertex_buffer(0, self.pipes.tri_full.slice(..));
            rp.draw(0..3, 0..1);
        }
        if let Some(t) = &mut self.timer {
            encoder.resolve_query_set(&t.set, 0..2, &t.resolve, 0);
            encoder.copy_buffer_to_buffer(&t.resolve, 0, &t.read, 0, 16);
            t.pending = true;
        }
    }

    /// Headless: advance by `dt_s`, prepare, encode and submit one frame.
    pub fn render(&mut self, dt_s: f32) -> Result<(), RenderError> {
        self.advance(dt_s);
        let Some(h) = &self.headless else {
            return Err(RenderError::NotHeadless);
        };
        let view = h.view.clone();
        let size = self.size;
        if size.0 == 0 || size.1 == 0 {
            return Ok(());
        }
        let queue = self.queue.clone();
        self.prepare(&queue, size);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        self.render_into(
            &mut enc,
            &view,
            Viewport {
                x: 0,
                y: 0,
                width: size.0,
                height: size.1,
            },
        );
        self.queue.submit([enc.finish()]);
        Ok(())
    }

    /// Block until submitted GPU work is done.
    pub fn wait_idle(&self) -> Result<(), RenderError> {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map(|_| ())
            .map_err(|e| RenderError::Readback(e.to_string()))
    }

    /// GPU time of the last [`Renderer::render`] in ms (timestamp queries), if enabled.
    pub fn last_gpu_time_ms(&mut self) -> Option<f64> {
        let t = self.timer.as_mut()?;
        if !t.pending {
            return None;
        }
        t.pending = false;
        let slice = t.read.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let ms = {
            let data = slice.get_mapped_range();
            let ts: &[u64] = bytemuck::cast_slice(&data[..16]);
            ts[1].saturating_sub(ts[0]) as f64 * f64::from(t.period_ns) / 1e6
        };
        t.read.unmap();
        Some(ms)
    }

    /// Read the headless output as tightly packed RGBA8 (sRGB), row 0 at the top.
    pub fn read_rgba(&mut self) -> Result<Vec<u8>, RenderError> {
        let h = self.headless.as_ref().ok_or(RenderError::NotHeadless)?;
        let (w, hgt) = self.size;
        if w == 0 || hgt == 0 {
            return Ok(Vec::new());
        }
        let unpadded = w * 4;
        let padded = unpadded.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded) * u64::from(hgt),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            h.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(hgt),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: hgt,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buf.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.wait_idle()?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut out = Vec::with_capacity((unpadded * hgt) as usize);
        {
            let data = buf.slice(..).get_mapped_range();
            for row in data.chunks(padded as usize) {
                out.extend_from_slice(&row[..unpadded as usize]);
            }
        }
        buf.unmap();
        Ok(out)
    }

    /// Write the headless output as an RGBA8 PNG.
    pub fn save_png(&mut self, path: impl AsRef<std::path::Path>) -> Result<(), RenderError> {
        let rgba = self.read_rgba()?;
        write_png(path.as_ref(), self.size.0, self.size.1, &rgba)
    }
}

impl FrameSink for Renderer {
    fn push(&mut self, frame: &SpectrumFrame) {
        Renderer::push(self, frame);
    }
}

impl GpuTimer {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buf = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("timestamps"),
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("frame_timestamps"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolve: buf(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buf(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            period_ns: queue.get_timestamp_period(),
            pending: false,
        }
    }
}

/// Encode tightly packed RGBA8 as PNG.
pub fn write_png(path: &std::path::Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), RenderError> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc
        .write_header()
        .map_err(|e| RenderError::Png(e.to_string()))?;
    wr.write_image_data(rgba)
        .map_err(|e| RenderError::Png(e.to_string()))?;
    wr.finish().map_err(|e| RenderError::Png(e.to_string()))
}

/// Decode a PNG into (width, height, RGBA8).
pub fn read_png(path: &std::path::Path) -> Result<(u32, u32, Vec<u8>), RenderError> {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    let mut reader = dec
        .read_info()
        .map_err(|e| RenderError::Png(e.to_string()))?;
    let mut buf = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| RenderError::Png("image too large".into()))?
    ];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| RenderError::Png(e.to_string()))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => (0..buf.len() / 3)
            .flat_map(|i| [buf[3 * i], buf[3 * i + 1], buf[3 * i + 2], 255])
            .collect(),
        other => {
            return Err(RenderError::Png(format!(
                "unsupported color type {other:?}"
            )));
        }
    };
    Ok((info.width, info.height, rgba))
}
