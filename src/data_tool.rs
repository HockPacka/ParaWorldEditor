//! Painting the native per sample data of a tile: holes, clutter suppression,
//! the road bit and zones. Edits are kept per file and applied to the bytes on
//! saving, so they work on every loaded tile and across tile borders.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use wildstar_formats::area::RawArea;
use wildstar_formats::area::data_write::{NO_CLUTTER, ROAD, TEXELS, TerrainData, VERTICES, ZONE_SLOT};
use wildstar_formats::zone::ZoneTileCoords;

use crate::LoadedArea;
use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum DataKind {
    #[default]
    Hole,
    NoClutter,
    Road,
    Zone,
}

#[derive(Default)]
pub struct DataTool {
    pub kind: DataKind,
    /// WorldZone id painted by the zone brush.
    pub zone: u32,
    edits: HashMap<PathBuf, TerrainData>,
    /// Values from before the running stroke, per file.
    stroke: HashMap<PathBuf, TerrainData>,
    undo: Vec<HashMap<PathBuf, TerrainData>>,
    /// Undo steps filed so far, for the shared history.
    pub pushes: u64,
    redo: Vec<HashMap<PathBuf, TerrainData>>,
    /// Files whose tile in memory is older than the edits.
    stale: HashSet<PathBuf>,
    /// Counts every change, for the overlay.
    pub serial: u64,
    pub message: String,
}

/// One tile the brush can reach: its file, its centre and its current content.
struct Target<'a> {
    path: &'a Path,
    centre: Vec2,
    area: &'a RawArea,
}

fn cell_of_texel(texel: usize) -> usize {
    texel / TEXELS / 64 * 16 + texel % TEXELS / 64
}

fn texel_flag(area: &RawArea, texel: usize) -> u8 {
    area.cells[cell_of_texel(texel)].as_ref()
        .and_then(|c| c.zone_flag(texel % TEXELS % 64, texel / TEXELS % 64)).unwrap_or(0)
}

fn vertex_hole(area: &RawArea, vertex: usize) -> bool {
    let (x, z) = (vertex % VERTICES, vertex / VERTICES);
    // A shared vertex is a hole when any stored copy says so.
    let (cx, cz) = (x.min(255) / 16, z.min(255) / 16);
    [(cx, cz), (cx.saturating_sub(1), cz), (cx, cz.saturating_sub(1)), (cx.saturating_sub(1), cz.saturating_sub(1))]
        .iter().any(|&(cx, cz)| {
            let (Some(lx), Some(lz)) = (x.checked_sub(cx * 16), z.checked_sub(cz * 16)) else { return false };
            area.cells[cz * 16 + cx].as_ref().is_some_and(|c| c.hole_vertex(lx, lz))
        })
}

/// The values `data` replaces in `edits`, falling back to the tile itself.
fn swap(edits: &mut TerrainData, data: &TerrainData, area: Option<&RawArea>) -> TerrainData {
    let mut before = TerrainData::default();
    for (&k, &v) in &data.holes {
        let old = edits.holes.insert(k, v).or_else(|| area.map(|a| vertex_hole(a, k))).unwrap_or(false);
        before.holes.insert(k, old);
    }
    for (&k, &(mask, v)) in &data.texels {
        let base = area.map_or(0, |a| texel_flag(a, k));
        let entry = edits.texels.entry(k).or_insert((0, 0));
        // Bits this edit did not own yet come from the tile.
        let old = entry.1 & entry.0 | base & !entry.0;
        before.texels.insert(k, (mask, old & mask));
        entry.1 = entry.1 & !mask | v & mask;
        entry.0 |= mask;
    }
    for (&k, &ids) in &data.zones {
        let old = edits.zones.insert(k, ids)
            .or_else(|| area.and_then(|a| a.cells[k].as_ref().and_then(|c| c.zones())))
            .unwrap_or([0; 4]);
        before.zones.insert(k, old);
    }
    before
}

/// `area` with holes and marks. They are written into the bytes of its file,
/// so whatever was painted since then in memory is carried over.
fn patched(area: &RawArea, data: &TerrainData) -> Result<RawArea, String> {
    let mut new = RawArea::from_bytes(area.with_terrain_data(data)?)?;
    let file = RawArea::from_bytes(area.original.clone())?;
    for ((new, now), file) in new.cells.iter_mut().zip(&area.cells).zip(&file.cells) {
        let (Some(new), Some(now), Some(file)) = (new, now, file) else { continue };
        for ((new, now), file) in new.blocks.iter_mut().zip(&now.blocks).zip(&file.blocks) {
            if new == file { new.clone_from(now); }
        }
    }
    Ok(new)
}

impl DataTool {
    /// Changes with every edit, 0 for none.
    pub fn mark(&self) -> u64 { if self.edits.is_empty() { 0 } else { self.serial } }
    /// Drop edits and undo steps; the brush settings stay.
    pub fn forget(&mut self) {
        *self = Self { kind: self.kind, zone: self.zone, pushes: self.pushes, serial: self.serial + 1, ..Default::default() };
    }
    pub fn stroking(&self) -> bool {
        !self.stroke.is_empty()
    }

    /// Change one dab of samples on a tile and remember what was there.
    fn stamp(&mut self, target: &Target, at: Vec2, radius: f32, erase: bool) {
        let low = target.centre - Vec2::splat(256.0);
        let local = at - low;
        let mut data = TerrainData::default();
        let span = |spacing: f32, offset: f32, count: usize, c: f32| {
            let first = ((c - radius) / spacing - offset).ceil().max(0.0) as usize;
            let last = (((c + radius) / spacing - offset).floor() as isize).min(count as isize - 1);
            first..(last + 1).max(0) as usize
        };
        if self.kind == DataKind::Hole {
            for z in span(2.0, 0.0, VERTICES, local.y) {
                for x in span(2.0, 0.0, VERTICES, local.x) {
                    if local.distance(Vec2::new(x as f32, z as f32) * 2.0) <= radius {
                        data.holes.insert(z * VERTICES + x, !erase);
                    }
                }
            }
        } else {
            // The zone slot of the chosen zone per touched cell.
            let mut slots: BTreeMap<usize, Option<u8>> = BTreeMap::new();
            for z in span(0.5, 0.5, TEXELS, local.y) {
                for x in span(0.5, 0.5, TEXELS, local.x) {
                    if local.distance(Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5) > radius {
                        continue;
                    }
                    let texel = z * TEXELS + x;
                    let cell = cell_of_texel(texel);
                    if target.area.cells[cell].is_none() { continue; }
                    let change = match self.kind {
                        DataKind::NoClutter => (NO_CLUTTER, if erase { 0 } else { NO_CLUTTER }),
                        DataKind::Road => (ROAD, if erase { 0 } else { ROAD }),
                        DataKind::Zone => {
                            let slot = *slots.entry(cell).or_insert_with(|| {
                                self.zone_slot(target, cell, erase, &mut data)
                            });
                            let Some(slot) = slot else { continue };
                            (ZONE_SLOT, slot << 3)
                        }
                        DataKind::Hole => unreachable!(),
                    };
                    data.texels.insert(texel, change);
                }
            }
        }
        if data.holes.is_empty() && data.texels.is_empty() && data.zones.is_empty() {
            return;
        }
        let edits = self.edits.entry(target.path.to_owned()).or_default();
        let before = swap(edits, &data, Some(target.area));
        let stroke = self.stroke.entry(target.path.to_owned()).or_default();
        // The first value seen in a stroke is the one to go back to.
        for (k, v) in before.holes { stroke.holes.entry(k).or_insert(v); }
        for (k, v) in before.texels { stroke.texels.entry(k).or_insert(v); }
        for (k, v) in before.zones { stroke.zones.entry(k).or_insert(v); }
        self.stale.insert(target.path.to_owned());
        self.serial += 1;
    }

    /// The slot of the painted zone in a cell, taking a free one if needed.
    /// Erasing goes back to slot 0, the zone of the unpainted cell.
    fn zone_slot(&mut self, target: &Target, cell: usize, erase: bool, data: &mut TerrainData) -> Option<u8> {
        if erase { return Some(0); }
        if self.zone == 0 { return None; }
        let ids = self.edits.get(target.path).and_then(|e| e.zones.get(&cell).copied())
            .or_else(|| target.area.cells[cell].as_ref().and_then(|c| c.zones()))
            .unwrap_or([0; 4]);
        if let Some(slot) = ids.iter().position(|&id| id == self.zone) {
            return Some(slot as u8);
        }
        // Slot 0 covers all unpainted ground, so it is never filled here.
        let Some(free) = (1..4).find(|&i| ids[i] == 0) else {
            self.message = format!("Cell {cell} already uses four zones.");
            return None;
        };
        let mut ids = ids;
        ids[free] = self.zone;
        data.zones.insert(cell, ids);
        Some(free as u8)
    }

    /// Paint one dab on every loaded tile it reaches.
    pub fn brush(&mut self, streaming: &WorldStreaming, loaded: &LoadedArea, edit: &TerrainEdit,
        at: Vec2, radius: f32, erase: bool) {
        for (path, centre, area) in tiles(streaming, loaded, edit) {
            if crate::cross_tile::reaches(centre, at, radius) {
                self.stamp(&Target { path, centre, area }, at, radius, erase);
            }
        }
    }

    /// Whether the ground is a hole here, and its road and clutter marks.
    pub fn sample(&self, streaming: &WorldStreaming, loaded: &LoadedArea, edit: &TerrainEdit, at: Vec2)
        -> Option<(bool, u8)> {
        for (path, centre, area) in tiles(streaming, loaded, edit) {
            let local = at - (centre - Vec2::splat(256.0));
            if local.min_element() < 0.0 || local.max_element() >= 512.0 { continue; }
            let vertex = (local.y / 2.0).round() as usize * VERTICES + (local.x / 2.0).round() as usize;
            let texel = (local.y * 2.0) as usize * TEXELS + (local.x * 2.0) as usize;
            let edits = self.edits.get(path);
            let hole = edits.and_then(|e| e.holes.get(&vertex).copied()).unwrap_or_else(|| vertex_hole(area, vertex));
            let base = texel_flag(area, texel);
            let marks = edits.and_then(|e| e.texels.get(&texel)).map_or(base, |&(mask, v)| base & !mask | v & mask);
            return Some((hole, marks & (NO_CLUTTER | ROAD)));
        }
        None
    }

    /// Set holes on vertices and marks on texels, given in world positions,
    /// as one undo step.
    pub fn lay(&mut self, streaming: &WorldStreaming, loaded: &LoadedArea, edit: &TerrainEdit,
        holes: &[(Vec2, bool)], marks: &[(Vec2, u8)]) {
        self.end_stroke();
        for (path, centre, area) in tiles(streaming, loaded, edit) {
            let low = centre - Vec2::splat(256.0);
            let mut data = TerrainData::default();
            for &(at, hole) in holes {
                let local = (at - low) / 2.0;
                if local.min_element() < -0.1 || local.max_element() > 256.1 { continue; }
                let vertex = local.y.round() as usize * VERTICES + local.x.round() as usize;
                if hole != vertex_hole(area, vertex)
                    || self.edits.get(path).is_some_and(|e| e.holes.contains_key(&vertex)) {
                    data.holes.insert(vertex, hole);
                }
            }
            for &(at, bits) in marks {
                let local = (at - low) * 2.0;
                if local.min_element() < 0.0 || local.max_element() >= TEXELS as f32 { continue; }
                let texel = local.y as usize * TEXELS + local.x as usize;
                if area.cells[cell_of_texel(texel)].is_none() { continue; }
                if texel_flag(area, texel) & (NO_CLUTTER | ROAD) != bits
                    || self.edits.get(path).is_some_and(|e| e.texels.contains_key(&texel)) {
                    data.texels.insert(texel, (NO_CLUTTER | ROAD, bits));
                }
            }
            if data.holes.is_empty() && data.texels.is_empty() { continue; }
            let before = swap(self.edits.entry(path.to_owned()).or_default(), &data, Some(area));
            let stroke = self.stroke.entry(path.to_owned()).or_default();
            stroke.holes.extend(before.holes);
            stroke.texels.extend(before.texels);
            self.stale.insert(path.to_owned());
            self.serial += 1;
        }
        self.end_stroke();
    }

    pub fn end_stroke(&mut self) {
        if self.stroke.is_empty() { return; }
        self.pushes += 1;
        self.undo.push(std::mem::take(&mut self.stroke));
        if self.undo.len() > 64 { self.undo.remove(0); }
        self.redo.clear();
    }

    pub fn step(&mut self, redo: bool) -> bool {
        self.end_stroke();
        let Some(group) = (if redo { self.redo.pop() } else { self.undo.pop() }) else { return false };
        let inverse = group.into_iter().map(|(path, data)| {
            let edits = self.edits.entry(path.clone()).or_default();
            let inverse = swap(edits, &data, None);
            self.stale.insert(path.clone());
            (path, inverse)
        }).collect();
        if redo { self.undo.push(inverse) } else { self.redo.push(inverse) }
        self.serial += 1;
        true
    }

    /// Once no stroke runs: put the edits into the tiles in memory and say which
    /// files changed.
    pub fn refresh(&mut self, streaming: &mut WorldStreaming, loaded: &mut LoadedArea,
        edit: &TerrainEdit) -> Vec<PathBuf> {
        if self.stroking() || self.stale.is_empty() { return Vec::new(); }
        let mut changed = Vec::new();
        for path in std::mem::take(&mut self.stale) {
            let Some(data) = self.edits.get(&path) else { continue };
            let patch = |area: &RawArea| patched(area, data);
            if let Some(tile) = streaming.loaded_tiles.values_mut().find(|t| t.path == path) {
                match patch(&tile.raw_area) {
                    Ok(area) => {
                        tile.cell_skies_zones = WorldStreaming::sky_cells(&area);
                        tile.raw_area = std::sync::Arc::new(area);
                    }
                    Err(error) => { self.message = error; continue; }
                }
            }
            if edit.source.as_deref() == Some(path.as_path()) && let Some(area) = loaded.tile.as_ref() {
                match patch(area) {
                    Ok(area) => loaded.tile = Some(area),
                    Err(error) => { self.message = error; continue; }
                }
            }
            changed.push(path);
        }
        changed
    }

    /// Apply the edits to composed tiles, and add edited tiles with no other change.
    pub fn add_to_tiles(&self, tiles: &mut Vec<(PathBuf, Vec<u8>, String)>, errors: &mut Vec<String>,
        original: &dyn Fn(&Path) -> Option<Vec<u8>>) {
        for (path, data) in &self.edits {
            if !tiles.iter().any(|t| &t.0 == path) {
                let Some(bytes) = original(path) else {
                    errors.push(format!("{}: tile no longer loaded, holes and masks not saved", path.display()));
                    continue;
                };
                tiles.push((path.clone(), bytes, String::new()));
            }
            let tile = tiles.iter_mut().find(|t| &t.0 == path).unwrap();
            match patch(&tile.1, data) {
                Ok(bytes) => {
                    tile.1 = bytes;
                    if !tile.2.is_empty() { tile.2.push_str(", "); }
                    tile.2.push_str("holes and masks");
                }
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
    }

    /// The same for a single tile being saved.
    pub fn apply(&self, source: &Path, bytes: Vec<u8>, summary: &mut String) -> Result<Vec<u8>, String> {
        let Some(data) = self.edits.get(source) else { return Ok(bytes) };
        summary.push_str(", holes and masks");
        patch(&bytes, data)
    }
}

fn patch(bytes: &[u8], data: &TerrainData) -> Result<Vec<u8>, String> {
    RawArea::from_bytes(bytes.to_vec())?.with_terrain_data(data)
}

/// Every tile that can be painted: the loaded ones of a zone, or the open one.
fn tiles<'a>(streaming: &'a WorldStreaming, loaded: &'a LoadedArea, edit: &'a TerrainEdit)
    -> Vec<(&'a Path, Vec2, &'a RawArea)> {
    if streaming.active_map.is_some() {
        streaming.loaded_tiles.iter().map(|(coords, tile): (&ZoneTileCoords, _)| {
            let centre = coords.world_center();
            (tile.path.as_path(), Vec2::new(centre[0], centre[2]), &*tile.raw_area)
        }).collect()
    } else {
        edit.source.as_deref().zip(loaded.tile.as_ref())
            .map(|(path, area)| (path, edit.origin, area)).into_iter().collect()
    }
}

/// The exact sample under the pipette, including subzones inside a single cell.
pub fn zone_at_point(streaming: &WorldStreaming, loaded: &LoadedArea, edit: &TerrainEdit, at: Vec2) -> Option<u32> {
    for (_, centre, area) in tiles(streaming, loaded, edit) {
        let local = (at - centre + Vec2::splat(256.0)) * 2.0;
        if local.min_element() < 0.0 || local.max_element() >= TEXELS as f32 { continue; }
        let (x, z) = (local.x as usize, local.y as usize);
        let cell = area.cells[cell_of_texel(z * TEXELS + x)].as_ref()?;
        return cell.zone_id_at(x % 64, z % 64).or_else(|| cell.zones().map(|ids| ids[0])).filter(|&id| id != 0);
    }
    None
}

/// Whether scattered objects are kept away from this world point. `areas` are
/// tiles with their centres.
pub fn blocked_in<'a>(areas: impl Iterator<Item = (Vec2, &'a RawArea)>, at: Vec2) -> bool {
    areas.into_iter().any(|(centre, area)| {
        let local = (at - centre + Vec2::splat(256.0)) * 2.0;
        (0.0..TEXELS as f32).contains(&local.x) && (0.0..TEXELS as f32).contains(&local.y)
            && texel_flag(area, local.y as usize * TEXELS + local.x as usize) & NO_CLUTTER != 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_keep_the_textures_painted_since_the_file_was_read() {
        use wildstar_formats::area::builder::AreaBuilder;
        let mut area = RawArea::from_bytes(AreaBuilder::flat(0.0, 0).build().unwrap()).unwrap();
        let slots = area.cells[5].as_mut().unwrap().blocks[1].as_mut().unwrap();
        slots[..4].copy_from_slice(&120u32.to_le_bytes());
        let texel = 5 * 64 + 3;
        let mut data = TerrainData::default();
        data.texels.insert(texel, (NO_CLUTTER, NO_CLUTTER));
        let new = patched(&area, &data).unwrap();
        assert_eq!(new.cells[5].as_ref().unwrap().layers().unwrap()[0], 120);
        assert_eq!(texel_flag(&new, texel) & NO_CLUTTER, NO_CLUTTER);
    }
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn a_stroke_over_a_hole_can_be_taken_back() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let path = PathBuf::from("T.4040.area");
        let target = Target { path: &path, centre: Vec2::splat(256.0), area: &area };
        let mut tool = DataTool::default();
        tool.stamp(&target, Vec2::new(40.0, 40.0), 5.0, false);
        tool.end_stroke();
        let cut = RawArea::from_bytes(patch(&area.original, &tool.edits[&path]).unwrap()).unwrap();
        assert!(vertex_hole(&cut, 20 * VERTICES + 20));
        assert!(!vertex_hole(&cut, 40 * VERTICES + 40));
        assert!(tool.step(false));
        let back = patch(&cut.original, &tool.edits[&path]).unwrap();
        assert_eq!(back, area.original);
    }

    #[test]
    fn zones_take_a_free_slot_and_leave_the_rest_of_the_cell() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let path = PathBuf::from("T.4040.area");
        let target = Target { path: &path, centre: Vec2::splat(256.0), area: &area };
        let mut tool = DataTool { kind: DataKind::Zone, zone: 77, ..Default::default() };
        tool.stamp(&target, Vec2::new(16.0, 16.0), 4.0, false);
        tool.end_stroke();
        let after = RawArea::from_bytes(patch(&area.original, &tool.edits[&path]).unwrap()).unwrap();
        let cell = after.cells[0].as_ref().unwrap();
        let ids = cell.zones().unwrap();
        let slot = (cell.zone_flag(32, 32).unwrap() & ZONE_SLOT) >> 3;
        assert_eq!(ids[slot as usize], 77);
        assert_eq!(cell.zone_flag(2, 2).unwrap_or(0) & ZONE_SLOT, 0);
    }
}
