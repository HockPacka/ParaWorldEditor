// WildStar scatterPS (SM4 program 1, frame + 0x8E0) radial light-shaft pass and scene composite.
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

@group(0) @binding(0) var tex0: texture_2d<f32>;
@group(0) @binding(1) var tex1: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> view: View;
@group(0) @binding(4) var<uniform> settings: WorldColor;

// Projects the directional sun vector into ViewTarget UV space and returns (sun_uv.x, sun_uv.y, facing_fade).
fn project_sun_uv(full_size: vec2<f32>) -> vec3<f32> {
    if settings.to_sun.w <= 0.0 {
        return vec3<f32>(0.5, 0.5, 0.0);
    }
    let to_sun = normalize(settings.to_sun.xyz);
    let view_sun = (view.view_from_world * vec4<f32>(to_sun, 0.0)).xyz;
    let forward_cos = -normalize(view_sun).z;
    if forward_cos <= 0.02 {
        return vec3<f32>(0.5, 0.5, 0.0);
    }
    let fade = smoothstep(0.02, 0.22, forward_cos);
    let clip = view.clip_from_view * vec4<f32>(view_sun, 1.0);
    let ndc = clip.xy / max(clip.w, 1e-4);
    let sun_vp_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let sun_tex_uv = (view.viewport.xy + sun_vp_uv * view.viewport.zw) / max(full_size, vec2<f32>(1.0));
    return vec3<f32>(sun_tex_uv, fade);
}

// scatterPS_ps_4_0_001: tex0 = quarter-res scatter_mask, tex1 = full-res scene (for exact ViewTarget dimensions).
@fragment
fn scatter_raymarch(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let full_size = vec2<f32>(textureDimensions(tex1));
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    if any(in.uv < vp_min) || any(in.uv > vp_max) {
        return vec4<f32>(0.0);
    }

    let sun = project_sun_uv(full_size);
    if sun.z <= 0.0 {
        return vec4<f32>(0.0);
    }

    let decay = clamp(settings.screen.scatter.x, 0.0, 1.0);
    let weight = max(settings.screen.scatter.y, 0.0);
    let exposure = max(settings.screen.scatter.z, 0.0);

    // Exact scatterPS_ps_4_0_001 radial step formulation (max_dist = 1.0, inv_steps = 1/48).
    let delta = sun.xy - in.uv;
    let dist = length(delta);
    let max_dist = 1.0;
    let inv_steps = 1.0 / 48.0;
    let step_len = max(min(dist, max_dist) * inv_steps, 1e-5);
    let step_count_f = clamp(dist / step_len, 1.0, 64.0);
    let step_count = i32(step_count_f);
    let dir = select(vec2<f32>(0.0), delta / dist, dist > 1e-5);

    var sample_uv = in.uv;
    var illumination_decay = 1.0;
    var accum = vec3<f32>(0.0);
    for (var i = 0; i < step_count; i = i + 1) {
        let clamped_uv = clamp(sample_uv, vp_min, vp_max);
        let tap = textureSampleLevel(tex0, linear_sampler, clamped_uv, 0.0);
        let decoded = tap.rgb * (tap.a * 3.0 + 1.0);
        accum += decoded * weight * illumination_decay;
        sample_uv += dir * step_len;
        illumination_decay *= decay;
    }

    let scaled = (accum / max(trunc(step_count_f), 1.0)) * exposure * sun.z;
    let m = clamp(max(max(scaled.r, scaled.g), max(scaled.b, 1.0)), 1.0, 4.0);
    return vec4<f32>(clamp(scaled / m, vec3<f32>(0.0), vec3<f32>(1.0)), clamp((m - 1.0) * 0.33333334, 0.0, 1.0));
}

// Composites quarter-res scatter_out (tex1) onto full-res scene (tex0) weighted by Screen.Alpha.
@fragment
fn scatter_composite(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let source = textureLoad(tex0, vec2<i32>(in.position.xy), 0);
    let full_size = vec2<f32>(textureDimensions(tex0));
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    if any(in.uv < vp_min) || any(in.uv > vp_max) {
        return source;
    }
    let alpha = clamp(settings.screen.scatter.w, 0.0, 1.0);
    let shaft = textureSampleLevel(tex1, linear_sampler, in.uv, 0.0).rgb;
    return vec4<f32>(source.rgb + shaft * alpha, source.a);
}
