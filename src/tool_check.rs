//! All terrain tools one after another on a real tile, saved and read back.
//! The tile is only read. `cargo test --release -p ParaWorldEditor tool_check -- --ignored`
use std::collections::BTreeMap;
use std::sync::Arc;

use bevy::prelude::*;
use wildstar_formats::area::RawArea;
use wildstar_formats::area::data_write::TerrainData;

use crate::terrain_edit::{BrushMode, TerrainEdit};

#[test]
#[ignore]
fn holes_rain_foundation_heightmap_and_river_survive_saving() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../WildStarDebug/Map/Test/Test.4040.area");
    let area = RawArea::from_bytes(std::fs::read(&path).unwrap()).unwrap();
    let centre = Vec2::splat(256.0);
    let mut edit = TerrainEdit::default();
    edit.load(&path, &area, centre);
    assert!(edit.is_ready());
    let loaded = edit.grid().unwrap().heights.clone();

    // Foundation: a level pad.
    let at = centre + Vec2::new(-100.0, -100.0);
    let height = edit.surface_height(at).unwrap() + 6.0;
    edit.begin_stroke(at);
    assert!(edit.pad(at, 12.0, 8.0, height));
    edit.end_stroke();
    assert!((edit.surface_height(at).unwrap() - height).abs() < 0.3);

    // Rain washes the slope of the pad.
    let slope = at + Vec2::new(16.0, 0.0);
    edit.begin_stroke(slope);
    for _ in 0..30 {
        edit.brush_ext(slope, 20.0, 1.0, 0.5, 0.5, 0.033, BrushMode::Rain, 0, None, false);
    }
    edit.end_stroke();

    // Heightmap out and in again changes nothing visible.
    let file = std::env::temp_dir().join(format!("{}-tool-check.png", std::process::id()));
    let shaped = edit.grid().unwrap().heights.clone();
    crate::heightmap::export(&file, &shaped, -1100.0, -800.0).unwrap();
    let back = crate::heightmap::import(&file, -1100.0, -800.0).unwrap();
    std::fs::remove_file(&file).unwrap();
    assert!(shaped.iter().zip(&back).all(|(a, b)| (a - b).abs() < 0.01), "heights within -1100..-800");

    // Undo leads back to the tile as loaded.
    let mut undone = 0;
    while edit.undo() { undone += 1; }
    assert!(undone >= 2);
    assert_eq!(edit.grid().unwrap().heights, loaded);
    while edit.redo() {}

    // Save the heights, then holes on top, then a river.
    let bytes = area.with_height_changes(&edit.changes()).unwrap();
    let mut data = TerrainData::default();
    let hole = 200 * 257 + 200;
    data.holes.insert(hole, true);
    let bytes = RawArea::from_bytes(bytes).unwrap().with_terrain_data(&data).unwrap();
    let saved = RawArea::from_bytes(bytes).unwrap();
    assert!(saved.cells[12 * 16 + 12].as_ref().unwrap().hole_vertex(8, 8));
    assert_eq!(saved.prop_count(), area.prop_count());

    let ground = edit.surface_height(centre + Vec2::new(100.0, 100.0)).unwrap();
    let samples: Vec<[f32; 3]> = (0..60).map(|i| {
        let x = 300.0 + i as f32 * 2.0;
        [x, ground + 1.0, 356.0]
    }).collect();
    let mut water = crate::water_tool::WaterTool::default();
    let wet = water.add_river(&path, &saved, &[], Arc::new(samples), Arc::new(vec![6.0; 60])).unwrap().expect("river cells");
    let mut tiles: Vec<(std::path::PathBuf, Vec<u8>, String)> = vec![(path.clone(), saved.original.clone(), String::new())];
    let mut errors = Vec::new();
    water.add_to_tiles(&mut tiles, &mut errors);
    assert!(errors.is_empty(), "{errors:?}");
    let done = RawArea::from_bytes(tiles.remove(0).1).unwrap();
    assert!(done.cells[12 * 16 + 12].as_ref().unwrap().hole_vertex(8, 8), "water keeps holes");
    let wet_cells: BTreeMap<usize, usize> = (0..256)
        .filter_map(|i| wet.cells[i].as_ref().map(|c| (i, c.water_chunks().len())))
        .filter(|&(_, n)| n > 0).collect();
    assert!(!wet_cells.is_empty());
    for (&i, &n) in &wet_cells {
        assert_eq!(done.cells[i].as_ref().unwrap().water_chunks().len(), n);
    }
}

/// How long one frame of a stroke takes: `-- --ignored --nocapture brush_and_mesh_timing`
#[test]
#[ignore]
fn brush_and_mesh_timing() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../WildStarDebug/Map/Test/Test.4040.area");
    let area = RawArea::from_bytes(std::fs::read(&path).unwrap()).unwrap();
    let mut edit = TerrainEdit::default();
    edit.load(&path, &area, Vec2::splat(256.0));
    for radius in [20.0, 100.0, 300.0] {
        for (name, mode) in [("raise", BrushMode::Raise), ("smooth", BrushMode::Smooth),
            ("erode", BrushMode::Erode), ("rain", BrushMode::Rain)] {
            edit.begin_stroke(Vec2::splat(256.0));
            let start = std::time::Instant::now();
            for _ in 0..10 {
                edit.brush_ext(Vec2::splat(256.0), radius, 1.0, 0.5, 0.5, 0.033, mode, 0, None, false);
            }
            println!("{name} r={radius}: {:.2} ms", start.elapsed().as_secs_f64() * 100.0);
            edit.end_stroke();
        }
    }
    let grid = edit.grid().unwrap();
    let start = std::time::Instant::now();
    for _ in 0..10 {
        crate::terrain::terrain_mesh_from_grid(&area, 5, 0, &grid).unwrap();
    }
    println!("mesh: {:.2} ms", start.elapsed().as_secs_f64() * 100.0);
}
