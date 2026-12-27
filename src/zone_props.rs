//! Props of the streamed zone view: one list over all loaded tiles, and which
//! records belong into which tile when saving.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use bevy::prelude::*;
use wildstar_formats::area::prop_write::{PropRecord, same_prop};
use wildstar_formats::area::{AreaProp, RawArea};
use wildstar_formats::zone::ZoneTileCoords;

use crate::streaming::WorldStreaming;

/// Record indices of a loaded tile start at a multiple of this.
pub const STRIDE: usize = 100_000;
/// Ids at or above this belong to records created in the editor.
pub const TEMPORARY_ID: u32 = 0xFFF0_0000;
/// Lowest counter for ids of new records; client files stay far below it.
/// Client ids stay below this counter (highest seen 18357); the top bit is never set.
const FIRST_NEW_COUNTER: u32 = 20_000;
/// Above the highest second id seen in client files (7.2 million).
const FIRST_NEW_SECOND_ID: u32 = 7_500_000;

/// First cell of a tile in map-wide 32 m cells.
pub fn cell_origin(coords: ZoneTileCoords) -> [i32; 2] {
    coords.world_origin().map(|v| (v / 32.0).round() as i32 + 1024)
}

fn tile_at(position: [f32; 3]) -> ZoneTileCoords {
    ZoneTileCoords::from_world_pos(position[0], position[2])
}

/// Give a tile's new records their real ids: home tile in the low 14 bits and a
/// counter above every id in `taken`. Parents and second ids follow.
pub fn assign_ids(records: &mut [PropRecord], origin: [i32; 2], taken: &HashSet<u32>) {
    let (x, z) = ((origin[0] / 16) as u32, (origin[1] / 16) as u32);
    let home = (z * 128 + x) & 0x3FFF;
    let mut counter = taken.iter().filter(|&&id| id < TEMPORARY_ID && id & 0x3FFF == home)
        .map(|id| (id >> 14) + 1).max().unwrap_or(0).max(FIRST_NEW_COUNTER);
    let mut temporary: Vec<u32> = records.iter().map(|r| r.prop.id())
        .filter(|&id| id >= TEMPORARY_ID).collect();
    temporary.sort_unstable();
    let mut real = HashMap::new();
    for id in temporary {
        let second = FIRST_NEW_SECOND_ID + home * 256 + (counter - FIRST_NEW_COUNTER);
        real.insert(id, (counter << 14 | home, second));
        counter += 1;
    }
    for record in records {
        let prop = &mut record.prop;
        if let Some(&(id, second)) = real.get(&prop.id()) {
            prop.raw_record[0..4].copy_from_slice(&id.to_le_bytes());
            prop.raw_record[92..96].copy_from_slice(&second.to_le_bytes());
        }
        if let Some(&(parent, _)) = real.get(&prop.parent_id()) {
            prop.raw_record[4..8].copy_from_slice(&parent.to_le_bytes());
        }
    }
}

/// The records every tile has to hold, for the tiles whose content differs from
/// what was loaded (and those in `saved`, which have a file of their own already).
/// `tiles` are the records as loaded, `zone` the edited list over all of them.
pub fn split(
    zone: &[AreaProp],
    removed: &BTreeSet<usize>,
    tiles: &HashMap<ZoneTileCoords, &[AreaProp]>,
    saved: &HashSet<ZoneTileCoords>,
    bounds: &dyn Fn(usize) -> Option<[f32; 4]>,
) -> BTreeMap<(i32, i32), (ZoneTileCoords, Vec<PropRecord>)> {
    let originals: HashMap<usize, (ZoneTileCoords, &AreaProp)> = tiles.iter()
        .flat_map(|(&coords, props)| props.iter().map(move |p| (p.index, (coords, p))))
        .collect();
    // New records carry temporary ids; their index says nothing about a tile.
    let source = |p: &AreaProp| originals.get(&p.index).filter(|_| p.id() < TEMPORARY_ID).copied();
    let live: Vec<&AreaProp> = zone.iter().filter(|p| !removed.contains(&p.index)).collect();
    // A group stays in one file: it follows its topmost parent.
    let by_key: HashMap<(Option<ZoneTileCoords>, u32), &AreaProp> = live.iter()
        .map(|&p| ((source(p).map(|s| s.0), p.id()), p)).collect();
    let root_of = |prop: &AreaProp| {
        let tile = source(prop).map(|s| s.0);
        let mut root = *by_key.get(&(tile, prop.id())).unwrap_or(&live[0]);
        for _ in 0..16 {
            let Some(&parent) = by_key.get(&(tile, root.parent_id()))
                .filter(|_| root.parent_id() != 0) else { break };
            root = parent;
        }
        (tile, root)
    };
    let changed = |p: &AreaProp| source(p).is_none_or(|(_, original)| !same_prop(original, p));
    let moved: HashSet<(Option<ZoneTileCoords>, u32)> = live.iter().filter(|p| changed(p))
        .map(|p| { let (tile, root) = root_of(p); (tile, root.id()) }).collect();

    let mut lists: HashMap<ZoneTileCoords, Vec<PropRecord>> =
        tiles.keys().map(|&c| (c, Vec::new())).collect();
    let mut differs: HashSet<ZoneTileCoords> = saved.clone();
    for &prop in &live {
        let (tile, root) = root_of(prop);
        let is_moved = moved.contains(&(tile, root.id()));
        let home = Some(tile_at(root.position_xyz)).filter(|c| is_moved && lists.contains_key(c));
        let Some(target) = home.or(tile) else { continue };
        if changed(prop) || Some(target) != tile {
            differs.insert(target);
            differs.extend(tile);
        }
        if let Some(list) = lists.get_mut(&target)
            && !list.iter().any(|r| r.prop.id() == prop.id())
        {
            let bounds = if changed(prop) { bounds(prop.index) } else { None };
            list.push(PropRecord { prop: prop.clone(), bounds });
        }
    }
    for (&index, &(coords, _)) in &originals {
        if removed.contains(&index) {
            differs.insert(coords);
        }
    }
    let taken: HashSet<u32> = originals.values().map(|(_, p)| p.id()).collect();
    lists.into_iter()
        .filter(|(coords, _)| differs.contains(coords))
        .map(|(coords, mut records)| {
            assign_ids(&mut records, cell_origin(coords), &taken);
            let [x, z] = cell_origin(coords);
            ((z, x), (coords, records))
        })
        .collect()
}

/// The prop index space of one streamed tile.
pub fn reindex(props: &mut [AreaProp], serial: usize) {
    for (n, prop) in props.iter_mut().enumerate() {
        prop.index = serial * STRIDE + n;
    }
}

/// Tile of an AREA file name such as `Eastern.3747.area` (z, x in hex).
pub fn tile_of_file(path: &std::path::Path) -> Option<ZoneTileCoords> {
    let code = path.file_stem()?.to_str()?.rsplit('.').next()?;
    let digit = |at: usize| u8::from_str_radix(code.get(at..at + 2)?, 16).ok()
        .map(|v| (f32::from(v) - 64.0) * 512.0 + 256.0);
    Some(ZoneTileCoords::from_world_pos(digit(2)?, digit(0)?))
}

/// The bytes of a standalone AREA with the edited props on top of `base`.
pub fn compose_single(area: &RawArea, base: Vec<u8>, props: &[AreaProp], removed: &BTreeSet<usize>,
    path: &std::path::Path, bounds: &dyn Fn(usize) -> Option<[f32; 4]>) -> Result<(Vec<u8>, bool), String> {
    let original = area.prop_placements()?;
    let coords = tile_of_file(path)
        .unwrap_or_else(|| tile_at(props.first().map_or([0.0; 3], |p| p.position_xyz)));
    let tiles: HashMap<ZoneTileCoords, &[AreaProp]> = [(coords, original.as_slice())].into();
    match split(props, removed, &tiles, &HashSet::new(), bounds).into_values().next() {
        None => Ok((base, false)),
        Some((_, records)) => {
            let bytes = RawArea::from_bytes(base)?.with_props(&records, cell_origin(coords))?;
            Ok((bytes, true))
        }
    }
}

/// An edited tile: source path, new bytes and what went into them.
pub type Tile = (PathBuf, Vec<u8>, String);

/// Put the edited props into the zone's tiles to save. Returns the tiles that got them.
pub fn add_to_tiles(streaming: &WorldStreaming, tiles: &mut Vec<Tile>, errors: &mut Vec<String>,
    removed: &BTreeSet<usize>, bounds: &dyn Fn(usize) -> Option<[f32; 4]>) -> Vec<ZoneTileCoords> {
    let loaded: HashMap<ZoneTileCoords, &[AreaProp]> = streaming.loaded_tiles.iter()
        .map(|(&coords, tile)| (coords, tile.props.as_slice())).collect();
    let changed = split(&streaming.zone_props, removed, &loaded, &streaming.prop_saved, bounds);
    if changed.is_empty() {
        return Vec::new();
    }
    // The tile under the mouse is listed even without edits.
    tiles.retain(|t| !t.2.starts_with("no changes"));
    let mut done = Vec::new();
    for (coords, records) in changed.into_values() {
        let Some(tile) = streaming.loaded_tiles.get(&coords) else { continue };
        let at = tiles.iter().position(|t| t.0 == tile.path);
        // A tile whose terrain could not be built keeps its error.
        if at.is_none() && streaming.edit_errors.contains_key(&coords) {
            continue;
        }
        let base = at.map_or_else(|| tile.raw_area.original.clone(), |n| tiles[n].1.clone());
        let count = records.len();
        let scenes = if crate::parat::linked(&tile.path).is_some() { Ok(()) }
            else { crate::godot_project::refuse(records.iter().map(|r| r.prop.model_path.as_deref())) };
        match scenes.and_then(|()| RawArea::from_bytes(base)).and_then(|area| area.with_props(&records, cell_origin(coords))) {
            Ok(bytes) => {
                let note = format!("{count} props");
                match at {
                    Some(n) => {
                        tiles[n].1 = bytes;
                        tiles[n].2 = format!("{}, {note}", tiles[n].2);
                    }
                    None => tiles.push((tile.path.clone(), bytes, note)),
                }
                done.push(coords);
            }
            Err(error) => {
                if let Some(n) = at {
                    tiles.remove(n);
                }
                errors.push(format!("{}: {error}", tile.path.display()));
            }
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop(index: usize, id: u32, at: [f32; 3]) -> AreaProp {
        let mut raw_record = [0; 104];
        raw_record[0..4].copy_from_slice(&id.to_le_bytes());
        AreaProp {
            index, model_path: Some("a.m3".into()), scale: 1.0, rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            position_xyz: at, tint: 0, name_offset: 0, raw_record, extra: Vec::new(),
        }
    }

    #[test]
    fn edits_end_up_in_the_tile_they_stand_on() {
        let first = ZoneTileCoords::from_world_pos(10.0, 10.0);
        let second = ZoneTileCoords::from_world_pos(600.0, 10.0);
        let a = [prop(0, 1, [10.0, 0.0, 10.0]), prop(1, 2, [20.0, 0.0, 10.0])];
        let b = [prop(STRIDE, 3, [600.0, 0.0, 10.0])];
        let tiles: HashMap<_, &[AreaProp]> = [(first, &a[..]), (second, &b[..])].into();
        let mut zone: Vec<AreaProp> = a.iter().chain(&b).cloned().collect();
        let none = (BTreeSet::new(), HashSet::new());
        assert!(split(&zone, &none.0, &tiles, &none.1, &|_| None).is_empty());

        // Move one over the border, place one, delete the one of the other tile.
        zone[0].position_xyz = [700.0, 0.0, 10.0];
        zone.push(prop(STRIDE + 1, TEMPORARY_ID + 1, [30.0, 0.0, 10.0]));
        let removed: BTreeSet<usize> = [STRIDE].into();
        let out = split(&zone, &removed, &tiles, &none.1, &|_| None);
        let of = |coords| out.values().find(|v| v.0 == coords).map(|v| &v.1).unwrap();
        let ids = |coords| {
            let mut ids: Vec<u32> = of(coords).iter().map(|r| r.prop.id()).collect();
            ids.sort();
            ids
        };
        assert_eq!(ids(second), [1]);
        let [x, z] = cell_origin(first);
        let home = (z as u32 / 16) * 128 + x as u32 / 16;
        assert_eq!(ids(first), [2, FIRST_NEW_COUNTER << 14 | home]);
    }

    /// `cargo test -p ParaWorldEditor real_zone_props -- --ignored`, with `WildStar/` present:
    /// place, move across a tile border and delete on two neighbouring Algoroc tiles.
    #[test]
    #[ignore]
    fn real_zone_props_are_written() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (cache, _) = wildstar_formats::archive::mount(&root.join("WildStar/Patch/ClientData")).unwrap();
        let load = |name: &str, serial: usize| {
            let path = cache.join("Map/Eastern").join(name);
            let area = RawArea::from_path(&path).unwrap();
            let mut props = area.prop_placements().unwrap();
            reindex(&mut props, serial);
            (tile_of_file(&path).unwrap(), area, props)
        };
        let (a, b) = (load("Eastern.3747.area", 1), load("Eastern.3748.area", 2));
        let tiles: HashMap<ZoneTileCoords, &[AreaProp]> = [(a.0, &a.2[..]), (b.0, &b.2[..])].into();
        let mut zone: Vec<AreaProp> = a.2.iter().chain(&b.2).cloned().collect();
        let (mut removed, saved) = (BTreeSet::new(), HashSet::new());
        assert!(split(&zone, &removed, &tiles, &saved, &|_| None).is_empty());

        // A free model moves to the middle of the neighbour, a copy of it is placed
        // here, and another record is deleted.
        let free = a.2.iter().position(|p| p.parent_id() == 0 && p.model_path.is_some()
            && a.2.iter().all(|c| c.parent_id() != p.id())).unwrap();
        let [x, z] = b.0.world_origin();
        zone[free].position_xyz = [x + 256.0, zone[free].position_xyz[1], z + 256.0];
        let mut placed = a.2[free].clone();
        placed.index = 3 * STRIDE;
        placed.raw_record[0..4].copy_from_slice(&(TEMPORARY_ID + 1).to_le_bytes());
        zone.push(placed);
        let gone = a.2.iter().position(|p| p.index != a.2[free].index && p.parent_id() == 0
            && a.2.iter().all(|c| c.parent_id() != p.id())).unwrap();
        removed.insert(a.2[gone].index);

        let out = split(&zone, &removed, &tiles, &saved, &|_| None);
        assert_eq!(out.len(), 2);
        for (coords, records) in out.into_values() {
            let area = if coords == a.0 { &a.1 } else { &b.1 };
            let bytes = area.with_props(&records, cell_origin(coords)).unwrap();
            let read = RawArea::from_bytes(bytes).unwrap().prop_placements().unwrap();
            let expected = if coords == a.0 { a.2.len() - 1 } else { b.2.len() + 1 };
            assert_eq!(read.len(), expected);
            println!("{}: {} props", coords.to_hex(), read.len());
        }
    }
}
