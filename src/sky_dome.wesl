import bevy_pbr::render::mesh_view_bindings::view;

struct SkyGradient {
    coefficients: array<vec4<f32>, 9>,
    bands: array<vec4<f32>, 16>,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> sky: SkyGradient;

struct SkyVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) sky_color: vec3<f32>,
}

@vertex
fn vertex(@location(0) position: vec3<f32>, @location(1) band: vec2<f32>) -> SkyVertex {
    let dir = normalize(position);
    let x = dir.x;
    let y = dir.y;
    let z = dir.z;
    let basis = array<f32, 9>(
        0.2820948, -0.48860252 * y, 0.48860252 * z, -0.48860252 * x,
        1.0925485 * x * y, -1.0925485 * y * z, 0.31539157 * (3.0 * z * z - 1.0),
        -1.0925485 * x * z, 0.54627424 * (x * x - y * y),
    );
    var color = sky.bands[u32(band.x)].rgb;
    for (var k = 0u; k < 9u; k++) {
        color += sky.coefficients[k].rgb * basis[k];
    }

    // Drop camera translation. Zero is the far plane in Bevy's reverse-Z projection.
    let view_position = view.view_from_world * vec4<f32>(position, 0.0);
    let clip = view.clip_from_view * vec4<f32>(view_position.xyz, 1.0);
    return SkyVertex(vec4<f32>(clip.xy, 0.0, clip.w), color);
}

@fragment
fn fragment(vertex_out: SkyVertex) -> @location(0) vec4<f32> {
    // SkyPS limits positive RGB after interpolating the band and SH terms.
    return vec4<f32>(clamp(vertex_out.sky_color, vec3<f32>(0.0), vec3<f32>(1.5)), 1.0);
}
