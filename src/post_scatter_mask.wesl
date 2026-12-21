// Depth-masked solar corona extraction feeding WildStar's scatterPS radial light-shaft pass.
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

@if(MULTISAMPLED)
@group(0) @binding(0) var scene_depth: texture_depth_multisampled_2d;
@else
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var scene_color: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> view: View;
@group(0) @binding(4) var<uniform> settings: WorldColor;

fn extract_mask(uv: vec2<f32>, depth: f32, full_size: vec2<f32>) -> vec4<f32> {
    if settings.to_sun.w <= 0.0 {
        return vec4<f32>(0.0);
    }
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    if any(uv < vp_min) || any(uv > vp_max) {
        return vec4<f32>(0.0);
    }
    // In Bevy's reverse-Z depth buffer, 0.0 is the cleared far plane (sky dome & celestials).
    // Any positive depth belongs to opaque terrain, clutter, or props that occlude sun shafts.
    if depth > 0.0 {
        return vec4<f32>(0.0);
    }

    let vp_uv = (uv * full_size - view.viewport.xy) / max(view.viewport.zw, vec2<f32>(1.0));
    let ndc = vp_uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let near_view = view.view_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let ray_world = normalize((view.world_from_view * vec4<f32>(near_view.xyz / near_view.w, 0.0)).xyz);
    let to_sun = normalize(settings.to_sun.xyz);
    let mu = max(dot(ray_world, to_sun), 0.0);
    let corona = pow(mu, 96.0) * 0.85 + pow(mu, 16.0) * 0.15;
    if corona <= 1e-4 {
        return vec4<f32>(0.0);
    }

    let hdr = clamp(textureSampleLevel(scene_color, linear_sampler, uv, 0.0).rgb, vec3<f32>(0.0), vec3<f32>(4.0)) * corona;
    // WildStar RGBM [0..4] packing read by scatterPS (mad a, 3.0, 1.0; mul rgb, a).
    let m = clamp(max(max(hdr.r, hdr.g), max(hdr.b, 1.0)), 1.0, 4.0);
    return vec4<f32>(clamp(hdr / m, vec3<f32>(0.0), vec3<f32>(1.0)), clamp((m - 1.0) * 0.33333334, 0.0, 1.0));
}

@if(MULTISAMPLED)
@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let dims = textureDimensions(scene_depth);
    let full_size = vec2<f32>(dims);
    let px = clamp(vec2<i32>(in.uv * full_size), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));
    return extract_mask(in.uv, textureLoad(scene_depth, px, 0), full_size);
}
@else
@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let dims = textureDimensions(scene_depth);
    let full_size = vec2<f32>(dims);
    let px = clamp(vec2<i32>(in.uv * full_size), vec2<i32>(0), vec2<i32>(dims) - vec2<i32>(1));
    return extract_mask(in.uv, textureLoad(scene_depth, px, 0), full_size);
}
