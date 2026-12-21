// WildStar WorldPS (SM4 programs 0 & 1) and FxaaPS (SM4 program 5).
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

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;
@group(0) @binding(3) var<uniform> view: View;
@group(0) @binding(4) var<uniform> settings: WorldColor;
@group(0) @binding(5) var lut0: texture_3d<f32>;
@group(0) @binding(6) var lut1: texture_3d<f32>;
@group(0) @binding(7) var lut2: texture_3d<f32>;
@group(0) @binding(8) var lut3: texture_3d<f32>;

@fragment
fn world_ps(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let source = textureLoad(scene, vec2<i32>(in.position.xy), 0);
    let full_size = vec2<f32>(textureDimensions(scene));
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    if any(in.uv < vp_min) || any(in.uv > vp_max) {
        return source;
    }

    let bloom = select(
        vec3<f32>(0.0),
        textureSampleLevel(bloom_tex, linear_sampler, in.uv, 0.0).rgb,
        settings.flags.y != 0u,
    );
    if settings.flags.x == 0u {
        return vec4<f32>(max(source.rgb + bloom, vec3<f32>(0.0)), source.a);
    }

    // WorldPS raises the scene to Screen.Gamma, then adds the quarter-res accumulated bloom buffer.
    let graded_input = pow(abs(source.rgb), vec3<f32>(settings.screen.controls.w)) + bloom;
    let grey = dot(graded_input, vec3<f32>(0.2125, 0.7154, 0.0721)) * settings.screen.sepia.rgb;
    let saturated = grey + (graded_input - grey) * settings.screen.controls.x;
    let pivot = settings.screen.sepia.rgb * settings.screen.sepia.a;
    let color = (pivot + (saturated - pivot) * settings.screen.controls.y) * settings.screen.controls.z;

    // Native 16³ 3D LUT coordinate transform addresses the centers of the first and last texels.
    // Profiles without a LUT reference (e.g. Everstar_Main_005.sky) have lut_weights == 0 and keep `color`.
    let clamped_color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    let uvw = clamped_color * 0.9375 + vec3<f32>(0.03125);
    var output = color;
    if settings.lut_weights.x > 0.0 && textureDimensions(lut0).x == 16u {
        output += (textureSampleLevel(lut0, linear_sampler, uvw, 0.0).rgb - color) * settings.lut_weights.x;
    }
    if settings.lut_weights.y > 0.0 && textureDimensions(lut1).x == 16u {
        output += (textureSampleLevel(lut1, linear_sampler, uvw, 0.0).rgb - color) * settings.lut_weights.y;
    }
    if settings.lut_weights.z > 0.0 && textureDimensions(lut2).x == 16u {
        output += (textureSampleLevel(lut2, linear_sampler, uvw, 0.0).rgb - color) * settings.lut_weights.z;
    }
    if settings.lut_weights.w > 0.0 && textureDimensions(lut3).x == 16u {
        output += (textureSampleLevel(lut3, linear_sampler, uvw, 0.0).rgb - color) * settings.lut_weights.w;
    }

    // Final ppp_gamma (CB0[0].x, defaults to 1.0 in WildStar64).
    let ppp_gamma = max(settings.screen.bloom.w, 1e-4);
    let final_rgb = select(abs(output), pow(abs(output), vec3<f32>(ppp_gamma)), abs(ppp_gamma - 1.0) > 1e-5);
    return vec4<f32>(final_rgb, source.a);
}

// WildStar FxaaPS perceptual green-red luma: g * (0.587 / 0.299) + r = g * 1.963211 + r.
// Computed in gamma-2.0 perceptual space (sqrt of linear [0..1]) so edge thresholds match native gamma targets.
fn fxaa_luma(linear_rgb: vec3<f32>) -> f32 {
    let p = sqrt(clamp(linear_rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    return p.y * 1.963211 + p.x;
}

// WildStar FxaaPS_ps_4_0_005 (highest non-debug quality tier: 9-tap subpixel filter + 32-step edge walk).
@fragment
fn fxaa_ps(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let full_size = vec2<f32>(textureDimensions(scene));
    let rcp_frame = 1.0 / max(full_size, vec2<f32>(1.0));
    let vp_min = view.viewport.xy / full_size;
    let vp_max = (view.viewport.xy + view.viewport.zw) / full_size;
    let center = textureSampleLevel(scene, linear_sampler, in.uv, 0.0);
    if any(in.uv < vp_min) || any(in.uv > vp_max) {
        return center;
    }

    let uv_min = vp_min + rcp_frame * 0.5;
    let uv_max = max(vp_max - rcp_frame * 0.5, uv_min);

    let rgb_n = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(0.0, -rcp_frame.y), uv_min, uv_max), 0.0).rgb;
    let rgb_w = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(-rcp_frame.x, 0.0), uv_min, uv_max), 0.0).rgb;
    let rgb_m = center.rgb;
    let rgb_e = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(rcp_frame.x, 0.0), uv_min, uv_max), 0.0).rgb;
    let rgb_s = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(0.0, rcp_frame.y), uv_min, uv_max), 0.0).rgb;

    let luma_n = fxaa_luma(rgb_n);
    let luma_w = fxaa_luma(rgb_w);
    let luma_m = fxaa_luma(rgb_m);
    let luma_e = fxaa_luma(rgb_e);
    let luma_s = fxaa_luma(rgb_s);

    let range_min = min(luma_m, min(min(luma_n, luma_w), min(luma_s, luma_e)));
    let range_max = max(luma_m, max(max(luma_n, luma_w), max(luma_s, luma_e)));
    let range = range_max - range_min;
    if range < max(0.04166667, range_max * 0.125) {
        return center;
    }

    let luma_l = (luma_n + luma_w + luma_e + luma_s) * 0.25;
    let range_l = abs(luma_l - luma_m);
    let blend_l = min(max(range_l / range - 0.25, 0.0) * 1.3333334, 0.75);

    let rgb_nw = textureSampleLevel(scene, linear_sampler, clamp(in.uv - rcp_frame, uv_min, uv_max), 0.0).rgb;
    let rgb_ne = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(rcp_frame.x, -rcp_frame.y), uv_min, uv_max), 0.0).rgb;
    let rgb_sw = textureSampleLevel(scene, linear_sampler, clamp(in.uv + vec2<f32>(-rcp_frame.x, rcp_frame.y), uv_min, uv_max), 0.0).rgb;
    let rgb_se = textureSampleLevel(scene, linear_sampler, clamp(in.uv + rcp_frame, uv_min, uv_max), 0.0).rgb;
    let rgb_avg = (rgb_n + rgb_w + rgb_m + rgb_e + rgb_s + rgb_nw + rgb_ne + rgb_sw + rgb_se) * 0.11111111;

    let luma_nw = fxaa_luma(rgb_nw);
    let luma_ne = fxaa_luma(rgb_ne);
    let luma_sw = fxaa_luma(rgb_sw);
    let luma_se = fxaa_luma(rgb_se);

    let edge_vert = abs(0.25 * luma_nw - 0.5 * luma_n + 0.25 * luma_ne)
        + abs(0.5 * luma_w - luma_m + 0.5 * luma_e)
        + abs(0.25 * luma_sw - 0.5 * luma_s + 0.25 * luma_se);
    let edge_horz = abs(0.25 * luma_nw - 0.5 * luma_w + 0.25 * luma_sw)
        + abs(0.5 * luma_n - luma_m + 0.5 * luma_s)
        + abs(0.25 * luma_ne - 0.5 * luma_e + 0.25 * luma_se);
    let horz_span = edge_horz >= edge_vert;

    var length_sign = select(-rcp_frame.x, -rcp_frame.y, horz_span);
    var luma_neg = select(luma_w, luma_n, horz_span);
    var luma_pos = select(luma_e, luma_s, horz_span);

    let grad_neg = abs(luma_neg - luma_m);
    let grad_pos = abs(luma_pos - luma_m);
    let luma_avg_neg = (luma_neg + luma_m) * 0.5;
    let luma_avg_pos = (luma_pos + luma_m) * 0.5;
    let neg_pair = grad_neg >= grad_pos;
    let luma_end_avg = select(luma_avg_pos, luma_avg_neg, neg_pair);
    let gradient_scaled = select(grad_pos, grad_neg, neg_pair) * 0.25;
    if !neg_pair {
        length_sign = -length_sign;
    }

    let sub_pos = in.uv + select(vec2<f32>(length_sign * 0.5, 0.0), vec2<f32>(0.0, length_sign * 0.5), horz_span);
    let off_np = select(vec2<f32>(0.0, rcp_frame.y), vec2<f32>(rcp_frame.x, 0.0), horz_span);

    var pos_n = sub_pos - off_np;
    var pos_p = sub_pos + off_np;
    var luma_end_n = luma_end_avg;
    var luma_end_p = luma_end_avg;
    var done_n = false;
    var done_p = false;

    for (var step = 0; step < 32; step = step + 1) {
        if !done_n {
            luma_end_n = fxaa_luma(textureSampleLevel(scene, linear_sampler, clamp(pos_n, uv_min, uv_max), 0.0).rgb);
        }
        if !done_p {
            luma_end_p = fxaa_luma(textureSampleLevel(scene, linear_sampler, clamp(pos_p, uv_min, uv_max), 0.0).rgb);
        }
        done_n = done_n || (abs(luma_end_n - luma_end_avg) >= gradient_scaled);
        done_p = done_p || (abs(luma_end_p - luma_end_avg) >= gradient_scaled);
        if done_n && done_p {
            break;
        }
        if !done_n {
            pos_n -= off_np;
        }
        if !done_p {
            pos_p += off_np;
        }
    }

    let dst_n = select(in.uv.y - pos_n.y, in.uv.x - pos_n.x, horz_span);
    let dst_p = select(pos_p.y - in.uv.y, pos_p.x - in.uv.x, horz_span);
    let dir_neg = dst_n < dst_p;
    let luma_end = select(luma_end_p, luma_end_n, dir_neg);
    let m_less = (luma_m - luma_end_avg) < 0.0;
    let end_less = (luma_end - luma_end_avg) < 0.0;
    let good_span = m_less != end_less;

    let span_len = max(dst_n + dst_p, 1e-6);
    let dst = min(dst_n, dst_p);
    let pixel_offset = select(0.0, (-dst / span_len + 0.5) * length_sign, good_span);
    let edge_uv = clamp(
        in.uv + select(vec2<f32>(pixel_offset, 0.0), vec2<f32>(0.0, pixel_offset), horz_span),
        uv_min,
        uv_max,
    );
    let rgb_edge = textureSampleLevel(scene, linear_sampler, edge_uv, 0.0).rgb;
    let aa_rgb = mix(rgb_edge, rgb_avg, blend_l);
    return vec4<f32>(aa_rgb, center.a);
}
