//! Named places to teleport to, worked out from the zones painted on the open map.
use std::collections::{BTreeMap, HashMap};

use bevy::prelude::Vec2;

use crate::streaming::WorldStreaming;

/// More places than this are not listed.
const MAX_PLACES: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub zone: u32,
    pub name: String,
    pub cells: usize,
    /// World position a little above the ground, in a 32 m cell of the zone.
    pub at: [f32; 3],
}

/// Every zone that has cells on the loaded tiles, with a spot inside it.
pub fn destinations(streaming: &WorldStreaming, names: &HashMap<u32, String>) -> Vec<Destination> {
    // Zone to (world x, ground, world z) of each of its cells.
    let mut found: BTreeMap<u32, Vec<[f32; 3]>> = BTreeMap::new();
    for (coords, tile) in &streaming.loaded_tiles {
        let centre = coords.world_center();
        for (index, cell) in tile.raw_area.cells.iter().enumerate() {
            let Some(cell) = cell.as_ref() else { continue };
            let Some(zones) = cell.zones() else { continue };
            let x = centre[0] - 256.0 + (index % 16) as f32 * 32.0 + 16.0;
            let z = centre[2] - 256.0 + (index / 16) as f32 * 32.0 + 16.0;
            let ground = cell.height(8, 8).unwrap_or(0.0);
            let mut seen = [0u32; 4];
            for (slot, &zone) in zones.iter().enumerate() {
                if zone != 0 && !seen[..slot].contains(&zone) {
                    seen[slot] = zone;
                    found.entry(zone).or_default().push([x, ground, z]);
                }
            }
        }
    }
    let mut list: Vec<Destination> = found.into_iter().map(|(zone, cells)| {
        // The cell nearest to the middle of the zone, so the spot is inside it.
        let n = cells.len() as f32;
        let middle = cells.iter().fold(Vec2::ZERO, |sum, c| sum + Vec2::new(c[0], c[2])) / n;
        let best = cells.iter().copied()
            .min_by(|a, b| Vec2::new(a[0], a[2]).distance(middle).total_cmp(&Vec2::new(b[0], b[2]).distance(middle)))
            .unwrap_or_default();
        Destination {
            zone,
            name: names.get(&zone).cloned().unwrap_or_else(|| format!("Zone {zone}")),
            cells: cells.len(),
            at: [best[0], best[1] + 1.5, best[2]],
        }
    }).collect();
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.zone.cmp(&b.zone)));
    list.truncate(MAX_PLACES);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cross_tile::tests::flat_tile;
    use std::sync::Arc;
    use wildstar_formats::zone::ZoneTileCoords;

    #[test]
    fn a_zone_is_found_with_a_spot_inside_its_cells() {
        let coords = ZoneTileCoords::new(64, 64);
        let mut tile = flat_tile(coords);
        let mut area = (*tile.raw_area).clone();
        // Zone 6031 on four cells of the first row, columns 6 to 9.
        for index in 6..10 {
            let mut blocks = vec![None; 29];
            blocks[0] = Some(vec![0u8; 19 * 19 * 2]);
            blocks[28] = Some([6031u32, 0, 0, 0].iter().flat_map(|id| id.to_le_bytes()).collect());
            area.cells[index] = Some(wildstar_formats::area::AreaCell { index, flags: 0, blocks, subchunks: Vec::new() });
        }
        tile.raw_area = Arc::new(area);
        let mut streaming = WorldStreaming::default();
        streaming.loaded_tiles.insert(coords, tile);
        let names = HashMap::from([(6031u32, "Genesis Testwiese".to_string())]);
        let list = destinations(&streaming, &names);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Genesis Testwiese");
        assert_eq!(list[0].cells, 4);
        let centre = coords.world_center();
        let [x, y, z] = list[0].at;
        assert!((x - centre[0]).abs() <= 256.0 && (z - (centre[2] - 256.0 + 16.0)).abs() < 0.01, "{x} {z}");
        assert!((y - (-2048.0 + 1.5)).abs() < 0.01, "{y}");
    }

    #[test]
    #[ignore]
    fn print_zones_of_a_real_area() {
        let path = std::env::var("ZONE_AREA").unwrap();
        let area = wildstar_formats::area::RawArea::from_path(std::path::Path::new(&path)).unwrap();
        let mut seen: std::collections::BTreeMap<u32, (usize, usize)> = Default::default();
        for (i, c) in area.cells.iter().enumerate() {
            if let Some(z) = c.as_ref().and_then(|c| c.zones()) {
                for id in z { let e = seen.entry(id).or_insert((0, i)); e.0 += 1; }
            }
        }
        println!("ZONES {seen:?}");
    }

    #[test]
    #[ignore]
    fn print_layers_of_a_real_area() {
        let path = std::env::var("ZONE_AREA").unwrap();
        let area = wildstar_formats::area::RawArea::from_path(std::path::Path::new(&path)).unwrap();
        let mut seen: std::collections::BTreeMap<Vec<u32>, usize> = Default::default();
        for c in area.cells.iter().flatten() {
            *seen.entry(c.layers().map(|l| l.to_vec()).unwrap_or_default()).or_default() += 1;
        }
        println!("LAYERS {seen:?}");
        let c = area.cells[140].as_ref().unwrap();
        println!("CELL140 layers {:?}", c.layers());
        for k in [2usize, 3] {
            let b = c.block(k).unwrap();
            let mut hist: std::collections::BTreeMap<u16, usize> = Default::default();
            for w in b.chunks(2) { *hist.entry(u16::from_le_bytes([w[0], w[1]])).or_default() += 1; }
            let mut top: Vec<_> = hist.into_iter().collect();
            top.sort_by_key(|t| std::cmp::Reverse(t.1));
            println!("HIST{k} {:?}", &top[..top.len().min(6)]);
        }
        for (i, b) in c.blocks.iter().enumerate() {
            if let Some(b) = b { println!("BLOCK {i} len {} nonzero {}", b.len(), b.iter().filter(|&&v| v != 0).count()); }
        }
    }
}
