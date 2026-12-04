// grid_floor.wgsl — infinite Tron floor grid (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals    (shared, 128 B)
//   @group(1) @binding(0) uniform GridParams (80 B)
// Vertex input: @location(0) pos: vec2<f32> in [-1,1]^2 (one quad, 2 triangles). The plane is
//   re-centred under the camera every frame, so with fog it reads as infinite.
// Entry points: vs_main (vertex), fs_main (fragment).
// Output: opaque HDR rgb (alpha 1). Major/minor lines are anti-aliased with fwidth, fade out
//   before they alias at the horizon, glow, pulse with `globals.energy`, and fog to the horizon.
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

struct GridParams {
    floor_color: vec4<f32>,  // rgb floor base, a = floor gain
    major_color: vec4<f32>,  // rgb, a = major line gain
    minor_color: vec4<f32>,  // rgb, a = minor line gain
    major_spacing: f32,      // world units between major lines
    minor_spacing: f32,      // world units between minor lines
    line_width: f32,         // px
    extent: f32,             // world half-size of the camera-centred quad
    floor_y: f32,            // world height of the floor plane
    pulse_speed: f32,        // world units / s of the outgoing energy ring
    pulse_gain: f32,         // how much energy brightens the grid
    halo_px: f32,            // glow radius around major lines, px
};

@group(1) @binding(0) var<uniform> grid: GridParams;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>) -> VsOut {
    let xz = globals.camera_pos.xz + pos * grid.extent;
    let world = vec3<f32>(xz.x, grid.floor_y, xz.y);
    var out: VsOut;
    out.clip = globals.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    return out;
}

// Anti-aliased line coverage for a unit-spaced grid in `coord`. Returns (coverage, px distance).
fn grid_line(coord: vec2<f32>, width_px: f32) -> vec2<f32> {
    let w = max(fwidth(coord), vec2<f32>(1e-5));
    let d = abs(fract(coord - 0.5) - 0.5) / w;
    let dm = min(d.x, d.y);
    let cov = clamp(width_px * 0.5 + 0.5 - dm, 0.0, 1.0);
    // Cells smaller than ~2 px would alias into moire: fade them out.
    let fade = clamp(2.0 - 2.0 * max(w.x, w.y), 0.0, 1.0);
    return vec2<f32>(cov * fade, dm + (1.0 - fade) * 1e4);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.world.xz;
    let minor = grid_line(p / max(grid.minor_spacing, 1e-4), grid.line_width);
    let major = grid_line(p / max(grid.major_spacing, 1e-4), grid.line_width * 1.5);
    let halo_r = max(grid.halo_px, 1e-3);
    let halo = exp(-(major.y * major.y) / (halo_r * halo_r));

    // Energy pulse: rings travelling outward from the origin plus an overall lift.
    let period = max(grid.major_spacing, 1e-4) * 8.0;
    let phase = (length(p) - globals.time * grid.pulse_speed) / period;
    let ring = pow(0.5 + 0.5 * cos(6.2831853 * phase), 12.0);
    let pulse = 1.0 + clamp(globals.energy, 0.0, 1.0) * grid.pulse_gain * (0.35 + ring);

    var rgb = grid.floor_color.rgb * grid.floor_color.a;
    rgb += grid.minor_color.rgb * (minor.x * grid.minor_color.a) * pulse;
    rgb += grid.major_color.rgb * (major.x * grid.major_color.a + halo * 0.3 * globals.glow) * pulse;

    let f = fog_factor(distance(in.world, globals.camera_pos.xyz));
    rgb = mix(rgb, globals.fog_color, f);
    return vec4<f32>(rgb, 1.0);
}
