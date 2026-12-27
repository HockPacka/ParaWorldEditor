//! Numbers about the ground of whole maps, for finding pieces worth keeping
//! (`tools/resource_parts.py`). Reads the game files, writes only to its output folder.
//!
//! `area_survey <client root> <output folder> [map]...`: per map `<map>.cells`, 40 little endian
//! f32 for every 32 m cell (`COLUMNS`), and `<map>.props`, one tab separated line per object.
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use wildstar_formats::area::{RawArea, tile_heights};
use wildstar_formats::assets::{AssetIndex, AssetRoots};
use wildstar_formats::zone::{MapDiscovery, ZoneTileCoords};

/// x and z in cells from the world origin, zone, sky, share steeper than 40 degrees, mean slope,
/// shares of water, road and holes, mean colour, four textures, their shares, 4 x 4 heights
/// every 8 m, height of the water, lowest and highest ground, objects.
const COLUMNS: usize = 40;

type Prop = (u32, String);

fn read(coords: ZoneTileCoords, path: &Path) -> Result<(Vec<f32>, Vec<Prop>), String> {
    let area = RawArea::from_bytes(wildstar_formats::archive::read_for_index(path)?)?;
    let [left, top] = coords.world_origin();
    let grid = tile_heights(&area);
    let mut out = Vec::with_capacity(256 * COLUMNS);
    for cell in area.cells.iter().flatten() {
        let Some(first) = cell.height(0, 0) else { continue };
        let h = |x: usize, z: usize| cell.height(x, z).unwrap_or(first);
        let (cx, cz) = (cell.index % 16, cell.index / 16);
        let mut row = [0f32; COLUMNS];
        row[0] = (left / 32.0).round() + cx as f32;
        row[1] = (top / 32.0).round() + cz as f32;
        row[2] = cell.zone_summary().and_then(|z| z.dominant_id).unwrap_or(0) as f32;
        if let (Some(ids), Some(weights)) = (cell.sky_ids(), cell.sky_weights()) {
            row[3] = (0..4).max_by_key(|&i| weights[0][i]).map_or(0, |i| ids[0][i]) as f32;
        }
        let bodies = cell.water_bodies();
        let level = bodies.iter().flat_map(|b| &b.vertices).map(|v| v.position[1]).fold(f32::MIN, f32::max);
        let wet = |x: usize, z: usize| {
            let (wx, wz) = (left + cx as f32 * 32.0 + x as f32 * 2.0, top + cz as f32 * 32.0 + z as f32 * 2.0);
            bodies.iter().any(|b| b.min[0] <= wx && wx <= b.max[0] && b.min[2] <= wz && wz <= b.max[2] && b.max[1] > h(x, z))
        };
        let (mut steep, mut slope, mut water, mut holes) = (0f32, 0f32, 0f32, 0f32);
        for z in 0..16 { for x in 0..16 {
            let rise = ((h(x + 1, z) - h(x, z)) / 2.0).hypot((h(x, z + 1) - h(x, z)) / 2.0).atan().to_degrees();
            slope += rise;
            if rise > 40.0 { steep += 1.0; }
            if wet(x, z) { water += 1.0; }
            if cell.hole_vertex(x, z) { holes += 1.0; }
        } }
        row[4] = steep / 256.0;
        row[5] = slope / 256.0;
        row[6] = water / 256.0;
        row[7] = cell.block(16).map_or(0.0, |f| f.iter().filter(|b| **b & 1 != 0).count() as f32 / 4096.0);
        row[8] = holes / 256.0;
        let ids = cell.layers().unwrap_or_default();
        let (mut colors, mut shares, mut seen) = ([0f32; 3], [0f32; 4], 0f32);
        for z in (4..64).step_by(8) { for x in (4..64).step_by(8) {
            if let Some(c) = cell.terrain_color(x, z) { for i in 0..3 { colors[i] += f32::from(c[i]); } }
            if let Some(w) = cell.gpu_weights(x, z) { for i in 0..4 { shares[i] += w[i]; } }
            seen += 1.0;
        } }
        for i in 0..3 { row[9 + i] = colors[i] / seen; }
        let whole = shares.iter().sum::<f32>().max(1e-6);
        for i in 0..4 { row[12 + i] = ids[i] as f32; row[16 + i] = shares[i] / whole; }
        let (mut low, mut high) = (f32::MAX, f32::MIN);
        for z in 0..17 { for x in 0..17 { low = low.min(h(x, z)); high = high.max(h(x, z)); } }
        for z in 0..4 { for x in 0..4 { row[20 + z * 4 + x] = h(x * 4, z * 4); } }
        (row[36], row[37], row[38]) = (if bodies.is_empty() { 0.0 } else { level }, low, high);
        out.extend(row);
    }
    let mut props = Vec::new();
    for p in area.prop_placements()? {
        let id = p.id();
        let Some(model) = p.model_path else { continue };
        let [x, y, z] = p.position_xyz;
        let (gx, gz) = ((x - left) / 2.0, (z - top) / 2.0);
        // The copy in the tile it stands on knows the ground below it.
        if !(0.0..256.0).contains(&gx) || !(0.0..256.0).contains(&gz) { continue; }
        let at = |x: usize, z: usize| grid.present[z * 257 + x].then_some(grid.heights[z * 257 + x]);
        let (ix, iz, fx, fz) = (gx as usize, gz as usize, gx.fract(), gz.fract());
        let ground = (|| Some((at(ix, iz)? * (1.0 - fx) + at(ix + 1, iz)? * fx) * (1.0 - fz) + (at(ix, iz + 1)? * (1.0 - fx) + at(ix + 1, iz + 1)? * fx) * fz))();
        let q = p.rotation_xyzw;
        let mut line = String::new();
        let _ = write!(line, "{id}\t{}\t{x}\t{y}\t{z}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", model.replace(['\t', '\n'], " "), q[0], q[1], q[2], q[3], p.scale,
            ground.map_or("nan".into(), |g| g.to_string()), p.tint);
        props.push((id, line));
    }
    Ok((out, props))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [client, out, maps @ ..] = args.as_slice() else {
        eprintln!("usage: area_survey <client root> <output folder> [map]...");
        std::process::exit(2);
    };
    let index = AssetIndex::build(AssetRoots::discover(Path::new(client)).expect("client"));
    for warning in &index.warnings { eprintln!("{warning}"); }
    let root = index.roots.as_ref().unwrap().client_data.join("Map");
    std::fs::create_dir_all(out).expect("output folder");
    let mut names = MapDiscovery::list_maps(&root);
    if !maps.is_empty() { names.retain(|n| maps.iter().any(|m| m.eq_ignore_ascii_case(n))); }
    for name in names {
        let Ok(mut map) = MapDiscovery::scan_dir(&root.join(&name)) else { continue };
        map.tiles.retain(|_, p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| !s.to_lowercase().contains("_low")));
        if maps.is_empty() { println!("{name}\t{}", map.tiles.len()); continue; }
        let tiles: Vec<_> = map.tiles.iter().collect();
        let (next, found) = (AtomicUsize::new(0), Mutex::new((Vec::<f32>::new(), HashMap::<ZoneTileCoords, Vec<Prop>>::new(), 0usize)));
        std::thread::scope(|scope| for _ in 0..8 { scope.spawn(|| while let Some((coords, path)) = tiles.get(next.fetch_add(1, Ordering::Relaxed)) {
            match read(**coords, path) {
                Ok((cells, props)) => { let mut f = found.lock().unwrap(); f.0.extend(cells); f.1.insert(**coords, props); }
                Err(_) => found.lock().unwrap().2 += 1,
            }
        }); });
        let (cells, props, failed) = found.into_inner().unwrap();
        let bytes: Vec<u8> = cells.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(Path::new(out).join(format!("{name}.cells")), bytes).expect("write");
        let mut order: Vec<_> = props.into_iter().collect();
        order.sort_by_key(|p| p.0);
        let mut seen = HashSet::new();
        let text: String = order.into_iter().flat_map(|p| p.1).filter(|p| seen.insert(p.0)).map(|p| p.1 + "\n").collect();
        std::fs::write(Path::new(out).join(format!("{name}.props")), text).expect("write");
        println!("{name}\t{} tiles\t{} cells\t{} objects\t{failed} unreadable", tiles.len(), cells.len() / COLUMNS, seen.len());
    }
}
