//! Make the last sculpt stroke weaker or stronger after it was drawn. The undo
//! step keeps the ground from before the stroke; only the end result moves.
use bevy_egui::egui;
use wildstar_formats::zone::ZoneTileCoords;

use crate::clutter_paint::ClutterPaint;
use crate::history::{History, Kind};
use crate::patch::Patch;
use crate::streaming::WorldStreaming;
use crate::terrain_edit::{Step, TerrainEdit};
use crate::terrain_paint::TerrainPaint;

/// Seconds between two updates while the slider moves.
const EVERY: f32 = 0.06;

/// One tile of the stroke. `coords` is `None` for a single AREA.
struct Part {
    coords: Option<ZoneTileCoords>,
    origin: bevy::prelude::Vec2,
    before: Step,
    after: Vec<f32>,
}

/// The last stroke at full strength.
pub(crate) struct Session {
    /// Count of height steps when it was the last one.
    pushes: u64,
    parts: Vec<Part>,
}

/// The slider in the Terrain panel.
pub struct Slider {
    percent: f32,
    wanted: Option<f32>,
    pushes: u64,
    /// Why there is nothing to adjust.
    blocked: Option<&'static str>,
    last: Option<std::time::Instant>,
}

impl Default for Slider {
    fn default() -> Self {
        Self { percent: 100.0, wanted: None, pushes: 0, blocked: Some("Draw a stroke first."), last: None }
    }
}

impl Slider {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let slider = egui::Slider::new(&mut self.percent, 0.0..=200.0).suffix(" %").fixed_decimals(0)
            .text("Last stroke");
        let answer = ui.add_enabled(self.blocked.is_none(), slider)
            .on_hover_text("Make the stroke you just drew weaker or stronger. 100 % is as drawn.")
            .on_disabled_hover_text(self.blocked.unwrap_or_default());
        if answer.changed() { self.wanted = Some(self.percent); }
    }
}

/// Keep the slider in step with the history and do what it asks for.
pub fn run(state: &mut crate::ParaWorldState, history: &History, pushes: u64, held: bool,
    edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
    let slider = &mut state.adjust;
    if slider.pushes != pushes {
        *slider = Slider { pushes, ..Default::default() };
        streaming.cross.adjusted = None;
    }
    slider.blocked = if edit.stroking() { Some("The stroke is still running.") }
        else if !history.undone().is_empty() { Some("Not after Undo: redo first or draw a new stroke.") }
        else if history.done().last().is_none_or(|e| e.kinds != [Kind::Height]) {
            Some("The last step was not a terrain stroke.")
        }
        else if edit.options.follow_rules.is_some() { Some("Not while textures follow the shaping.") }
        else { None };
    if slider.blocked.is_some() {
        slider.wanted = None;
        return;
    }
    // While the mouse is down the ground follows a few times per second.
    if held && slider.last.is_some_and(|at| at.elapsed().as_secs_f32() < EVERY) { return; }
    let Some(percent) = slider.wanted.take() else { return };
    let result = streaming.adjust(percent / 100.0, pushes, edit, paint);
    slider.last = Some(std::time::Instant::now());
    if let Err(reason) = result {
        slider.percent = 100.0;
        state.status = reason.into();
    }
}

/// The stroke at `amount` of its strength, 1 as drawn.
fn blend(part: &Part, amount: f32) -> Vec<f32> {
    part.before.0.iter().zip(&part.after).map(|(&before, &after)| {
        // Untouched and fully kept points stay exact.
        if before == after || amount == 1.0 { after } else { before + (after - before) * amount }
    }).collect()
}

fn corner(part: &Part) -> crate::area_ops::Key {
    crate::area_ops::key(part.origin - bevy::prelude::Vec2::splat(256.0))
}

/// Cut back slopes that grew too steep, over all tiles at once.
fn limit(parts: &[Part], targets: &mut [Vec<f32>], degrees: f32) {
    let changed = parts.iter().flat_map(|part| {
        let (x, z) = corner(part);
        part.before.0.iter().zip(&part.after).enumerate().filter(|(_, (a, b))| a != b)
            .map(move |(i, _)| (x + (i % 257) as i32, z + (i / 257) as i32))
    });
    let points: Vec<_> = changed.collect();
    let Some((low, high)) = crate::area_ops::bounds(&points) else { return };
    let side = (high.0 - low.0).max(high.1 - low.1) as usize + 5;
    let mut patch = Patch::new((low.0 - 2, low.1 - 2), side);
    for (part, target) in parts.iter().zip(targets.iter()) {
        let mut found = Vec::new();
        patch.overlap(corner(part), 257, |here, i| found.push((here, i)));
        for (here, i) in found { patch.put(here, target[i], part.before.0[i], 0.0, 1.0); }
    }
    patch.settle(&Default::default(), 0, Some(degrees));
    for (part, target) in parts.iter().zip(targets) {
        patch.overlap(corner(part), 257, |here, i| {
            if patch.now[here] != patch.was[here] { target[i] = patch.now[here]; }
        });
    }
}

impl WorldStreaming {
    /// Note how the last stroke left the ground.
    fn adjust_session(&self, pushes: u64, edit: &mut TerrainEdit, paint: &TerrainPaint) -> Result<Session, &'static str> {
        const LAYERS: &str = "The last step changed the layers, not the ground.";
        let mut parts = Vec::new();
        if self.active_map.is_none() {
            let before = edit.last_step().cloned().ok_or("There is no stroke to adjust.")?;
            if !before.1.same_setup(&edit.layers) { return Err(LAYERS); }
            parts.push(Part { coords: None, origin: edit.origin, before, after: edit.snapshot().0 });
            return Ok(Session { pushes, parts });
        }
        for (coords, before) in self.last_heights() {
            if parts.iter().any(|p: &Part| p.coords == Some(coords)) {
                return Err("This step cannot be adjusted.");
            }
            let origin = crate::cross_tile::origin_of(coords);
            let (after, layers) = if self.bound_tile == Some(coords) && edit.is_ready() {
                edit.snapshot()
            } else {
                let mut space = self.workspace(coords, edit, paint).ok_or("A tile of the stroke is not loaded.")?;
                let now = space.edit.snapshot();
                edit.reclaim(&mut space.edit);
                now
            };
            if !before.1.same_setup(&layers) { return Err(LAYERS); }
            parts.push(Part { coords: Some(coords), origin, before, after });
        }
        if parts.is_empty() { return Err("There is no stroke to adjust."); }
        Ok(Session { pushes, parts })
    }

    /// Set the last stroke to `amount` of its strength on every tile it touched.
    pub fn adjust(&mut self, amount: f32, pushes: u64, edit: &mut TerrainEdit, paint: &mut TerrainPaint)
        -> Result<(), &'static str> {
        let session = match self.cross.adjusted.take().filter(|s| s.pushes == pushes) {
            Some(session) => session,
            None => self.adjust_session(pushes, edit, paint)?,
        };
        let loaded = session.parts.iter().all(|p| p.coords.is_none_or(|c| self.loaded_tiles.contains_key(&c)));
        if !loaded { return Err("A tile of the stroke is not loaded."); }
        let mut targets: Vec<Vec<f32>> = session.parts.iter().map(|p| blend(p, amount)).collect();
        if amount > 1.0 && let Some(degrees) = edit.stroke_slope {
            limit(&session.parts, &mut targets, degrees);
        }
        self.cross.serial += 1;
        self.cross.written = session.parts.iter().filter_map(|p| p.coords)
            .filter(|&c| Some(c) != self.bound_tile).collect();
        for (part, mut target) in session.parts.iter().zip(targets) {
            for height in &mut target { *height = crate::terrain_layers::quantize(*height); }
            let Some(coords) = part.coords.filter(|&c| self.bound_tile != Some(c) || !edit.is_ready()) else {
                edit.redo_stroke(&part.before, &target);
                continue;
            };
            let Some(mut space) = self.workspace(coords, edit, paint) else { continue };
            space.edit.redo_stroke(&part.before, &target);
            space.show_heights = true;
            if let Some(tile) = self.loaded_tiles.get_mut(&coords) {
                tile.cached_heights = space.edit.grid();
            }
            self.save_tile(coords, &space.edit, &mut space.paint, &ClutterPaint::default());
            edit.reclaim(&mut space.edit);
            space.done = true;
            self.cross.tiles.insert(coords, space);
        }
        self.cross.adjusted = Some(session);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use bevy::prelude::*;
    use super::*;
    use crate::cross_tile::{Dab, origin_of, tests::flat_tile};
    use crate::terrain_edit::BrushMode;

    pub(crate) fn zone() -> (WorldStreaming, TerrainEdit, ZoneTileCoords, ZoneTileCoords) {
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let mut streaming = WorldStreaming::default();
        for coords in [west, east] { streaming.loaded_tiles.insert(coords, flat_tile(coords)); }
        streaming.bound_tile = Some(west);
        streaming.active_map = Some(wildstar_formats::zone::MapDiscovery {
            name: String::new(), dir_path: Default::default(), tiles: Default::default(),
            min_z: 64, max_z: 64, min_x: 64, max_x: 65 });
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(std::path::Path::new("cross-test-64.area"),
            &flat_tile(west).cached_heights.unwrap(), origin_of(west));
        (streaming, edit, west, east)
    }

    fn raise(streaming: &mut WorldStreaming, edit: &mut TerrainEdit, paint: &mut TerrainPaint, at: Vec2, dabs: usize) {
        let dab = Dab::Height { at, radius: 30.0, power: 8.0, hardness: 0.3, falloff: 1.0, dt: 0.1,
            mode: BrushMode::Raise, shape: 0, tip: false };
        edit.begin_stroke(at);
        for _ in 0..dabs {
            edit.brush_ext(at, 30.0, 8.0, 0.3, 1.0, 0.1, BrushMode::Raise, 0, None, false);
            if streaming.active_map.is_some() { streaming.spread(dab, edit, paint); }
            streaming.settle(dab, edit, paint);
        }
        edit.end_stroke();
        streaming.finish_stroke(edit, paint);
    }

    #[test]
    fn a_stroke_over_two_tiles_changes_strength_without_a_seam() {
        let (mut streaming, mut edit, west, east) = zone();
        let mut paint = TerrainPaint::default();
        edit.options.shaping.max_slope = None;
        let border = origin_of(west) + Vec2::new(256.0, 0.0);
        raise(&mut streaming, &mut edit, &mut paint, border, 10);
        let row = |i: usize| i * 257;
        let other = |s: &WorldStreaming| s.loaded_tiles[&east].cached_heights.as_ref().unwrap().heights.clone();
        let (full, full_east) = (edit.snapshot().0, other(&streaming));
        let top = full[row(128) + 256];
        assert!(top > 4.0);
        for amount in [0.5, 1.7, 0.0, 1.0] {
            let pushes = streaming.history_counts().0;
            streaming.adjust(amount, pushes, &mut edit, &mut paint).unwrap();
            assert_eq!(streaming.history_counts().0, pushes, "no new undo step");
            let (now, now_east) = (edit.snapshot().0, other(&streaming));
            assert!((now[row(128) + 256] - top * amount).abs() <= 0.07, "{amount}: {}", now[row(128) + 256]);
            assert!((0..257).all(|z| now[row(z) + 256] == now_east[row(z)]), "seam at {amount}");
        }
        assert!(edit.snapshot().0 == full && other(&streaming) == full_east, "100 % is as drawn");
        // One undo takes the adjusted stroke back, one redo brings it back.
        let pushes = streaming.history_counts().0;
        streaming.adjust(0.5, pushes, &mut edit, &mut paint).unwrap();
        let half = other(&streaming);
        assert!(streaming.step_back(false, false, &mut edit, &mut paint));
        assert!(edit.snapshot().0.iter().chain(&other(&streaming)).all(|&h| h == 0.0));
        assert!(streaming.step_back(true, false, &mut edit, &mut paint));
        assert_eq!(other(&streaming), half);
    }

    #[test]
    fn a_stronger_stroke_keeps_the_slope_limit() {
        let (mut streaming, mut edit, west, _) = zone();
        streaming.active_map = None;
        let mut paint = TerrainPaint::default();
        edit.options.shaping.max_slope = Some(45.0);
        raise(&mut streaming, &mut edit, &mut paint, origin_of(west), 25);
        let pushes = edit.pushes;
        streaming.adjust(2.0, pushes, &mut edit, &mut paint).unwrap();
        let heights = edit.snapshot().0;
        let steepest = (0..256).map(|x| (heights[128 * 257 + x] - heights[128 * 257 + x + 1]).abs())
            .fold(0.0, f32::max);
        assert!(steepest > 1.5 && steepest <= 2.2, "{steepest} m over 2 m");
        assert!(edit.undo());
        assert!(edit.snapshot().0.iter().all(|&h| h == 0.0));
    }

    #[test]
    fn only_the_stroke_in_a_layer_changes() {
        let (mut streaming, mut edit, west, _) = zone();
        streaming.active_map = None;
        let mut paint = TerrainPaint::default();
        let at = origin_of(west);
        raise(&mut streaming, &mut edit, &mut paint, at, 5);
        let ground = edit.surface_height(at).unwrap();
        edit.change_layers(true, |stack, heights, _| stack.add_sculpt(heights));
        assert!(streaming.adjust(0.5, edit.pushes, &mut edit, &mut paint).is_err());
        raise(&mut streaming, &mut edit, &mut paint, at, 5);
        let rise = edit.surface_height(at).unwrap() - ground;
        let pushes = edit.pushes;
        streaming.adjust(0.5, pushes, &mut edit, &mut paint).unwrap();
        assert!((edit.surface_height(at).unwrap() - ground - rise * 0.5).abs() <= 0.07);
        edit.change_layers(true, |stack, _, _| stack.layers[0].visible = false);
        assert_eq!(edit.surface_height(at), Some(ground));
    }

    /// Needs the test map; also prints what one move of the slider costs.
    #[test]
    #[ignore]
    fn an_adjusted_stroke_is_what_gets_saved() {
        use wildstar_formats::area::{RawArea, tile_heights};
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStarDebug/Map/Test");
        let (mut streaming, mut edit, west, east) = zone();
        for (coords, name) in [(west, "Test.4040.area"), (east, "Test.4041.area")] {
            let path = folder.join(name);
            let area = RawArea::from_bytes(std::fs::read(&path).unwrap()).unwrap();
            let tile = streaming.loaded_tiles.get_mut(&coords).unwrap();
            tile.cached_heights = Some(tile_heights(&area));
            tile.raw_area = std::sync::Arc::new(area);
            tile.path = path;
        }
        let tile = &streaming.loaded_tiles[&west];
        edit.load_from_grid(&tile.path.clone(), tile.cached_heights.as_ref().unwrap(), origin_of(west));
        let original = streaming.loaded_tiles[&east].cached_heights.as_ref().unwrap().heights.clone();
        let mut paint = TerrainPaint::default();
        let masked = std::time::Instant::now();
        std::hint::black_box(streaming.surroundings(&edit, &edit));
        println!("ground for the curve mask: {:.1} ms", masked.elapsed().as_secs_f32() * 1000.0);
        raise(&mut streaming, &mut edit, &mut paint, origin_of(west) + Vec2::new(256.0, 0.0), 10);
        let pushes = streaming.history_counts().0;
        for amount in [0.5, 2.0, 0.0, 0.4] {
            let start = std::time::Instant::now();
            streaming.adjust(amount, pushes, &mut edit, &mut paint).unwrap();
            println!("{amount}: {:.1} ms", start.elapsed().as_secs_f32() * 1000.0);
            let (tiles, errors) = streaming.edited_tiles(&edit, &mut paint, &ClutterPaint::default());
            assert!(errors.is_empty(), "{errors:?}");
            let saved = |coords| {
                let path = &streaming.loaded_tiles[&coords].path;
                let (_, bytes, _) = tiles.iter().find(|t| &t.0 == path).unwrap();
                tile_heights(&RawArea::from_bytes(bytes.clone()).unwrap()).heights
            };
            let shown = &streaming.loaded_tiles[&east].cached_heights.as_ref().unwrap().heights;
            assert_eq!(&saved(east), shown, "east at {amount}");
            if amount == 0.0 { assert_eq!(shown, &original); } else { assert_ne!(shown, &original); }
        }
    }
}
