//! `#[repr(C)]` mirrors of the WGSL uniform structs in `shaders/`. Sizes are asserted below so a
//! layout drift between Rust and WGSL fails at compile time.

use bytemuck::{Pod, Zeroable};

/// `Globals` (group 0, binding 0), 128 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct Globals {
    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub fog_color: [f32; 3],
    pub fog_density: f32,
    pub resolution: [f32; 2],
    pub time: f32,
    pub glow: f32,
    pub energy: f32,
    pub exposure: f32,
    pub uv_flip: f32,
    pub _pad0: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct GridParams {
    pub floor_color: [f32; 4],
    pub major_color: [f32; 4],
    pub minor_color: [f32; 4],
    pub major_spacing: f32,
    pub minor_spacing: f32,
    pub line_width: f32,
    pub extent: f32,
    pub floor_y: f32,
    pub pulse_speed: f32,
    pub pulse_gain: f32,
    pub halo_px: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct MeshParams {
    pub model: [[f32; 4]; 4],
    pub db_min: f32,
    pub db_max: f32,
    pub height_scale: f32,
    pub scroll_frac: f32,
    pub head: u32,
    pub rows: u32,
    pub bins: u32,
    pub palette_v: f32,
    pub wire_cells: [f32; 2],
    pub line_width: f32,
    pub fill_alpha: f32,
    pub line_gain: f32,
    pub halo_px: f32,
    pub _pad0: f32,
    pub _pad1: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct WaterfallParams {
    pub rect: [f32; 4],
    pub db_min: f32,
    pub db_max: f32,
    pub scroll_frac: f32,
    pub palette_v: f32,
    pub head: u32,
    pub rows: u32,
    pub bins: u32,
    pub gain: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct StripParams {
    pub rect: [f32; 4],
    pub db_min: f32,
    pub db_max: f32,
    pub scroll_frac: f32,
    pub palette_v: f32,
    pub head: u32,
    pub rows: u32,
    pub bands: u32,
    pub gap: f32,
    pub line_width: f32,
    pub edge_gain: f32,
    pub fill_gain: f32,
    pub halo_px: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct TraceParams {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub width_px: f32,
    pub glow_px: f32,
    pub core_white: f32,
    pub _pad0: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct PointParams {
    pub rect: [f32; 4],
    pub color: [f32; 4],
    pub size_px: f32,
    pub persistence: f32,
    pub age_decay: f32,
    pub _pad0: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct BloomParams {
    pub texel: [f32; 2],
    pub threshold: f32,
    pub knee: f32,
    pub intensity: f32,
    pub radius: f32,
    pub scanline: f32,
    pub grain: f32,
    pub aberration: f32,
    pub vignette: f32,
    pub encode_srgb: f32,
    pub _pad0: f32,
}

/// Renderer-local sky gradient (src/internal.wgsl), 64 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(crate) struct SkyParams {
    pub top: [f32; 4],
    pub fog: [f32; 4],
    pub horizon: [f32; 4],
    /// x = horizon y in NDC, y = glow height (NDC), z = glow gain, w = unused.
    pub shape: [f32; 4],
}

const _: () = {
    assert!(std::mem::size_of::<Globals>() == 128);
    assert!(std::mem::size_of::<GridParams>() == 80);
    assert!(std::mem::size_of::<MeshParams>() == 128);
    assert!(std::mem::size_of::<WaterfallParams>() == 48);
    assert!(std::mem::size_of::<StripParams>() == 64);
    assert!(std::mem::size_of::<TraceParams>() == 48);
    assert!(std::mem::size_of::<PointParams>() == 48);
    assert!(std::mem::size_of::<BloomParams>() == 48);
    assert!(std::mem::size_of::<SkyParams>() == 64);
};
