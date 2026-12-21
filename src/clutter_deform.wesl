// Shared by the base and layered M3 vegetation shaders.
fn bend_position(
    world_position: vec4<f32>,
    local_height: f32,
    pivot: vec2<f32>,
    time: f32,
    params: vec4<f32>,
    direction: vec4<f32>,
) -> vec4<f32> {
    let tip = clamp(local_height * params.z, 0.0, 1.0);
    let phase = dot(pivot, vec2<f32>(0.11, 0.17)) + time * params.y;
    let gust = sin(phase) * 0.72 + sin(phase * 0.53 + 1.8) * 0.28;
    let displacement = direction.xy * (params.x * tip * tip * gust);
    return world_position + vec4<f32>(displacement.x, 0.0, displacement.y, 0.0);
}
