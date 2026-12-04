//! Per-view GPU resources, per-frame uniform updates, and draw encoding.

use crate::gpu::{HDR_FORMAT, Pipelines, texture};
use crate::stream::StreamState;
use crate::uniforms::*;
use crate::{Rect, Scene};
use glam::{Mat4, Vec3, Vec4};
use sa_core::ViewSpec;
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// World size of a height-field mesh: x across bins, z toward the horizon.
pub(crate) const MESH_WIDTH: f32 = 16.0;
pub(crate) const MESH_DEPTH: f32 = 24.0;
const MAX_MESH_COLS: u32 = 2048;
const MAX_MESH_ROWS: u32 = 512;
/// Data-space margin of 2D views inside their viewport (NDC).
const RECT_2D: [f32; 4] = [-0.97, -0.94, 0.97, 0.94];

pub(crate) struct MeshGeom {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

impl MeshGeom {
    fn new(device: &wgpu::Device, cols: u32, rows: u32) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(2));
        let mut verts = Vec::with_capacity((cols * rows) as usize);
        for r in 0..rows {
            for c in 0..cols {
                verts.push([c as f32 / (cols - 1) as f32, r as f32 / (rows - 1) as f32]);
            }
        }
        // Front rows first so depth-tested hills hide the lines behind them.
        let mut idx = Vec::with_capacity(((cols - 1) * (rows - 1) * 6) as usize);
        for r in 0..rows - 1 {
            for c in 0..cols - 1 {
                let i = r * cols + c;
                idx.extend_from_slice(&[i, i + 1, i + cols, i + 1, i + cols + 1, i + cols]);
            }
        }
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh_grid_uv"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh_grid_idx"),
            contents: bytemuck::cast_slice(&idx),
            usage: wgpu::BufferUsages::INDEX,
        });
        Self {
            vertices,
            indices,
            index_count: idx.len() as u32,
        }
    }
}

/// A set of polylines drawn with trace.wgsl sharing one TraceParams.
pub(crate) struct TraceLayer {
    params: wgpu::Buffer,
    bg: wgpu::BindGroup,
    points: wgpu::Buffer,
    cap: usize,
    lines: Vec<(u32, u32)>,
}

impl TraceLayer {
    fn new(device: &wgpu::Device, p: &Pipelines) -> Self {
        let params = Pipelines::uniform_buffer(device, "trace_params", 48);
        let bg = p.uniform_group(device, &p.uniform_bgl, &params);
        let cap = 64;
        Self {
            params,
            bg,
            points: point_buffer(device, cap * 8),
            cap,
            lines: Vec::new(),
        }
    }

    fn set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lines: &[Vec<[f32; 2]>],
        params: TraceParams,
    ) {
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        let total: usize = lines.iter().map(Vec::len).sum();
        if total > self.cap {
            self.cap = total.next_power_of_two();
            self.points = point_buffer(device, self.cap * 8);
        }
        let mut flat: Vec<[f32; 2]> = Vec::with_capacity(total);
        self.lines.clear();
        for l in lines {
            if l.len() >= 2 {
                self.lines.push((flat.len() as u32, l.len() as u32));
                flat.extend_from_slice(l);
            }
        }
        if !flat.is_empty() {
            queue.write_buffer(&self.points, 0, bytemuck::cast_slice(&flat));
        }
    }

    fn draw(&self, rp: &mut wgpu::RenderPass<'_>, p: &Pipelines) {
        if self.lines.is_empty() {
            return;
        }
        rp.set_pipeline(&p.trace);
        rp.set_bind_group(1, &self.bg, &[]);
        rp.set_vertex_buffer(0, p.trace_corners.slice(..));
        for &(start, count) in &self.lines {
            let a = start as u64 * 8;
            let b = (start + count) as u64 * 8;
            rp.set_vertex_buffer(1, self.points.slice(a..b - 8));
            rp.set_vertex_buffer(2, self.points.slice(a + 8..b));
            rp.draw(0..6, 0..count - 1);
        }
    }
}

fn point_buffer(device: &wgpu::Device, bytes: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("trace_points"),
        size: bytes.max(16) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

struct MeshRes {
    sky: (wgpu::Buffer, wgpu::BindGroup),
    grid: (wgpu::Buffer, wgpu::BindGroup),
    mesh: wgpu::Buffer,
    refl: wgpu::Buffer,
    draw: Option<(Arc<MeshGeom>, wgpu::BindGroup, wgpu::BindGroup)>,
}

struct RingRes {
    params: wgpu::Buffer,
    bg: Option<wgpu::BindGroup>,
}

struct Accum {
    view: wgpu::TextureView,
    size: (u32, u32),
    blit_bg: wgpu::BindGroup,
    fresh: bool,
}

struct ConstRes {
    params: wgpu::Buffer,
    bg: wgpu::BindGroup,
    inst: wgpu::Buffer,
    cap: usize,
    n: u32,
    accum: Option<Accum>,
}

enum Kind {
    Mesh(MeshRes),
    Ring(RingRes),
    Traces,
    Constellation(ConstRes),
}

pub(crate) struct ViewRes {
    pub spec: ViewSpec,
    pub rect: Rect,
    globals: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    /// Pixel viewport for this frame; `None` = zero-size, skipped.
    vp: Option<[u32; 4]>,
    kind: Kind,
    /// Graticule/frame, then data traces (peak hold, live).
    layers: Vec<TraceLayer>,
}

pub(crate) fn stream_of(spec: &ViewSpec) -> u16 {
    match spec {
        ViewSpec::Mesh3d { stream_id, .. }
        | ViewSpec::Spectrum2d { stream_id, .. }
        | ViewSpec::Waterfall { stream_id, .. }
        | ViewSpec::Strip { stream_id, .. }
        | ViewSpec::Scope { stream_id, .. }
        | ViewSpec::Constellation { stream_id, .. }
        | ViewSpec::Tunnel { stream_id, .. } => *stream_id,
    }
}

/// Rows of the BandsDb ring for a strip of `seconds` (assumes ~60 frames/s).
pub(crate) fn strip_rows(seconds: f32) -> u32 {
    let s = if seconds.is_finite() { seconds } else { 4.0 };
    ((s * 60.0).round() as i64).clamp(2, crate::MAX_HISTORY as i64) as u32
}

/// History rows used by ring-backed views; `None` for views without a PowerDb ring.
pub(crate) fn power_rows(spec: &ViewSpec) -> Option<u32> {
    match spec {
        ViewSpec::Mesh3d { history, .. }
        | ViewSpec::Waterfall { history, .. }
        | ViewSpec::Tunnel { history, .. } => {
            Some(u32::from(*history).clamp(1, crate::MAX_HISTORY))
        }
        _ => None,
    }
}

fn linear(hex: &str, fallback: [f32; 3]) -> [f32; 3] {
    sa_shaders::hex_to_linear(hex).unwrap_or(fallback)
}

fn accent(scene: &Scene, name: &str, fallback: [f32; 3]) -> [f32; 3] {
    scene
        .theme
        .accents
        .get(name)
        .map(|h| linear(h, fallback))
        .unwrap_or(fallback)
}

fn rgba(c: [f32; 3], a: f32) -> [f32; 4] {
    [c[0], c[1], c[2], a]
}

fn mat(m: Mat4) -> [[f32; 4]; 4] {
    m.to_cols_array_2d()
}

impl ViewRes {
    pub fn new(device: &wgpu::Device, p: &Pipelines, spec: ViewSpec, rect: Rect) -> Self {
        let globals = Pipelines::uniform_buffer(device, "view_globals", 128);
        let globals_bg = p.uniform_group(device, &p.globals_bgl, &globals);
        let ub = |label, size| Pipelines::uniform_buffer(device, label, size);
        let (kind, n_layers) = match &spec {
            ViewSpec::Mesh3d { .. } | ViewSpec::Tunnel { .. } => {
                let sky = ub("sky_params", 64);
                let sky_bg = p.uniform_group(device, &p.uniform_bgl, &sky);
                let grid = ub("grid_params", 80);
                let grid_bg = p.uniform_group(device, &p.uniform_bgl, &grid);
                (
                    Kind::Mesh(MeshRes {
                        sky: (sky, sky_bg),
                        grid: (grid, grid_bg),
                        mesh: ub("mesh_params", 128),
                        refl: ub("mesh_reflect_params", 128),
                        draw: None,
                    }),
                    0,
                )
            }
            ViewSpec::Waterfall { .. } => (
                Kind::Ring(RingRes {
                    params: ub("waterfall_params", 48),
                    bg: None,
                }),
                1,
            ),
            ViewSpec::Strip { .. } => (
                Kind::Ring(RingRes {
                    params: ub("strip_params", 64),
                    bg: None,
                }),
                1,
            ),
            ViewSpec::Spectrum2d { .. } | ViewSpec::Scope { .. } => (Kind::Traces, 3),
            ViewSpec::Constellation { .. } => {
                let params = ub("point_params", 48);
                let bg = p.uniform_group(device, &p.uniform_bgl, &params);
                let cap = 256;
                (
                    Kind::Constellation(ConstRes {
                        params,
                        bg,
                        inst: inst_buffer(device, cap),
                        cap,
                        n: 0,
                        accum: None,
                    }),
                    1,
                )
            }
        };
        Self {
            spec,
            rect,
            globals,
            globals_bg,
            vp: None,
            kind,
            layers: (0..n_layers).map(|_| TraceLayer::new(device, p)).collect(),
        }
    }

    /// Per-frame uniform and instance updates.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        p: &Pipelines,
        scene: &Scene,
        streams: &HashMap<u16, StreamState>,
        geoms: &mut HashMap<(u32, u32), Arc<MeshGeom>>,
        size: (u32, u32),
        time: f32,
    ) {
        self.vp = self.rect.to_pixels(size);
        let Some(vp) = self.vp else { return };
        let (w, h) = (vp[2] as f32, vp[3] as f32);
        let stream = streams.get(&stream_of(&self.spec));
        let (db_min, db_max) = scene.db_range;
        let det = scene.deterministic;
        let fog = linear(&scene.theme.fog.color, [0.0, 0.004, 0.01]);
        let glow = scene.theme.grid.glow as f32;
        let energy = stream.map_or(0.0, |s| s.energy);
        let cyan = accent(scene, "cyan", [0.0, 0.75, 1.0]);
        let magenta = accent(scene, "magenta", [1.0, 0.03, 0.45]);
        let amber = accent(scene, "amber", [1.0, 0.43, 0.0]);
        let minor = linear(&scene.theme.grid.minor, [0.003, 0.11, 0.19]);
        let major = linear(&scene.theme.grid.major, [0.009, 0.75, 1.0]);
        // Floor lines, fog and horizon glow take the accent matching a mesh's palette.
        let tint = match &self.spec {
            ViewSpec::Mesh3d { palette, .. } if palette == "synthwave" => magenta,
            ViewSpec::Mesh3d { palette, .. } if palette == "tron-ember" => amber,
            ViewSpec::Tunnel { .. } => amber,
            _ => major,
        };
        let fog_tinted = [
            fog[0] + tint[0] * scene.fog_tint,
            fog[1] + tint[1] * scene.fog_tint,
            fog[2] + tint[2] * scene.fog_tint,
        ];

        // 3D camera for mesh views; identity for 2D views.
        let aspect = w / h.max(1.0);
        let (view_proj, eye) = match self.kind {
            Kind::Mesh(_) => {
                let eye = scene.camera.eye(time);
                let target = Vec3::from(scene.camera.target);
                let view = glam::camera::rh::view::look_at_mat4(eye, target, Vec3::Y);
                let proj = glam::camera::rh::proj::directx::perspective(
                    scene.camera.fov_y_deg.clamp(10.0, 120.0).to_radians(),
                    aspect,
                    0.1,
                    800.0,
                );
                (proj * view, eye)
            }
            _ => (Mat4::IDENTITY, Vec3::ZERO),
        };
        let globals = Globals {
            view_proj: mat(view_proj),
            camera_pos: [eye.x, eye.y, eye.z, 1.0],
            fog_color: fog_tinted,
            fog_density: scene.theme.fog.density as f32 * scene.fog_scale,
            resolution: [w, h],
            time,
            glow,
            energy,
            exposure: scene.exposure,
            uv_flip: 1.0,
            _pad0: 0.0,
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let norm = |db: f32| ((db - db_min) / (db_max - db_min).max(1e-3)).clamp(0.0, 1.0);
        let frame_params = |color: [f32; 3], k: f32, rect: [f32; 4]| TraceParams {
            rect,
            color: rgba(color, k),
            width_px: 1.0,
            glow_px: 0.0,
            core_white: 0.0,
            _pad0: 0.0,
        };
        let border = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]];
        let full = [-1.0, -1.0, 1.0, 1.0];
        let border_rect = [-1.0 + 1.0 / w, -1.0 + 1.0 / h, 1.0 - 1.0 / w, 1.0 - 1.0 / h];

        match (&self.spec, &mut self.kind) {
            (spec @ (ViewSpec::Mesh3d { .. } | ViewSpec::Tunnel { .. }), Kind::Mesh(m)) => {
                let (rows, height_scale, palette, wire_density) = match spec {
                    ViewSpec::Mesh3d {
                        history,
                        height_scale,
                        palette,
                        wire_density,
                        ..
                    } => (*history, *height_scale, palette.as_str(), *wire_density),
                    ViewSpec::Tunnel { history, .. } => (*history, 4.0, "tron-ember", 1.0),
                    _ => unreachable!(),
                };
                let rows = u32::from(rows).clamp(1, crate::MAX_HISTORY);
                let height_scale = if height_scale.is_finite() {
                    height_scale.clamp(0.0, 100.0)
                } else {
                    4.0
                };
                let wire_density = if wire_density.is_finite() {
                    wire_density.clamp(0.05, 8.0)
                } else {
                    1.0
                };
                // Sky: dark zenith fading into a glow band at the projected horizon.
                let far = view_proj * Vec4::new(eye.x, 0.0, eye.z - 1.0e4, 1.0);
                let horizon_y = if far.w > 0.0 { far.y / far.w } else { -1.0 };
                let bg = linear(&scene.theme.background, [0.0, 0.001, 0.003]);
                let sky = SkyParams {
                    top: rgba(bg, 1.0),
                    fog: rgba(fog_tinted, 1.0),
                    horizon: rgba(tint, 1.0),
                    shape: [horizon_y, 0.9, scene.horizon_glow, 0.0],
                };
                queue.write_buffer(&m.sky.0, 0, bytemuck::bytes_of(&sky));
                let floor = linear(&scene.theme.grid.floor, [0.004, 0.045, 0.1]);
                let grid = GridParams {
                    floor_color: rgba(floor, 0.04),
                    major_color: rgba(tint, 0.9),
                    minor_color: rgba(tint, 0.18),
                    major_spacing: MESH_WIDTH / 8.0,
                    minor_spacing: MESH_WIDTH / 32.0,
                    line_width: 1.1,
                    extent: 3000.0,
                    floor_y: -0.01,
                    pulse_speed: 6.0,
                    pulse_gain: 0.6,
                    halo_px: 5.0,
                };
                queue.write_buffer(&m.grid.0, 0, bytemuck::bytes_of(&grid));

                m.draw = None;
                if let Some(ring) = stream.and_then(|s| s.power.get(rows)) {
                    let s = stream.expect("ring implies stream");
                    let cols = ring.width.clamp(2, MAX_MESH_COLS);
                    let grows = ring.rows.clamp(2, MAX_MESH_ROWS);
                    let geom = geoms
                        .entry((cols, grows))
                        .or_insert_with(|| Arc::new(MeshGeom::new(device, cols, grows)))
                        .clone();
                    let model = Mat4::from_cols(
                        Vec4::new(MESH_WIDTH, 0.0, 0.0, 0.0),
                        Vec4::new(0.0, 1.0, 0.0, 0.0),
                        Vec4::new(0.0, 0.0, -MESH_DEPTH, 0.0),
                        Vec4::new(-MESH_WIDTH * 0.5, 0.0, 0.0, 1.0),
                    );
                    let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
                    let wire = [
                        (40.0 * wire_density).clamp(1.0, ring.width.max(1) as f32),
                        (ring.rows as f32 * 0.25 * wire_density)
                            .clamp(1.0, ring.rows.max(1) as f32),
                    ];
                    let params = MeshParams {
                        model: mat(model),
                        db_min,
                        db_max,
                        height_scale,
                        scroll_frac: s.scroll_frac(det),
                        head: ring.head,
                        rows: ring.rows,
                        bins: ring.width,
                        palette_v: p.palette_v(palette),
                        wire_cells: wire,
                        line_width: 1.25,
                        fill_alpha: 0.16,
                        line_gain: 2.4,
                        halo_px: 3.0,
                        _pad0: 0.0,
                        _pad1: 0.0,
                    };
                    let refl = MeshParams {
                        model: mat(flip * model),
                        fill_alpha: 0.03,
                        line_gain: 0.35,
                        halo_px: 2.0,
                        ..params
                    };
                    queue.write_buffer(&m.mesh, 0, bytemuck::bytes_of(&params));
                    queue.write_buffer(&m.refl, 0, bytemuck::bytes_of(&refl));
                    let bg_main = p.ring_group(device, &m.mesh, &ring.view);
                    let bg_refl = p.ring_group(device, &m.refl, &ring.view);
                    m.draw = Some((geom, bg_main, bg_refl));
                }
            }
            (
                ViewSpec::Waterfall {
                    history, palette, ..
                },
                Kind::Ring(r),
            ) => {
                r.bg = None;
                let rows = u32::from(*history).clamp(1, crate::MAX_HISTORY);
                if let (Some(s), Some(ring)) = (stream, stream.and_then(|s| s.power.get(rows))) {
                    let params = WaterfallParams {
                        rect: full,
                        db_min,
                        db_max,
                        scroll_frac: s.scroll_frac(det),
                        palette_v: p.palette_v(palette),
                        head: ring.head,
                        rows: ring.rows,
                        bins: ring.width,
                        gain: 1.0,
                    };
                    queue.write_buffer(&r.params, 0, bytemuck::bytes_of(&params));
                    r.bg = Some(p.ring_group(device, &r.params, &ring.view));
                }
                self.layers[0].set(
                    device,
                    queue,
                    &[border],
                    frame_params(major, 0.35, border_rect),
                );
            }
            (ViewSpec::Strip { seconds, .. }, Kind::Ring(r)) => {
                r.bg = None;
                let rows = strip_rows(*seconds);
                if let (Some(s), Some(ring)) = (stream, stream.and_then(|s| s.bands.get(rows))) {
                    let params = StripParams {
                        rect: full,
                        db_min,
                        db_max,
                        scroll_frac: s.band_scroll_frac(det),
                        palette_v: p.palette_v(&scene.strip_palette),
                        head: ring.head,
                        rows: ring.rows,
                        bands: ring.width,
                        gap: 0.22,
                        line_width: 1.4,
                        edge_gain: 2.0,
                        fill_gain: 0.45,
                        halo_px: 3.0,
                    };
                    queue.write_buffer(&r.params, 0, bytemuck::bytes_of(&params));
                    r.bg = Some(p.ring_group(device, &r.params, &ring.view));
                }
                self.layers[0].set(
                    device,
                    queue,
                    &[border],
                    frame_params(major, 0.35, border_rect),
                );
            }
            (ViewSpec::Spectrum2d { peak_hold, .. }, Kind::Traces) => {
                let mut grat = vec![border.clone()];
                let step = if db_max - db_min > 60.0 { 20.0 } else { 10.0 };
                let mut db = (db_min / step).ceil() * step;
                while db < db_max {
                    let y = norm(db);
                    grat.push(vec![[0.0, y], [1.0, y]]);
                    db += step;
                }
                for k in 1..10 {
                    let x = k as f32 / 10.0;
                    grat.push(vec![[x, 0.0], [x, 1.0]]);
                }
                self.layers[0].set(device, queue, &grat, frame_params(minor, 0.6, RECT_2D));
                let max_pts = (vp[2] as usize * 2).max(2);
                let poly = |v: &[f32]| -> Vec<[f32; 2]> {
                    let v = if v.len() > max_pts {
                        sa_dsp::decimate_max(v, max_pts)
                    } else {
                        v.to_vec()
                    };
                    match v.len() {
                        0 => Vec::new(),
                        1 => vec![[0.0, norm(v[0])], [1.0, norm(v[0])]],
                        n => v
                            .iter()
                            .enumerate()
                            .map(|(i, d)| [i as f32 / (n - 1) as f32, norm(*d)])
                            .collect(),
                    }
                };
                let (live, peak) = stream.map_or((Vec::new(), Vec::new()), |s| {
                    (
                        poly(&s.spectrum),
                        if *peak_hold {
                            poly(&s.peak)
                        } else {
                            Vec::new()
                        },
                    )
                });
                self.layers[1].set(
                    device,
                    queue,
                    &[peak],
                    TraceParams {
                        rect: RECT_2D,
                        color: rgba(magenta, 0.9),
                        width_px: 1.0,
                        glow_px: 3.0,
                        core_white: 0.1,
                        _pad0: 0.0,
                    },
                );
                self.layers[2].set(
                    device,
                    queue,
                    &[live],
                    TraceParams {
                        rect: RECT_2D,
                        color: rgba(cyan, 1.6),
                        width_px: 1.6,
                        glow_px: 5.0,
                        core_white: 0.35,
                        _pad0: 0.0,
                    },
                );
            }
            (ViewSpec::Scope { trigger, .. }, Kind::Traces) => {
                let mut grat = vec![border.clone()];
                for k in 1..8 {
                    let y = k as f32 / 8.0;
                    grat.push(vec![[0.0, y], [1.0, y]]);
                }
                for k in 1..10 {
                    let x = k as f32 / 10.0;
                    grat.push(vec![[x, 0.0], [x, 1.0]]);
                }
                self.layers[0].set(device, queue, &grat, frame_params(minor, 0.6, RECT_2D));
                let samples = stream.map_or(&[][..], |s| &s.time[..]);
                let shown = scope_window(samples, *trigger);
                let max_pts = (vp[2] as usize * 2).max(2);
                let step = shown.len().div_ceil(max_pts).max(1);
                let pts: Vec<f32> = shown.iter().step_by(step).copied().collect();
                let n = pts.len();
                let line: Vec<[f32; 2]> = match n {
                    0 => Vec::new(),
                    1 => vec![[0.0, 0.5 + 0.45 * pts[0]], [1.0, 0.5 + 0.45 * pts[0]]],
                    _ => pts
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            [
                                i as f32 / (n - 1) as f32,
                                (0.5 + 0.45 * s.clamp(-1.1, 1.1)).clamp(0.0, 1.0),
                            ]
                        })
                        .collect(),
                };
                self.layers[1].set(device, queue, &[], frame_params(magenta, 0.0, RECT_2D));
                self.layers[2].set(
                    device,
                    queue,
                    &[line],
                    TraceParams {
                        rect: RECT_2D,
                        color: rgba(amber, 1.5),
                        width_px: 1.6,
                        glow_px: 5.0,
                        core_white: 0.3,
                        _pad0: 0.0,
                    },
                );
            }
            (ViewSpec::Constellation { persistence, .. }, Kind::Constellation(c)) => {
                let sx = 0.92 * (h / w).min(1.0);
                let sy = 0.92 * (w / h).min(1.0);
                let rect = [-sx, -sy, sx, sy];
                let keep = if persistence.is_finite() {
                    persistence.clamp(0.0, 0.995)
                } else {
                    0.9
                };
                let params = PointParams {
                    rect,
                    color: rgba(magenta, 0.035),
                    size_px: 4.0,
                    persistence: keep,
                    age_decay: 0.0,
                    _pad0: 0.0,
                };
                queue.write_buffer(&c.params, 0, bytemuck::bytes_of(&params));
                let (pts, scale) = stream.map_or((&[][..], 1.0), |s| (&s.iq[..], s.iq_scale));
                let k = 0.5 / (scale.max(1e-6) * 1.15);
                let inst: Vec<[f32; 4]> = pts
                    .iter()
                    .map(|z| [0.5 + z[0] * k, 0.5 + z[1] * k, 1.0, 0.0])
                    .collect();
                if inst.len() > c.cap {
                    c.cap = inst.len().next_power_of_two();
                    c.inst = inst_buffer(device, c.cap);
                }
                if !inst.is_empty() {
                    queue.write_buffer(&c.inst, 0, bytemuck::cast_slice(&inst));
                }
                c.n = inst.len() as u32;
                let size = (vp[2], vp[3]);
                if c.accum.as_ref().is_none_or(|a| a.size != size) {
                    let t = texture(
                        device,
                        "constellation_accum",
                        size.0,
                        size.1,
                        HDR_FORMAT,
                        wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                    );
                    let view = t.create_view(&Default::default());
                    let blit_bg = p.blit_group(device, &view);
                    c.accum = Some(Accum {
                        view,
                        size,
                        blit_bg,
                        fresh: true,
                    });
                }
                // Graticule: frame, I/Q axes and the unit-scale ring.
                let r = 0.5 / 1.15;
                let circle: Vec<[f32; 2]> = (0..=96)
                    .map(|i| {
                        let a = i as f32 / 96.0 * std::f32::consts::TAU;
                        [0.5 + r * a.cos(), 0.5 + r * a.sin()]
                    })
                    .collect();
                self.layers[0].set(
                    device,
                    queue,
                    &[
                        border.clone(),
                        vec![[0.0, 0.5], [1.0, 0.5]],
                        vec![[0.5, 0.0], [0.5, 1.0]],
                        circle,
                    ],
                    frame_params(minor, 0.7, rect),
                );
            }
            _ => {}
        }
    }

    /// Constellation phosphor accumulation (its own pass, before the scene pass).
    pub fn encode_accum(&mut self, enc: &mut wgpu::CommandEncoder, p: &Pipelines) {
        if self.vp.is_none() {
            return;
        }
        let Kind::Constellation(c) = &mut self.kind else {
            return;
        };
        let Some(acc) = c.accum.as_mut() else { return };
        let load = if acc.fresh {
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        } else {
            wgpu::LoadOp::Load
        };
        acc.fresh = false;
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("constellation_accum"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &acc.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_bind_group(0, &self.globals_bg, &[]);
        rp.set_bind_group(1, &c.bg, &[]);
        rp.set_pipeline(&p.fade);
        rp.set_vertex_buffer(0, p.tri_full.slice(..));
        rp.draw(0..3, 0..1);
        if c.n > 0 {
            rp.set_pipeline(&p.points);
            rp.set_vertex_buffer(0, p.quad_ndc.slice(..));
            rp.set_vertex_buffer(1, c.inst.slice(..));
            rp.draw(0..6, 0..c.n);
        }
    }

    /// Draw into the scene pass (HDR + depth).
    pub fn draw(&self, rp: &mut wgpu::RenderPass<'_>, p: &Pipelines) {
        let Some(vp) = self.vp else { return };
        rp.set_viewport(
            vp[0] as f32,
            vp[1] as f32,
            vp[2] as f32,
            vp[3] as f32,
            0.0,
            1.0,
        );
        rp.set_scissor_rect(vp[0], vp[1], vp[2], vp[3]);
        match &self.kind {
            Kind::Mesh(m) => {
                rp.set_pipeline(&p.sky);
                rp.set_bind_group(0, &m.sky.1, &[]);
                rp.set_vertex_buffer(0, p.tri_full.slice(..));
                rp.draw(0..3, 0..1);
                rp.set_bind_group(0, &self.globals_bg, &[]);
                rp.set_pipeline(&p.grid);
                rp.set_bind_group(1, &m.grid.1, &[]);
                rp.set_vertex_buffer(0, p.quad_ndc.slice(..));
                rp.draw(0..6, 0..1);
                if let Some((geom, bg_main, bg_refl)) = &m.draw {
                    rp.set_vertex_buffer(0, geom.vertices.slice(..));
                    rp.set_index_buffer(geom.indices.slice(..), wgpu::IndexFormat::Uint32);
                    rp.set_pipeline(&p.mesh_reflect);
                    rp.set_bind_group(1, bg_refl, &[]);
                    rp.draw_indexed(0..geom.index_count, 0, 0..1);
                    rp.set_pipeline(&p.mesh);
                    rp.set_bind_group(1, bg_main, &[]);
                    rp.draw_indexed(0..geom.index_count, 0, 0..1);
                }
            }
            Kind::Ring(r) => {
                rp.set_bind_group(0, &self.globals_bg, &[]);
                if let Some(bg) = &r.bg {
                    let pipe = match self.spec {
                        ViewSpec::Strip { .. } => &p.strip,
                        _ => &p.waterfall,
                    };
                    rp.set_pipeline(pipe);
                    rp.set_bind_group(1, bg, &[]);
                    rp.set_vertex_buffer(0, p.quad_unit.slice(..));
                    rp.draw(0..6, 0..1);
                }
            }
            Kind::Traces => {}
            Kind::Constellation(c) => {
                if let Some(acc) = &c.accum {
                    rp.set_pipeline(&p.blit);
                    rp.set_bind_group(0, &acc.blit_bg, &[]);
                    rp.set_vertex_buffer(0, p.tri_full.slice(..));
                    rp.draw(0..3, 0..1);
                }
            }
        }
        rp.set_bind_group(0, &self.globals_bg, &[]);
        for layer in &self.layers {
            layer.draw(rp, p);
        }
    }
}

fn inst_buffer(device: &wgpu::Device, cap: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("points_inst"),
        size: (cap.max(1) * 16) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Samples shown by a scope: from the first rising crossing of `trigger` (searched in the
/// first half) for half the buffer, else the whole buffer.
pub(crate) fn scope_window(s: &[f32], trigger: Option<f32>) -> &[f32] {
    let Some(t) = trigger.filter(|t| t.is_finite()) else {
        return s;
    };
    let half = s.len() / 2;
    (1..half.max(1))
        .find(|&i| s[i - 1] < t && s[i] >= t)
        .map_or(s, |i| &s[i..i + half])
}
