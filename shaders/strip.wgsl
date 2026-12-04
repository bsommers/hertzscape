// strip.wgsl — strip plot: time across, one lane per band, neon edge on each level (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals          (shared, 128 B)
//   @group(1) @binding(0) uniform StripParams      (64 B)
//   @group(1) @binding(1) texture_2d<f32> history  R32Float band-level ring: width = bands,
//                                                  height = rows, newest row = head (same ring scheme)
//   @group(1) @binding(2) texture_2d<f32> palette  RGBA8 256 x N palettes
//   @group(1) @binding(3) sampler palette_samp     linear, clamp-to-edge
// Vertex input: @location(0) pos: vec2<f32> in [0,1]^2 (unit quad), placed into `rect` (NDC).
// Entry points: vs_main (vertex), fs_main (fragment).
// Layout: x = time (right = newest, ring rows scroll left), y = band lanes (bottom = band 0)
//   separated by `gap`; each lane fills up to its level with an anti-aliased neon edge line.
// Output: premultiplied HDR rgba.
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

struct StripParams {
    rect: vec4<f32>,         // NDC x0, y0, x1, y1
    db_min: f32,
    db_max: f32,
    scroll_frac: f32,        // [0,1) sub-row phase
    palette_v: f32,
    head: u32,
    rows: u32,
    bands: u32,
    gap: f32,                // fraction of each lane left empty, 0..0.9
    line_width: f32,         // edge line width, px
    edge_gain: f32,
    fill_gain: f32,
    halo_px: f32,
};

@group(1) @binding(0) var<uniform> strip: StripParams;
@group(1) @binding(1) var history: texture_2d<f32>;
@group(1) @binding(2) var palette: texture_2d<f32>;
@group(1) @binding(3) var palette_samp: sampler;

fn load_db(band: i32, age: i32) -> f32 {
    let rows = i32(max(strip.rows, 1u));
    let head = i32(strip.head % max(strip.rows, 1u));
    let a = clamp(age, 0, rows - 1);
    let row = (head - a + rows) % rows;
    let b = clamp(band, 0, i32(max(strip.bands, 1u)) - 1);
    let v = textureLoad(history, vec2<i32>(b, row), 0).r;
    return select(strip.db_min, v, v == v);
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(mix(strip.rect.xy, strip.rect.zw, pos), 0.0, 1.0);
    out.uv = pos;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let bands_f = f32(max(strip.bands, 1u));
    let rows_f = f32(max(strip.rows, 1u));
    let y = clamp(in.uv.y, 0.0, 1.0) * bands_f;
    let lane = clamp(floor(y), 0.0, bands_f - 1.0);
    let g = clamp(strip.gap, 0.0, 0.9) * 0.5;
    let inner = (y - lane - g) / (1.0 - 2.0 * g);
    let in_lane = step(0.0, inner) * step(inner, 1.0);

    let age_f = clamp((1.0 - clamp(in.uv.x, 0.0, 1.0)) * (rows_f - 1.0) - strip.scroll_frac, 0.0, rows_f - 1.0);
    let a0 = floor(age_f);
    let band = i32(lane);
    let db = mix(load_db(band, i32(a0)), load_db(band, i32(a0) + 1), age_f - a0);
    let level = clamp((db - strip.db_min) / max(strip.db_max - strip.db_min, 1e-3), 0.0, 1.0);

    // Pixel distance to the level curve and to the lane baseline.
    let e = inner - level;
    let de = max(fwidth(e), 1e-5);
    let dpx = abs(e) / de;
    let edge = clamp(strip.line_width * 0.5 + 0.5 - dpx, 0.0, 1.0) * in_lane;
    let halo_r = max(strip.halo_px, 1e-3);
    let halo = exp(-(dpx * dpx) / (halo_r * halo_r)) * in_lane;
    let base_px = abs(inner) / max(fwidth(inner), 1e-5);
    let base = clamp(1.0 - base_px, 0.0, 1.0) * in_lane * 0.35;
    let fill = step(inner, level) * in_lane * strip.fill_gain * (0.2 + 0.8 * inner);

    let color = textureSampleLevel(palette, palette_samp, vec2<f32>(level, strip.palette_v), 0.0).rgb;
    let rgb = color * (fill + edge * strip.edge_gain + halo * 0.35 * globals.glow + base);
    let alpha = clamp(max(max(edge, base), fill), 0.0, 1.0);
    return vec4<f32>(rgb, alpha);
}
