//! Materials of the open `.ParaT` map folder (`map.parat.json`). They join the editor's material
//! list like extra WorldLayer rows: the id is large, the "path" is a PNG inside the map folder.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use serde::{Deserialize, Serialize};
use wildstar_formats::{tbl::{ClutterAsset, TerrainHeightBlend, WorldClutter, WorldLayer}, tex::RgbaImage};

/// Ids of plant sets, far above those of WorldClutter.
const FIRST_SET: u32 = 0xC000_0000;
/// How many plants a set and how many sets a material can have.
pub const PLANTS: usize = 6;
pub const SETS: usize = 4;

/// A scene of the Godot project that grows on a material.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Plant {
    pub asset: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uid: String,
    /// How often compared to the other plants of the set.
    pub weight: f32,
    pub min_scale: f32,
    pub max_scale: f32,
    /// Stands at a right angle to the ground instead of upright.
    #[serde(default)]
    pub align: bool,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct PlantSet {
    /// Tries per 32 m cell.
    pub density: f32,
    /// Steepest ground in degrees, 0 = any.
    pub max_slope: f32,
    pub plants: Vec<Plant>,
}

impl Default for PlantSet {
    fn default() -> Self { Self { density: 512.0, max_slope: 45.0, plants: Vec::new() } }
}

#[derive(Clone, PartialEq)]
struct Own {
    layer: WorldLayer,
    normal: Option<PathBuf>,
    /// A separate height map; without one the albedo's alpha is the height.
    height: Option<PathBuf>,
    settings: Settings,
    sets: Vec<Option<PlantSet>>,
}

/// The plant sets of a material, always four.
pub fn plant_sets(id: u32) -> Vec<Option<PlantSet>> {
    let mut sets = MAP.lock().ok().and_then(|m| m.as_ref()?.1.iter().find(|o| o.settings.id == id).map(|o| o.sets.clone()))
        .unwrap_or_default();
    sets.resize(SETS, None);
    sets
}

fn as_clutter(id: u32, name: &str, set: &PlantSet) -> WorldClutter {
    let mut plants = set.plants.iter();
    WorldClutter { id, name: name.to_owned(), density: set.density / 16.0, flags: 0, max_slope: set.max_slope,
        assets: std::array::from_fn(|_| plants.next().map_or_else(ClutterAsset::default, |p| ClutterAsset {
            path: p.asset.clone(), weight: p.weight, min_scale: p.min_scale, max_scale: p.max_scale,
            rotation_min: 0.0, rotation_max: std::f32::consts::TAU, flags: if p.align { 2 } else { 0 }, emissive_glow: 0 })) }
}

/// The plant sets of the map in the form of the game's table; `layers` refer to them.
pub fn clutter() -> Vec<WorldClutter> {
    let map = MAP.lock().ok();
    let Some((_, own)) = map.as_ref().and_then(|m| m.as_ref()) else { return Vec::new() };
    own.iter().flat_map(|o| o.sets.iter().enumerate().filter_map(|(slot, set)|
        Some(as_clutter(o.layer.clutter_ids[slot], &format!("{} {}", o.settings.name, slot + 1), set.as_ref()?)))).collect()
}

/// Counts changes of the materials.
pub fn version() -> u64 { VERSION.load(Ordering::Relaxed) }
static VERSION: AtomicU64 = AtomicU64::new(0);

/// What can be changed about a material; `roughness` and `surface` are used by the game only.
#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub id: u32,
    pub name: String,
    pub metres: f32,
    pub height_scale: f32,
    pub height_offset: f32,
    pub roughness: f32,
    pub surface: String,
}

pub fn settings() -> Vec<Settings> {
    MAP.lock().ok().and_then(|m| m.as_ref().map(|(_, own)| own.iter().map(|o| o.settings.clone()).collect()))
        .unwrap_or_default()
}

static MAP: Mutex<Option<(PathBuf, Vec<Own>)>> = Mutex::new(None);

/// The map folder a `.parat` belongs to: its own folder, or the one above `tiles/`.
pub fn map_folder(parat: &Path) -> Option<PathBuf> {
    parat.ancestors().skip(1).take(2).find(|f| f.join("map.parat.json").is_file()).map(Path::to_path_buf)
}

/// The folder whose materials are loaded.
pub fn folder() -> Option<PathBuf> {
    MAP.lock().ok()?.as_ref().map(|(f, _)| f.clone())
}

fn parse(lines: &str) -> Vec<Own> {
    lines.lines().enumerate().filter_map(|(row, line)| {
        let part: Vec<&str> = line.split('\t').collect();
        if part.len() < 6 { return None; }
        let id: u32 = part[0].parse().ok()?;
        let number = |i: usize, or: f32| part[i].parse().ok().filter(|v: &f32| v.is_finite()).unwrap_or(or);
        let metres = number(3, 4.0);
        let settings = Settings {
            id,
            name: part.get(6).map_or_else(|| id.to_string(), |n| n.to_string()),
            metres: if metres > 0.001 { metres } else { 4.0 },
            height_scale: number(4, 1.0),
            height_offset: number(5, 0.0),
            roughness: part.get(7).and_then(|v| v.parse().ok()).unwrap_or(0.8),
            surface: part.get(8).map_or_else(String::new, |s| s.to_string()),
        };
        let mut sets: Vec<Option<PlantSet>> = part.get(11).and_then(|p| serde_json::from_str(p).ok()).unwrap_or_default();
        sets.resize(SETS, None);
        // A place painted with an empty set grows the first one there is, as in the game.
        let first = sets.iter().position(Option::is_some);
        let set_id = |slot: usize| if sets[slot].is_some() { Some(slot) } else { first }
            .map_or(0, |slot| FIRST_SET + (row * SETS + slot) as u32);
        let clutter_ids = std::array::from_fn(set_id);
        Some(Own {
            settings,
            sets,
            height: part.get(9).filter(|p| !p.is_empty()).map(PathBuf::from),
            normal: Some(PathBuf::from(part[2])).filter(|p| !p.as_os_str().is_empty()),
            layer: WorldLayer {
                id,
                color_map: part[1].into(),
                normal_map: part[1].into(), // height and normal are built together, see `load`
                meters_per_tile: if metres > 0.001 { metres } else { 4.0 },
                projection: Default::default(),
                height_blend: Some(TerrainHeightBlend { scale: number(4, 1.0), offset: number(5, 0.0) }),
                clutter_ids,
                material_type: 0,
            },
        })
    }).collect()
}

/// Take over the materials of a map folder, or none.
pub fn set(folder: Option<&Path>) -> Result<(), String> {
    let next = match folder {
        Some(folder) => Some((folder.to_path_buf(),
            parse(&crate::parat::run(&["materials".as_ref(), folder.as_os_str()])?))),
        None => None,
    };
    let mut map = MAP.lock().map_err(|_| "materials are locked")?;
    if *map != next {
        *map = next;
        drop(map);
        VERSION.fetch_add(1, Ordering::Relaxed);
        crate::clutter_native::renew();
    }
    Ok(())
}

pub fn layers() -> Vec<WorldLayer> {
    MAP.lock().ok().and_then(|m| m.as_ref().map(|(_, own)| own.iter().map(|o| o.layer.clone()).collect()))
        .unwrap_or_default()
}

pub fn is_own(path: &str) -> bool {
    let path = Path::new(path);
    path.is_absolute() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

fn read_png(path: &Path, side: usize) -> Result<image::RgbaImage, String> {
    let image = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?.to_rgba8();
    let side = side as u32;
    Ok(if image.dimensions() == (side, side) { image } else {
        image::imageops::resize(&image, side, side, image::imageops::FilterType::Triangle)
    })
}

/// The colour texture. Its alpha is the height (Terrain3D convention) and is not part of the colour.
pub fn load_colour(path: &str, side: usize) -> Result<RgbaImage, String> {
    let image = read_png(Path::new(path), side)?;
    let mut rgba = image.into_raw();
    rgba.chunks_exact_mut(4).for_each(|p| p[3] = 255);
    Ok(RgbaImage { width: side, height: side, rgba })
}

/// Height and normal in the packing the terrain shader reads: R = height, G = normal Y,
/// A = normal X. `colour` is the albedo path of the material.
pub fn load_normal(colour: &str, side: usize) -> Result<RgbaImage, String> {
    let (normal, height_map) = MAP.lock().ok().and_then(|m| m.as_ref().and_then(|(_, own)| own.iter()
        .find(|o| o.layer.color_map == colour).map(|o| (o.normal.clone(), o.height.clone()))))
        .unwrap_or_default();
    let height = read_png(height_map.as_deref().unwrap_or(Path::new(colour)), side)?;
    let channel = if height_map.is_some() { 0 } else { 3 };
    let normal = normal.map(|path| read_png(&path, side)).transpose()?;
    let mut rgba = Vec::with_capacity(side * side * 4);
    for (i, pixel) in height.pixels().enumerate() {
        let (x, y) = normal.as_ref().map_or((128, 128), |n| {
            let p = n.get_pixel((i % side) as u32, (i / side) as u32);
            (p[0], p[1])
        });
        // 0 and 255 would be read as "not a two channel normal".
        rgba.extend_from_slice(&[pixel[channel], y, 255, x.clamp(1, 254)]);
    }
    Ok(RgbaImage { width: side, height: side, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_lines_become_materials_and_pack_height_and_normal() {
        let folder = std::env::temp_dir().join(format!("own-mat-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let colour = folder.join("a.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 20, 30, 200])).save(&colour).unwrap();
        let own = parse(&format!("1000001\t{}\t\t2.5\t1\t0\tgrass\n", colour.display()));
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].layer.meters_per_tile, 2.5);
        assert!(is_own(&own[0].layer.color_map));
        assert!(!is_own("Art/Terrain/x.tex"));
        let path = colour.to_string_lossy();
        assert_eq!(&load_colour(&path, 4).unwrap().rgba[..4], &[10, 20, 30, 255]);
        assert_eq!(&load_normal(&path, 4).unwrap().rgba[..4], &[200, 128, 255, 128]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn plant_sets_become_clutter() {
        let sets = r#"[null,{"density":320,"max_slope":30,"plants":[{"asset":"res://Grass.tscn","weight":2,"min_scale":0.5,"max_scale":1.5,"align":true}]}]"#;
        let own = parse(&format!("5\ta.png\t\t4\t1\t0\tgrass\t0.8\t\t\t\t{sets}\n"));
        // Empty sets fall back to the one there is.
        let id = FIRST_SET + 1;
        assert_eq!(own[0].layer.clutter_ids, [id; 4]);
        let clutter = as_clutter(id, "grass", own[0].sets[1].as_ref().unwrap());
        assert_eq!((clutter.density, clutter.max_slope), (20.0, 30.0));
        let plant = &clutter.assets[0];
        assert_eq!((plant.path.as_str(), plant.max_scale, plant.flags), ("res://Grass.tscn", 1.5, 2));
        assert!(clutter.assets[1].path.is_empty());
    }
}
