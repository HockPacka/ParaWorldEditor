import bevy_pbr::render::{
    mesh_functions,
    view_transformations::position_world_to_clip,
};
import bevy_pbr::render::mesh_view_bindings::view;

struct CloudGradient {
    coefficients: array<vec4<f32>, 9>,
    bands: array<vec4<f32>, 16>,
}

struct CloudParams {
    gradient: CloudGradient,
    sun_direction: vec4<f32>,
    // Alpha selects the dedicated cloud path versus ordinary M3 diffuse.
    sun_color: vec4<f32>,
    tint: vec4<f32>,
    fog: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var cloud_texture: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var cloud_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var<uniform> cloud: CloudParams;

struct CloudVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) direction: vec3<f32>,
}

@vertex
fn vertex(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @builtin(instance_index) instance_index: u32,
) -> CloudVertex {
    let world = mesh_functions::get_world_from_local(instance_index);
    let world_position = mesh_functions::mesh_position_local_to_world(world, vec4<f32>(position, 1.0));
    var out: CloudVertex;
    // At clear depth, opaque terrain and props occlude the cloud field.
    // Clouds read depth only, so their alpha blends still follow transparent sort order.
    let clip = position_world_to_clip(world_position.xyz);
    out.position = vec4<f32>(clip.xy, 0.0, clip.w);
    out.direction = world_position.xyz - view.world_from_view[3].xyz;
    out.uv = uv;
    return out;
}

@fragment
fn fragment(input: CloudVertex) -> @location(0) vec4<f32> {
    let source = textureSample(cloud_texture, cloud_sampler, input.uv);
    if cloud.sun_color.w < 0.5 {
        return source * cloud.tint;
    }

    let d = normalize(input.direction);
    let basis = array<f32, 9>(
        0.2820948, -0.48860252 * d.y, 0.48860252 * d.z, -0.48860252 * d.x,
        1.0925485 * d.x * d.y, -1.0925485 * d.y * d.z, 0.31539157 * (3.0 * d.z * d.z - 1.0),
        -1.0925485 * d.x * d.z, 0.54627424 * (d.x * d.x - d.y * d.y),
    );
    var lighting = vec3<f32>(0.0);
    for (var k = 0u; k < 9u; k++) {
        lighting += cloud.gradient.coefficients[k].rgb * basis[k];
    }

    let index = saturate(source.r) * 15.0;
    var lookup = vec3<f32>(0.0);
    for (var band = 0u; band < 16u; band++) {
        lookup += cloud.gradient.bands[band].rgb * saturate(1.0 - abs(index - f32(band)));
    }
    let highlight = saturate(dot(d, cloud.sun_direction.xyz) - 0.8660254)
        * source.g * 7.464102;
    let alpha = source.a * cloud.tint.a;
    let rgb = lookup * cloud.tint.rgb * (lighting * 2.0) + highlight * cloud.sun_color.rgb;
    return vec4<f32>(mix(cloud.fog.rgb, rgb, max(alpha, cloud.fog.a)), alpha);
}
