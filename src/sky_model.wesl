import bevy_pbr::render::{mesh_functions, mesh_view_bindings::view};

struct SkyModelParams {
    tint: vec4<f32>,
    layers: array<vec4<f32>, 4>,
    enabled: vec4<f32>,
    fallback_weights: vec4<f32>,
    cutoff: f32,
    use_texture_alpha: u32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var color_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var color_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> material: SkyModelParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var color_texture1: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var color_sampler1: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var color_texture2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(6) var color_sampler2: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(7) var color_texture3: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(8) var color_sampler3: sampler;

struct SkyVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) weights: vec4<f32>,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) weights: vec4<f32>,
    @builtin(instance_index) instance_index: u32,
) -> SkyVertex {
    let world = mesh_functions::get_world_from_local(instance_index);
    let direction = (world * vec4<f32>(position, 0.0)).xyz;
    let view_direction = (view.view_from_world * vec4<f32>(direction, 0.0)).xyz;
    let clip = view.clip_from_view * vec4<f32>(view_direction, 1.0);
    return SkyVertex(vec4<f32>(clip.xy, 0.0, clip.w), uv, color, weights);
}

@fragment
fn fragment(input: SkyVertex) -> @location(0) vec4<f32> {
    // Keep the coverage assigned to empty slots transparent. Normalizing only
    // the textured slots would restore full opacity at the edge of a cirrus card.
    let total = dot(input.weights, vec4<f32>(1.0));
    let single_base_layer = material.enabled.x == 1.0 && dot(material.enabled, vec4<f32>(1.0)) == 1.0;
    let weights = select(material.fallback_weights,
        input.weights * material.enabled / max(total, 1e-6), total > 0.0 && !single_base_layer);
    let layer0 = textureSample(color_texture, color_sampler, input.uv);
    let layer1 = textureSample(color_texture1, color_sampler1, input.uv);
    let layer2 = textureSample(color_texture2, color_sampler2, input.uv);
    let layer3 = textureSample(color_texture3, color_sampler3, input.uv);
    let source = (layer0 * material.layers[0] * weights.x
        + layer1 * material.layers[1] * weights.y
        + layer2 * material.layers[2] * weights.z
        + layer3 * material.layers[3] * weights.w) * input.color;
    let cutoff = max(material.cutoff, select(0.0, 1.0 / 255.0, material.use_texture_alpha != 0u));
    if source.a < cutoff {
        discard;
    }
    let opacity = dot(weights, vec4<f32>(material.layers[0].a, material.layers[1].a,
        material.layers[2].a, material.layers[3].a));
    let alpha = material.tint.a * select(opacity, source.a, material.use_texture_alpha != 0u);
    let rgb = source.rgb * material.tint.rgb / max(dot(weights, vec4<f32>(1.0)), 1e-6);
    @if(BLEND_PREMULTIPLIED_ALPHA) {
        return vec4<f32>(rgb * alpha, 0.0);
    }
    @if(BLEND_MULTIPLY) {
        return vec4<f32>(rgb * alpha, alpha);
    }
    return vec4<f32>(rgb, alpha);
}
