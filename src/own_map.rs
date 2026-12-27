//! A whole `.ParaT` map in the zone view: all tiles of a map folder, and new tiles beside them.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bevy::prelude::Vec3;
use bevy_egui::egui;
use wildstar_formats::area::{RawArea, builder::AreaBuilder, tile_heights};
use wildstar_formats::zone::{MapDiscovery, ZoneTileCoords};

use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;

const GRID: usize = 257;

/// The map of these working files. `folder` holds `map.parat.json` and stands for the map everywhere.
pub fn discovery(folder: &Path, areas: Vec<PathBuf>) -> Result<MapDiscovery, String> {
    let tiles: HashMap<ZoneTileCoords, PathBuf> = areas.into_iter().filter_map(|area|
        Some((ZoneTileCoords::from_path_or_name(area.file_name()?.to_str()?)?, area))).collect();
    let mut map = MapDiscovery {
        name: folder.file_name().map_or_else(|| "Map".into(), |n| n.to_string_lossy().into_owned()),
        dir_path: folder.to_path_buf(), tiles, min_z: 0, max_z: 0, min_x: 0, max_x: 0,
    };
    if map.tiles.is_empty() { return Err(format!("{} holds no tiles", folder.display())); }
    limits(&mut map);
    Ok(map)
}

fn limits(map: &mut MapDiscovery) {
    let of = |part: fn(&ZoneTileCoords) -> u8| {
        let all = map.tiles.keys().map(part);
        (all.clone().min().unwrap_or(0), all.max().unwrap_or(0))
    };
    let (x, z) = (of(|c| c.x), of(|c| c.z));
    ((map.min_x, map.max_x), (map.min_z, map.max_z)) = (x, z);
}

fn beside(coords: ZoneTileCoords, dx: i32, dz: i32) -> Option<ZoneTileCoords> {
    Some(ZoneTileCoords::new(u8::try_from(i32::from(coords.z) + dz).ok()?, u8::try_from(i32::from(coords.x) + dx).ok()?))
}

/// Free places that touch a tile along an edge.
fn free_places(map: &MapDiscovery) -> Vec<ZoneTileCoords> {
    let mut free: Vec<_> = map.tiles.keys().flat_map(|&c| [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter()
        .filter_map(move |(dx, dz)| beside(c, dx, dz))).filter(|c| !map.tiles.contains_key(c)).collect();
    free.sort_unstable();
    free.dedup();
    free
}

/// Heights of a new tile: exactly those of its neighbours at the border, and softly in between.
/// `border(x, z)` gives the known heights at points of the rim.
fn heights_between(border: &dyn Fn(usize, usize) -> Option<f32>) -> Vec<f32> {
    let last = GRID - 1;
    let known: Vec<(f32, f32, f32)> = (0..GRID).flat_map(|i| [(i, 0), (i, last), (0, i), (last, i)])
        .filter_map(|(x, z)| Some((x as f32, z as f32, border(x, z)?))).collect();
    if known.is_empty() { return vec![0.0; GRID * GRID]; }
    // Every fourth point of the rim is enough inside; it is exact on the rim itself.
    let coarse: Vec<_> = known.iter().copied().filter(|k| k.0 as usize % 4 == 0 && k.1 as usize % 4 == 0).collect();
    let mut heights = vec![0.0; GRID * GRID];
    let rows = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 8));
    std::thread::scope(|scope| for (part, chunk) in heights.chunks_mut(GRID * GRID.div_ceil(rows)).enumerate() {
        let (coarse, first) = (&coarse, part * GRID.div_ceil(rows));
        scope.spawn(move || for (i, out) in chunk.iter_mut().enumerate() {
            let (x, z) = ((i % GRID) as f32, (first + i / GRID) as f32);
            let (mut sum, mut total) = (0.0f64, 0.0f64);
            for &(kx, kz, h) in coarse {
                let near = f64::from((kx - x).powi(2) + (kz - z).powi(2)).max(1e-6).powf(-1.5);
                sum += near * f64::from(h);
                total += near;
            }
            *out = (sum / total) as f32;
        });
    });
    // Close to the rim the coarse points show as dents: go over to the nearest known height there.
    const SOFT: usize = 8;
    let rim = |x: usize, z: usize| border(x, z);
    let mut out = heights.clone();
    for z in 0..GRID { for x in 0..GRID {
        let near = [(x, rim(0, z)), (last - x, rim(last, z)), (z, rim(x, 0)), (last - z, rim(x, last))];
        let (mut sum, mut total) = (0.0, 0.0);
        for (distance, height) in near {
            let Some(height) = height.filter(|_| distance < SOFT) else { continue };
            if distance == 0 { (sum, total) = (height, 1.0); break; }
            let weight = 1.0 / distance as f32;
            sum += height * weight;
            total += weight;
        }
        if total > 0.0 {
            let distance = near.iter().filter(|n| n.1.is_some()).map(|n| n.0).min().unwrap_or(SOFT);
            let share = 1.0 - distance as f32 / SOFT as f32;
            let i = z * GRID + x;
            out[i] = heights[i] + (sum / total - heights[i]) * share;
        }
    } }
    // Corners a diagonal neighbour alone knows.
    for (x, z) in [(0, 0), (last, 0), (0, last), (last, last)] {
        if let Some(height) = border(x, z) { out[z * GRID + x] = height; }
    }
    out
}

/// The texture that shows on most of the ground.
fn main_texture<'a>(areas: impl Iterator<Item = &'a RawArea>) -> u32 {
    let mut count: HashMap<u32, u64> = HashMap::new();
    for cell in areas.flat_map(|a| a.cells.iter().flatten()) {
        let Some(ids) = cell.layers() else { continue };
        for (x, z) in (4..64).step_by(8).flat_map(|z| (4..64).step_by(8).map(move |x| (x, z))) {
            let weights = cell.normalized_weights(x, z).unwrap_or([15, 0, 0, 0]);
            for (id, weight) in ids.into_iter().zip(weights).filter(|p| p.0 != 0) {
                *count.entry(id).or_default() += u64::from(weight);
            }
        }
    }
    count.into_iter().max_by_key(|&(id, n)| (n, id)).map_or(0, |c| c.0)
}

/// Make a tile at a free place beside the others. It is on disk at once and loads like any other.
pub fn add_tile(streaming: &mut WorldStreaming, edit: &TerrainEdit, coords: ZoneTileCoords) -> Result<String, String> {
    let map = streaming.own_map().ok_or("Open a .ParaT map first")?;
    let folder = map.dir_path.clone();
    if map.tiles.contains_key(&coords) { return Err("There is a tile already".into()); }
    if !free_places(map).contains(&coords) { return Err("New tiles have to touch a tile of the map".into()); }
    if map.tiles.len() >= 256 { return Err("A map can have 256 tiles".into()); }
    let around: Vec<((i32, i32), PathBuf, ZoneTileCoords)> = (-1..=1).flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
        .filter_map(|(dx, dz)| { let c = beside(coords, dx, dz)?; Some(((dx, dz), map.tiles.get(&c)?.clone(), c)) }).collect();
    streaming.settle_saves();
    let mut grids = HashMap::new();
    let mut areas = Vec::new();
    for (side, path, c) in around {
        let live = (streaming.bound_tile == Some(c)).then(|| edit.grid()).flatten();
        let (area, grid) = match streaming.loaded_tiles.get(&c) {
            Some(tile) => (tile.raw_area.clone(), live.or_else(|| tile.cached_heights.clone())),
            None => {
                let area = match streaming.pending.get(&c) {
                    Some((_, bytes, _)) => RawArea::from_bytes(bytes.clone()),
                    None => RawArea::from_path(&path),
                }?;
                (std::sync::Arc::new(area), None)
            }
        };
        grids.insert(side, grid.unwrap_or_else(|| tile_heights(&area)));
        areas.push(area);
    }
    let last = GRID - 1;
    let border = |x: usize, z: usize| {
        let sides = |v: usize| if v == 0 { [0, -1] } else if v == last { [0, 1] } else { [0, 0] };
        sides(z).into_iter().flat_map(|dz| sides(x).into_iter().map(move |dx| (dx, dz))).find_map(|(dx, dz)| {
            let grid = grids.get(&(dx, dz))?;
            let i = (z as i32 - dz * last as i32) as usize * GRID + (x as i32 - dx * last as i32) as usize;
            grid.present[i].then_some(grid.heights[i])
        })
    };
    let bytes = AreaBuilder::flat(0.0, main_texture(areas.iter().map(|a| &**a))).with_heights(heights_between(&border)).build()?;
    let target = folder.join("tiles").join(format!("tile_{}.parat", coords.to_hex()));
    if target.exists() { return Err(format!("{} exists already", target.display())); }
    let area = crate::parat::work_area(&target, Path::new(&format!("x.{}.area", coords.to_hex())));
    crate::area_save::write(&area, &bytes, true)?;
    crate::parat::save(&area, &target)?;
    let map = streaming.active_map.as_mut().ok_or("The map was closed")?;
    map.tiles.insert(coords, area);
    limits(map);
    streaming.failed_tiles.remove(&coords);
    Ok(format!("New tile {}", target.file_name().unwrap_or_default().to_string_lossy()))
}

/// The tiles of the map from above. A click on a tile goes there, one on a "+" asks for a new tile.
pub fn tile_grid(ui: &mut egui::Ui, streaming: &WorldStreaming, orbit: &mut crate::OrbitCamera) -> Option<ZoneTileCoords> {
    let map = streaming.own_map()?;
    let free = free_places(map);
    let all = || map.tiles.keys().chain(&free);
    let (min_x, max_x) = (all().map(|c| c.x).min()?, all().map(|c| c.x).max()?);
    let (min_z, max_z) = (all().map(|c| c.z).min()?, all().map(|c| c.z).max()?);
    let (wide, high) = (f32::from(max_x - min_x) + 1.0, f32::from(max_z - min_z) + 1.0);
    let side = (220.0 / wide.max(high)).clamp(7.0, 34.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(wide, high) * side, egui::Sense::click());
    let place = |c: &ZoneTileCoords| egui::Rect::from_min_size(
        rect.min + egui::vec2(f32::from(c.x - min_x), f32::from(c.z - min_z)) * side, egui::Vec2::splat(side)).shrink(1.0);
    let under = response.hover_pos().and_then(|at| all().find(|c| place(c).contains(at)).copied());
    let painter = ui.painter_at(rect);
    for coords in map.tiles.keys() {
        let color = if streaming.loaded_tiles.contains_key(coords) { egui::Color32::from_rgb(70, 160, 100) }
            else if streaming.in_flight.contains(coords) { egui::Color32::from_rgb(230, 160, 40) }
            else { egui::Color32::from_rgb(110, 110, 125) };
        painter.rect_filled(place(coords), 2.0, color);
        if streaming.camera_tile == Some(*coords) {
            painter.rect_stroke(place(coords), 2.0, egui::Stroke::new(2.0, egui::Color32::from_rgb(255, 230, 50)), egui::StrokeKind::Inside);
        }
    }
    for coords in &free {
        let hot = under == Some(*coords);
        painter.rect_stroke(place(coords), 2.0, egui::Stroke::new(1.0, egui::Color32::GRAY), egui::StrokeKind::Inside);
        painter.text(place(coords).center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(side * 0.6),
            if hot { ui.visuals().strong_text_color() } else { egui::Color32::GRAY });
    }
    let new = under.is_some_and(|c| !map.tiles.contains_key(&c));
    if under.is_some() {
        response.clone().on_hover_text(if new { "New tile, 512 x 512 m. It joins the ground of its neighbours." } else { "Go there" });
    }
    let coords = under.filter(|_| response.clicked())?;
    if new { return Some(coords); }
    let centre = coords.world_center();
    (orbit.eye.x, orbit.eye.z) = (centre[0], centre[2]);
    orbit.focus = Vec3::new(centre[0], orbit.focus.y, centre[2]);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_tile_joins_its_neighbours() {
        let last = GRID - 1;
        // Neighbours on the left and above, and one that only touches the lower right corner.
        let left = |z: usize| 20.0 + (z as f32 / 20.0).sin() * 8.0;
        let top = |x: usize| 20.0 + (x as f32 / 30.0).sin() * 5.0;
        let border = |x: usize, z: usize| if x == 0 { Some(left(z)) } else if z == 0 { Some(top(x)) }
            else if (x, z) == (last, last) { Some(-30.0) } else { None };
        let heights = heights_between(&border);
        for i in 0..GRID {
            assert!((heights[i * GRID] - left(i)).abs() < 1e-3, "left {i}");
            assert!((heights[i] - top(i)).abs() < 1e-3, "top {i}");
        }
        assert_eq!(heights[last * GRID + last], -30.0);
        // No steps: neighbouring points stay close, but for the lone corner.
        for z in 0..GRID - 3 { for x in 0..GRID - 3 {
            let step = (heights[z * GRID + x + 1] - heights[z * GRID + x]).abs();
            assert!(step < 1.0, "{x} {z}: {step}");
        } }
        assert!(heights.iter().all(|h| (-31.0..=29.0).contains(h)));
    }

    #[test]
    fn new_tiles_touch_the_map() {
        let at = |z, x| ZoneTileCoords::new(z, x);
        let areas = vec![PathBuf::from("w/a/a.4040.area"), PathBuf::from("w/b/b.4041.area")];
        let map = discovery(Path::new("maps/Hills"), areas).unwrap();
        assert_eq!((map.name.as_str(), map.min_x, map.max_x, map.min_z, map.max_z), ("Hills", 64, 65, 64, 64));
        let free = free_places(&map);
        assert_eq!(free.len(), 6);
        assert!(free.contains(&at(0x3f, 0x41)) && free.contains(&at(0x40, 0x42)) && !free.contains(&at(0x3f, 0x42)));
    }
}
