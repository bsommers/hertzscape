// points.wgsl — constellation points: gaussian sprites with phosphor persistence (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals      (shared, 128 B)
//   @group(1) @binding(0) uniform PointParams  (48 B)
// Vertex inputs:
//   vs_point: @location(0) corner: vec2<f32>  per-vertex quad corner in [-1,1]^2 (6 vertices)
//             @location(1) point: vec4<f32>   per-instance (x, y in data space [0,1]^2, intensity, age)
//   vs_fade:  @location(0) pos: vec2<f32>     full-screen quad/triangle in NDC
// Entry points: vs_point/fs_point draw sprites (blend additively into a persistent accumulation
//   target); vs_fade/fs_fade run first each frame with blend (src_alpha, one_minus_src_alpha)
//   so the accumulation decays to `persistence` of its previous value.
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

struct PointParams {
    rect: vec4<f32>,         // NDC x0, y0, x1, y1 that data space maps into
    color: vec4<f32>,        // linear rgb, a = intensity
    size_px: f32,            // sprite radius in px
    persistence: f32,        // fraction of the accumulation kept per frame (0..1)
    age_decay: f32,          // per-point fade: weight *= exp(-age * age_decay)
    _pad0: f32,
};

@group(1) @binding(0) var<uniform> pts: PointParams;

struct PointOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) corner: vec2<f32>,
    @location(1) weight: f32,
};

@vertex
fn vs_point(@location(0) corner: vec2<f32>, @location(1) point: vec4<f32>) -> PointOut {
    let res = max(globals.resolution, vec2<f32>(1.0));
    let center = mix(pts.rect.xy, pts.rect.zw, point.xy);
    var out: PointOut;
    out.clip = vec4<f32>(center + corner * pts.size_px * 2.0 / res, 0.0, 1.0);
    out.corner = corner;
    out.weight = max(point.z, 0.0) * exp(-max(point.w, 0.0) * pts.age_decay);
    return out;
}

@fragment
fn fs_point(in: PointOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.corner, in.corner);
    let halo = exp(-r2 * 4.0);
    let core = exp(-r2 * 24.0);
    let k = pts.color.a * in.weight;
    let rgb = pts.color.rgb * k * (halo * globals.glow + core) + vec3<f32>(core * 0.3 * k);
    return vec4<f32>(rgb, clamp(halo * in.weight, 0.0, 1.0));
}

struct FadeOut {
    @builtin(position) clip: vec4<f32>,
};

@vertex
fn vs_fade(@location(0) pos: vec2<f32>) -> FadeOut {
    var out: FadeOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    return out;
}

@fragment
fn fs_fade() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0 - clamp(pts.persistence, 0.0, 1.0));
}
