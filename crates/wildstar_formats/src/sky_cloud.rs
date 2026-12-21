//! SkyCloudSet / SkyTrackCloudSet resources and deterministic cloud-field motion.
//!
//! Placement follows the native lane, LCG, scale and wrap order. The initial
//! population is a deterministic steady-state representation, not a replay of
//! the original stochastic spawn history.

use std::collections::HashMap;
use crate::tbl::{Table, Value};

pub const CLOUD_LANES: usize = 6;
pub const CLOUD_TRACK_SLOTS: usize = 12;
const BOUNDARIES: [f32; 7] = [-2000.0, -1200.0, -200.0, 0.0, 200.0, 1200.0, 2000.0];
const DIAGONAL: f64 = std::f64::consts::FRAC_1_SQRT_2;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CloudAsset {
    pub path: String,
    pub min_size: f32,
    pub max_size: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkyTrackCloudSet {
    /// Only the authored `count` slots participate in random asset selection.
    pub assets: Vec<CloudAsset>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkyCloudSet {
    pub density: f32,
    pub track_ids: [u32; CLOUD_LANES],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkyCloud {
    pub set_id: u32,
    pub index: u32,
    pub path: String,
    pub scale: f32,
    /// WildStar/Bevy Y-up position relative to the camera.
    pub position: [f32; 3],
    pub alpha: f32,
}

fn slot(prefix: &str, index: usize) -> String {
    format!("{prefix}{index:02}")
}

pub fn sky_track_cloud_sets(table: &Table) -> Result<HashMap<u32, SkyTrackCloudSet>, String> {
    for name in ["ID", "count"] {
        if table.column(name).is_none() {
            return Err(format!("SkyTrackCloudSet: mandatory column {name} absent"));
        }
    }
    let mut result = HashMap::new();
    for row in &table.rows {
        let Some(id) = table.get(row, "ID").and_then(Value::as_id) else { continue };
        let count = table.get(row, "count").and_then(Value::as_id)
            .unwrap_or(0).min(CLOUD_TRACK_SLOTS as u32) as usize;
        let mut assets = Vec::with_capacity(count);
        for index in 0..count {
            let path = table.get(row, &slot("model", index))
                .and_then(Value::as_text).unwrap_or("").replace('\\', "/");
            let size = |prefix: &str| table.get(row, &slot(prefix, index))
                .and_then(Value::as_float).unwrap_or(1.0);
            assets.push(CloudAsset { path, min_size: size("minSize"), max_size: size("maxSize") });
        }
        result.insert(id, SkyTrackCloudSet { assets });
    }
    Ok(result)
}

pub fn sky_cloud_sets(table: &Table) -> Result<HashMap<u32, SkyCloudSet>, String> {
    for name in ["ID", "density"] {
        if table.column(name).is_none() {
            return Err(format!("SkyCloudSet: mandatory column {name} absent"));
        }
    }
    let mut result = HashMap::new();
    for row in &table.rows {
        let Some(id) = table.get(row, "ID").and_then(Value::as_id) else { continue };
        let density = table.get(row, "density").and_then(Value::as_float).unwrap_or(0.0);
        let track_ids = std::array::from_fn(|index| {
            table.get(row, &slot("skyTrackCloudSetId", index))
                .and_then(Value::as_id).unwrap_or(0)
        });
        result.insert(id, SkyCloudSet { density, track_ids });
    }
    Ok(result)
}

/// Build all participating fields at an elapsed (not time-of-day) second value.
pub fn build_sky_clouds(
    sets: &HashMap<u32, SkyCloudSet>,
    tracks: &HashMap<u32, SkyTrackCloudSet>,
    weights: &[(u32, f32)],
    seconds: f64,
) -> Vec<SkyCloud> {
    let mut result = Vec::new();
    if !seconds.is_finite() {
        return result;
    }
    for &(set_id, weight) in weights {
        if set_id == 0 || !weight.is_finite() || weight <= 0.0 {
            continue;
        }
        let Some(set) = sets.get(&set_id) else { continue };
        if !set.density.is_finite() {
            continue;
        }
        let density = set.density.clamp(0.0, 256.0);
        for index in 0..density.ceil() as u32 {
            let mut seed = set_id.wrapping_mul(0x9e37_79b9)
                .wrapping_add(index.wrapping_mul(0x85eb_ca6b));
            let mut random = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f64::from(seed) / 4_294_967_296.0
            };

            // The random draw order is native: z, asset, scale, phase.
            let z = (random() * 4000.0 - 2000.0) as f32;
            let lane = (0..CLOUD_LANES).find(|&lane| z <= BOUNDARIES[lane + 1])
                .unwrap_or(CLOUD_LANES - 1);
            let Some(track) = tracks.get(&set.track_ids[lane]) else { continue };
            if track.assets.is_empty() {
                continue;
            }
            let asset_index = ((random() * track.assets.len() as f64) as usize)
                .min(track.assets.len() - 1);
            let asset = &track.assets[asset_index];
            if asset.path.is_empty() || !asset.min_size.is_finite() || !asset.max_size.is_finite() {
                continue;
            }
            let scale = asset.min_size + random() as f32 * (asset.max_size - asset.min_size);
            if scale <= 0.0 || scale > 10000.0 {
                continue;
            }
            let mut x = (random() * 4000.0 + seconds * 15.0) % 4000.0;
            if x < 0.0 {
                x += 4000.0;
            }
            x -= 2000.0;
            let position = [
                ((x + f64::from(z)) * DIAGONAL) as f32,
                200.0,
                ((f64::from(z) - x) * DIAGONAL) as f32,
            ];
            let edge_fade = ((2000.0 - x.abs() as f32) / 400.0).clamp(0.0, 1.0);
            let alpha = edge_fade * weight * (density - index as f32).min(1.0);
            result.push(SkyCloud {
                set_id,
                index,
                path: asset.path.clone(),
                scale,
                position,
                alpha,
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(paths: &[&str], min: &[f32], max: &[f32]) -> SkyTrackCloudSet {
        SkyTrackCloudSet {
            assets: paths.iter().enumerate().map(|(index, path)| CloudAsset {
                path: (*path).into(), min_size: min[index], max_size: max[index],
            }).collect(),
        }
    }

    fn whitevale_tables() -> (HashMap<u32, SkyCloudSet>, HashMap<u32, SkyTrackCloudSet>) {
        let sets = HashMap::from([(1, SkyCloudSet {
            density: 14.0,
            track_ids: [1, 2, 3, 0, 4, 5],
        })]);
        let tracks = HashMap::from([
            (2, track(&[
                "Track1_000.m3", "Track1_001.m3", "Track1_002.m3", "Track1_003.m3", "Track1_004.m3",
            ], &[0.2, 0.4, 0.5, 0.4, 0.4], &[0.4, 0.5, 0.7, 0.5, 0.6])),
            (3, track(&[
                "Track2_000.m3", "Track2_001.m3", "Track2_002.m3", "Track2_003.m3", "Track2_004.m3", "Track2_005.m3",
            ], &[0.6, 0.6, 0.5, 0.5, 0.5, 0.5], &[0.7, 0.7, 0.6, 0.6, 0.6, 0.6])),
            (4, track(&[
                "Track4_000.m3", "Track4_001.m3", "Track4_002.m3", "Track4_003.m3", "Track4_004.m3", "Track4_005.m3",
            ], &[0.5; 6], &[0.6; 6])),
            (5, track(&[
                "Track5_000.m3", "Track5_001.m3", "Track5_002.m3", "Track5_003.m3",
                "Track5_004.m3", "Track5_005.m3", "Track5_006.m3", "Track5_007.m3",
            ], &[0.7; 8], &[1.1; 8])),
        ]);
        (sets, tracks)
    }

    #[test]
    fn parses_only_the_authored_track_count_and_lane_ids() {
        let mut columns = vec!["ID".into(), "count".into()];
        let mut row = vec![Value::Integer(8), Value::Integer(1)];
        for index in 0..12 {
            columns.extend([slot("model", index), slot("minSize", index), slot("maxSize", index)]);
            row.extend([
                Value::Text(format!("Art\\Cloud\\{index}.m3")),
                Value::Float(0.25), Value::Float(0.75),
            ]);
        }
        let tracks = sky_track_cloud_sets(&Table { columns, rows: vec![row] }).unwrap();
        assert_eq!(tracks[&8].assets.len(), 1);
        assert_eq!(tracks[&8].assets[0].path, "Art/Cloud/0.m3");
        assert_eq!(tracks[&8].assets[0].min_size, 0.25);

        let table = Table {
            columns: vec!["ID".into(), "density".into(), "skyTrackCloudSetId00".into(), "skyTrackCloudSetId05".into()],
            rows: vec![vec![Value::Integer(4), Value::Float(2.5), Value::Integer(8), Value::Integer(9)]],
        };
        let sets = sky_cloud_sets(&table).unwrap();
        assert_eq!(sets[&4].density, 2.5);
        assert_eq!(sets[&4].track_ids, [8, 0, 0, 0, 0, 9]);
        assert!(sky_cloud_sets(&Table { columns: vec!["ID".into()], rows: vec![] }).is_err());
    }

    #[test]
    fn whitevale_population_matches_native_reference_and_wrap_motion() {
        let (sets, tracks) = whitevale_tables();
        let clouds = build_sky_clouds(&sets, &tracks, &[(1, 1.0)], 0.0);
        assert_eq!(clouds.len(), 14);
        assert_eq!(clouds[0].path, "Track1_004.m3");
        assert!((clouds[0].scale - 0.449685782).abs() < 1e-7);
        assert!((clouds[0].position[0] + 1022.11774).abs() < 0.0001);
        assert!((clouds[0].position[2] + 329.874969).abs() < 0.0001);
        assert_eq!(clouds[13].path, "Track5_003.m3");
        assert!((clouds[13].alpha - 0.772983372).abs() < 1e-6);

        let moved = build_sky_clouds(&sets, &tracks, &[(1, 1.0)], 300.0);
        assert!((moved[0].position[0] + 668.564392).abs() < 0.0002);
        assert!((moved[0].position[2] + 683.428345).abs() < 0.0002);
        assert_eq!(moved[0].path, clouds[0].path);
        assert_eq!(moved[0].scale, clouds[0].scale);
        assert!((moved[12].alpha - 1.0).abs() < 1e-6);
    }

    #[test]
    fn fractional_density_weights_and_invalid_values_are_bounded() {
        let sets = HashMap::from([(7, SkyCloudSet { density: 1.5, track_ids: [3; 6] })]);
        let tracks = HashMap::from([(3, track(&["Cloud.m3"], &[1.0], &[2.0]))]);
        let clouds = build_sky_clouds(&sets, &tracks, &[(7, 0.4)], 0.0);
        assert_eq!(clouds.len(), 2);
        assert!(clouds[0].alpha <= 0.4);
        assert!(clouds[1].alpha <= 0.2);
        assert!(build_sky_clouds(&sets, &tracks, &[(7, 1.0)], f64::NAN).is_empty());
        assert!(build_sky_clouds(&sets, &tracks, &[(0, 1.0), (7, f32::NAN)], 0.0).is_empty());

        let invalid = HashMap::from([(3, SkyTrackCloudSet { assets: vec![CloudAsset {
            path: "Cloud.m3".into(), min_size: f32::NAN, max_size: 2.0,
        }] })]);
        assert!(build_sky_clouds(&sets, &invalid, &[(7, 1.0)], 0.0).is_empty());
    }
}
