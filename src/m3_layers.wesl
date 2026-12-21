import bevy_pbr::render::{
    pbr_functions,
    pbr_bindings,
    pbr_types,
    mesh_bindings::mesh,
    mesh_functions,
    mesh_view_bindings::view,
    view_transformations::position_world_to_clip,
};
import ParaWorldEditor::clutter_deform::bend_position;

@if(!PREPASS_PIPELINE)
import bevy_pbr::render::mesh_view_bindings::{globals, lights};
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::shadows::fetch_directional_shadow;
@if(PREPASS_PIPELINE)
import bevy_render::globals::Globals;
@if(PREPASS_PIPELINE)
import bevy_pbr::prepass::io::{Vertex, decompress_vertex};
@if(PREPASS_PIPELINE)
import bevy_pbr::render::pbr_prepass_functions;
@if(PREPASS_PIPELINE && PREPASS_FRAGMENT)
import bevy_pbr::prepass::io::FragmentOutput;
@if(!PREPASS_PIPELINE)
import bevy_pbr::render::{
    forward_io::{Vertex, VertexOutput, FragmentOutput, decompress_vertex},
    pbr_fragment::pbr_input_from_standard_material,
};

// Bevy's prepass layout puts the same frame globals at a different binding.
@if(PREPASS_PIPELINE)
@group(0) @binding(1) var<uniform> globals: Globals;

struct M3LayerParams {
    colour: array<vec4<f32>, 3>,
    colour_slots: vec4<f32>,
    fallback_weights: vec4<f32>,
    normal_slots: vec4<u32>,
    alternate_uv: vec4<u32>,
    wind: array<vec4<f32>, 2>,
    rim: vec4<f32>,
    tint: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> layers: M3LayerParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var colour1: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var colour2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var colour3: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var normal1: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var normal2: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var normal3: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var layer_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var ramp_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var env_cube: texture_cube<f32>;

struct LayerVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) world_position: vec4<f32>,
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS)
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv_b: vec2<f32>,
    @if(VERTEX_TANGENTS && (!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS))
    @location(4) world_tangent: vec4<f32>,
    @location(5) color: vec4<f32>,
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    @location(6) @interpolate(flat) instance_index: u32,
    @if(VISIBILITY_RANGE_DITHER)
    @location(7) @interpolate(flat) visibility_range_dither: i32,
    @location(8) weights: vec4<f32>,
    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION)
    @location(9) unclipped_depth: f32,
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS)
    @location(10) previous_world_position: vec4<f32>,
}

@vertex
fn vertex(input: Vertex, @location(10) weights: vec4<f32>) -> LayerVertex {
    let instance = input.instance_index;
    let source = decompress_vertex(input, input.instance_index);
    let world = mesh_functions::get_world_from_local(instance);
    var out: LayerVertex;
    out.world_position = mesh_functions::mesh_position_local_to_world(world, vec4<f32>(source.position, 1.0));
    out.world_position = bend_position(out.world_position, source.position.y, world[3].xz,
        globals.time, layers.wind[0], layers.wind[1]);
    out.position = position_world_to_clip(out.world_position.xyz);
    @if(!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS)
    out.world_normal = mesh_functions::mesh_normal_local_to_world(source.normal, instance);
    out.uv = source.uv;
    out.uv_b = source.uv_b;
    @if(VERTEX_TANGENTS && (!PREPASS_PIPELINE || NORMAL_PREPASS_OR_DEFERRED_PREPASS))
    out.world_tangent = mesh_functions::mesh_tangent_local_to_world(world, source.tangent, instance);
    out.color = source.color;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    out.instance_index = instance;
    @if(VISIBILITY_RANGE_DITHER)
    out.visibility_range_dither = mesh_functions::get_visibility_range_dither_level(instance, world[3]);
    out.weights = weights;
    @if(PREPASS_PIPELINE && UNCLIPPED_DEPTH_ORTHO_EMULATION) {
        out.unclipped_depth = out.position.z;
        out.position.z = min(out.position.z, 1.0);
    }
    @if(PREPASS_PIPELINE && MOTION_VECTOR_PREPASS) {
        let previous = mesh_functions::get_previous_world_from_local(instance);
        out.previous_world_position = bend_position(previous * vec4<f32>(source.position, 1.0),
            source.position.y, previous[3].xz, globals.time - globals.delta_time,
            layers.wind[0], layers.wind[1]);
    }
    return out;
}

fn layer_uv(input: LayerVertex, slot: u32) -> vec2<f32> {
    return select(input.uv, input.uv_b, layers.alternate_uv[slot] != 0u);
}

fn compose_colour(input: LayerVertex, base: vec4<f32>) -> vec4<f32> {
    let active_weights = input.weights * layers.colour_slots;
    let sum = dot(active_weights, vec4<f32>(1.0));
    let weights = select(layers.fallback_weights, active_weights / max(sum, 1e-6), sum > 0.0);
    var blended = base * weights.x;
    if layers.colour_slots.y > 0.0 {
        let texel = textureSampleBias(colour1, layer_sampler, layer_uv(input, 0u), view.mip_bias);
        blended += texel * input.color * layers.colour[0] * layers.tint * weights.y;
    }
    if layers.colour_slots.z > 0.0 {
        let texel = textureSampleBias(colour2, layer_sampler, layer_uv(input, 1u), view.mip_bias);
        blended += texel * input.color * layers.colour[1] * layers.tint * weights.z;
    }
    if layers.colour_slots.w > 0.0 {
        let texel = textureSampleBias(colour3, layer_sampler, layer_uv(input, 2u), view.mip_bias);
        blended += texel * input.color * layers.colour[2] * layers.tint * weights.w;
    }
    return blended;
}

@if(VERTEX_TANGENTS && (!PREPASS_PIPELINE || NORMAL_PREPASS))
fn compose_normal(input: LayerVertex, base: vec3<f32>, flags: u32, front: bool) -> vec3<f32> {
    let weights = input.weights.yzw * vec3<f32>(layers.normal_slots.xyz);
    let coverage = min(dot(weights, vec3<f32>(1.0)), 1.0);
    if coverage <= 0.0 {
        return base;
    }
    let tbn = pbr_functions::calculate_tbn_mikktspace(input.world_normal, input.world_tangent);
    let sides = (flags & pbr_types::STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u;
    let is_front = pbr_functions::winding_corrected_front_facing(mesh[input.instance_index].flags, front);
    var normal = base * (1.0 - coverage);
    if layers.normal_slots.x != 0u {
        let texel = textureSampleBias(normal1, layer_sampler, layer_uv(input, 0u), view.mip_bias).rgb;
        normal += weights.x * pbr_functions::apply_normal_mapping(flags, tbn, sides, is_front, texel);
    }
    if layers.normal_slots.y != 0u {
        let texel = textureSampleBias(normal2, layer_sampler, layer_uv(input, 1u), view.mip_bias).rgb;
        normal += weights.y * pbr_functions::apply_normal_mapping(flags, tbn, sides, is_front, texel);
    }
    if layers.normal_slots.z != 0u {
        let texel = textureSampleBias(normal3, layer_sampler, layer_uv(input, 2u), view.mip_bias).rgb;
        normal += weights.z * pbr_functions::apply_normal_mapping(flags, tbn, sides, is_front, texel);
    }
    return select(base, normalize(normal), dot(normal, normal) > 1e-8);
}

// MaterialData ramps (RGBA16F 256x276): column = ramp coordinate, row = material*4 + sub.
@if(!PREPASS_PIPELINE)
fn material_ramp(material: u32, sub: u32, u: f32) -> vec4<f32> {
    let size = textureDimensions(ramp_map);
    let x = clamp(u, 0.0, 1.0) * f32(size.x - 1u);
    let x0 = u32(floor(x));
    let x1 = min(x0 + 1u, size.x - 1u);
    let y = min(material * 4u + sub, size.y - 1u);
    return mix(textureLoad(ramp_map, vec2<u32>(x0, y), 0), textureLoad(ramp_map, vec2<u32>(x1, y), 0), x - f32(x0));
}

// LightSunSkyPS rim / backlight: ramp row 2 over N.V. |w|-1 blends towards albedo tint; w >= 0 means
// the rim is multiplied by the sun colour (backlight), w < 0 means it is unmodulated.
@if(!PREPASS_PIPELINE)
fn add_rim(pbr: pbr_types::PbrInput, sun_colour: vec3<f32>, sun_direction: vec3<f32>, shadow: f32) -> vec3<f32> {
    if layers.rim.x <= 0.0 {
        return vec3<f32>(0.0);
    }
    let row = u32(layers.rim.y);
    let albedo = pbr.material.base_color.rgb;
    let ndv = clamp(dot(pbr.N, pbr.V), 0.0, 1.0);
    let ramp = material_ramp(row, 2u, ndv);
    let tint = mix(vec3<f32>(1.0), albedo, clamp(abs(ramp.w) - 1.0, 0.0, 1.0));
    var extra = ramp.rgb * tint;
    if ramp.w >= 0.0 {
        extra *= sun_colour * (0.8 * shadow + 0.2);
    }
    let gloss = clamp(1.0 - pbr.material.perceptual_roughness, 0.0, 1.0);

    // Row 1: specular ramp over (N.H)^4, tinted towards albedo by its w, scaled by gloss and the sun colour.
    let h = normalize(sun_direction + pbr.V);
    let nh = clamp(dot(pbr.N, h), 0.0, 1.0);
    let spec = material_ramp(row, 1u, nh * nh * nh * nh);
    let spec_tint = mix(vec3<f32>(1.0), albedo, clamp(spec.w, 0.0, 1.0));
    extra += spec.rgb * spec_tint * sun_colour * gloss * (0.8 * shadow + 0.2);

    // Row 3: Fresnel ramp over N.V scales the sky reflection; w desaturates the reflected colour.
    if layers.rim.z > 0.0 {
        let fresnel = material_ramp(row, 3u, ndv);
        let reflected_dir = reflect(-pbr.V, pbr.N);
        let env = textureSampleLevel(env_cube, layer_sampler, reflected_dir * vec3<f32>(1.0, 1.0, -1.0), 0.0).rgb;
        let shown = pow(max(env, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        let grey = vec3<f32>(dot(shown, vec3<f32>(0.2125, 0.7154, 0.0721)));
        extra += mix(shown, grey, clamp(fresnel.w, 0.0, 1.0)) * fresnel.rgb * gloss;
    }
    return extra * layers.rim.x;
}

// LightSunSkyPS: albedo * (SH(N) + ramp(N.L) * sun * shadow) plus the ramp highlights, in gamma space.
@if(!PREPASS_PIPELINE)
fn sun_sky_light(pbr: pbr_types::PbrInput, frag_coord: vec2<f32>) -> vec4<f32> {
    let n = pbr.N;
    let albedo = pow(max(pbr.material.base_color.rgb, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    // The cube holds the ambient term decoded to linear, mirrored in z like Bevy's environment maps.
    var light = pow(max(textureSampleLevel(env_cube, layer_sampler, n * vec3<f32>(1.0, 1.0, -1.0), 0.0).rgb * (layers.rim.w / 998.1),
        vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    var extra = vec3<f32>(0.0);
    if lights.n_directional_lights > 0u {
        let sun = lights.directional_lights[0];
        // 3135.7 = sky::SUN_UNIT
        let colour = pow(max(sun.color.rgb / 3135.7, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        let u = dot(n, sun.direction_to_light) * 0.5 + 0.5;
        var diffuse = vec3<f32>(clamp(u * 2.0 - 1.0, 0.0, 1.0));
        if layers.rim.x > 0.0 {
            diffuse = material_ramp(u32(layers.rim.y), 0u, u).rgb;
        }
        var shadow = 1.0;
        if (sun.flags & 1u) != 0u {
            let view_z = dot(vec4<f32>(view.view_from_world[0].z, view.view_from_world[1].z,
                view.view_from_world[2].z, view.view_from_world[3].z), pbr.world_position);
            shadow = fetch_directional_shadow(0u, pbr.world_position, n, view_z, frag_coord);
        }
        light += colour * diffuse * shadow;
        extra = add_rim(pbr, colour, sun.direction_to_light, shadow);
    }
    var out = pow(max(albedo * light + extra, vec3<f32>(0.0)), vec3<f32>(2.2));
    let glow = pbr.material.emissive;
    out += glow.rgb * mix(1.0, view.exposure, glow.a);
    return vec4<f32>(out, pbr.material.base_color.a);
}

@if(!PREPASS_PIPELINE)
@fragment
fn fragment(input: LayerVertex, @builtin(front_facing) front: bool) -> FragmentOutput {
    var vertex: VertexOutput;
    vertex.position = input.position;
    vertex.world_position = input.world_position;
    vertex.world_normal = input.world_normal;
    vertex.uv = input.uv;
    vertex.uv_b = input.uv_b;
    vertex.color = input.color;
    @if(VERTEX_TANGENTS)
    vertex.world_tangent = input.world_tangent;
    @if(VERTEX_OUTPUT_INSTANCE_INDEX)
    vertex.instance_index = input.instance_index;
    @if(VISIBILITY_RANGE_DITHER) {
        vertex.visibility_range_dither = input.visibility_range_dither;
        pbr_functions::visibility_range_dither(input.position, input.visibility_range_dither);
    }
    var pbr = pbr_input_from_standard_material(vertex, front);
    let base = compose_colour(input, pbr.material.base_color);
    pbr.material.base_color = pbr_functions::alpha_discard(pbr.material.flags, pbr.material.alpha_cutoff, base);
    @if(VERTEX_TANGENTS)
    pbr.N = compose_normal(input, pbr.N, pbr.material.flags, front);
    var output: FragmentOutput;
    if (pbr.material.flags & pbr_types::STANDARD_MATERIAL_FLAGS_UNLIT_BIT) == 0u {
        // Without a sky cube (skies lacking SH) the standard lighting stays.
        if layers.rim.w > 0.0 {
            output.color = sun_sky_light(pbr, input.position.xy);
        } else {
            output.color = pbr_functions::apply_pbr_lighting(pbr);
        }
    } else {
        output.color = pbr.material.base_color;
    }
    output.color = pbr_functions::main_pass_post_lighting_processing(pbr, output.color);
    return output;
}

@if(PREPASS_PIPELINE)
fn discard_depth(input: LayerVertex) {
    @if(VISIBILITY_RANGE_DITHER)
    pbr_functions::visibility_range_dither(input.position, input.visibility_range_dither);
    @if(MAY_DISCARD) {
        let mat = pbr_bindings::material;
        var base = mat.base_color * input.color;
        if (mat.flags & pbr_types::STANDARD_MATERIAL_FLAGS_BASE_COLOR_TEXTURE_BIT) != 0u {
            let uv = (mat.uv_transform * vec3<f32>(input.uv, 1.0)).xy;
            base *= textureSampleBias(pbr_bindings::base_color_texture, pbr_bindings::base_color_sampler, uv, view.mip_bias);
        }
        pbr_prepass_functions::prepass_alpha_discard(mat.flags, mat.alpha_cutoff, compose_colour(input, base));
    }
}

@if(PREPASS_PIPELINE && !PREPASS_FRAGMENT)
@fragment
fn fragment(input: LayerVertex) {
    discard_depth(input);
}

@if(PREPASS_PIPELINE && PREPASS_FRAGMENT)
@fragment
fn fragment(input: LayerVertex, @builtin(front_facing) front: bool) -> FragmentOutput {
    discard_depth(input);
    var out: FragmentOutput;
    @if(UNCLIPPED_DEPTH_ORTHO_EMULATION)
    out.frag_depth = input.unclipped_depth;
    @if(NORMAL_PREPASS) {
        let mat = pbr_bindings::material;
        let sides = (mat.flags & pbr_types::STANDARD_MATERIAL_FLAGS_DOUBLE_SIDED_BIT) != 0u;
        let is_front = pbr_functions::winding_corrected_front_facing(mesh[input.instance_index].flags, front);
        let prepared = pbr_functions::prepare_world_normal(input.world_normal, sides, is_front);
        var normal = normalize(prepared);
        @if(VERTEX_TANGENTS) {
            @if(STANDARD_MATERIAL_NORMAL_MAP) {
                let uv = (mat.uv_transform * vec3<f32>(input.uv, 1.0)).xy;
                let texel = textureSampleBias(pbr_bindings::normal_map_texture, pbr_bindings::normal_map_sampler, uv, view.mip_bias).rgb;
                let tbn = pbr_functions::calculate_tbn_mikktspace(prepared, input.world_tangent);
                normal = pbr_functions::apply_normal_mapping(mat.flags, tbn, sides, is_front, texel);
            }
            normal = compose_normal(input, normal, mat.flags, front);
        }
        out.normal = vec4<f32>(normal * 0.5 + vec3<f32>(0.5), 1.0);
    }
    @if(MOTION_VECTOR_PREPASS)
    out.motion_vector = pbr_prepass_functions::calculate_motion_vector(input.world_position, input.previous_world_position);
    return out;
}
