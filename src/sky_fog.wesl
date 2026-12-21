import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;
import bevy_render::view::View;

struct SkyGradient {
    coefficients: array<vec4<f32>, 9>,
    bands: array<vec4<f32>, 16>,
}

struct SkyFog {
    color: vec4<f32>,
    curve: vec4<f32>,
    band_heights: array<vec4<f32>, 4>,
    gradient: SkyGradient,
}

@if(MULTISAMPLED)
@group(0) @binding(0) var scene_depth: texture_depth_multisampled_2d;
@else
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var<uniform> fog: SkyFog;

fn band_height(index: u32) -> f32 {
    return fog.band_heights[index / 4u][index % 4u];
}

fn fog_input(view_position: vec3<f32>) -> vec4<f32> {
    if fog.curve.z == 0.0 {
        return fog.color;
    }

    let dir = normalize((view.world_from_view * vec4<f32>(view_position, 0.0)).xyz);
    let x = dir.x;
    let y = dir.y;
    let z = dir.z;
    let basis = array<f32, 9>(
        0.2820948, -0.48860252 * y, 0.48860252 * z, -0.48860252 * x,
        1.0925485 * x * y, -1.0925485 * y * z, 0.31539157 * (3.0 * z * z - 1.0),
        -1.0925485 * x * z, 0.54627424 * (x * x - y * y),
    );
    var sh = vec3<f32>(0.0);
    for (var k = 0u; k < 9u; k++) {
        sh += fog.gradient.coefficients[k].rgb * basis[k];
    }
    let height = y / max(length(dir.xz), 1e-5);
    var lower = 1u;
    while lower < 15u && height < band_height(lower) {
        lower += 1u;
    }
    let upper = lower - 1u;
    let t = clamp((band_height(upper) - height) / (band_height(upper) - band_height(lower)), 0.0, 1.0);
    let band = mix(fog.gradient.bands[upper], fog.gradient.bands[lower], t);
    // SkyVS/PS variant 1 supplies FogSH multiplied by the band color, and band alpha.
    return vec4<f32>(min(2.0 * sh * band.rgb, vec3<f32>(1.5)), max(band.a, 0.0));
}

fn fog_at_depth(uv: vec2<f32>, depth: f32) -> vec4<f32> {
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    // On the cleared background, reconstruct a finite ray at the near plane.
    if depth <= 0.0 {
        if fog.curve.w == 0.0 {
            return vec4<f32>(0.0);
        }
        let near = view.view_from_clip * vec4<f32>(ndc, 1.0, 1.0);
        let input = fog_input(near.xyz / near.w);
        // Use a neutral fogSkyPS CB0 multiplier until its source is verified.
        let amount = clamp(input.a * fog.curve.w, 0.0, 1.0);
        return vec4<f32>(input.rgb * amount, amount);
    }
    if fog.curve.x == 0.0 {
        return vec4<f32>(0.0);
    }
    let clip = vec4<f32>(ndc, depth, 1.0);
    let view_position = view.view_from_clip * clip;
    let position = view_position.xyz / view_position.w;
    let distance = length(position);
    let input = fog_input(position);
    // FogPS program 0 uses d² + d and the alpha of the fog input as density.
    let transmittance = exp2(fog.curve.x * input.a * distance * (distance + 1.0));
    let amount = clamp((transmittance - 1.0) * fog.curve.y, 0.0, 1.0);
    return vec4<f32>(input.rgb * amount, amount);
}

@if(MULTISAMPLED)
@fragment
fn fragment(in_vertex: FullscreenVertexOutput, @builtin(sample_index) sample_index: u32) -> @location(0) vec4<f32> {
    return fog_at_depth(in_vertex.uv, textureLoad(scene_depth, vec2<i32>(in_vertex.position.xy), i32(sample_index)));
}
@else
@fragment
fn fragment(in_vertex: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    return fog_at_depth(in_vertex.uv, textureLoad(scene_depth, vec2<i32>(in_vertex.position.xy), 0));
}
