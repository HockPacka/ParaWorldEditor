// Runtime WorldLayer splatting (4 layers per 32 m cell), modelled on LandPS:
// Each WorldLayer samples its own projection in world metres.
import bevy_pbr::render::{
    pbr_fragment::pbr_input_from_standard_material,
    pbr_functions::{alpha_discard, apply_pbr_lighting, main_pass_post_lighting_processing},
    forward_io::{VertexOutput, FragmentOutput},
    mesh_view_bindings::{lights, view},
    shadows::fetch_directional_shadow,
};

struct SplatParams {
    enabled: u32,
    has_normals: u32,
    tint_strength: f32,
    tint_gamma: u32,
    layers: array<vec4<f32>, 254>,
    debug_options: vec4<u32>,
    surface_options: vec4<f32>,
    sh: array<vec4<f32>, 9>,
    lighting: vec4<f32>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> splat: SplatParams;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var albedo_layers: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var layer_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(103) var normal_layers: texture_2d_array<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(104) var weight_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(105) var weight_sampler: sampler;
@group(constants::MATERIAL_BIND_GROUP) @binding(106) var tint_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(107) var cell_layers: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(108) var paint_weight_map: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(109) var ramp_map: texture_2d<f32>;

var<private> splat_materials: array<u32, 4>;
var<private> ramp_weights: vec4<f32>;

// MaterialData ramp: column = N.L*0.5+0.5, row = material*4 + sub (0 = diffuse, 1 = fill, 2 = rim, 3 = spec).
fn material_ramp(material: u32, sub: u32, u: f32) -> vec4<f32> {
    let size = textureDimensions(ramp_map);
    let x = clamp(u, 0.0, 1.0) * f32(size.x - 1u);
    let x0 = u32(floor(x));
    let x1 = min(x0 + 1u, size.x - 1u);
    let y = min(material * 4u + sub, size.y - 1u);
    return mix(textureLoad(ramp_map, vec2<u32>(x0, y), 0), textureLoad(ramp_map, vec2<u32>(x1, y), 0), x - f32(x0));
}

fn project_layer(position: vec3<f32>, projection: u32) -> vec2<f32> {
    switch projection {
        case 1u: { return vec2<f32>(position.x, -position.y); }
        case 2u: { return vec2<f32>(position.z, -position.y); }
        default: { return position.xz; }
    }
}

// Painted texture size: the step lies in the lower half of the tint alpha, see texture_size.rs.
// How often each step repeats the textures, 1 / SIZES there.
fn size_repeats(texel: vec2<i32>) -> f32 {
    let alpha = u32(round(textureLoad(tint_map, texel, 0).a * 255.0));
    var repeats = array<f32, 16>(1.0, 0.8, 0.6, 0.4, 0.2, 1.6, 1.4, 1.2,
        1.0, 4.0, 1.0 / 0.35, 2.0, 0.5, 1.0 / 3.5, 1.0 / 7.0, 0.1);
    return repeats[((alpha >> 4u) ^ alpha) & 15u];
}

fn unit_axis(axis: vec3<f32>) -> vec3<f32> {
    return axis * inverseSqrt(max(dot(axis, axis), 1e-12));
}

// LandVS o4, o5 and o6. The regularized -Y axis fades to zero on flat ground,
// where a height-projected texture has no V direction along the surface.
fn terrain_normal_axes(n: vec3<f32>) -> mat3x3<f32> {
    let along_x = unit_axis(cross(n, vec3<f32>(0.0, 0.0, 1.0)));
    let along_z = unit_axis(cross(vec3<f32>(1.0, 0.0, 0.0), n));
    let down_slope = cross(cross(vec3<f32>(0.0, 1.0, 0.0), n), n);
    return mat3x3<f32>(along_x, along_z, down_slope * inverseSqrt(dot(down_slope, down_slope) + 0.001));
}

fn projected_normal(packed_xy: vec2<f32>, projection: u32, axes: mat3x3<f32>,
                    normal: vec3<f32>, strength: f32) -> vec3<f32> {
    // LandPS unpacks alpha and reversed green after texture filtering.
    let xy = packed_xy * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let z = sqrt(max(1.0 - dot(xy, xy), 0.0));
    let u_axis = select(axes[0], axes[1], projection == 2u);
    let v_axis = select(axes[1], axes[2], projection != 0u);
    return normal * z + (u_axis * xy.x + v_axis * xy.y) * strength;
}

// LightSunSkyPS diffuse: albedo * (SH(N) / pi convolved + ramp(N.L) * sun * shadow), in gamma space.
fn native_ambient(n: vec3<f32>) -> vec3<f32> {
    var c = splat.sh[0].rgb * 0.2820948;
    c += (splat.sh[1].rgb * (-0.48860252 * n.y) + splat.sh[2].rgb * (0.48860252 * n.z)
        + splat.sh[3].rgb * (-0.48860252 * n.x)) * 0.6666667;
    c += (splat.sh[4].rgb * (1.0925485 * n.x * n.y) + splat.sh[5].rgb * (-1.0925485 * n.y * n.z)
        + splat.sh[6].rgb * (0.31539157 * (3.0 * n.z * n.z - 1.0))
        + splat.sh[7].rgb * (-1.0925485 * n.x * n.z)
        + splat.sh[8].rgb * (0.54627424 * (n.x * n.x - n.y * n.y))) * 0.25;
    return max(c, vec3<f32>(0.0));
}

fn sun_sky_light(n: vec3<f32>, albedo: vec3<f32>, world_position: vec4<f32>, frag_coord: vec2<f32>) -> vec3<f32> {
    var light = native_ambient(n) * splat.lighting.x;
    if (lights.n_directional_lights > 0u) {
        let sun = lights.directional_lights[0];
        // 3135.7 = sky::SUN_UNIT
        let colour = pow(max(sun.color.rgb / 3135.7, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
        let u = dot(n, sun.direction_to_light) * 0.5 + 0.5;
        var diffuse = clamp(u * 2.0 - 1.0, 0.0, 1.0);
        let wsum = dot(ramp_weights, vec4<f32>(1.0));
        if (splat.lighting.y > 0.0 && wsum > 1e-5) {
            var ramp = 0.0;
            for (var slot = 0u; slot < 4u; slot++) {
                ramp += material_ramp(splat_materials[slot], 0u, u).x * ramp_weights[slot];
            }
            diffuse = mix(diffuse, ramp / wsum, splat.lighting.y);
        }
        var shadow = 1.0;
        if ((sun.flags & 1u) != 0u) {
            let view_z = dot(vec4<f32>(view.view_from_world[0].z, view.view_from_world[1].z,
                view.view_from_world[2].z, view.view_from_world[3].z), world_position);
            shadow = fetch_directional_shadow(0u, world_position, n, view_z, frag_coord);
        }
        light += colour * diffuse * shadow;
    }
    let shown = pow(max(albedo, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)) * light;
    return pow(shown, vec3<f32>(2.2));
}

@fragment
fn fragment(
    vertex_output: VertexOutput,
    @builtin(front_facing) is_front: bool,
) -> FragmentOutput {
    var in = vertex_output;
    var pbr_input = pbr_input_from_standard_material(in, is_front);

    // Clay: plain ground under a light of its own, to judge the shape alone.
    // The light angles lie in surface_options.zw (turn, height above the horizon).
    if (splat.debug_options.x == 7u) {
        let n = normalize(in.world_normal);
        let turn = splat.surface_options.z;
        let high = splat.surface_options.w;
        let to_light = vec3<f32>(cos(turn) * cos(high), sin(high), sin(turn) * cos(high));
        let shade = 0.22 + 0.13 * n.y + 0.75 * max(dot(n, to_light), 0.0);
        var clay: FragmentOutput;
        clay.color = vec4<f32>(pow(vec3<f32>(0.80, 0.74, 0.68) * shade, vec3<f32>(2.2)), 1.0);
        return clay;
    }

    if (splat.enabled != 0u) {
        let uv = in.uv;
        // The native per-cell fractional phase plus scaled cell coordinates
        // is equivalent to projecting world coordinates with a repeat sampler.
        let meters = in.world_position.xyz * splat.surface_options.x;
        // Derivatives are taken here, in uniform control flow, then reused for every layer fetch.
        let dx = dpdx(meters);
        let dy = dpdy(meters);
        let cell_count = vec2<f32>(textureDimensions(cell_layers));
        let cell_pos = uv * cell_count;
        let cell = clamp(vec2<i32>(floor(cell_pos)), vec2<i32>(0), vec2<i32>(cell_count) - vec2<i32>(1));
        let map_size = vec2<f32>(textureDimensions(weight_map));
        let samples = map_size / cell_count;
        // The 65 texels cover 64 intervals. Both ends of the cell land on a
        // texel center, including its own trailing edge and corner samples.
        let local_uv = clamp(cell_pos - vec2<f32>(cell), vec2<f32>(0.0), vec2<f32>(1.0));
        let cell_sample = local_uv * (samples - vec2<f32>(1.0)) + vec2<f32>(0.5);
        let map_uv = (vec2<f32>(cell) * samples + cell_sample) / map_size;
        // Array indices, rounded to exact integers here. Never convert with `u32(x + 0.5)`:
        // NVIDIA drops the integer round trip when the index is used as a texture array layer,
        // hands 3.5 to the sampler, and the hardware rounds that to layer 4.
        let ids = round(textureLoad(cell_layers, cell, 0) * 255.0);
        let source = textureSampleLevel(weight_map, weight_sampler, map_uv, 0.0);
        let native_weights = source.a > 1.5;
        var weights = source;
        if (native_weights) {
            // LandPS computes the fourth weight from the signed, filtered RGB
            // before saturating the four lanes and applying base BC1 coverage.
            let complement = 1.0 - dot(source.rgb, vec3<f32>(1.0));
            weights = clamp(vec4<f32>(source.rgb, complement), vec4<f32>(0.0), vec4<f32>(1.0))
                * (source.a - 2.0);
        }
        // Painted texels carry a full unit of editable weights. A zero texel
        // leaves the source intact, and bilinear filtering softens the transition.
        let paint = textureSampleLevel(paint_weight_map, weight_sampler, map_uv, 0.0);
        let paint_coverage = clamp(dot(paint, vec4<f32>(1.0)), 0.0, 1.0);
        weights = weights * (1.0 - paint_coverage) + paint;
        // Neutral of the colour map is 128; strength blends between no tint and the full tint.
        let tint_sample = textureSampleLevel(tint_map, weight_sampler, map_uv, 0.0);
        let tint = mix(vec3<f32>(1.0), tint_sample.rgb * (255.0 / 128.0), splat.tint_strength);

        let zero = vec4<f32>(0.0);
        let one = vec4<f32>(1.0);
        let resolved_weights = select(zero, weights, ids < vec4<f32>(253.5));
        let painted = resolved_weights > vec4<f32>(0.0001);
        let base_weights = select(zero, resolved_weights, painted);
        let total = dot(base_weights, one);
        let mixed = dot(select(zero, one, painted), one) > 1.0;
        let use_normals = splat.has_normals != 0u && splat.debug_options.z != 0u;
        let surface_normal = pbr_input.N;
        var axes: mat3x3<f32>;
        if (use_normals) {
            axes = terrain_normal_axes(surface_normal);
        }

        var colors: array<vec3<f32>, 4>;
        var normals: array<vec3<f32>, 4>;
        var height_scores = vec4<f32>(0.0);
        var complete_height_data = true;
        // The four texels around may ask for different sizes: each is drawn once, by its share.
        let spot = vec2<f32>(cell) * samples + cell_sample - vec2<f32>(0.5);
        let corner = vec2<i32>(floor(spot));
        let part = spot - floor(spot);
        let last = vec2<i32>(map_size) - vec2<i32>(1);
        var sizes = vec4<f32>(
            size_repeats(min(corner, last)),
            size_repeats(min(corner + vec2<i32>(1, 0), last)),
            size_repeats(min(corner + vec2<i32>(0, 1), last)),
            size_repeats(min(corner + vec2<i32>(1, 1), last)));
        var shares = vec4<f32>((1.0 - part.x) * (1.0 - part.y), part.x * (1.0 - part.y),
            (1.0 - part.x) * part.y, part.x * part.y);
        for (var a = 1u; a < 4u; a++) {
            for (var b = 0u; b < a; b++) {
                if (sizes[a] == sizes[b]) {
                    shares[b] += shares[a];
                    shares[a] = 0.0;
                    break;
                }
            }
        }
        for (var slot = 0u; slot < 4u; slot++) {
            let id = u32(ids[slot]);
            let w = base_weights[slot];
            if (id < 254u && (w > 0.0 || mixed)) {
                let layer = splat.layers[id];
                let projection = u32(layer.y) & 3u;
                splat_materials[slot] = u32(layer.y) >> 2u;
                ramp_weights[slot] = w;
                let has_height = layer.z >= 0.0;
                let need_surface = use_normals || (mixed && has_height);
                var surface = vec4<f32>(0.0);
                for (var k = 0u; k < 4u; k++) {
                    if (shares[k] <= 0.001) { continue; }
                    let repeats = layer.x * sizes[k];
                    let p = project_layer(meters, projection) * repeats;
                    let grad_x = project_layer(dx, projection) * repeats;
                    let grad_y = project_layer(dy, projection) * repeats;
                    colors[slot] += textureSampleGrad(albedo_layers, layer_sampler, p, id, grad_x, grad_y).rgb * shares[k];
                    if (need_surface) {
                        surface += textureSampleGrad(normal_layers, layer_sampler, p, id, grad_x, grad_y) * shares[k];
                    }
                }
                if (need_surface) {
                    if (use_normals) {
                        normals[slot] = projected_normal(surface.rg, projection, axes, surface_normal, splat.surface_options.y);
                    }
                    if (mixed && has_height) {
                        let height = surface.a * layer.z + layer.w;
                        height_scores[slot] = w * height + 0.001;
                    }
                }
                complete_height_data = complete_height_data && (has_height || w == 0.0);
            }
        }

        var blend_weights = base_weights;
        let score_total = dot(height_scores, height_scores);
        if (mixed && complete_height_data && score_total > 0.0 && score_total <= 3.402823e38) {
            // LandPS quality tier 1 redistributes the same weight among the layers.
            blend_weights = ((height_scores * height_scores) / score_total) * total;
        }

        let neutral_weight = select(0.0, 1.0 - total, native_weights);
        var raw_albedo = vec3<f32>(0.0);
        if (total > 0.0001 || native_weights) {
            var color = vec3<f32>(0.0);
            var normal = vec3<f32>(0.0);
            for (var slot = 0u; slot < 4u; slot++) {
                color += colors[slot] * blend_weights[slot];
                normal += normals[slot] * blend_weights[slot];
            }
            var albedo = color + vec3<f32>(0.5 * neutral_weight);
            if (!native_weights) {
                albedo = color / total;
            }
            raw_albedo = albedo;
            if (splat.tint_gamma != 0u) {
                // Multiply in gamma space: the sRGB bytes times the tint, as the atlas bake did.
                albedo = pow(pow(max(albedo, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2)) * max(tint, vec3<f32>(0.0)), vec3<f32>(2.2));
            } else {
                albedo = albedo * tint;
            }
            pbr_input.material.base_color = vec4<f32>(albedo, 1.0);
            let blended_normal = normal + surface_normal * neutral_weight;
            if (use_normals && dot(blended_normal, blended_normal) > 0.000001) {
                pbr_input.N = normalize(blended_normal);
            }
        } else {
            // No texture to draw here: the grey of an empty tile, never the bare white material.
            pbr_input.material.base_color = vec4<f32>(0.305, 0.305, 0.305, 1.0);
        }
        // Unlit editor diagnostics: render the actual channels without PBR lighting.
        // BC2 alpha is a source attribute, NOT an opacity value.
        if (splat.debug_options.x != 0u) {
            var debug_color = vec3<f32>(0.0);
            switch (splat.debug_options.x) {
                case 1u: { debug_color = raw_albedo; }
                case 2u: { debug_color = weights.rgb; }
                case 3u: {
                    let channel = weights[splat.debug_options.y];
                    debug_color = vec3<f32>(channel);
                }
                case 4u: { debug_color = tint_sample.rgb; }
                case 5u: { debug_color = vec3<f32>(floor(tint_sample.a * 255.0 / 16.0) / 15.0); }
                case 6u: { debug_color = pbr_input.N * 0.5 + 0.5; }
                default: { debug_color = pbr_input.material.base_color.rgb; }
            }
            var debug_out: FragmentOutput;
            debug_out.color = vec4<f32>(debug_color, 1.0);
            return debug_out;
        }
    }

    pbr_input.material.base_color = alpha_discard(
        pbr_input.material.flags,
        pbr_input.material.alpha_cutoff,
        pbr_input.material.base_color,
    );

    var out: FragmentOutput;
    if (splat.lighting.x > 0.0) {
        out.color = vec4<f32>(sun_sky_light(pbr_input.N, pbr_input.material.base_color.rgb,
            pbr_input.world_position, vertex_output.position.xy), pbr_input.material.base_color.a);
    } else {
        out.color = apply_pbr_lighting(pbr_input);
    }
    out.color = main_pass_post_lighting_processing(pbr_input, out.color);
    return out;
}
