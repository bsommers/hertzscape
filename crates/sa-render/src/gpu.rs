//! Shared GPU objects: bind group layouts, pipelines, static vertex buffers, palette texture.

use wgpu::util::DeviceExt;

pub(crate) const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

const INTERNAL_WGSL: &str = include_str!("internal.wgsl");

#[derive(Clone, Copy)]
pub(crate) enum Blend {
    Replace,
    Premul,
    Additive,
    /// dst * (1 - src_alpha): the phosphor fade of points.wgsl.
    Fade,
    /// Per-channel max: overlapping glow quads of one polyline do not stack up.
    Max,
}

impl Blend {
    fn state(self) -> Option<wgpu::BlendState> {
        use wgpu::{BlendComponent as C, BlendFactor as F, BlendOperation as O};
        let comp = |s, d| C {
            src_factor: s,
            dst_factor: d,
            operation: O::Add,
        };
        match self {
            Blend::Replace => None,
            Blend::Premul => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            Blend::Additive => Some(wgpu::BlendState {
                color: comp(F::One, F::One),
                alpha: comp(F::One, F::One),
            }),
            Blend::Max => Some(wgpu::BlendState {
                color: C {
                    src_factor: F::One,
                    dst_factor: F::One,
                    operation: O::Max,
                },
                alpha: C {
                    src_factor: F::One,
                    dst_factor: F::One,
                    operation: O::Max,
                },
            }),
            Blend::Fade => Some(wgpu::BlendState {
                color: comp(F::SrcAlpha, F::OneMinusSrcAlpha),
                alpha: comp(F::Zero, F::One),
            }),
        }
    }
}

/// Depth behaviour of a scene-pass pipeline (`None` = pass without depth attachment).
#[derive(Clone, Copy)]
pub(crate) enum Depth {
    None,
    /// Attached but ignored (2D overlays inside the scene pass).
    Ignore,
    TestWrite,
}

pub(crate) struct Pipelines {
    pub globals_bgl: wgpu::BindGroupLayout,
    pub uniform_bgl: wgpu::BindGroupLayout,
    pub ring_bgl: wgpu::BindGroupLayout,
    pub bloom_bgl: wgpu::BindGroupLayout,
    pub blit_bgl: wgpu::BindGroupLayout,

    pub sky: wgpu::RenderPipeline,
    pub grid: wgpu::RenderPipeline,
    pub mesh: wgpu::RenderPipeline,
    pub mesh_reflect: wgpu::RenderPipeline,
    pub waterfall: wgpu::RenderPipeline,
    pub strip: wgpu::RenderPipeline,
    pub trace: wgpu::RenderPipeline,
    pub points: wgpu::RenderPipeline,
    pub fade: wgpu::RenderPipeline,
    pub blit: wgpu::RenderPipeline,
    pub bright: wgpu::RenderPipeline,
    pub down: wgpu::RenderPipeline,
    pub up: wgpu::RenderPipeline,
    pub composite: wgpu::RenderPipeline,
    pub target_format: wgpu::TextureFormat,

    pub sampler: wgpu::Sampler,
    pub palette_view: wgpu::TextureView,
    pub palette_names: Vec<String>,
    pub dummy_view: wgpu::TextureView,
    /// Two triangles covering [-1,1]^2.
    pub quad_ndc: wgpu::Buffer,
    /// Two triangles covering [0,1]^2.
    pub quad_unit: wgpu::Buffer,
    /// One triangle covering the whole viewport.
    pub tri_full: wgpu::Buffer,
    /// trace.wgsl corners: x in {0,1}, y in {-1,1}.
    pub trace_corners: wgpu::Buffer,
}

fn quad(lo: f32, hi: f32) -> [[f32; 2]; 6] {
    [[lo, lo], [hi, lo], [hi, hi], [lo, lo], [hi, hi], [lo, hi]]
}

fn vbuf(device: &wgpu::Device, label: &str, data: &[[f32; 2]]) -> wgpu::Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(data),
        usage: wgpu::BufferUsages::VERTEX,
    })
}

const VIS_VF: wgpu::ShaderStages = wgpu::ShaderStages::VERTEX_FRAGMENT;

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: VIS_VF,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn tex_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: VIS_VF,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: VIS_VF,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

const POS2: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: 8,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &[wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32x2,
        offset: 0,
        shader_location: 0,
    }],
};

const TRACE_LAYOUT: [wgpu::VertexBufferLayout<'static>; 3] = [
    POS2,
    wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 1,
        }],
    },
    wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 2,
        }],
    },
];

const POINTS_LAYOUT: [wgpu::VertexBufferLayout<'static>; 2] = [
    POS2,
    wgpu::VertexBufferLayout {
        array_stride: 16,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x4,
            offset: 0,
            shader_location: 1,
        }],
    },
];

struct PipeDesc<'a> {
    label: &'a str,
    module: &'a wgpu::ShaderModule,
    vs: &'a str,
    fs: &'a str,
    layout: &'a wgpu::PipelineLayout,
    buffers: &'a [wgpu::VertexBufferLayout<'a>],
    format: wgpu::TextureFormat,
    blend: Blend,
    depth: Depth,
}

fn pipeline(device: &wgpu::Device, d: PipeDesc<'_>) -> wgpu::RenderPipeline {
    let depth_stencil = match d.depth {
        Depth::None => None,
        Depth::Ignore => Some((wgpu::CompareFunction::Always, false)),
        Depth::TestWrite => Some((wgpu::CompareFunction::LessEqual, true)),
    }
    .map(|(cmp, write)| wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: write,
        depth_compare: cmp,
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(d.label),
        layout: Some(d.layout),
        vertex: wgpu::VertexState {
            module: d.module,
            entry_point: Some(d.vs),
            compilation_options: Default::default(),
            buffers: d.buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: d.module,
            entry_point: Some(d.fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: d.format,
                blend: d.blend.state(),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview: None,
        cache: None,
    })
}

impl Pipelines {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let bgl = |label: &str, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let globals_bgl = bgl("globals", &[uniform_entry(0)]);
        let uniform_bgl = bgl("params", &[uniform_entry(0)]);
        let ring_bgl = bgl(
            "ring",
            &[
                uniform_entry(0),
                tex_entry(1, false),
                tex_entry(2, true),
                sampler_entry(3),
            ],
        );
        let bloom_bgl = bgl(
            "bloom",
            &[
                uniform_entry(0),
                tex_entry(1, true),
                sampler_entry(2),
                tex_entry(3, true),
            ],
        );
        let blit_bgl = bgl("blit", &[tex_entry(0, true), sampler_entry(1)]);

        let layout = |groups: &[&wgpu::BindGroupLayout]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: groups,
                push_constant_ranges: &[],
            })
        };
        let l_uniform = layout(&[&globals_bgl, &uniform_bgl]);
        let l_ring = layout(&[&globals_bgl, &ring_bgl]);
        let l_bloom = layout(&[&globals_bgl, &bloom_bgl]);
        let l_blit = layout(&[&blit_bgl]);
        let l_sky = layout(&[&uniform_bgl]);

        let module = |name: &str| {
            let src = sa_shaders::shader(name).expect("shader registered in sa-shaders");
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            })
        };
        let m_grid = module("grid_floor");
        let m_mesh = module("mesh_surface");
        let m_wf = module("waterfall");
        let m_strip = module("strip");
        let m_trace = module("trace");
        let m_points = module("points");
        let m_bloom = module("bloom");
        let m_int = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("internal"),
            source: wgpu::ShaderSource::Wgsl(INTERNAL_WGSL.into()),
        });

        let h = HDR_FORMAT;
        let mk = |label, module, vs, fs, layout, buffers, format, blend, depth| {
            pipeline(
                device,
                PipeDesc {
                    label,
                    module,
                    vs,
                    fs,
                    layout,
                    buffers,
                    format,
                    blend,
                    depth,
                },
            )
        };
        let pos2 = &[POS2][..];
        let sky = mk(
            "sky",
            &m_int,
            "vs_sky",
            "fs_sky",
            &l_sky,
            pos2,
            h,
            Blend::Replace,
            Depth::Ignore,
        );
        let grid = mk(
            "grid_floor",
            &m_grid,
            "vs_main",
            "fs_main",
            &l_uniform,
            pos2,
            h,
            Blend::Replace,
            Depth::TestWrite,
        );
        let mesh = mk(
            "mesh",
            &m_mesh,
            "vs_main",
            "fs_main",
            &l_ring,
            pos2,
            h,
            Blend::Premul,
            Depth::TestWrite,
        );
        let mesh_reflect = mk(
            "mesh_reflect",
            &m_mesh,
            "vs_main",
            "fs_main",
            &l_ring,
            pos2,
            h,
            Blend::Additive,
            Depth::Ignore,
        );
        let waterfall = mk(
            "waterfall",
            &m_wf,
            "vs_main",
            "fs_main",
            &l_ring,
            pos2,
            h,
            Blend::Replace,
            Depth::Ignore,
        );
        let strip = mk(
            "strip",
            &m_strip,
            "vs_main",
            "fs_main",
            &l_ring,
            pos2,
            h,
            Blend::Premul,
            Depth::Ignore,
        );
        let trace = mk(
            "trace",
            &m_trace,
            "vs_main",
            "fs_main",
            &l_uniform,
            &TRACE_LAYOUT,
            h,
            Blend::Max,
            Depth::Ignore,
        );
        let points = mk(
            "points",
            &m_points,
            "vs_point",
            "fs_point",
            &l_uniform,
            &POINTS_LAYOUT,
            h,
            Blend::Additive,
            Depth::None,
        );
        let fade = mk(
            "points_fade",
            &m_points,
            "vs_fade",
            "fs_fade",
            &l_uniform,
            pos2,
            h,
            Blend::Fade,
            Depth::None,
        );
        let blit = mk(
            "blit",
            &m_int,
            "vs_blit",
            "fs_blit",
            &l_blit,
            pos2,
            h,
            Blend::Additive,
            Depth::Ignore,
        );
        let bright = mk(
            "bloom_bright",
            &m_bloom,
            "vs_fullscreen",
            "fs_bright",
            &l_bloom,
            pos2,
            h,
            Blend::Replace,
            Depth::None,
        );
        let down = mk(
            "bloom_down",
            &m_bloom,
            "vs_fullscreen",
            "fs_down",
            &l_bloom,
            pos2,
            h,
            Blend::Replace,
            Depth::None,
        );
        let up = mk(
            "bloom_up",
            &m_bloom,
            "vs_fullscreen",
            "fs_up",
            &l_bloom,
            pos2,
            h,
            Blend::Additive,
            Depth::None,
        );
        let composite = mk(
            "bloom_composite",
            &m_bloom,
            "vs_fullscreen",
            "fs_composite",
            &l_bloom,
            pos2,
            target_format,
            Blend::Replace,
            Depth::None,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear_clamp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // Stacked palette texture: one 256-wide row per theme palette, sorted by name.
        let palette_names = sa_shaders::palette_names();
        let rows = palette_names.len().max(1) as u32;
        let mut texels = Vec::with_capacity(sa_shaders::PALETTE_LEN * 4 * rows as usize);
        for name in &palette_names {
            let row = sa_shaders::palette_rgba(name).unwrap_or([255; sa_shaders::PALETTE_LEN * 4]);
            texels.extend_from_slice(&row);
        }
        if texels.is_empty() {
            texels.resize(sa_shaders::PALETTE_LEN * 4, 255);
        }
        let palette = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("palettes"),
                size: wgpu::Extent3d {
                    width: sa_shaders::PALETTE_LEN as u32,
                    height: rows,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &texels,
        );
        let dummy = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dummy"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        Self {
            globals_bgl,
            uniform_bgl,
            ring_bgl,
            bloom_bgl,
            blit_bgl,
            sky,
            grid,
            mesh,
            mesh_reflect,
            waterfall,
            strip,
            trace,
            points,
            fade,
            blit,
            bright,
            down,
            up,
            composite,
            target_format,
            sampler,
            palette_view: palette.create_view(&Default::default()),
            palette_names,
            dummy_view: dummy.create_view(&Default::default()),
            quad_ndc: vbuf(device, "quad_ndc", &quad(-1.0, 1.0)),
            quad_unit: vbuf(device, "quad_unit", &quad(0.0, 1.0)),
            tri_full: vbuf(
                device,
                "tri_full",
                &[[-1.0, -1.0], [3.0, -1.0], [-1.0, 3.0]],
            ),
            trace_corners: vbuf(
                device,
                "trace_corners",
                &[
                    [0.0, -1.0],
                    [1.0, -1.0],
                    [1.0, 1.0],
                    [0.0, -1.0],
                    [1.0, 1.0],
                    [0.0, 1.0],
                ],
            ),
        }
    }

    /// `v` coordinate of a palette row centre; unknown names fall back to the first palette.
    pub fn palette_v(&self, name: &str) -> f32 {
        let n = self.palette_names.len().max(1) as f32;
        let idx = self
            .palette_names
            .iter()
            .position(|p| p == name)
            .unwrap_or(0) as f32;
        (idx + 0.5) / n
    }

    /// Uniform buffers are padded to 128 bytes (the largest param block). wgpu 27 keeps the
    /// late-bound minimum binding size of the previous pipeline when switching between
    /// pipelines that share a layout (e.g. mesh -> waterfall), so smaller buffers would fail
    /// validation even though each shader only reads its own struct.
    pub fn uniform_buffer(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(128),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn uniform_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        buf: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            }],
        })
    }

    pub fn ring_group(
        &self,
        device: &wgpu::Device,
        params: &wgpu::Buffer,
        history: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ring"),
            layout: &self.ring_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(history),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    pub fn bloom_group(
        &self,
        device: &wgpu::Device,
        params: &wgpu::Buffer,
        src: &wgpu::TextureView,
        bloom: Option<&wgpu::TextureView>,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bloom"),
            layout: &self.bloom_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(bloom.unwrap_or(&self.dummy_view)),
                },
            ],
        })
    }

    pub fn blit_group(&self, device: &wgpu::Device, src: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit"),
            layout: &self.blit_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }
}

/// Create a 2D texture with the given usage.
pub(crate) fn texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w.max(1),
            height: h.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}
