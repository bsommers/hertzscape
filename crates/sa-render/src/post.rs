//! Size-dependent targets: HDR scene, depth, and the bloom mip chain.

use crate::gpu::{DEPTH_FORMAT, HDR_FORMAT, Pipelines, texture};
use crate::uniforms::BloomParams;

/// Maximum bloom levels below the half-resolution bright pass.
const MAX_LEVELS: usize = 6;

pub(crate) struct Level {
    pub view: wgpu::TextureView,
    pub size: (u32, u32),
}

pub(crate) struct Targets {
    pub size: (u32, u32),
    pub hdr_view: wgpu::TextureView,
    pub depth_view: wgpu::TextureView,
    pub levels: Vec<Level>,
    /// bright, down[1..n], up[n-1..1], composite: one uniform buffer each.
    pub bright: (wgpu::Buffer, wgpu::BindGroup),
    pub down: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    pub up: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    pub composite: (wgpu::Buffer, wgpu::BindGroup),
}

impl Targets {
    pub fn new(device: &wgpu::Device, p: &Pipelines, size: (u32, u32)) -> Self {
        let (w, h) = (size.0.max(1), size.1.max(1));
        let rt = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let hdr = texture(device, "hdr_scene", w, h, HDR_FORMAT, rt);
        let depth = texture(
            device,
            "depth",
            w,
            h,
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let hdr_view = hdr.create_view(&Default::default());
        let mut levels = Vec::new();
        let (mut lw, mut lh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
        loop {
            let t = texture(device, "bloom_level", lw, lh, HDR_FORMAT, rt);
            levels.push(Level {
                view: t.create_view(&Default::default()),
                size: (lw, lh),
            });
            if levels.len() > MAX_LEVELS || lw.min(lh) < 8 {
                break;
            }
            lw = lw.div_ceil(2).max(1);
            lh = lh.div_ceil(2).max(1);
        }
        let ub = || Pipelines::uniform_buffer(device, "bloom_params", 48);
        let b = ub();
        let bright_bg = p.bloom_group(device, &b, &hdr_view, None);
        let down = (1..levels.len())
            .map(|i| {
                let b = ub();
                let g = p.bloom_group(device, &b, &levels[i - 1].view, None);
                (b, g)
            })
            .collect();
        let up = (1..levels.len())
            .rev()
            .map(|i| {
                let b = ub();
                let g = p.bloom_group(device, &b, &levels[i].view, None);
                (b, g)
            })
            .collect();
        let cb = ub();
        let composite_bg = p.bloom_group(device, &cb, &hdr_view, Some(&levels[0].view));
        Self {
            size: (w, h),
            hdr_view,
            depth_view: depth.create_view(&Default::default()),
            levels,
            bright: (b, bright_bg),
            down,
            up,
            composite: (cb, composite_bg),
        }
    }

    /// Write every pass's BloomParams (texel = 1 / size of the pass's source).
    pub fn write_params(&self, queue: &wgpu::Queue, base: BloomParams) {
        let texel = |s: (u32, u32)| [1.0 / s.0 as f32, 1.0 / s.1 as f32];
        let w = |buf: &wgpu::Buffer, src: (u32, u32)| {
            let p = BloomParams {
                texel: texel(src),
                ..base
            };
            queue.write_buffer(buf, 0, bytemuck::bytes_of(&p));
        };
        w(&self.bright.0, self.size);
        for (i, (buf, _)) in self.down.iter().enumerate() {
            w(buf, self.levels[i].size);
        }
        let n = self.levels.len();
        for (k, (buf, _)) in self.up.iter().enumerate() {
            w(buf, self.levels[n - 1 - k].size);
        }
        w(&self.composite.0, self.size);
    }

    pub fn encode_bloom(
        &self,
        enc: &mut wgpu::CommandEncoder,
        p: &Pipelines,
        globals: &wgpu::BindGroup,
    ) {
        let pass = |enc: &mut wgpu::CommandEncoder,
                    target: &wgpu::TextureView,
                    pipe: &wgpu::RenderPipeline,
                    bg: &wgpu::BindGroup,
                    load: wgpu::LoadOp<wgpu::Color>| {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("bloom"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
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
            rp.set_pipeline(pipe);
            rp.set_bind_group(0, globals, &[]);
            rp.set_bind_group(1, bg, &[]);
            rp.set_vertex_buffer(0, p.tri_full.slice(..));
            rp.draw(0..3, 0..1);
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        pass(enc, &self.levels[0].view, &p.bright, &self.bright.1, clear);
        for (i, (_, bg)) in self.down.iter().enumerate() {
            pass(enc, &self.levels[i + 1].view, &p.down, bg, clear);
        }
        let n = self.levels.len();
        for (k, (_, bg)) in self.up.iter().enumerate() {
            // up[k] reads level n-1-k and adds into level n-2-k.
            pass(
                enc,
                &self.levels[n - 2 - k].view,
                &p.up,
                bg,
                wgpu::LoadOp::Load,
            );
        }
    }
}
