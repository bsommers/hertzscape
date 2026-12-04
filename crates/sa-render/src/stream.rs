//! Per-stream CPU state and GPU history rings.

use crate::{MAX_HISTORY, MAX_TEXTURE_BINS};
use sa_core::{FrameKind, SpectrumFrame};

/// Value written for non-finite input; far below any display floor.
const SANITIZED_DB: f32 = -400.0;
/// Peak-hold decay on the source clock.
const PEAK_DECAY_DB_PER_S: f32 = 18.0;

/// R32Float ring: width = bins (<= 4096), height = rows; row `head` is the newest.
/// Exactly one `queue.write_texture` row per pushed frame, never a full copy.
pub(crate) struct Ring {
    pub rows: u32,
    pub width: u32,
    pub head: u32,
    pub pushes: u64,
    pub view: wgpu::TextureView,
    tex: wgpu::Texture,
}

impl Ring {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, rows: u32) -> Self {
        let width = width.clamp(1, MAX_TEXTURE_BINS as u32);
        let rows = rows.clamp(1, MAX_HISTORY);
        let tex = crate::gpu::texture(
            device,
            "history_ring",
            width,
            rows,
            wgpu::TextureFormat::R32Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        // Fresh textures are zero (= 0 dB, full scale); start empty instead (NaN reads as floor).
        let nan = vec![f32::NAN; (width * rows) as usize];
        queue.write_texture(
            tex.as_image_copy(),
            bytemuck::cast_slice(&nan),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        Self {
            rows,
            width,
            head: rows - 1,
            pushes: 0,
            view: tex.create_view(&Default::default()),
            tex,
        }
    }

    fn push_row(&mut self, queue: &wgpu::Queue, row: &[f32]) {
        debug_assert_eq!(row.len(), self.width as usize);
        self.head = (self.head + 1) % self.rows;
        self.pushes += 1;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: self.head,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(row),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: self.width,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// A set of rings for one frame kind, one per distinct history length requested by views.
#[derive(Default)]
pub(crate) struct RingSet {
    pub wanted: Vec<u32>,
    pub rings: Vec<Ring>,
}

impl RingSet {
    pub fn want(&mut self, rows: u32) {
        let rows = rows.clamp(1, MAX_HISTORY);
        if !self.wanted.contains(&rows) {
            self.wanted.push(rows);
        }
    }

    pub fn retain_wanted(&mut self) {
        let wanted = &self.wanted;
        self.rings.retain(|r| wanted.contains(&r.rows));
    }

    pub fn get(&self, rows: u32) -> Option<&Ring> {
        let rows = rows.clamp(1, MAX_HISTORY);
        self.rings.iter().find(|r| r.rows == rows)
    }

    fn push(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, row: &[f32]) {
        let width = row.len() as u32;
        for &rows in &self.wanted {
            let idx = match self.rings.iter().position(|r| r.rows == rows) {
                Some(i) if self.rings[i].width == width => i,
                Some(i) => {
                    // Bin count changed (new FFT size): restart this ring.
                    self.rings[i] = Ring::new(device, queue, width, rows);
                    i
                }
                None => {
                    self.rings.push(Ring::new(device, queue, width, rows));
                    self.rings.len() - 1
                }
            };
            self.rings[idx].push_row(queue, row);
        }
    }
}

pub(crate) struct StreamState {
    pub power: RingSet,
    pub bands: RingSet,
    /// Latest PowerDb row (decimated to <= 4096, sanitized).
    pub spectrum: Vec<f32>,
    pub peak: Vec<f32>,
    pub band_levels: Vec<f32>,
    pub time: Vec<f32>,
    pub iq: Vec<[f32; 2]>,
    pub iq_scale: f32,
    pub power_frames: u64,
    last_power_t: Option<u64>,
    last_band_t: Option<u64>,
    /// Estimated seconds between PowerDb rows (source clock).
    pub interval_s: f32,
    pub band_interval_s: f32,
    /// Render time elapsed since the newest PowerDb row arrived.
    pub since_push_s: f32,
    pub since_band_s: f32,
    pub energy: f32,
}

impl Default for StreamState {
    fn default() -> Self {
        Self {
            power: RingSet::default(),
            bands: RingSet::default(),
            spectrum: Vec::new(),
            peak: Vec::new(),
            band_levels: Vec::new(),
            time: Vec::new(),
            iq: Vec::new(),
            iq_scale: 0.0,
            power_frames: 0,
            last_power_t: None,
            last_band_t: None,
            interval_s: 1.0 / 60.0,
            band_interval_s: 1.0 / 60.0,
            since_push_s: 0.0,
            since_band_s: 0.0,
            energy: 0.0,
        }
    }
}

fn sanitize(v: &[f32]) -> Vec<f32> {
    v.iter()
        .map(|x| if x.is_finite() { *x } else { SANITIZED_DB })
        .collect()
}

fn interval_update(last: &mut Option<u64>, t_ns: u64, interval: &mut f32) -> f32 {
    let dt = match *last {
        Some(prev) if t_ns > prev => ((t_ns - prev) as f64 * 1e-9) as f32,
        _ => 0.0,
    };
    *last = Some(t_ns);
    if dt > 0.0 && dt < 10.0 {
        *interval = if *interval > 0.0 {
            0.8 * *interval + 0.2 * dt
        } else {
            dt
        };
    }
    dt
}

impl StreamState {
    pub fn push(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        f: &SpectrumFrame,
        db_range: (f32, f32),
    ) {
        match f.kind {
            FrameKind::PowerDb => {
                if f.data.is_empty() {
                    return;
                }
                let clean = sanitize(&f.data);
                let row = if clean.len() > MAX_TEXTURE_BINS {
                    sa_dsp::decimate_max(&clean, MAX_TEXTURE_BINS)
                } else {
                    clean
                };
                let dt = interval_update(&mut self.last_power_t, f.t_ns, &mut self.interval_s);
                if self.peak.len() != row.len() {
                    self.peak = row.clone();
                } else {
                    let decay = PEAK_DECAY_DB_PER_S * dt;
                    for (p, v) in self.peak.iter_mut().zip(&row) {
                        *p = (*p - decay).max(*v);
                    }
                }
                let (lo, hi) = db_range;
                let span = (hi - lo).max(1e-3);
                let mean = row
                    .iter()
                    .map(|v| ((v - lo) / span).clamp(0.0, 1.0))
                    .sum::<f32>()
                    / row.len() as f32;
                self.energy = 0.85 * self.energy + 0.15 * (mean * 2.5).min(1.0);
                self.power.push(device, queue, &row);
                self.spectrum = row;
                self.power_frames += 1;
                self.since_push_s = 0.0;
            }
            FrameKind::BandsDb => {
                if f.data.is_empty() {
                    return;
                }
                let mut row = sanitize(&f.data);
                row.truncate(MAX_TEXTURE_BINS);
                interval_update(&mut self.last_band_t, f.t_ns, &mut self.band_interval_s);
                self.bands.push(device, queue, &row);
                self.band_levels = row;
                self.since_band_s = 0.0;
            }
            FrameKind::TimeSamples => {
                self.time = f
                    .data
                    .iter()
                    .map(|x| if x.is_finite() { *x } else { 0.0 })
                    .collect();
            }
            FrameKind::IqPoints => {
                let d = &f.data;
                self.iq = (0..d.len() / 2)
                    .map(|i| [d[2 * i], d[2 * i + 1]])
                    .filter(|c| c[0].is_finite() && c[1].is_finite())
                    .collect();
                let peak = self
                    .iq
                    .iter()
                    .map(|p| (p[0] * p[0] + p[1] * p[1]).sqrt())
                    .fold(0.0f32, f32::max);
                self.iq_scale = if self.iq_scale <= 0.0 {
                    peak
                } else {
                    (self.iq_scale * 0.97).max(peak)
                };
            }
            FrameKind::Peaks => {}
        }
    }

    pub fn advance(&mut self, dt: f32) {
        self.since_push_s += dt;
        self.since_band_s += dt;
    }

    pub fn scroll_frac(&self, deterministic: bool) -> f32 {
        if deterministic || self.interval_s <= 0.0 {
            0.0
        } else {
            (self.since_push_s / self.interval_s).clamp(0.0, 0.999)
        }
    }

    pub fn band_scroll_frac(&self, deterministic: bool) -> f32 {
        if deterministic || self.band_interval_s <= 0.0 {
            0.0
        } else {
            (self.since_band_s / self.band_interval_s).clamp(0.0, 0.999)
        }
    }
}
