//! Bevy renderer integration for WildStar .sky files.
//! Evaluates day-night cycles, sun positions, ambient and directional lighting,
//! fog, skydome background, and celestial models (suns, moons, stars, clouds, nebulae)
//! to drive Bevy's lighting, camera systems and skybox background.

use bevy::camera::ClearColorConfig;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::color::Color;
use bevy::light::NotShadowCaster;
use bevy::math::{Vec3, Vec4};
use bevy::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use wildstar_formats::assets::{AssetIndex, virtual_key};
use wildstar_formats::m3::{self, M3Material, M3Model};
use wildstar_formats::sky::{SkyFile, SkyGroup, read_sky};
use wildstar_formats::tbl::{Table, WorldSky, WorldZone, world_skies, world_zones};

use crate::sky_dome::SkyGradient;
use crate::sky_fog::SkyFog;
use crate::sky_model::SkyModelMaterial;
use crate::world_color::ScreenColor;

/// Evaluated atmospheric parameters for the Bevy renderer at a specific time of day.
#[derive(Debug, Clone)]
pub struct EvaluatedSky {
    pub ambient_color: Color,
    pub sun_diffuse_color: Color,
    pub sun_direction: Vec3,
    pub sun_elevation_deg: f32,
    pub sun_azimuth_deg: f32,
    pub sun_specular_color: Color,
    pub fog_start: f32,
    pub fog_end: f32,
    pub sky_start: f32,
    pub sky_end: f32,
    pub cloud_fog: f32,
    pub sky_fog: f32,
    pub cloud_set_id: u32,
    /// Aggregated `(SkyCloudSet ID, opacity weight)` pairs, including each
    /// source sky's temporal CloudAlpha and normalized WorldSky weight.
    pub cloud_sets: Vec<(u32, f32)>,
    pub cloud_alpha: f32,
    pub night_ambient: Color,
    pub horizon_fog_mod: Color,
    /// Raw SunDiffuse RGB and FogSH DC term used by M3CloudPS.
    pub cloud_sun_color: Vec3,
    pub cloud_fog_color: Vec3,
    /// Sun colour of the terrain and model lighting (gamma space, may exceed 1).
    pub sun_light_color: Vec3,
    /// LightingSH (0x28) second-order SH irradiance (RGB per basis, w unused); LightSunSkyPS cb1[0..6].
    pub lighting_sh: [Vec4; 9],
    pub(super) sky_gradient: Option<SkyGradient>,
    pub(super) cloud_gradient: SkyGradient,
    fog_gradient: Option<SkyGradient>,
    pub(super) screen_color: ScreenColor,
    pub(super) color_luts: Vec<(String, f32)>,
}

impl Default for EvaluatedSky {
    fn default() -> Self {
        Self {
            ambient_color: Color::srgb(0.2, 0.2, 0.25),
            sun_diffuse_color: Color::srgb(1.0, 0.95, 0.9),
            sun_direction: Vec3::new(0.5, -1.0, 0.3).normalize(),
            sun_elevation_deg: 45.0,
            sun_azimuth_deg: 135.0,
            sun_specular_color: Color::srgb(1.0, 1.0, 1.0),
            fog_start: 100.0,
            fog_end: 1500.0,
            sky_start: 50.0,
            sky_end: 2000.0,
            cloud_fog: 0.1,
            sky_fog: 0.5,
            cloud_set_id: 0,
            cloud_sets: Vec::new(),
            cloud_alpha: 1.0,
            night_ambient: Color::BLACK,
            horizon_fog_mod: Color::srgb(0.15, 0.2, 0.3),
            cloud_sun_color: Vec3::new(1.0, 0.95, 0.9),
            cloud_fog_color: Vec3::ZERO,
            sun_light_color: Vec3::new(1.0, 0.95, 0.9),
            lighting_sh: [Vec4::ZERO; 9],
            sky_gradient: None,
            cloud_gradient: SkyGradient::default(),
            fog_gradient: None,
            screen_color: ScreenColor::default(),
            color_luts: Vec::new(),
        }
    }
}

fn sh_basis(d: [f32; 3]) -> [f32; 9] {
    let [x, y, z] = d;
    [
        0.2820948,
        -0.48860252 * y,
        0.48860252 * z,
        -0.48860252 * x,
        1.0925485 * x * y,
        -1.0925485 * y * z,
        0.31539157 * (3.0 * z * z - 1.0),
        -1.0925485 * x * z,
        0.54627424 * (x * x - y * y),
    ]
}

fn sh_direction(elev_deg: f32, azim_deg: f32) -> [f32; 3] {
    let e = elev_deg.to_radians();
    let a = azim_deg.to_radians();
    [a.cos() * e.cos(), e.sin(), a.sin() * e.cos()]
}

fn add_directional_sh(sh: &mut [f32; 27], color: &[f32], d: [f32; 3]) {
    let basis = sh_basis(d);
    for c in 0..3 {
        for k in 0..9 {
            sh[c * 9 + k] += color[c] * 2.956793 * basis[k];
        }
    }
}

/// Angular source projection shared by cone and local-source tracks.
/// Coefficients follow the client's two projections and the independent
/// `tools/analysis/sky_native_check.py` reference.
fn add_angular_sh(
    sh: &mut [f32; 27],
    color: &[f32],
    d: [f32; 3],
    angle: f32,
    normalize_cone: bool,
) {
    let cs = angle.cos();
    let sn = angle.sin();
    let norm = if normalize_cone {
        angle.min(1.0).sin().powi(2)
    } else {
        1.0
    };
    let gains = [
        1.7724539 * (1.0 - cs),
        sn * sn * 3.0699801 * 0.5,
        (cs * cs - 1.0) * cs * -3.9633274 * 0.5,
    ];
    let [x, y, z] = d;
    let shape = [
        1.0,
        -y,
        z,
        -x,
        8.6602545 * x * y * 0.2,
        8.6602545 * y * z * -0.2,
        z * z - x * x * 0.5 - y * y * 0.5,
        8.6602545 * x * z * -0.2,
        8.6602545 * (x * x - y * y) * 0.1,
    ];
    for c in 0..3 {
        for k in 0..9 {
            let gain = gains[if k == 0 {
                0
            } else if k < 4 {
                1
            } else {
                2
            }];
            sh[c * 9 + k] += color[c] / norm * gain * shape[k];
        }
    }
}

fn add_cone_sh(sh: &mut [f32; 27], color: &[f32], d: [f32; 3], angle: f32) {
    if angle < 0.0001 {
        add_directional_sh(sh, color, d);
    } else {
        add_angular_sh(sh, color, d, angle, true);
    }
}

fn add_local_source_sh(sh: &mut [f32; 27], color: &[f32], d: [f32; 3], distance: f32) {
    let length = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if length <= 1e-12 {
        return;
    }
    let unit = [d[0] / length, d[1] / length, d[2] / length];
    let angle = if distance < length {
        (distance / length).clamp(-1.0, 1.0).acos()
    } else {
        1.0
    };
    add_angular_sh(sh, color, unit, angle, false);
}

fn group_has_data(g: &SkyGroup) -> bool {
    !g.ambient_tracks.is_empty()
        || !g.directional_tracks.is_empty()
        || !g.hemisphere_tracks.is_empty()
        || !g.cone_tracks.is_empty()
        || !g.array_0x48.is_empty()
        || !g.array_0x58.is_empty()
        || !g.sh_track.is_empty()
        || !g.record_110_track.is_empty()
}

/// Samples the supported SH contributions and the sixteen band colors once per sky.
fn sample_sky_group(g: &SkyGroup, time_seconds: f32) -> Option<SkyGradient> {
    if !group_has_data(g) {
        return None;
    }
    let mut sh = [0.0f32; 27];
    let mut bands = [Vec4::ZERO; 16];

    for t in &g.ambient_tracks {
        if let Some(v) = t.sample(time_seconds) {
            if v.len() >= 3 {
                for c in 0..3 {
                    sh[c * 9] += v[c] * 3.5449078;
                }
            }
        }
    }
    for t in &g.directional_tracks {
        if let Some(v) = t.sample(time_seconds) {
            if v.len() >= 7 {
                add_directional_sh(&mut sh, &v[4..7], sh_direction(v[0], v[1]));
            }
        }
    }
    for t in &g.hemisphere_tracks {
        if let Some(v) = t.sample(time_seconds) {
            if v.len() >= 11 {
                let d = sh_direction(v[0], v[1]);
                for c in 0..3 {
                    let mean = (v[4 + c] + v[8 + c]) * 0.5;
                    let delta = (v[4 + c] - mean) * 3.0699801;
                    sh[c * 9] += mean * 5.317362;
                    sh[c * 9 + 1] -= delta * d[1];
                    sh[c * 9 + 2] += delta * d[2];
                    sh[c * 9 + 3] -= delta * d[0];
                }
            }
        }
    }
    for t in &g.cone_tracks {
        if let Some(v) = t.sample(time_seconds) {
            if v.len() >= 9 {
                add_cone_sh(&mut sh, &v[4..7], sh_direction(v[0], v[1]), v[8]);
            }
        }
    }
    for t in &g.array_0x48 {
        if let Some(v) = t.sample(time_seconds) {
            if v.len() >= 10 {
                let mut d = sh_direction(v[0], v[1]);
                for component in &mut d {
                    *component *= v[9];
                }
                add_local_source_sh(&mut sh, &v[4..7], d, v[8]);
            }
        }
    }
    for t in &g.array_0x58 {
        if let Some(v) = t.sample(time_seconds) {
            for (dst, &src) in sh.iter_mut().zip(v.iter()) {
                *dst += src;
            }
        }
    }
    if let Some(v) = g.sh_track.sample(time_seconds) {
        for (dst, &src) in sh.iter_mut().zip(v.iter()) {
            *dst += src;
        }
    }
    if let Some(v) = g.record_110_track.sample(time_seconds) {
        if v.len() >= 68 {
            for i in 0..16 {
                let offset = 4 + i * 4;
                bands[i] = Vec4::new(v[offset], v[offset + 1], v[offset + 2], v[offset + 3]);
            }
        }
    }

    Some(SkyGradient {
        coefficients: std::array::from_fn(|k| Vec4::new(sh[k], sh[9 + k], sh[18 + k], 0.0)),
        bands,
    })
}

fn sample_sky_color(gradient: &SkyGradient, direction: [f32; 3], band: usize) -> [f32; 3] {
    let mut color = gradient.bands[band];
    for (coefficient, basis) in gradient.coefficients.iter().zip(sh_basis(direction)) {
        color += *coefficient * basis;
    }
    color
        .truncate()
        .clamp(Vec3::ZERO, Vec3::splat(1.5))
        .to_array()
}

/// Evaluates a `SkyFile` at a given day second (0.0 .. 86400.0).
pub fn evaluate_sky(sky: &SkyFile, time_seconds: f32) -> EvaluatedSky {
    // WildStar 16042 uses these fog defaults when the 0x2D0 track is empty
    // (the client's evaluator and its preset tables).
    let mut eval = EvaluatedSky {
        fog_start: 50.0,
        fog_end: 700.0,
        cloud_fog: 0.5,
        sky_fog: 0.0,
        sky_gradient: sample_sky_group(&sky.sky_group, time_seconds),
        cloud_gradient: sample_sky_group(&sky.cloud_group, time_seconds).unwrap_or_default(),
        ..Default::default()
    };

    // NightAmbient (0x3B0)
    let mut night_rgb = [0.0f32; 3];
    if let Some(na) = sky.night_ambient.sample(time_seconds) {
        if na.len() >= 4 {
            night_rgb = [na[0].max(0.0), na[1].max(0.0), na[2].max(0.0)];
            eval.night_ambient = Color::srgba(
                night_rgb[0],
                night_rgb[1],
                night_rgb[2],
                na[3].clamp(0.0, 1.0),
            );
        }
    }

    // Ambient RGBA: combine 0x288 track with LightingSH (0x28) upward/DC irradiance and NightAmbient (0x3B0).
    // Many WildStar zones (e.g. Arcterra) store their primary ambient irradiance in LightingSH (0x28)
    // while 0x288 contains only a dark offset (~0.03).
    let lighting = sample_sky_group(&sky.lighting_group, time_seconds);
    if let Some(g) = &lighting {
        eval.lighting_sh = g.coefficients;
    }
    let sh_amb = lighting
        .as_ref()
        .map(|g| sample_sky_color(g, [0.0, 1.0, 0.0], 0));
    if let Some(amb) = sky.ambient.sample(time_seconds) {
        if amb.len() >= 4 {
            let mut r = amb[0].max(0.0);
            let mut g = amb[1].max(0.0);
            let mut b = amb[2].max(0.0);
            if let Some(sh) = sh_amb {
                r = (r + sh[0] + night_rgb[0]).clamp(0.0, 1.0);
                g = (g + sh[1] + night_rgb[1]).clamp(0.0, 1.0);
                b = (b + sh[2] + night_rgb[2]).clamp(0.0, 1.0);
            }
            eval.ambient_color = Color::srgba(r, g, b, amb[3].clamp(0.0, 1.0));
        }
    } else if let Some(rgb) = sh_amb {
        eval.ambient_color = Color::srgb(
            (rgb[0] + night_rgb[0]).clamp(0.0, 1.0),
            (rgb[1] + night_rgb[1]).clamp(0.0, 1.0),
            (rgb[2] + night_rgb[2]).clamp(0.0, 1.0),
        );
    }

    // SunDiffuse (0x2A0): elevationDeg, azimuthDeg, _, _, RGBA
    if let Some(sun) = sky.sun_diffuse.sample(time_seconds) {
        if sun.len() >= 8 {
            eval.sun_elevation_deg = sun[0];
            eval.sun_azimuth_deg = sun[1];

            // The direction the light travels. The running client holds the direction
            // towards the sun as (-sin a cos e, sin e, -cos a cos e).
            let (e, a) = (sun[0].to_radians(), sun[1].to_radians());
            eval.sun_direction = Vec3::new(a.sin() * e.cos(), -e.sin(), a.cos() * e.cos());

            let mut sr = sun[4].max(0.0);
            let mut sg = sun[5].max(0.0);
            let mut sb = sun[6].max(0.0);
            eval.cloud_sun_color = Vec3::new(sr, sg, sb);
            eval.sun_light_color = eval.cloud_sun_color;
            // In LightSunSkyPS, directional SH from LightingSH (0x28) contributes alongside SunDiffuse (0x2A0).
            let ws_sun_dir = sh_direction(sun[0], sun[1]);
            if let Some(sh_sun) = lighting
                .as_ref()
                .map(|g| sample_sky_color(g, ws_sun_dir, 0))
            {
                sr = (sr + sh_sun[0]).clamp(0.0, 1.0);
                sg = (sg + sh_sun[1]).clamp(0.0, 1.0);
                sb = (sb + sh_sun[2]).clamp(0.0, 1.0);
            }
            eval.sun_diffuse_color = Color::srgba(sr, sg, sb, sun[7].clamp(0.0, 1.0));
        }
    }

    // The client lights with three times the 0x288 track, not with SunDiffuse
    // (read from the running game's sky struct, +0x90).
    if let Some(amb) = sky.ambient.sample(time_seconds) {
        if amb.len() >= 4 {
            eval.sun_light_color =
                Vec3::new(amb[0], amb[1], amb[2]).max(Vec3::ZERO) * SUN_COLOUR_SCALE;
        }
    }

    // SunSpecular (0x2B8): RGBA
    if let Some(spec) = sky.sun_specular.sample(time_seconds) {
        if spec.len() >= 4 {
            eval.sun_specular_color = Color::srgba(
                spec[0].max(0.0),
                spec[1].max(0.0),
                spec[2].max(0.0),
                spec[3].clamp(0.0, 1.0),
            );
        }
    }

    // FogDistance (0x2D0): FogStart, FogEnd, SkyStart, SkyEnd, CloudFog, SkyFog
    if let Some(fog) = sky.fog_distance.sample(time_seconds) {
        if fog.len() >= 6 {
            eval.fog_start = fog[0];
            eval.fog_end = fog[1];
            eval.sky_start = fog[2];
            eval.sky_end = fog[3];
            eval.cloud_fog = fog[4];
            eval.sky_fog = fog[5];
        }
    }

    // CloudSetId (0x310)
    let resources = sky.cloud_set_id.sample_resources(time_seconds as u32);
    if let Some((id, _)) = resources.first() {
        eval.cloud_set_id = *id;
    }

    // CloudAlpha (0x328)
    if let Some(ca) = sky.cloud_alpha.sample(time_seconds) {
        if let Some(&alpha) = ca.first() {
            eval.cloud_alpha = alpha.max(0.0);
        }
    }
    eval.cloud_sets = resources
        .into_iter()
        .filter(|(id, weight)| *id != 0 && *weight > 0.0)
        .map(|(id, weight)| (id, weight * eval.cloud_alpha))
        .collect();

    // M3CloudPS uses the FogSH DC term rather than the horizon band colour.
    if let Some(fog) = sample_sky_group(&sky.fog_group, time_seconds) {
        eval.cloud_fog_color = fog.coefficients[0].truncate() * 0.2820948;
    }

    // Horizon fog colour: evaluated from FogSH group (0x158) band 12 (horizon) or SkySH group (0xC0) band 12,
    // modulated by HorizonFogMod (0x3C8) when present, falling back to ambient colour instead of pure white.
    let fog_gradient = sample_sky_group(&sky.fog_group, time_seconds);
    let base_fog_rgb = fog_gradient
        .as_ref()
        .or(eval.sky_gradient.as_ref())
        .map(|gradient| sample_sky_color(gradient, [0.0, 0.0, 1.0], 12));
    if !sky.fog_group.record_110_track.is_empty() {
        eval.fog_gradient = fog_gradient;
    }

    if let Some(hf) = sky.horizon_fog_mod.sample(time_seconds) {
        if hf.len() >= 4 {
            if let Some(fog_rgb) = base_fog_rgb {
                eval.horizon_fog_mod = Color::srgba(
                    (fog_rgb[0] * hf[0].max(0.0)).clamp(0.0, 1.0),
                    (fog_rgb[1] * hf[1].max(0.0)).clamp(0.0, 1.0),
                    (fog_rgb[2] * hf[2].max(0.0)).clamp(0.0, 1.0),
                    hf[3].clamp(0.0, 1.0),
                );
            } else {
                eval.horizon_fog_mod = Color::srgba(
                    hf[0].max(0.0),
                    hf[1].max(0.0),
                    hf[2].max(0.0),
                    hf[3].clamp(0.0, 1.0),
                );
            }
        }
    } else if let Some(fog_rgb) = base_fog_rgb {
        eval.horizon_fog_mod = Color::srgb(
            fog_rgb[0].clamp(0.0, 1.0),
            fog_rgb[1].clamp(0.0, 1.0),
            fog_rgb[2].clamp(0.0, 1.0),
        );
    } else {
        eval.horizon_fog_mod = eval.ambient_color;
    }

    eval.screen_color = sky.screen.sample(time_seconds)
        .and_then(|sample| ScreenColor::from_track(&sample))
        .unwrap_or_default();
    if !sky.color_lut_tex.is_empty() {
        eval.color_luts.push((virtual_key(&sky.color_lut_tex), 1.0));
    }

    eval
}

/// Blends multiple `EvaluatedSky` results according to normalized weights.
#[allow(dead_code)]
pub fn blend_evaluated_skies(entries: &[(EvaluatedSky, f32)]) -> EvaluatedSky {
    if entries.is_empty() {
        return EvaluatedSky::default();
    }
    if let [(sky, _)] = entries {
        return sky.clone();
    }
    let total_weight: f32 = entries.iter().map(|(_, w)| *w).sum();
    if total_weight <= 1e-6 {
        return entries[0].0.clone();
    }

    let mut blended = EvaluatedSky::default();
    let mut amb = Vec4::ZERO;
    let mut sun_diff = Vec4::ZERO;
    let mut sun_spec = Vec4::ZERO;
    let mut sun_dir = Vec3::ZERO;
    let mut night_amb = Vec4::ZERO;
    let mut fog_colour = Vec4::ZERO;
    let mut fog_start = 0.0;
    let mut fog_end = 0.0;
    let mut sky_start = 0.0;
    let mut sky_end = 0.0;
    let mut cloud_alpha = 0.0;
    let mut cloud_fog = 0.0;
    let mut sky_fog = 0.0;
    let mut fog_gradient_weight = 0.0;
    let mut cloud_sets: HashMap<u32, f32> = HashMap::new();
    let mut color_luts = HashMap::<String, f32>::new();
    let mut screen_color = ScreenColor::ZERO;
    blended.cloud_sun_color = Vec3::ZERO;
    blended.cloud_fog_color = Vec3::ZERO;
    blended.sun_light_color = Vec3::ZERO;

    for (sky, weight) in entries {
        let norm = weight / total_weight;
        screen_color.sepia += sky.screen_color.sepia * norm;
        screen_color.controls += sky.screen_color.controls * norm;
        screen_color.bloom += sky.screen_color.bloom * norm;
        screen_color.scatter += sky.screen_color.scatter * norm;
        for (path, coverage) in &sky.color_luts {
            *color_luts.entry(path.clone()).or_default() += norm * coverage;
        }
        blended
            .cloud_gradient
            .add_weighted(&sky.cloud_gradient, norm);
        for (dst, src) in blended.lighting_sh.iter_mut().zip(sky.lighting_sh.iter()) {
            *dst += *src * norm;
        }
        blended.cloud_sun_color += sky.cloud_sun_color * norm;
        blended.cloud_fog_color += sky.cloud_fog_color * norm;
        blended.sun_light_color += sky.sun_light_color * norm;
        for &(id, cloud_weight) in &sky.cloud_sets {
            if id != 0 && cloud_weight > 0.0 {
                *cloud_sets.entry(id).or_insert(0.0) += cloud_weight * norm;
            }
        }
        if let Some(gradient) = &sky.sky_gradient {
            blended
                .sky_gradient
                .get_or_insert_with(SkyGradient::default)
                .add_weighted(gradient, norm);
        }
        if let Some(gradient) = &sky.fog_gradient {
            blended
                .fog_gradient
                .get_or_insert_with(SkyGradient::default)
                .add_weighted(gradient, norm);
            fog_gradient_weight += norm;
        }
        let c = sky.ambient_color.to_linear();
        amb += Vec4::new(c.red, c.green, c.blue, c.alpha) * norm;

        let s = sky.sun_diffuse_color.to_linear();
        sun_diff += Vec4::new(s.red, s.green, s.blue, s.alpha) * norm;

        let sp = sky.sun_specular_color.to_linear();
        sun_spec += Vec4::new(sp.red, sp.green, sp.blue, sp.alpha) * norm;

        let na = sky.night_ambient.to_linear();
        night_amb += Vec4::new(na.red, na.green, na.blue, na.alpha) * norm;
        let fc = sky.horizon_fog_mod.to_linear();
        fog_colour += Vec4::new(fc.red, fc.green, fc.blue, fc.alpha) * norm;

        sun_dir += sky.sun_direction * norm;
        fog_start += sky.fog_start * norm;
        fog_end += sky.fog_end * norm;
        sky_start += sky.sky_start * norm;
        sky_end += sky.sky_end * norm;
        cloud_alpha += sky.cloud_alpha * norm;
        cloud_fog += sky.cloud_fog * norm;
        sky_fog += sky.sky_fog * norm;
    }

    blended.ambient_color = Color::linear_rgba(amb.x, amb.y, amb.z, amb.w);
    blended.sun_diffuse_color = Color::linear_rgba(sun_diff.x, sun_diff.y, sun_diff.z, sun_diff.w);
    blended.sun_specular_color = Color::linear_rgba(sun_spec.x, sun_spec.y, sun_spec.z, sun_spec.w);
    blended.night_ambient = Color::linear_rgba(night_amb.x, night_amb.y, night_amb.z, night_amb.w);
    // This colour drives both camera background and distance-fog, so it must
    // blend alongside sun/ambient when crossing WorldSky zone boundaries.
    blended.horizon_fog_mod =
        Color::linear_rgba(fog_colour.x, fog_colour.y, fog_colour.z, fog_colour.w);
    blended.sun_direction = sun_dir.normalize_or_zero();
    blended.fog_start = fog_start;
    blended.fog_end = fog_end;
    blended.sky_start = sky_start;
    blended.sky_end = sky_end;
    blended.cloud_alpha = cloud_alpha;
    blended.cloud_fog = cloud_fog;
    blended.sky_fog = sky_fog;
    if let Some(gradient) = blended.fog_gradient.as_mut()
        && fog_gradient_weight > 0.0
    {
        let summed = std::mem::take(gradient);
        gradient.add_weighted(&summed, fog_gradient_weight.recip());
    }
    blended.cloud_set_id = entries[0].0.cloud_set_id;
    blended.cloud_sets = cloud_sets.into_iter().collect();
    blended.cloud_sets.sort_unstable_by_key(|(id, _)| *id);
    blended.screen_color = screen_color;
    blended.color_luts = color_luts.into_iter().collect();
    blended.color_luts.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    blended
}

/// Cache of loaded `.sky` files, `WorldSky.tbl`, and `WorldZone.tbl` index.
#[derive(Resource, Default)]
pub struct SkyManager {
    pub world_skies: HashMap<u32, WorldSky>,
    pub world_zones: HashMap<u32, WorldZone>,
    pub loaded_skies: HashMap<String, Arc<SkyFile>>,
    pub time_of_day: f32, // In seconds (default e.g. 12:00 = 43200.0)
    pub current_evaluated: Option<EvaluatedSky>,
    pub current_sky_id: Option<u32>,
    pub current_sky_path: Option<String>,
    pub current_zone_id: Option<u32>,
    pub skybox_root_entity: Option<Entity>,
    skybox_sky_ids: Vec<u32>,
    active_sky_weights: HashMap<u32, f32>,
}

impl SkyManager {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self {
            world_skies: HashMap::new(),
            world_zones: HashMap::new(),
            loaded_skies: HashMap::new(),
            time_of_day: 43200.0, // 12:00 PM
            current_evaluated: None,
            current_sky_id: None,
            current_sky_path: None,
            current_zone_id: None,
            skybox_root_entity: None,
            skybox_sky_ids: Vec::new(),
            active_sky_weights: HashMap::new(),
        }
    }

    /// Load or ensure `WorldSky.tbl` and `WorldZone.tbl` are parsed.
    pub fn ensure_tables(&mut self, index: &AssetIndex) -> Result<(), String> {
        if self.world_skies.is_empty() {
            if let Some(tbl_path) = index
                .resolve("DB/WorldSky.tbl")
                .or_else(|| index.find_name("WorldSky.tbl").into_iter().next())
            {
                if let Ok(table) = Table::read_file(&tbl_path.path) {
                    if let Ok(skies) = world_skies(&table) {
                        self.world_skies = skies;
                    }
                }
            }
        }
        if self.world_zones.is_empty() {
            if let Some(zone_path) = index
                .resolve("DB/WorldZone.tbl")
                .or_else(|| index.find_name("WorldZone.tbl").into_iter().next())
            {
                if let Ok(ztable) = Table::read_file(&zone_path.path) {
                    if let Ok(zones) = world_zones(&ztable) {
                        self.world_zones = zones;
                    }
                }
            }
        }
        Ok(())
    }

    /// Read or fetch cached `SkyFile` by virtual asset path.
    pub fn get_or_load_sky(&mut self, index: &AssetIndex, path: &str) -> Option<Arc<SkyFile>> {
        if let Some(sky) = self.loaded_skies.get(path) {
            return Some(sky.clone());
        }
        let asset = index.resolve(path)?;
        let bytes = std::fs::read(&asset.path).ok()?;
        let sky = read_sky(&bytes).ok()?;
        let arc = Arc::new(sky);
        self.loaded_skies.insert(path.to_string(), arc.clone());
        Some(arc)
    }

    /// Resolve a `WorldSky.tbl` ID into a `SkyFile`.
    pub fn get_sky_by_id(&mut self, index: &AssetIndex, sky_id: u32) -> Option<Arc<SkyFile>> {
        let path = self.world_skies.get(&sky_id)?.asset_path.clone();
        self.get_or_load_sky(index, &path)
    }
}

/// Apply evaluated sky directional lighting to Bevy DirectionalLight component.
pub fn apply_sky_to_sun_light(
    evaluated: &EvaluatedSky,
    light: &mut DirectionalLight,
    transform: &mut Transform,
) {
    // LightSunSkyPS adds the sun colour to the sky's SH. The shaders decode with
    // gamma 2.2, so encode with the same curve.
    let sun = evaluated.sun_light_color.max(Vec3::ZERO).powf(2.2);
    light.color = Color::linear_rgb(sun.x, sun.y, sun.z);
    // Aim light along sun direction
    if evaluated.sun_direction.length_squared() > 1e-4 {
        let dir = evaluated.sun_direction.normalize();
        // Prevent colinear NaN / panic when sun points straight down or up
        let up = if dir.dot(Vec3::Y).abs() > 0.98 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        *transform = Transform::from_translation(Vec3::ZERO).looking_to(dir, up);
    }
}

#[derive(Component)]
pub struct ParaWorldSun;

/// Illuminance at which a Bevy Lambert surface facing the sun shows `albedo * sun colour`
/// (pi / exposure of the default camera). The terrain and M3 shaders divide by it again.
pub const SUN_UNIT: f32 = 3135.7;
const SUN_COLOUR_SCALE: f32 = 3.0;
/// Environment map intensity that turns a texel into the same displayed brightness.
pub const AMBIENT_UNIT: f32 = 998.1;

/// Component tagging spawned skybox root entities that should follow the camera translation.
#[derive(Component)]
pub struct SkyboxRoot;

/// Marker and tracking data for celestial and sky models (suns, moons, stars, clouds).
#[derive(Component)]
pub struct SkyboxCelestial {
    pub model_index: usize,
    /// All WorldSky IDs represented by this deduplicated .sky model instance.
    pub sky_ids: Vec<u32>,
    pub sky_path: String,
    asset_key: String,
    draw_order: usize,
    parts: Vec<SkyboxPart>,
    model: M3Model,
    clock: SkyboxClipClock,
    last_sample: Option<u32>,
    animated_bones: bool,
}

struct SkyboxPart {
    mesh: Handle<Mesh>,
    material: Handle<SkyModelMaterial>,
    source_material: u16,
    skin_sources: Vec<(u32, u16)>,
}

#[derive(Default)]
struct SkyboxClipClock {
    start_ms: u32,
    duration_ms: u32,
    created_at: f64,
    sync_to_day: bool,
}

impl SkyboxClipClock {
    fn new(model: &M3Model, created_at: f64, sync_to_day: bool) -> Self {
        let clip = crate::m3_skin::sky_clip(model);
        Self {
            start_ms: clip.map_or(0, |clip| clip.start_ms),
            duration_ms: clip.map_or(0, |clip| clip.end_ms.saturating_sub(clip.start_ms)),
            created_at,
            sync_to_day,
        }
    }

    fn sample(&self, now: f64, day_seconds: f32) -> u32 {
        if self.duration_ms == 0 {
            return self.start_ms;
        }
        let offset = if self.sync_to_day {
            let seconds = day_seconds.rem_euclid(86_400.0) as u64;
            (seconds * u64::from(self.duration_ms) / 86_400) as u32
        } else {
            let elapsed_ms = ((now - self.created_at).max(0.0) * 1000.0) as u64;
            (elapsed_ms % u64::from(self.duration_ms)) as u32
        };
        self.start_ms + offset
    }
}

fn celestial_spatial_weight(weights: &HashMap<u32, f32>, sky_ids: &[u32]) -> f32 {
    sky_ids
        .iter()
        .filter_map(|id| weights.get(id))
        .sum::<f32>()
        .clamp(0.0, 1.0)
}

/// Rebuild model instances only when the set of contributing skies changes.
/// Changing which sky is dominant does not reload the hierarchy.
pub fn rebuild_skybox(
    commands: &mut Commands,
    sky_mgr: &mut SkyManager,
    primary_sky_id: u32,
    contributing_sky_ids: &[u32],
    index: &AssetIndex,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<SkyModelMaterial>,
    images: &mut Assets<Image>,
    cache: &crate::props::PropModelCache,
    created_at: f64,
) {
    if let Some(old) = sky_mgr.skybox_root_entity.take() {
        if let Ok(mut ent) = commands.get_entity(old) {
            ent.despawn();
        }
    }

    let mut sky_ids = contributing_sky_ids.to_vec();
    if sky_ids.is_empty() {
        sky_ids.push(primary_sky_id);
    }
    sky_ids.sort_unstable();
    sky_ids.dedup();
    sky_mgr.skybox_sky_ids = sky_ids.clone();
    sky_mgr.current_sky_id = Some(primary_sky_id);
    sky_mgr.current_sky_path = sky_mgr
        .world_skies
        .get(&primary_sky_id)
        .map(|sky| sky.asset_path.clone());

    let root_entity = commands
        .spawn((
            SkyboxRoot,
            Transform::default(),
            InheritedVisibility::default(),
        ))
        .id();
    sky_mgr.skybox_root_entity = Some(root_entity);

    // Identical SKY files share a source. Tracks from distinct files are sampled
    // independently and combined only when they place the same M3 at the same angles.
    let mut sky_paths: Vec<String> = sky_ids
        .iter()
        .filter_map(|id| {
            sky_mgr
                .world_skies
                .get(id)
                .map(|sky| sky.asset_path.clone())
        })
        .collect();
    sky_paths.sort();
    sky_paths.dedup();
    let mut draw_order = 0;
    for sky_path in sky_paths {
        let source_sky_ids: Vec<u32> = sky_ids
            .iter()
            .copied()
            .filter(|id| {
                sky_mgr
                    .world_skies
                    .get(id)
                    .is_some_and(|sky| sky.asset_path == sky_path)
            })
            .collect();
        let Some(sky_file) = sky_mgr.get_or_load_sky(index, &sky_path) else {
            continue;
        };
        for (model_index, sky_model) in sky_file.models.iter().enumerate() {
            if !sky_model.track.is_empty()
                && sky_model.track.sample_cyclic(sky_mgr.time_of_day).is_none()
            {
                continue;
            }
            let Some(bytes) = crate::props::read_asset(index, &sky_model.path) else {
                continue;
            };
            let asset_key = virtual_key(&sky_model.path);
            let Ok(model) = m3::read_m3(&bytes) else {
                continue;
            };
            let skinned = !model.bone_map.is_empty() && !model.bones.is_empty();
            let Ok(mut parts) = crate::props::m3_model_geometry(&model, skinned) else {
                continue;
            };
            let sync_to_day = sky_model.header_words[0] & (2 << 16) != 0;
            let clock = SkyboxClipClock::new(&model, created_at, sync_to_day);
            let initial_ms = clock.sample(created_at, sky_mgr.time_of_day);
            if skinned {
                let matrices = crate::m3_skin::skin_matrices(&model, initial_ms);
                for (geometry, _) in &mut parts {
                    geometry.positions = crate::m3_skin::skin_positions(
                        &model, &matrices, &geometry.skin_sources,
                    );
                }
            }

            // The shader projects directions. Keep bounds near the camera so the
            // transparent sort can use the authored part order along any view axis.
            let radius = parts
                .iter()
                .flat_map(|(geometry, _)| &geometry.positions)
                .map(|&position| Vec3::from_array(position).length())
                .fold(0.1, f32::max);

            let first_part_order = draw_order;
            let mut model_parts = Vec::new();
            let mut part_entities = Vec::new();
            let default_material = M3Material::default();
            for (mut geom, source_material) in parts {
                let desc = model.materials.get(source_material as usize)
                    .unwrap_or(&default_material);
                let textures = std::array::from_fn(|layer| {
                    let slot = desc.layers.get(layer)?.color_texture?;
                    cache.texture(index, images, &model.textures.get(slot)?.name)
                });
                if desc.layers.iter().any(|layer| layer.color_texture.is_some())
                    && textures.iter().all(Option::is_none)
                {
                    continue;
                }
                // This card has no COLOR0 fade and its tiled texture still has
                // coverage at the open edge. Fade only its outer vertex row.
                if asset_key == "art/sky/skybox/algoroc/sky_algoroc_clouds_cirrus_001.m3" {
                    geom.fade_open_edges();
                }
                let material = materials.add(SkyModelMaterial::new(desc, textures, draw_order, initial_ms));
                draw_order += 1;
                let skin_sources = std::mem::take(&mut geom.skin_sources);
                let mesh = meshes.add(geom.into_mesh());
                let child = commands
                    .spawn((
                        NotShadowCaster,
                        NoFrustumCulling,
                        Mesh3d(mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                        InheritedVisibility::default(),
                    ))
                    .id();
                model_parts.push(SkyboxPart { mesh, material, source_material, skin_sources });
                part_entities.push(child);
            }
            if part_entities.is_empty() {
                continue;
            }

            let animated_bones = crate::m3_skin::has_bone_motion(&model);
            let celestial = commands
                .spawn((
                    Transform::from_scale(Vec3::splat(radius.recip())),
                    Visibility::Hidden,
                    SkyboxCelestial {
                        model_index,
                        sky_ids: source_sky_ids.clone(),
                        sky_path: sky_path.clone(),
                        asset_key,
                        draw_order: first_part_order,
                        parts: model_parts,
                        model,
                        clock,
                        last_sample: Some(initial_ms),
                        animated_bones,
                    },
                ))
                .id();
            for child in part_entities {
                commands.entity(celestial).add_child(child);
            }
            commands.entity(root_entity).add_child(celestial);
        }
    }
}

/// System that syncs Bevy's directional light and triggers skybox rebuilding with the evaluated WildStar sky.
pub fn update_sky_lighting(
    mut commands: Commands,
    time: Res<Time>,
    state: Res<crate::ParaWorldState>,
    mut sky_mgr: ResMut<SkyManager>,
    client: Res<crate::client_data::ClientFiles>,
    loaded: Res<crate::LoadedArea>,
    streaming: Res<crate::streaming::WorldStreaming>,
    orbit: Res<crate::OrbitCamera>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SkyModelMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut lights: Query<
        (&mut DirectionalLight, &mut Transform),
        (
            With<ParaWorldSun>,
            Without<crate::ParaWorldCamera>,
            Without<SkyboxRoot>,
        ),
    >,
    mut ambient: ResMut<GlobalAmbientLight>,
    edit: Res<crate::terrain_edit::TerrainEdit>,
) {
    let Some(index) = client.index.as_deref() else {
        return;
    };
    let _ = sky_mgr.ensure_tables(index);

    // Convert UI slider hours (0.0 .. 24.0) to day seconds
    let time_seconds = (state.time_of_day * 3600.0).clamp(0.0, 86400.0);
    sky_mgr.time_of_day = time_seconds;

    // 1. Sample camera position to determine active zone and sky weights
    let cam_pos = orbit.origin();
    let (mut active_skies, mut current_zone) =
        streaming.sample_sky_and_zone_at(cam_pos.x, cam_pos.z);

    if active_skies.is_empty() {
        if let Some(tile) = loaded.tile.as_ref() {
            // TerrainEdit stores the same world-space tile center used to place the mesh.
            let rel_x = (cam_pos.x - edit.origin.x + 256.0).clamp(0.0, 511.999);
            let rel_z = (cam_pos.z - edit.origin.y + 256.0).clamp(0.0, 511.999);
            let (tile_skies, tile_zone) = tile.sample_sky_and_zone(rel_x, rel_z);
            active_skies = tile_skies;
            if current_zone.is_none() {
                current_zone = tile_zone;
            }
        }
    }

    sky_mgr.current_zone_id = current_zone;

    // 2. Determine dominant / primary sky ID
    let primary_sky_id = active_skies
        .first()
        .map(|(id, _)| *id)
        .or_else(|| streaming.fallback_sky_id())
        .or_else(|| {
            loaded
                .tile
                .as_ref()
                .and_then(|tile| tile.all_sky_ids().into_iter().next())
        })
        .or_else(|| {
            if sky_mgr.world_skies.contains_key(&11) {
                Some(11)
            } else {
                sky_mgr.world_skies.keys().copied().next()
            }
        });

    if let Some(primary_sky_id) = primary_sky_id {
        let mut skybox_sky_ids: Vec<u32> = active_skies.iter().map(|(id, _)| *id).collect();
        if skybox_sky_ids.is_empty() {
            skybox_sky_ids.push(primary_sky_id);
        }
        skybox_sky_ids.sort_unstable();
        skybox_sky_ids.dedup();
        sky_mgr.active_sky_weights = if active_skies.is_empty() {
            HashMap::from([(primary_sky_id, 1.0)])
        } else {
            active_skies.iter().copied().collect()
        };
        sky_mgr.current_sky_id = Some(primary_sky_id);
        sky_mgr.current_sky_path = sky_mgr
            .world_skies
            .get(&primary_sky_id)
            .map(|sky| sky.asset_path.clone());
        if sky_mgr.skybox_sky_ids != skybox_sky_ids {
            rebuild_skybox(
                &mut commands,
                &mut sky_mgr,
                primary_sky_id,
                &skybox_sky_ids,
                index,
                &mut meshes,
                &mut materials,
                &mut images,
                &client.prop_models,
                time.elapsed_secs_f64(),
            );
        }

        // 3. Evaluate and blend all active skies
        let mut evaluated_list = Vec::with_capacity(active_skies.len());
        for &(sky_id, weight) in &active_skies {
            if let Some(sky_file) = sky_mgr.get_sky_by_id(index, sky_id) {
                let eval = evaluate_sky(&sky_file, time_seconds);
                evaluated_list.push((eval, weight));
            }
        }

        let eval = if !evaluated_list.is_empty() {
            blend_evaluated_skies(&evaluated_list)
        } else if let Some(sky_file) = sky_mgr.get_sky_by_id(index, primary_sky_id) {
            evaluate_sky(&sky_file, time_seconds)
        } else {
            EvaluatedSky::default()
        };

        for (mut light, mut transform) in lights.iter_mut() {
            apply_sky_to_sun_light(&eval, &mut light, &mut transform);
            light.illuminance = SUN_UNIT * state.sun_light_scale.clamp(0.0, 2.0);
            light.shadow_maps_enabled = state.shadow_preview_enabled;
        }
        ambient.color = eval.ambient_color;
        ambient.brightness = 350.0 * state.ambient_light_scale.clamp(0.0, 2.0);
        sky_mgr.current_evaluated = Some(eval);
    }
}

fn canonical_angle(angle: f32) -> f32 {
    let wrapped = angle.rem_euclid(360.0);
    if wrapped == 0.0 || wrapped == 360.0 {
        0.0
    } else {
        wrapped
    }
}

struct CelestialBlend {
    entity: Entity,
    order: usize,
    elevation: f32,
    azimuth: f32,
    weighted_color: Vec3,
    coverage: f32,
}

impl CelestialBlend {
    fn add(&mut self, entity: Entity, order: usize, color: Vec3, coverage: f32) {
        if order < self.order {
            self.entity = entity;
            self.order = order;
        }
        self.weighted_color += color * coverage;
        self.coverage += coverage;
    }

    fn tint(&self) -> Vec4 {
        (self.weighted_color / self.coverage).extend(self.coverage.min(1.0))
    }

    fn rotation(&self) -> Quat {
        let elevation = self.elevation.to_radians();
        let azimuth = self.azimuth.to_radians();
        let cos_elev = elevation.cos();
        let target_dir = Vec3::new(
            azimuth.sin() * cos_elev,
            elevation.sin(),
            -azimuth.cos() * cos_elev,
        );
        let up = if target_dir.y.abs() > 0.98 { Vec3::Z } else { Vec3::Y };
        Transform::IDENTITY.looking_to(target_dir, up).rotation
    }
}

/// Sample each profile, then draw coincident copies of the same model once.
pub fn update_skybox_celestials(
    sky_mgr: Res<SkyManager>,
    time: Res<Time>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SkyModelMaterial>>,
    mut query: Query<(Entity, &mut SkyboxCelestial, &mut Transform, &mut Visibility)>,
) {
    let mut groups = HashMap::new();
    for (entity, celestial, _, _) in &query {
        let spatial_weight =
            celestial_spatial_weight(&sky_mgr.active_sky_weights, &celestial.sky_ids);
        let Some(model) = sky_mgr.loaded_skies.get(&celestial.sky_path)
            .and_then(|sky| sky.models.get(celestial.model_index))
        else {
            continue;
        };
        let values = if model.track.is_empty() {
            Vec::new()
        } else {
            let Some(values) = model.track.sample_cyclic(sky_mgr.time_of_day) else {
                continue;
            };
            values
        };
        let value = |index, default| values.get(index).copied().unwrap_or(default);
        let elevation = canonical_angle(value(0, 0.0));
        let azimuth = canonical_angle(value(1, 0.0));
        let coverage = value(7, 1.0).clamp(0.0, 1.0) * spatial_weight;
        if !elevation.is_finite() || !azimuth.is_finite() || !coverage.is_finite() || coverage <= 0.0 {
            continue;
        }
        let linear = Color::srgb(
            value(4, 1.0).clamp(0.0, 2.0),
            value(5, 1.0).clamp(0.0, 2.0),
            value(6, 1.0).clamp(0.0, 2.0),
        ).to_linear();
        let color = Vec3::new(linear.red, linear.green, linear.blue);
        if !color.is_finite() {
            continue;
        }

        let key = (
            celestial.asset_key.as_str(),
            elevation.to_bits(),
            azimuth.to_bits(),
            celestial.clock.sync_to_day,
        );
        groups.entry(key).or_insert(CelestialBlend {
            entity,
            order: celestial.draw_order,
            elevation,
            azimuth,
            weighted_color: Vec3::ZERO,
            coverage: 0.0,
        }).add(entity, celestial.draw_order, color, coverage);
    }

    let visible: HashMap<_, _> = groups.into_values()
        .filter(|blend| blend.coverage >= 0.005)
        .map(|blend| (blend.entity, blend))
        .collect();
    for (entity, mut celestial, transform, mut visibility) in &mut query {
        let Some(blend) = visible.get(&entity) else {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        visibility.set_if_neq(Visibility::Inherited);
        transform
            .map_unchanged(|transform| &mut transform.rotation)
            .set_if_neq(blend.rotation());
        let tint = blend.tint();
        let time_ms = celestial.clock.sample(time.elapsed_secs_f64(), sky_mgr.time_of_day);
        let new_sample = celestial.last_sample != Some(time_ms);
        let skin_matrices = (new_sample && celestial.animated_bones)
            .then(|| crate::m3_skin::skin_matrices(&celestial.model, time_ms));
        for part in &celestial.parts {
            if let Some(mut material) = materials.get_mut(&part.material) {
                material.set_track_tint(tint);
                if new_sample {
                    if let Some(source) = celestial.model.materials.get(part.source_material as usize) {
                        material.sample_layers(source, time_ms);
                    }
                }
            }
            if let Some(matrices) = &skin_matrices {
                if let Some(mut mesh) = meshes.get_mut(&part.mesh) {
                    let positions = crate::m3_skin::skin_positions(
                        &celestial.model, matrices, &part.skin_sources,
                    );
                    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
                }
            }
        }
        celestial.last_sample = Some(time_ms);
    }
}

/// System to sync skybox root position to the main camera so sky elements remain at visual infinity.
pub fn update_skybox_position(
    camera_q: Query<&Transform, (With<crate::ParaWorldCamera>, Without<SkyboxRoot>)>,
    mut skybox_q: Query<&mut Transform, With<SkyboxRoot>>,
) {
    if let Ok(cam_tf) = camera_q.single() {
        for mut skybox_tf in skybox_q.iter_mut() {
            skybox_tf.translation = cam_tf.translation;
        }
    }
}

/// Send the evaluated .sky values to the fog pass and camera background.
pub fn update_camera_fog(
    sky_mgr: Res<SkyManager>,
    client: Res<crate::client_data::ClientFiles>,
    state: Res<crate::ParaWorldState>,
    mut cameras: Query<(&mut Camera, &mut SkyFog, &mut DistanceFog), With<crate::ParaWorldCamera>>,
) {
    let evaluated = sky_mgr
        .current_evaluated
        .as_ref()
        .filter(|_| client.index.is_some());
    for (mut camera, mut fog, mut fallback) in &mut cameras {
        if let Some(eval) = evaluated {
            camera.clear_color = ClearColorConfig::Custom(eval.horizon_fog_mod);
            if state.native_fog_preview {
                fog.set_if_neq(SkyFog::from_sky(
                    eval.horizon_fog_mod,
                    eval.fog_start,
                    eval.fog_end,
                    eval.fog_gradient.as_ref(),
                    eval.sky_fog,
                ));
                fallback.color = Color::NONE;
            } else {
                let start = if eval.fog_start.is_finite() {
                    eval.fog_start.max(900.0)
                } else {
                    900.0
                };
                let end = if eval.fog_end.is_finite() {
                    (eval.fog_end * 3.5).max(start + 1800.0)
                } else {
                    3500.0
                };
                fog.set_if_neq(SkyFog::default());
                fallback.color = eval.horizon_fog_mod.with_alpha(0.35);
                fallback.falloff = FogFalloff::Linear { start, end };
            }
        } else {
            camera.clear_color = ClearColorConfig::Custom(Color::srgb(0.15, 0.2, 0.3));
            fog.set_if_neq(SkyFog::default());
            fallback.color = Color::srgb(0.7, 0.8, 0.9);
            fallback.falloff = FogFalloff::Linear {
                start: 100.0,
                end: 2000.0,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::sky::Track;

    #[test]
    fn sky_clip_prefers_150_and_uses_the_authored_day_clock() {
        let model = M3Model {
            clips: vec![
                m3::M3Clip { anim_id: 0, variant: 0, start_ms: 0, end_ms: 200, speed: 0.0 },
                m3::M3Clip { anim_id: 150, variant: 1, start_ms: 500, end_ms: 800, speed: 0.0 },
                m3::M3Clip { anim_id: 150, variant: 0, start_ms: 1000, end_ms: 5000, speed: 0.0 },
            ],
            ..default()
        };
        let day = SkyboxClipClock::new(&model, 10.0, true);
        assert_eq!(day.sample(100.0, 0.0), 1000);
        assert_eq!(day.sample(100.0, 43_200.0), 3000);
        assert_eq!(day.sample(100.0, 86_400.0), 1000);
        let continuous = SkyboxClipClock::new(&model, 10.0, false);
        assert_eq!(continuous.sample(12.0, 0.0), 3000);
        assert_eq!(continuous.sample(15.0, 43_200.0), 2000);
    }

    #[test]
    fn coincident_sky_models_blend_coverage_and_keep_first_draw_order() {
        let first = Entity::from_raw_u32(1).unwrap();
        let second = Entity::from_raw_u32(2).unwrap();
        let mut blend = CelestialBlend {
            entity: second,
            order: 4,
            elevation: 0.0,
            azimuth: 0.0,
            weighted_color: Vec3::ZERO,
            coverage: 0.0,
        };
        blend.add(second, 4, Vec3::X, 0.25);
        blend.add(first, 1, Vec3::Z, 0.75);
        assert_eq!(blend.entity, first);
        assert_eq!(blend.tint(), Vec4::new(0.25, 0.0, 0.75, 1.0));
        assert_eq!(canonical_angle(-0.0).to_bits(), canonical_angle(360.0).to_bits());
        assert_eq!(canonical_angle(-45.0), canonical_angle(315.0));
        assert_ne!(canonical_angle(45.0), canonical_angle(315.0));
    }

    #[test]
    fn skybox_draws_shared_model_once_per_pose() {
        let mut header = [0; 0x4C0];
        header[..8].copy_from_slice(b"YKSX\x10\0\0\0");
        let mut app = App::new();
        app.init_resource::<Assets<SkyModelMaterial>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Time>()
            .insert_resource(SkyManager {
                active_sky_weights: HashMap::from([(1, 0.25), (2, 0.5), (3, 0.25)]),
                ..default()
            })
            .add_systems(Update, update_skybox_celestials);

        let mut entities = Vec::new();
        for (index, azimuth) in [0.0, 360.0, 45.0].into_iter().enumerate() {
            let sky_path = format!("sky/profile{index}.sky");
            let mut profile = read_sky(&header).unwrap();
            profile.models.push(wildstar_formats::sky::SkyModel {
                header_words: [0; 2],
                path: "art/sky/shared.m3".to_owned(),
                track: Track {
                    times: vec![0],
                    values: vec![vec![0.0, azimuth, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]],
                },
            });
            let world = app.world_mut();
            world.resource_mut::<SkyManager>()
                .loaded_skies.insert(sky_path.clone(), Arc::new(profile));
            entities.push(world.spawn((
                SkyboxCelestial {
                    model_index: 0,
                    sky_ids: vec![index as u32 + 1],
                    sky_path,
                    asset_key: "art/sky/shared.m3".to_owned(),
                    draw_order: index,
                    parts: Vec::new(),
                    model: M3Model::default(),
                    clock: SkyboxClipClock::default(),
                    last_sample: None,
                    animated_bones: false,
                },
                Transform::default(),
                Visibility::Hidden,
            )).id());
        }

        app.update();
        let visibility = |entity| *app.world().get::<Visibility>(entity).unwrap();
        assert_eq!(visibility(entities[0]), Visibility::Inherited);
        assert_eq!(visibility(entities[1]), Visibility::Hidden);
        assert_eq!(visibility(entities[2]), Visibility::Inherited);
    }

    #[test]
    fn deduplicated_sky_instances_sum_their_source_weights() {
        let weights = HashMap::from([(3, 0.25), (7, 0.5), (11, 0.25)]);
        assert_eq!(celestial_spatial_weight(&weights, &[3, 7]), 0.75);
        assert_eq!(celestial_spatial_weight(&weights, &[7, 11]), 0.75);
        assert_eq!(celestial_spatial_weight(&weights, &[3, 7, 11]), 1.0);
        assert_eq!(celestial_spatial_weight(&weights, &[99]), 0.0);
    }

    #[test]
    fn authored_sky_bands_and_directional_coefficients_blend_before_shading() {
        let mut group = SkyGroup::default();
        let mut dawn = vec![0.0; 68];
        let mut noon = vec![0.0; 68];
        dawn[4] = 0.125;
        noon[4] = 0.625;
        dawn[4 + 12 * 4] = 0.375;
        noon[4 + 12 * 4] = 0.875;
        group.record_110_track = Track {
            times: vec![0, 43200],
            values: vec![dawn, noon],
        };
        let mut coefficients = vec![0.0; 27];
        coefficients[7] = 0.25;
        group.sh_track = Track {
            times: vec![0],
            values: vec![coefficients],
        };
        let morning = sample_sky_group(&group, 21600.0).unwrap();
        assert_eq!(morning.bands[0].x, 0.375);
        assert_eq!(morning.bands[12].x, 0.625);
        assert_eq!(morning.coefficients[7].x, 0.25);
        let first = EvaluatedSky {
            sky_gradient: Some(morning),
            ..default()
        };
        let second = EvaluatedSky {
            sky_gradient: sample_sky_group(&group, 43200.0),
            ..default()
        };
        let mixed = blend_evaluated_skies(&[(first, 1.0), (second, 3.0)])
            .sky_gradient
            .unwrap();
        assert_eq!(mixed.bands[12].x, 0.8125);
        assert_eq!(mixed.coefficients[7].x, 0.25);
    }

    #[test]
    fn cone_and_local_source_match_independent_projection_references() {
        fn flattened(gradient: &SkyGradient) -> Vec<f32> {
            (0..3)
                .flat_map(|channel| (0..9).map(move |basis| gradient.coefficients[basis][channel]))
                .collect()
        }
        fn assert_close(actual: &[f32], expected: &[f32]) {
            assert_eq!(actual.len(), expected.len());
            for (index, (&actual, &expected)) in actual.iter().zip(expected).enumerate() {
                assert!(
                    (actual - expected).abs() < 2e-6,
                    "SH coefficient {index}: actual {actual}, expected {expected}"
                );
            }
        }

        let mut group = SkyGroup::default();
        group.cone_tracks.push(Track {
            times: vec![0],
            values: vec![vec![
                20.0, 30.0, 0.0, 0.0, 1.0, 0.5, 0.25, 1.0, 0.65, 0.0, 0.0, 0.0,
            ]],
        });
        let cone = flattened(&sample_sky_group(&group, 0.0).unwrap());
        assert_close(
            &cone,
            &[
                0.986843655,
                -0.524997517,
                0.721209411,
                -1.24917134,
                0.760532054,
                -0.439093386,
                -0.266399049,
                -1.04477232,
                0.74498245,
                0.493421827,
                -0.262498758,
                0.360604706,
                -0.624585672,
                0.380266027,
                -0.219546693,
                -0.133199525,
                -0.522386161,
                0.372491225,
                0.246710914,
                -0.131249379,
                0.180302353,
                -0.312292836,
                0.190133013,
                -0.109773347,
                -0.0665997624,
                -0.261193081,
                0.186245612,
            ],
        );

        let mut group = SkyGroup::default();
        group.array_0x48.push(Track {
            times: vec![0],
            values: vec![vec![
                20.0, 30.0, 0.0, 0.0, 1.0, 0.5, 0.25, 1.0, 2.0, 3.0, 0.0, 0.0,
            ]],
        });
        let local = flattened(&sample_sky_group(&group, 0.0).unwrap());
        assert_close(
            &local,
            &[
                0.590817967,
                -0.291665287,
                0.400671895,
                -0.69398408,
                0.353830261,
                -0.204283997,
                -0.123939609,
                -0.486070327,
                0.346595957,
                0.295408983,
                -0.145832644,
                0.200335948,
                -0.34699204,
                0.176915131,
                -0.102141998,
                -0.0619698044,
                -0.243035163,
                0.173297978,
                0.147704492,
                -0.0729163218,
                0.100167974,
                -0.17349602,
                0.0884575653,
                -0.0510709992,
                -0.0309849022,
                -0.121517582,
                0.0866489892,
            ],
        );

        let color = [1.0, 0.5, 0.25];
        let direction = sh_direction(20.0, 30.0);
        let mut tiny_cone = [0.0; 27];
        let mut directional = [0.0; 27];
        add_cone_sh(&mut tiny_cone, &color, direction, 0.00001);
        add_directional_sh(&mut directional, &color, direction);
        assert_close(&tiny_cone, &directional);
        let mut zero_source = [0.0; 27];
        add_local_source_sh(&mut zero_source, &color, [0.0; 3], 1.0);
        assert_eq!(zero_source, [0.0; 27]);
    }

    #[test]
    fn mixed_sky_zones_blend_fog_color_in_linear_space() {
        let mut first = EvaluatedSky::default();
        first.horizon_fog_mod = Color::srgb(0.0, 0.0, 1.0);
        let mut second = EvaluatedSky::default();
        second.horizon_fog_mod = Color::srgb(1.0, 0.0, 0.0);
        let blended = blend_evaluated_skies(&[(first, 1.0), (second, 3.0)]);
        let colour = blended.horizon_fog_mod.to_linear();
        assert!((colour.red - 0.75).abs() < 1e-5);
        assert!((colour.green).abs() < 1e-5);
        assert!((colour.blue - 0.25).abs() < 1e-5);
    }

    #[test]
    fn sky_applies_sun_color_and_preserves_shadow_toggle() {
        let mut eval = EvaluatedSky::default();
        eval.sun_light_color = Vec3::new(0.2, 0.4, 0.6);
        let mut light = DirectionalLight {
            shadow_maps_enabled: true,
            ..default()
        };
        let mut transform = Transform::default();
        apply_sky_to_sun_light(&eval, &mut light, &mut transform);
        let sun = Vec3::new(0.2, 0.4, 0.6).powf(2.2);
        assert_eq!(light.color, Color::linear_rgb(sun.x, sun.y, sun.z));
        assert!(light.shadow_maps_enabled);
        assert!(transform.rotation.is_finite());
    }

    #[test]
    fn cloud_fields_merge_all_sets_and_blend_their_own_sh_and_sun() {
        let mut first = EvaluatedSky::default();
        first.cloud_sets = vec![(10, 0.6), (11, 0.4)];
        first.cloud_gradient.coefficients[0].x = 1.0;
        first.cloud_sun_color = Vec3::new(0.4, 0.0, 0.0);
        first.cloud_fog_color = Vec3::new(0.2, 0.0, 0.0);
        let mut second = EvaluatedSky::default();
        second.cloud_sets = vec![(11, 0.8), (12, 0.2)];
        second.cloud_gradient.coefficients[0].x = 3.0;
        second.cloud_sun_color = Vec3::new(0.8, 0.0, 0.0);
        second.cloud_fog_color = Vec3::new(0.6, 0.0, 0.0);

        let blended = blend_evaluated_skies(&[(first, 1.0), (second, 3.0)]);
        assert_eq!(
            blended.cloud_sets,
            vec![(10, 0.15), (11, 0.70000005), (12, 0.15)]
        );
        assert!((blended.cloud_gradient.coefficients[0].x - 2.5).abs() < 1e-6);
        assert!((blended.cloud_sun_color.x - 0.7).abs() < 1e-6);
        assert!((blended.cloud_fog_color.x - 0.5).abs() < 1e-6);
    }

    #[test]
    fn evaluates_sky_and_sun_direction() {
        let mut sky = SkyFile {
            version: 16,
            source_xml: String::new(),
            header_words: [0; 4],
            header_10_float: 0.0,
            lighting_group: Default::default(),
            sky_group: Default::default(),
            fog_group: Default::default(),
            cloud_group: Default::default(),
            ambient: Track {
                times: vec![0, 43200],
                values: vec![vec![0.1, 0.1, 0.2, 1.0], vec![0.5, 0.5, 0.6, 1.0]],
            },
            sun_diffuse: Track {
                times: vec![0, 43200],
                values: vec![
                    vec![-30.0, 0.0, 0.0, 0.0, 0.1, 0.1, 0.3, 1.0],
                    vec![60.0, 180.0, 0.0, 0.0, 1.0, 0.9, 0.8, 1.0],
                ],
            },
            sun_specular: Default::default(),
            fog_distance: Track {
                times: vec![0],
                values: vec![vec![50.0, 1000.0, 10.0, 1200.0, 0.2, 0.8]],
            },
            models: Vec::new(),
            screen: Default::default(),
            cloud_set_id: Track {
                times: vec![0, 43200],
                values: vec![10, 20],
            },
            cloud_alpha: Track {
                times: vec![0],
                values: vec![vec![0.5]],
            },
            particulates: Vec::new(),
            env_map_tex: String::new(),
            sun_glare: Default::default(),
            sun_glare_model1: String::new(),
            sun_glare_model2: String::new(),
            window_glow: Default::default(),
            night_ambient: Default::default(),
            horizon_fog_mod: Default::default(),
            liquid_colors: Default::default(),
            wind_spawns: Vec::new(),
            color_lut_tex: String::new(),
        };

        let noon = evaluate_sky(&sky, 43200.0);
        assert_eq!(noon.sun_elevation_deg, 60.0);
        assert_eq!(noon.sun_azimuth_deg, 180.0);
        assert_eq!(noon.fog_start, 50.0);
        assert_eq!(noon.fog_end, 1000.0);
        assert!(noon.sun_direction.length_squared() > 0.99);
        assert_eq!(noon.cloud_sets, vec![(20, 0.5)]);
        let morning = evaluate_sky(&sky, 21600.0);
        assert_eq!(morning.cloud_sets, vec![(10, 0.25), (20, 0.25)]);

        // Test blending of two evaluated skies
        let dusk = evaluate_sky(&sky, 0.0);
        let blended = blend_evaluated_skies(&[(noon, 0.5), (dusk, 0.5)]);
        assert_eq!(blended.fog_start, 50.0);

        sky.fog_distance = Track::default();
        let whitevale_defaults = evaluate_sky(&sky, 9.0 * 3600.0);
        assert_eq!(whitevale_defaults.fog_start, 50.0);
        assert_eq!(whitevale_defaults.fog_end, 700.0);
        assert_eq!(whitevale_defaults.cloud_fog, 0.5);
        assert_eq!(whitevale_defaults.sky_fog, 0.0);

        sky.screen = Track {
            times: vec![0, 43200],
            values: vec![
                vec![
                    0.5, 0.25, 0.5, 0.5, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0,
                    0.0, 0.0, 0.0, 0.0, 0.0, 0.2, 0.4, 1.0, 0.94, 2.0, 1.0, 0.4, 0.0, 0.0,
                ],
                vec![
                    0.5, 0.75, 0.5, 0.5, 0.0, 0.0, 1.5, 1.0, 0.5, 1.5,
                    0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.8, 0.5, 0.98, 6.0, 3.0, 0.8, 0.0, 0.0,
                ],
            ],
        };
        sky.color_lut_tex = "Art\\Sky\\Lut\\First.tex".into();
        let first = evaluate_sky(&sky, 21600.0);
        assert_eq!(first.screen_color.controls, Vec4::new(1.0, 1.0, 0.75, 1.25));
        assert_eq!(first.screen_color.sepia, Vec4::new(0.5, 0.5, 0.5, 0.5));
        assert!((first.screen_color.bloom - Vec4::new(0.6, 0.6, 0.75, 1.0)).length() < 1e-6);
        assert!((first.screen_color.scatter - Vec4::new(0.96, 4.0, 2.0, 0.6)).length() < 1e-6);
        sky.color_lut_tex = "Art\\Sky\\Lut\\Second.tex".into();
        let second = evaluate_sky(&sky, 43200.0);
        let mixed = blend_evaluated_skies(&[(first, 1.0), (second, 3.0)]);
        assert_eq!(mixed.screen_color.controls, Vec4::new(1.375, 1.0, 0.5625, 1.4375));
        assert!((mixed.screen_color.bloom - Vec4::new(0.9, 0.75, 0.5625, 1.0)).length() < 1e-6);
        assert!((mixed.screen_color.scatter - Vec4::new(0.975, 5.5, 2.75, 0.75)).length() < 1e-6);
        assert_eq!(mixed.color_luts, vec![("art/sky/lut/first.tex".into(), 0.25), ("art/sky/lut/second.tex".into(), 0.75)]);
    }
}


/// Pushes the active sky's LightingSH into every terrain material so the terrain shader can
/// replace the flat ambient colour by the directional SH irradiance WildStar's LightSunSkyPS uses.
pub fn sync_terrain_sh(
    sky_mgr: Res<SkyManager>,
    state: Res<crate::ParaWorldState>,
    mut materials: ResMut<Assets<crate::terrain_splat::TerrainMaterial>>,
) {
    let Some(eval) = sky_mgr.current_evaluated.as_ref() else {
        return;
    };
    let strength = if eval.lighting_sh.iter().any(|c| c.truncate().length_squared() > 0.0) {
        // Also the ambient slider; it has to stay above zero to select the sky lighting.
        state.ambient_light_scale.clamp(0.001, 2.0)
    } else { 0.0 };
    let stale: Vec<_> = materials
        .iter()
        .filter(|(_, m)| {
            let p = &m.extension.params;
            p.sh != eval.lighting_sh || p.lighting.x != strength
        })
        .map(|(id, _)| id)
        .collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.params.sh = eval.lighting_sh;
            m.extension.params.lighting.x = strength;
        }
    }
}

/// Directional sky ambient for every PBR material (terrain, M3, clutter): LightSunSkyPS's
/// `SH(N)` as a tiny irradiance cubemap.
const ENV_SIDE: u32 = 4;

/// Light on the ground with this normal, in gamma space, as the terrain shader works it out
/// for a plain material without shadow.
pub fn ground_light(sky: &EvaluatedSky, ambient: f32, sun: f32, normal: Vec3) -> Vec3 {
    if !sky.lighting_sh.iter().any(|c| c.truncate().length_squared() > 0.0) { return Vec3::ONE; }
    let facing = normal.dot(-sky.sun_direction.normalize_or_zero()).max(0.0);
    native_ambient(&sky.lighting_sh, normal.to_array()) * ambient.clamp(0.0, 2.0)
        + sky.sun_light_color.max(Vec3::ZERO) * sun.clamp(0.0, 2.0).powf(1.0 / 2.2) * facing
}

/// Cosine-convolved SH (divided by pi), as the client packs it for the shader.
fn native_ambient(sh: &[Vec4; 9], d: [f32; 3]) -> Vec3 {
    const BAND: [f32; 9] = [1.0, 2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 0.25, 0.25, 0.25, 0.25, 0.25];
    let mut c = Vec3::ZERO;
    for ((coefficient, basis), band) in sh.iter().zip(sh_basis(d)).zip(BAND) {
        c += coefficient.truncate() * basis * band;
    }
    c.max(Vec3::ZERO)
}

fn env_cubemap_bytes(eval: &EvaluatedSky) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((ENV_SIDE * ENV_SIDE * 6 * 8) as usize);
    for face in 0..6 {
        for y in 0..ENV_SIDE {
            for x in 0..ENV_SIDE {
                let s = 2.0 * (x as f32 + 0.5) / ENV_SIDE as f32 - 1.0;
                let t = 2.0 * (y as f32 + 0.5) / ENV_SIDE as f32 - 1.0;
                let d = match face {
                    0 => Vec3::new(1.0, -t, -s),
                    1 => Vec3::new(-1.0, -t, s),
                    2 => Vec3::new(s, 1.0, t),
                    3 => Vec3::new(s, -1.0, -t),
                    4 => Vec3::new(s, -t, 1.0),
                    _ => Vec3::new(-s, -t, -1.0),
                }
                .normalize();
                // Bevy samples environment maps with z mirrored. The game lights in gamma
                // space, so the stored linear value is the native one decoded.
                let c = native_ambient(&eval.lighting_sh, [d.x, d.y, -d.z]).powf(2.2);
                for v in [c.x, c.y, c.z, 1.0] {
                    bytes.extend_from_slice(&half::f16::from_f32(v).to_le_bytes());
                }
            }
        }
    }
    bytes
}

/// The irradiance cubemap and its intensity, shared with M3 materials for the reflection term.
#[derive(Resource, Default)]
pub struct SkyEnvironment {
    pub image: Option<Handle<Image>>,
    pub intensity: f32,
}

#[derive(Default)]
pub struct EnvState {
    image: Option<Handle<Image>>,
    /// Black cubemap: the specular environment is replaced by the MaterialData Fresnel ramp in the M3 shader.
    dark: Option<Handle<Image>>,
    key: Vec<f32>,
}

pub fn update_sky_environment(
    mut commands: Commands,
    state: Res<crate::ParaWorldState>,
    sky_mgr: Res<SkyManager>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut images: ResMut<Assets<Image>>,
    mut shared: ResMut<SkyEnvironment>,
    mut local: Local<EnvState>,
    cameras: Query<(Entity, Option<&bevy::light::EnvironmentMapLight>), With<crate::ParaWorldCamera>>,
) {
    let Some(eval) = sky_mgr.current_evaluated.as_ref() else {
        return;
    };
    if !eval.lighting_sh.iter().any(|c| c.truncate().length_squared() > 0.0) {
        // No SH in this sky: stay on the flat ambient.
        for (entity, env) in &cameras {
            if env.is_some() {
                commands.entity(entity).remove::<bevy::light::EnvironmentMapLight>();
            }
        }
        return;
    }
    let intensity = AMBIENT_UNIT * state.ambient_light_scale.clamp(0.0, 2.0);
    let mut key: Vec<f32> = vec![intensity];
    key.extend(eval.lighting_sh.iter().flat_map(|c| [c.x, c.y, c.z]));
    let changed = local.key.len() != key.len()
        || local.key.iter().zip(&key).map(|(a, b)| (a - b).abs()).sum::<f32>() > 1e-3;

    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
    if local.image.is_none() {
        let mut image = Image::new(
            Extent3d { width: ENV_SIDE, height: ENV_SIDE, depth_or_array_layers: 6 },
            TextureDimension::D2,
            env_cubemap_bytes(eval),
            TextureFormat::Rgba16Float,
            RenderAssetUsages::default(),
        );
        image.texture_view_descriptor = Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::Cube),
            ..Default::default()
        });
        let mut dark = image.clone();
        dark.data = Some(vec![0u8; (ENV_SIDE * ENV_SIDE * 6 * 8) as usize]);
        local.dark = Some(images.add(dark));
        local.image = Some(images.add(image));
        local.key = key.clone();
    } else if changed {
        if let Some(mut image) = images.get_mut(local.image.as_ref().unwrap()) {
            image.data = Some(env_cubemap_bytes(eval));
        }
        local.key = key.clone();
    }
    let handle = local.image.clone().unwrap();
    let dark = local.dark.clone().unwrap();
    if shared.image.as_ref() != Some(&handle) {
        shared.image = Some(handle.clone());
    }
    if (shared.intensity - intensity).abs() > 1e-3 {
        shared.intensity = intensity;
    }
    // The cubemap now carries all ambient light.
    ambient.brightness = 0.0;
    for (entity, env) in &cameras {
        match env {
            None => {
                commands.entity(entity).insert(bevy::light::EnvironmentMapLight {
                    diffuse_map: handle.clone(),
                    specular_map: dark.clone(),
                    intensity,
                    ..default()
                });
            }
            Some(existing) if (existing.intensity - intensity).abs() > 1e-3 => {
                commands.entity(entity).insert(bevy::light::EnvironmentMapLight {
                    diffuse_map: handle.clone(),
                    specular_map: dark.clone(),
                    intensity,
                    ..default()
                });
            }
            _ => {}
        }
    }
}
