// LandWaterPS: four scrolling WorldWaterLayer textures blended by the vertex
// weights, Fresnel over the refracted scene, water colour lit by sun and sky.
// The refraction is plain alpha blending, so there is no screen distortion.
import bevy_pbr::render::{
    mesh_view_bindings::{globals, lights, view},
    forward_io::VertexOutput,
    shadows::fetch_directional_shadow,
};

struct WaterParams {
    /// xy: UV basis (rotation times scale), z: scroll speed, w: unused.
    uv: array<vec4<f32>, 4>,
    /// x: frequency, y: magnitude, z: rotation, w: phase.
    osc: array<vec4<f32>, 4>,
    /// x: min layer weight, y: max layer weight, z: weight phase.
    weight: array<vec4<f32>, 4>,
    sh: array<vec4<f32>, 9>,
    /// x: sky ambient strength, y: 1 = tint the water so the editor shows it.
    lighting: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> water: WaterParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(1) var colour_0: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(2) var colour_1: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(3) var colour_2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(4) var colour_3: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(5) var normal_0: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(6) var normal_1: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(7) var normal_2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(8) var normal_3: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(9) var water_sampler: sampler;

fn sky_light(n: vec3<f32>) -> vec3<f32> {
    var c = water.sh[0].rgb * 0.2820948;
    c += (water.sh[1].rgb * (-0.48860252 * n.y) + water.sh[2].rgb * (0.48860252 * n.z)
        + water.sh[3].rgb * (-0.48860252 * n.x)) * 0.6666667;
    c += (water.sh[4].rgb * (1.0925485 * n.x * n.y) + water.sh[5].rgb * (-1.0925485 * n.y * n.z)
        + water.sh[6].rgb * (0.31539157 * (3.0 * n.z * n.z - 1.0))
        + water.sh[7].rgb * (-1.0925485 * n.x * n.z)
        + water.sh[8].rgb * (0.54627424 * (n.x * n.x - n.y * n.y))) * 0.25;
    return max(c, vec3<f32>(0.0)) * water.lighting.x;
}

fn layer_uv(uv: vec2<f32>, k: u32) -> vec2<f32> {
    let basis = water.uv[k].xy;
    let turned = vec2<f32>(basis.x * uv.x - basis.y * uv.y, basis.y * uv.x + basis.x * uv.y);
    let osc = water.osc[k];
    let sway = vec2<f32>(cos(osc.z), sin(osc.z)) * (osc.y * sin(globals.time * osc.x + osc.w));
    return turned + vec2<f32>(water.uv[k].z * globals.time, 0.0) + sway;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    // Vertex colour carries the blend weights, UV1.x the water depth.
    let blend = in.color;
    var colour = vec4<f32>(0.0);
    var bump = vec3<f32>(0.0);
    for (var k = 0u; k < 4u; k++) {
        let uv = layer_uv(in.uv, k);
        let dx = dpdx(uv);
        let dy = dpdy(uv);
        var c: vec4<f32>;
        var n: vec4<f32>;
        switch k {
            case 0u: {
                c = textureSampleGrad(colour_0, water_sampler, uv, dx, dy);
                n = textureSampleGrad(normal_0, water_sampler, uv, dx, dy);
            }
            case 1u: {
                c = textureSampleGrad(colour_1, water_sampler, uv, dx, dy);
                n = textureSampleGrad(normal_1, water_sampler, uv, dx, dy);
            }
            case 2u: {
                c = textureSampleGrad(colour_2, water_sampler, uv, dx, dy);
                n = textureSampleGrad(normal_2, water_sampler, uv, dx, dy);
            }
            default: {
                c = textureSampleGrad(colour_3, water_sampler, uv, dx, dy);
                n = textureSampleGrad(normal_3, water_sampler, uv, dx, dy);
            }
        }
        let range = water.weight[k];
        let swing = 0.5 + 0.5 * sin(globals.time * water.osc[k].x + water.osc[k].w + range.z);
        let strength = mix(range.x, range.y, swing);
        let w = blend[k];
        colour += c * (w * strength);
        let xy = (vec2<f32>(n.a, n.g) - vec2<f32>(0.5)) * (2.0 * w * w * strength) * vec2<f32>(1.0, -1.0);
        let basis = water.uv[k].xy;
        bump += vec3<f32>(basis.x * xy.x - basis.y * xy.y, basis.y * xy.x + basis.x * xy.y, n.b * w);
    }
    bump = normalize(bump + vec3<f32>(0.0, 0.0, 0.0001));
    // The surfaces are flat: the texture frame lies along the world axes.
    let n = normalize(vec3<f32>(bump.x, 1.0, bump.y));
    let to_eye = normalize(view.world_position - in.world_position.xyz);
    let facing = abs(dot(n, to_eye));
    let fresnel = 0.125 + 0.5 * pow(1.0 - facing, 4.0);
    let opacity = clamp(colour.a, 0.0, 1.0);

    var light = sky_light(n);
    var glint = vec3<f32>(0.0);
    if (lights.n_directional_lights > 0u) {
        let sun = lights.directional_lights[0];
        // 3135.7 = sky::SUN_UNIT
        let sun_colour = pow(max(sun.color.rgb / 3135.7, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        var shadow = 1.0;
        if ((sun.flags & 1u) != 0u) {
            let view_z = dot(vec4<f32>(view.view_from_world[0].z, view.view_from_world[1].z,
                view.view_from_world[2].z, view.view_from_world[3].z), in.world_position);
            shadow = fetch_directional_shadow(0u, in.world_position, vec3<f32>(0.0, 1.0, 0.0),
                view_z, in.position.xy);
        }
        light += sun_colour * clamp(dot(n, sun.direction_to_light), 0.0, 1.0) * shadow;
        let mirrored = reflect(-to_eye, n);
        glint = sun_colour * pow(clamp(dot(mirrored, sun.direction_to_light), 0.0, 1.0), 180.0) * shadow;
    }
    let albedo = pow(max(colour.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)) * opacity;
    let lit = pow(albedo * light, vec3<f32>(2.2));
    // Reflection of the sky in place of the client's environment cube.
    let sky = sky_light(normalize(reflect(-to_eye, n) * vec3<f32>(1.0, 1.0, 1.0)));
    let reflection = (pow(sky, vec3<f32>(2.2)) + glint) * (fresnel * (1.0 - opacity));

    // Fade out where the water gets shallow.
    let shore = clamp(in.uv_b.x * 1.5, 0.0, 1.0);
    let cover = 1.0 - (1.0 - fresnel) * (1.0 - opacity);
    // Premultiplied: what is added, and how much of the scene behind is hidden.
    let surface = vec4<f32>((lit + reflection) * shore, cover * shore);
    if (water.lighting.y < 0.5) {
        return surface;
    }
    // Not in the client: ripple textures alone are nearly invisible from above
    // without its refraction, so lay a depth tint underneath.
    let deep = clamp(in.uv_b.x / 4.0, 0.0, 1.0);
    let brightness = clamp(dot(light, vec3<f32>(0.3333)), 0.35, 1.0);
    let tint = mix(vec3<f32>(0.04, 0.30, 0.48), vec3<f32>(0.01, 0.10, 0.28), deep) * brightness;
    let amount = mix(0.55, 0.85, deep) * clamp(in.uv_b.x * 6.0, 0.0, 1.0) * (1.0 - surface.a);
    return vec4<f32>(surface.rgb + tint * amount, surface.a + amount);
}
