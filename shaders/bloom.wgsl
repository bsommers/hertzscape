// bloom.wgsl — HDR post: bright pass, dual-kawase blur, ACES composite + scanlines/grain/CA (Hertzscape).
// Bind groups:
//   @group(0) @binding(0) uniform Globals            (shared, 128 B; exposure, glow, time, uv_flip)
//   @group(1) @binding(0) uniform BloomParams        (48 B)
//   @group(1) @binding(1) texture_2d<f32> src_tex    filterable; scene (bright/composite) or previous level
//   @group(1) @binding(2) sampler samp               linear, clamp-to-edge
//   @group(1) @binding(3) texture_2d<f32> bloom_tex  composite only: final upsampled bloom level
// Vertex input: @location(0) pos: vec2<f32> full-screen quad/triangle in NDC (vs_fullscreen).
// Entry points: vs_fullscreen (vertex); fs_bright, fs_down, fs_up, fs_composite (fragment).
// Chain: scene -> fs_bright (1/2 res) -> fs_down xN -> fs_up xN -> fs_composite (to the surface).
//   `texel` must be 1 / size of the texture bound as src_tex for each pass.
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

struct BloomParams {
    texel: vec2<f32>,        // 1 / src_tex size in px
    threshold: f32,          // bright-pass threshold (theme bloom.threshold)
    knee: f32,               // soft knee width
    intensity: f32,          // bloom add gain (theme bloom.intensity)
    radius: f32,             // kawase offset scale (theme bloom.radius)
    scanline: f32,           // scanline opacity (theme scanline.opacity)
    grain: f32,              // film grain amplitude (theme scanline.grain)
    aberration: f32,         // chromatic aberration at the corners, px
    vignette: f32,           // 0..1
    encode_srgb: f32,        // 1 = apply the sRGB OETF here (non-sRGB target, e.g. WebGL canvas)
    _pad0: f32,
};

@group(1) @binding(0) var<uniform> bloom: BloomParams;
@group(1) @binding(1) var src_tex: texture_2d<f32>;
@group(1) @binding(2) var samp: sampler;
@group(1) @binding(3) var bloom_tex: texture_2d<f32>;

struct FsIn {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@location(0) pos: vec2<f32>) -> FsIn {
    var out: FsIn;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5 * globals.uv_flip);
    return out;
}

fn src(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(src_tex, samp, uv, 0.0).rgb;
}

@fragment
fn fs_bright(in: FsIn) -> @location(0) vec4<f32> {
    // 4-tap box prefilter while halving resolution.
    let o = bloom.texel * 0.5;
    let c = 0.25 * (src(in.uv + vec2<f32>(-o.x, -o.y)) + src(in.uv + vec2<f32>(o.x, -o.y))
        + src(in.uv + vec2<f32>(-o.x, o.y)) + src(in.uv + vec2<f32>(o.x, o.y)));
    let b = max(c.r, max(c.g, c.b));
    let knee = max(bloom.knee, 1e-5);
    let soft = clamp(b - bloom.threshold + knee, 0.0, 2.0 * knee);
    let contrib = max(soft * soft / (4.0 * knee), b - bloom.threshold) / max(b, 1e-5);
    return vec4<f32>(c * contrib, 1.0);
}

@fragment
fn fs_down(in: FsIn) -> @location(0) vec4<f32> {
    let o = bloom.texel * (0.5 + bloom.radius);
    var c = src(in.uv) * 4.0;
    c += src(in.uv + vec2<f32>(-o.x, -o.y));
    c += src(in.uv + vec2<f32>(o.x, -o.y));
    c += src(in.uv + vec2<f32>(-o.x, o.y));
    c += src(in.uv + vec2<f32>(o.x, o.y));
    return vec4<f32>(c / 8.0, 1.0);
}

@fragment
fn fs_up(in: FsIn) -> @location(0) vec4<f32> {
    let o = bloom.texel * (0.5 + bloom.radius);
    var c = src(in.uv + vec2<f32>(-2.0 * o.x, 0.0));
    c += src(in.uv + vec2<f32>(2.0 * o.x, 0.0));
    c += src(in.uv + vec2<f32>(0.0, -2.0 * o.y));
    c += src(in.uv + vec2<f32>(0.0, 2.0 * o.y));
    c += src(in.uv + vec2<f32>(-o.x, -o.y)) * 2.0;
    c += src(in.uv + vec2<f32>(o.x, -o.y)) * 2.0;
    c += src(in.uv + vec2<f32>(-o.x, o.y)) * 2.0;
    c += src(in.uv + vec2<f32>(o.x, o.y)) * 2.0;
    return vec4<f32>(c / 12.0, 1.0);
}

// Narkowicz ACES filmic fit.
fn aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_oetf(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

// PCG hash -> [0,1).
fn hash(p: vec2<u32>, t: u32) -> f32 {
    var v = p.x * 1973u + p.y * 9277u + t * 26699u;
    v = v * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return f32((w >> 22u) ^ w) / 4294967296.0;
}

@fragment
fn fs_composite(in: FsIn) -> @location(0) vec4<f32> {
    // Chromatic aberration: R and B pulled apart radially, strongest at the corners.
    let dir = in.uv - 0.5;
    let off = dir * 2.0 * bloom.aberration * bloom.texel;
    let scene = vec3<f32>(
        textureSampleLevel(src_tex, samp, in.uv + off, 0.0).r,
        textureSampleLevel(src_tex, samp, in.uv, 0.0).g,
        textureSampleLevel(src_tex, samp, in.uv - off, 0.0).b,
    );
    let glow = textureSampleLevel(bloom_tex, samp, in.uv, 0.0).rgb;
    let hdr = (scene + glow * bloom.intensity * globals.glow) * max(globals.exposure, 0.0);
    var c = aces(hdr);

    // Scanlines (per output row), vignette, film grain.
    let row = floor(in.clip.y); // floor: clip.y sits on pixel centres (k+0.5); cos(row*pi) would be 0 everywhere
    let scan = 1.0 - bloom.scanline * (0.5 + 0.5 * cos(row * 3.14159265));
    let vig = 1.0 - bloom.vignette * dot(dir, dir) * 2.0;
    c = c * scan * clamp(vig, 0.0, 1.0);
    let n = hash(vec2<u32>(in.clip.xy), u32(globals.time * 60.0)) - 0.5;
    c = clamp(c + vec3<f32>(n * bloom.grain), vec3<f32>(0.0), vec3<f32>(1.0));
    c = select(c, srgb_oetf(c), bloom.encode_srgb > 0.5);
    return vec4<f32>(c, 1.0);
}
