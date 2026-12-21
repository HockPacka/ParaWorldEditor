// Ground clutter like ClutterVS/ClutterPS: texture times the baked vertex colour
// (model colour and ground tint), lit like the terrain. No vertex animation.
import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, main_pass_post_lighting_processing},
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::{lights, view},
    shadows::fetch_directional_shadow,
};

struct ClutterParams {
    sh: array<vec4<f32>, 9>,
    /// x: sky ambient strength, y: 1 when the MaterialData ramp is bound.
    lighting: vec4<f32>,
    /// x: strength of the additive layer tint.
    tint: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> clutter: ClutterParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var ramp_map: texture_2d<f32>;

fn native_ambient(n: vec3<f32>) -> vec3<f32> {
    var c = clutter.sh[0].rgb * 0.2820948;
    c += (clutter.sh[1].rgb * (-0.48860252 * n.y) + clutter.sh[2].rgb * (0.48860252 * n.z)
        + clutter.sh[3].rgb * (-0.48860252 * n.x)) * 0.6666667;
    c += (clutter.sh[4].rgb * (1.0925485 * n.x * n.y) + clutter.sh[5].rgb * (-1.0925485 * n.y * n.z)
        + clutter.sh[6].rgb * (0.31539157 * (3.0 * n.z * n.z - 1.0))
        + clutter.sh[7].rgb * (-1.0925485 * n.x * n.z)
        + clutter.sh[8].rgb * (0.54627424 * (n.x * n.x - n.y * n.y))) * 0.25;
    return max(c, vec3<f32>(0.0));
}

@fragment
fn fragment(
    vertex_output: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var pbr_input = pbr_input_from_standard_material(vertex_output, is_front);
    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );
    let n = pbr_input.N;
    var light = native_ambient(n) * clutter.lighting.x;
    if (lights.n_directional_lights > 0u) {
        let sun = lights.directional_lights[0];
        // 3135.7 = sky::SUN_UNIT
        let colour = pow(max(sun.color.rgb / 3135.7, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        let u = clamp(dot(n, sun.direction_to_light) * 0.5 + 0.5, 0.0, 1.0);
        var diffuse = clamp(u * 2.0 - 1.0, 0.0, 1.0);
        if (clutter.lighting.y > 0.0) {
            let size = textureDimensions(ramp_map);
            diffuse = textureLoad(ramp_map, vec2<u32>(u32(u * f32(size.x - 1u) + 0.5), 0u), 0).x;
        }
        var shadow = 1.0;
        if ((sun.flags & 1u) != 0u) {
            let view_z = dot(vec4<f32>(view.view_from_world[0].z, view.view_from_world[1].z,
                view.view_from_world[2].z, view.view_from_world[3].z), pbr_input.world_position);
            shadow = fetch_directional_shadow(0u, pbr_input.world_position, n, view_z, vertex_output.position.xy);
        }
        light += colour * diffuse * shadow;
    }
    var albedo = pow(max(pbr_input.material.base_color.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    // Layer colour above the plant's own layer, packed as r*256+g and b (8 bit each).
    @if(VERTEX_UVS_B)
    {
        let packed = round(vertex_output.uv_b);
        let r = floor(packed.x / 256.0);
        let add = vec3<f32>(r, packed.x - r * 256.0, packed.y) / 255.0 * 2.0;
        albedo += add * clutter.tint.x;
    }
    var out: FragmentOutput;
    out.color = vec4<f32>(pow(albedo * light, vec3<f32>(2.2)), 1.0);
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
