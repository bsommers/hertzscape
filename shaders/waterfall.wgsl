// waterfall.wgsl — 2D scrolling spectrogram from the history ring + palette (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals             (shared, 128 B)
//   @group(1) @binding(0) uniform WaterfallParams     (48 B)
//   @group(1) @binding(1) texture_2d<f32> history     R32Float dB ring, same layout as mesh_surface
//                                                     (width = bins, height = rows, newest row = head)
//   @group(1) @binding(2) texture_2d<f32> palette     RGBA8 256 x N palettes
//   @group(1) @binding(3) sampler palette_samp        linear, clamp-to-edge
// Vertex input: @location(0) pos: vec2<f32> in [0,1]^2 (unit quad), placed into `rect` (NDC).
// Entry points: vs_main (vertex), fs_main (fragment).
// Layout: x = frequency bin (left = bin 0), y = time (top = newest), scrolling down with
//   sub-row interpolation via `scroll_frac`. Output: opaque HDR rgb.
// Shared per-frame uniform. Identical in every Hertzscape shader (checked by sa-shaders tests).
// std140-compatible layout, 128 bytes:
//   0 view_proj  64 camera_pos  80 fog_color  92 fog_density  96 resolution
// 104 time  108 glow  112 energy  116 exposure  120 uv_flip  124 _pad0
struct Globals {
    view_proj: mat4x4<f32>,  // world -> clip
    camera_pos: vec4<f32>,   // xyz camera world position, w unused
    fog_color: vec3<f32>,    // linear rgb
    fog_density: f32,        // exponential fog density per world unit
    resolution: vec2<f32>,   // framebuffer size in px
    time: f32,               // seconds
    glow: f32,               // global glow / halo gain
    energy: f32,             // smoothed signal energy 0..1 (drives the grid pulse)
    exposure: f32,           // HDR exposure before tone mapping
    uv_flip: f32,            // +1 when render-target row 0 is the top (wgpu), -1 for GL/WebGL targets
    _pad0: f32,
};

@group(0) @binding(0) var<uniform> globals: Globals;

fn fog_factor(dist: f32) -> f32 {
    return 1.0 - exp(-globals.fog_density * max(dist, 0.0));
}

struct WaterfallParams {
    rect: vec4<f32>,         // NDC x0, y0, x1, y1 covered by the view
    db_min: f32,
    db_max: f32,
    scroll_frac: f32,        // [0,1) sub-row phase
    palette_v: f32,          // palette row centre v
    head: u32,               // ring row holding the newest spectrum
    rows: u32,
    bins: u32,
    gain: f32,               // emission gain (HDR)
};

@group(1) @binding(0) var<uniform> wf: WaterfallParams;
@group(1) @binding(1) var history: texture_2d<f32>;
@group(1) @binding(2) var palette: texture_2d<f32>;
@group(1) @binding(3) var palette_samp: sampler;

fn load_db(bin: i32, age: i32) -> f32 {
    let rows = i32(max(wf.rows, 1u));
    let head = i32(wf.head % max(wf.rows, 1u));
    let a = clamp(age, 0, rows - 1);
    let row = (head - a + rows) % rows;
    let b = clamp(bin, 0, i32(max(wf.bins, 1u)) - 1);
    let v = textureLoad(history, vec2<i32>(b, row), 0).r;
    return select(wf.db_min, v, v == v);
}

fn sample_db(bin_f: f32, age_f: f32) -> f32 {
    let b0 = floor(bin_f);
    let a0 = floor(age_f);
    let bi = i32(b0);
    let ai = i32(a0);
    let top = mix(load_db(bi, ai), load_db(bi + 1, ai), bin_f - b0);
    let bot = mix(load_db(bi, ai + 1), load_db(bi + 1, ai + 1), bin_f - b0);
    return mix(top, bot, age_f - a0);
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(mix(wf.rect.xy, wf.rect.zw, pos), 0.0, 1.0);
    out.uv = pos;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bins_f = f32(max(wf.bins, 1u));
    let rows_f = f32(max(wf.rows, 1u));
    let bin_f = clamp(in.uv.x, 0.0, 1.0) * (bins_f - 1.0);
    let age_f = clamp((1.0 - clamp(in.uv.y, 0.0, 1.0)) * (rows_f - 1.0) - wf.scroll_frac, 0.0, rows_f - 1.0);
    let db = sample_db(bin_f, age_f);
    let power = clamp((db - wf.db_min) / max(wf.db_max - wf.db_min, 1e-3), 0.0, 1.0);
    let color = textureSampleLevel(palette, palette_samp, vec2<f32>(power, wf.palette_v), 0.0).rgb;
    return vec4<f32>(color * wf.gain * (1.0 + power * globals.glow * 0.5), 1.0);
}
