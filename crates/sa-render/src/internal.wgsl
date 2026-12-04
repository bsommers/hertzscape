// internal.wgsl — renderer-local helpers for sa-render only (not part of the shared shader set,
// no GLSL twin): accumulation blit and the horizon sky gradient behind 3D views.

struct BlitOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var blit_tex: texture_2d<f32>;
@group(0) @binding(1) var blit_samp: sampler;

@vertex
fn vs_blit(@location(0) pos: vec2<f32>) -> BlitOut {
    var out: BlitOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = vec2<f32>(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return out;
}

@fragment
fn fs_blit(in: BlitOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(blit_tex, blit_samp, in.uv, 0.0).rgb, 1.0);
}

struct SkyParams {
    top: vec4<f32>,      // linear rgb at the top of the view
    fog: vec4<f32>,      // linear fog colour (matches Globals.fog_color at the horizon)
    horizon: vec4<f32>,  // linear rgb of the horizon glow
    shape: vec4<f32>,    // x = horizon NDC y, y = glow height (NDC), z = glow gain
};

@group(0) @binding(0) var<uniform> sky: SkyParams;

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@location(0) pos: vec2<f32>) -> SkyOut {
    var out: SkyOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.ndc = pos;
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let h = (in.ndc.y - sky.shape.x) / max(sky.shape.y, 1e-3);
    let above = max(h, 0.0);
    let glow = exp(-above * 5.0) * sky.shape.z * 0.5;
    let band = exp(-abs(h) * 40.0) * sky.shape.z;
    let rgb = mix(sky.fog.rgb, sky.top.rgb, clamp(above * 2.5, 0.0, 1.0)) + sky.horizon.rgb * (glow + band);
    return vec4<f32>(rgb, 1.0);
}
