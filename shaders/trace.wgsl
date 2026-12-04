// trace.wgsl — 2D spectrum / scope polyline as instanced screen-space quads (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals      (shared, 128 B)
//   @group(1) @binding(0) uniform TraceParams  (48 B)
// Vertex inputs (vertex buffers, no storage buffers so it also runs on WebGL2):
//   @location(0) corner: vec2<f32>  per-vertex, 6 vertices (2 triangles): x in {0,1} = segment
//                                   start/end, y in {-1,1} = side
//   @location(1) p0: vec2<f32>      per-instance, segment start in data space [0,1]^2
//   @location(2) p1: vec2<f32>      per-instance, segment end   in data space [0,1]^2
//   (instance i = points[i] -> points[i+1]; draw N-1 instances for N points)
// Entry points: vs_main (vertex), fs_main (fragment).
// Output: premultiplied HDR rgba with round caps, AA core and gaussian glow (blend additively).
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

struct TraceParams {
    rect: vec4<f32>,         // NDC x0, y0, x1, y1 that data space [0,1]^2 maps into
    color: vec4<f32>,        // linear rgb, a = intensity
    width_px: f32,           // core line width
    glow_px: f32,            // gaussian glow radius
    core_white: f32,         // how much the core burns toward white
    _pad0: f32,
};

@group(1) @binding(0) var<uniform> trace: TraceParams;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,                       // (along, across) in px
    @location(1) @interpolate(flat) seg_len: f32,        // segment length in px
};

@vertex
fn vs_main(
    @location(0) corner: vec2<f32>,
    @location(1) p0: vec2<f32>,
    @location(2) p1: vec2<f32>,
) -> VsOut {
    let res = max(globals.resolution, vec2<f32>(1.0));
    let a = (mix(trace.rect.xy, trace.rect.zw, p0) * 0.5 + 0.5) * res;
    let b = (mix(trace.rect.xy, trace.rect.zw, p1) * 0.5 + 0.5) * res;
    let d = b - a;
    let len = length(d);
    let dir = select(vec2<f32>(1.0, 0.0), d / max(len, 1e-6), len > 1e-4);
    let nrm = vec2<f32>(-dir.y, dir.x);
    let r = trace.width_px * 0.5 + max(trace.glow_px, 0.0) * 2.0 + 1.0;
    let along = mix(-r, len + r, corner.x);
    let across = corner.y * r;
    let p = a + dir * along + nrm * across;
    var out: VsOut;
    out.clip = vec4<f32>(p / res * 2.0 - 1.0, 0.0, 1.0);
    out.local = vec2<f32>(along, across);
    out.seg_len = len;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let ext = vec2<f32>(max(-in.local.x, 0.0) + max(in.local.x - in.seg_len, 0.0), in.local.y);
    let d = length(ext);
    let core = clamp(trace.width_px * 0.5 + 0.5 - d, 0.0, 1.0);
    let g = max(trace.glow_px, 1e-3);
    let halo = exp(-(d * d) / (g * g)) * globals.glow;
    let k = trace.color.a;
    let rgb = trace.color.rgb * k * (core + 0.5 * halo) + vec3<f32>(core * trace.core_white * k);
    return vec4<f32>(rgb, clamp(core + 0.5 * halo, 0.0, 1.0));
}
