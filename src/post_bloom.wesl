// WildStar HDR Bloom pyramid:
// Downsample1_2PS -> BrightPassPS -> 5-level 13-tap GaussianBlurPS -> AccPS.
import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_render::view::View;

struct ScreenColor {
    sepia: vec4<f32>,
    controls: vec4<f32>,
    bloom: vec4<f32>,
    scatter: vec4<f32>,
}

struct WorldColor {
    screen: ScreenColor,
    lut_weights: vec4<f32>,
    to_sun: vec4<f32>,
    flags: vec4<u32>,
}

@group(0) @binding(0) var t0: texture_2d<f32>;
@group(0) @binding(1) var t1: texture_2d<f32>;
@group(0) @binding(2) var t2: texture_2d<f32>;
@group(0) @binding(3) var t3: texture_2d<f32>;
@group(0) @binding(4) var t4: texture_2d<f32>;
@group(0) @binding(5) var linear_sampler: sampler;
@group(0) @binding(6) var<uniform> view: View;
@group(0) @binding(7) var<uniform> settings: WorldColor;

// Downsample1_2PS variant 1 (full-res scene -> half-res HDR clamped to WildStar's [0..4] range,
// masked to the 3D camera viewport so UI clear color never bleeds into the bloom pyramid).
@fragment
fn downsample_scene(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let full_size = vec2<f32>(textureDimensions(t0));
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    if any(in.uv < vp_min) || any(in.uv > vp_max) {
        return vec4<f32>(0.0);
    }
    let half_texel = 0.5 / full_size;
    let clamped_uv = clamp(in.uv, vp_min + half_texel, max(vp_max - half_texel, vp_min + half_texel));
    let rgb = clamp(textureSampleLevel(t0, linear_sampler, clamped_uv, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(4.0));
    return vec4<f32>(rgb, 1.0);
}

// Downsample1_2PS variant 0 (mip N -> mip N+1).
@fragment
fn downsample_mip(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let rgb = textureSampleLevel(t0, linear_sampler, in.uv, 0.0).rgb;
    return vec4<f32>(rgb, 0.0);
}

// BrightPassPS (SM4 variants 0..3):
// pow(|rgb * 0.25|, BloomExp) * 4.0 - BloomBright, followed by WildStar's [1..4] div_sat soft-knee.
@fragment
fn bright_pass(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let rgb = clamp(textureSampleLevel(t0, linear_sampler, in.uv, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(4.0));
    let bloom_bright = settings.screen.bloom.x;
    let bloom_exp = max(settings.screen.bloom.z, 1e-4);

    var extracted: vec3<f32>;
    if abs(bloom_exp - 1.0) > 1e-5 {
        extracted = pow(abs(rgb * 0.25), vec3<f32>(bloom_exp)) * 4.0 - vec3<f32>(bloom_bright);
    } else {
        extracted = rgb - vec3<f32>(bloom_bright);
    }
    extracted = max(extracted, vec3<f32>(0.0));

    let m = clamp(max(max(extracted.r, extracted.g), max(extracted.b, 1.0)), 1.0, 4.0);
    let compressed = clamp(extracted / m, vec3<f32>(0.0), vec3<f32>(1.0));
    let packed_a = clamp((m - 1.0) * 0.33333334, 0.0, 1.0);
    return vec4<f32>(compressed, packed_a);
}

// Separable 13-tap bilinear GaussianBlurPS (taps = 13, sigma = 2.1666667 = 13/6).
fn gaussian_blur_13(uv: vec2<f32>, step_uv: vec2<f32>) -> vec4<f32> {
    const W0: f32 = 0.18458359;
    const W12: f32 = 0.28648485;
    const W34: f32 = 0.10435718;
    const W56: f32 = 0.01686617;

    const O12: f32 = 1.42079112;
    const O34: f32 = 3.32178906;
    const O56: f32 = 5.23656633;

    var acc = textureSampleLevel(t0, linear_sampler, uv, 0.0) * W0;
    acc += (textureSampleLevel(t0, linear_sampler, uv - step_uv * O12, 0.0)
        + textureSampleLevel(t0, linear_sampler, uv + step_uv * O12, 0.0)) * W12;
    acc += (textureSampleLevel(t0, linear_sampler, uv - step_uv * O34, 0.0)
        + textureSampleLevel(t0, linear_sampler, uv + step_uv * O34, 0.0)) * W34;
    acc += (textureSampleLevel(t0, linear_sampler, uv - step_uv * O56, 0.0)
        + textureSampleLevel(t0, linear_sampler, uv + step_uv * O56, 0.0)) * W56;
    return acc;
}

@fragment
fn blur_horizontal(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let inv_w = 1.0 / max(f32(textureDimensions(t0).x), 1.0);
    return gaussian_blur_13(in.uv, vec2<f32>(inv_w, 0.0));
}

@fragment
fn blur_vertical(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let inv_h = 1.0 / max(f32(textureDimensions(t0).y), 1.0);
    return gaussian_blur_13(in.uv, vec2<f32>(0.0, inv_h));
}

// AccPS (frame + 0x8D0): averages all 5 blurred mip levels (1/4 .. 1/64) and scales by saturate(BloomAdd).
@fragment
fn accumulate_bloom(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let b0 = textureSampleLevel(t0, linear_sampler, in.uv, 0.0);
    let b1 = textureSampleLevel(t1, linear_sampler, in.uv, 0.0);
    let b2 = textureSampleLevel(t2, linear_sampler, in.uv, 0.0);
    let b3 = textureSampleLevel(t3, linear_sampler, in.uv, 0.0);
    let b4 = textureSampleLevel(t4, linear_sampler, in.uv, 0.0);
    let bloom_add = clamp(settings.screen.bloom.y, 0.0, 1.0);
    return (b0 + b1 + b2 + b3 + b4) * (0.20 * bloom_add);
}
