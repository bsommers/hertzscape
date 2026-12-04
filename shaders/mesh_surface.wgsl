// mesh_surface.wgsl — neon height-field mesh from the spectrum history ring (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals          (shared, 128 B)
//   @group(1) @binding(0) uniform MeshParams       (128 B)
//   @group(1) @binding(1) texture_2d<f32> history  R32Float dB, width = bins, height = history rows;
//                                                  unfilterable, read with textureLoad only.
//                                                  Ring buffer: row `head` is the newest spectrum,
//                                                  row (head - k) mod rows is k frames old. No copies.
//   @group(1) @binding(2) texture_2d<f32> palette  RGBA8 256 x N (one palette per row, see palette_rgba)
//   @group(1) @binding(3) sampler palette_samp     linear, clamp-to-edge
// Vertex input: @location(0) grid_uv: vec2<f32> in [0,1]^2 — u across bins, v across history
//   (v = 0 newest / front, v = 1 oldest / horizon). Index a regular grid, 2 triangles per cell.
// Entry points: vs_main (vertex), fs_main (fragment).
// Output: premultiplied HDR rgba (blend: one, one_minus_src_alpha, or additive one/one).
//   Wireframe is drawn from grid-UV derivatives in the fragment shader (never GL lines).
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

struct MeshParams {
    model: mat4x4<f32>,      // grid space (u, height, v) -> world
    db_min: f32,
    db_max: f32,
    height_scale: f32,       // grid-space height of a full-scale (db_max) bin
    scroll_frac: f32,        // [0,1) sub-row phase: content shifts this many rows toward the horizon
    head: u32,               // ring row holding the newest spectrum
    rows: u32,               // history rows in the ring (texture height)
    bins: u32,               // bins (texture width)
    palette_v: f32,          // v coordinate of the palette row centre in the palette texture
    wire_cells: vec2<f32>,   // wireframe cells along (bins, history)
    line_width: f32,         // px
    fill_alpha: f32,         // faint fill under the lines
    line_gain: f32,          // emission gain of the lines (HDR, feeds bloom)
    halo_px: f32,            // glow radius around lines, px
    _pad0: f32,
    _pad1: f32,
};

@group(1) @binding(0) var<uniform> mesh: MeshParams;
@group(1) @binding(1) var history: texture_2d<f32>;
@group(1) @binding(2) var palette: texture_2d<f32>;
@group(1) @binding(3) var palette_samp: sampler;

fn load_db(bin: i32, age: i32) -> f32 {
    let rows = i32(max(mesh.rows, 1u));
    let head = i32(mesh.head % max(mesh.rows, 1u));
    let a = clamp(age, 0, rows - 1);
    let row = (head - a + rows) % rows;
    let b = clamp(bin, 0, i32(max(mesh.bins, 1u)) - 1);
    let v = textureLoad(history, vec2<i32>(b, row), 0).r;
    // NaN (never equal to itself) falls to the floor.
    return select(mesh.db_min, v, v == v);
}

// Bilinear dB lookup at fractional (bin, age).
fn sample_db(bin_f: f32, age_f: f32) -> f32 {
    let b0 = floor(bin_f);
    let a0 = floor(age_f);
    let fb = bin_f - b0;
    let fa = age_f - a0;
    let bi = i32(b0);
    let ai = i32(a0);
    let top = mix(load_db(bi, ai), load_db(bi + 1, ai), fb);
    let bot = mix(load_db(bi, ai + 1), load_db(bi + 1, ai + 1), fb);
    return mix(top, bot, fa);
}

fn norm_db(db: f32) -> f32 {
    return clamp((db - mesh.db_min) / max(mesh.db_max - mesh.db_min, 1e-3), 0.0, 1.0);
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) wire: vec2<f32>,
    @location(2) power: f32,
};

@vertex
fn vs_main(@location(0) grid_uv: vec2<f32>) -> VsOut {
    let bins_f = f32(max(mesh.bins, 1u));
    let rows_f = f32(max(mesh.rows, 1u));
    let span = max(rows_f - 1.0, 1.0);
    let bin_f = clamp(grid_uv.x, 0.0, 1.0) * (bins_f - 1.0);
    let age_raw = clamp(grid_uv.y, 0.0, 1.0) * span - mesh.scroll_frac;
    let age_f = clamp(age_raw, 0.0, rows_f - 1.0);
    let power = norm_db(sample_db(bin_f, age_f));
    let local = vec4<f32>(grid_uv.x, power * mesh.height_scale, grid_uv.y, 1.0);
    let world = mesh.model * local;
    var out: VsOut;
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    // Wire coordinates travel with the content so lines flow toward the horizon.
    out.wire = vec2<f32>(grid_uv.x * mesh.wire_cells.x, (age_raw / span) * mesh.wire_cells.y);
    out.power = power;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let w = max(fwidth(in.wire), vec2<f32>(1e-5));
    let d = abs(fract(in.wire - 0.5) - 0.5) / w;
    let dm = min(d.x, d.y);
    let line = clamp(mesh.line_width * 0.5 + 0.5 - dm, 0.0, 1.0);
    let halo_r = max(mesh.halo_px, 1e-3);
    let halo = exp(-(dm * dm) / (halo_r * halo_r));

    let power = clamp(in.power, 0.0, 1.0);
    let color = textureSampleLevel(palette, palette_samp, vec2<f32>(power, mesh.palette_v), 0.0).rgb;
    let fill = mesh.fill_alpha * (0.25 + 0.75 * power);
    var rgb = color * (line * mesh.line_gain + halo * 0.4 * globals.glow + fill);
    var alpha = clamp(max(line, fill), 0.0, 1.0);

    // Emission fades into the fog toward the horizon (premultiplied).
    let f = fog_factor(distance(in.world, globals.camera_pos.xyz));
    rgb = mix(rgb, globals.fog_color * alpha, f);
    alpha = alpha * (1.0 - 0.5 * f);
    return vec4<f32>(rgb, alpha);
}
