//! Brushes that reach over tile borders in the zone view. One tile stays bound
//! to the editor during a stroke; every other tile the brush touches gets a
//! working copy of its own that receives the same dabs and is written back
//! when the button is let go. Undo steps of all tiles are kept here as one
//! history, so they also survive switching tiles.
use bevy::prelude::*;
use wildstar_formats::zone::ZoneTileCoords;

use crate::clutter_paint::ClutterPaint;
use crate::streaming::WorldStreaming;
use crate::terrain_edit::{StampShape, BrushMode, Step, TerrainEdit};
use crate::terrain_paint::{Snapshot, TerrainPaint};

const HALF: f32 = 256.0;
const SIDE: usize = 257;
const HEIGHT_DEPTH: usize = 100;
/// Paint snapshots are large.
const PAINT_DEPTH: usize = 32;

/// What the brush did in one frame.
#[derive(Clone, Copy)]
pub enum Dab {
    /// Only start the stroke on the tiles in reach.
    Open { at: Vec2, radius: f32 },
    Height { at: Vec2, radius: f32, power: f32, hardness: f32, falloff: f32, dt: f32,
        mode: BrushMode, shape: usize, tip: bool },
    Stamp { at: Vec2, radius: f32, rise: f32, hardness: f32, falloff: f32, shape: usize, tip: bool },
    Paint { at: Vec2, id: u32, radius: f32, power: f32, hardness: f32, falloff: f32, dt: f32,
        shape: usize, tip: bool },
    Pad { at: Vec2, radius: f32, skirt: f32, height: f32 },
    Color { at: Vec2, radius: f32, power: f32, hardness: f32, falloff: f32, dt: f32,
        shape: usize, tip: bool },
}

impl Dab {
    fn reach(&self) -> (Vec2, f32) {
        match *self {
            Dab::Height { at, radius, .. } | Dab::Stamp { at, radius, .. }
            | Dab::Paint { at, radius, .. } | Dab::Color { at, radius, .. }
            | Dab::Open { at, radius } => (at, radius),
            Dab::Pad { at, radius, skirt, .. } => (at, radius + skirt),
        }
    }
}

/// Give the paint stroke on a neighbouring tile the masks of the brush.
fn mask_neighbour(space: &mut Workspace, main: &TerrainEdit) {
    if space.paint.mask.is_some() { return; }
    let masks = &main.options.masks;
    let Some(grid) = space.edit.grid() else { return };
    let Some(mut mask) = masks.grid(&grid.heights, space.edit.origin) else { return };
    masks.with_texture(&mut mask, space.edit.origin, &|id, at| space.paint.coverage(id, at));
    space.paint.mask = Some(std::sync::Arc::new(mask));
}

/// Does a brush at `at` reach the tile centred on `origin`?
pub fn reaches(origin: Vec2, at: Vec2, radius: f32) -> bool {
    (at - origin).abs().cmple(Vec2::splat(HALF + radius)).all()
}

/// The working copy of one neighbouring tile.
#[derive(Default)]
pub struct Workspace {
    pub edit: TerrainEdit,
    pub paint: TerrainPaint,
    /// Changed since the tile was last drawn.
    pub show_heights: bool,
    pub show_paint: bool,
    /// Written back; dropped once drawn.
    pub done: bool,
}

/// One tile's part of an undo step.
struct TileStep {
    coords: ZoneTileCoords,
    heights: Option<Step>,
    paint: Option<Snapshot>,
}

#[derive(Default)]
struct History {
    undo: Vec<Vec<TileStep>>,
    redo: Vec<Vec<TileStep>>,
    pushes: u64,
}

impl History {
    fn push(&mut self, group: Vec<TileStep>, depth: usize) {
        if group.is_empty() { return; }
        self.pushes += 1;
        self.undo.push(group);
        if self.undo.len() > depth { self.undo.remove(0); }
        self.redo.clear();
    }
}

#[derive(Default)]
pub struct CrossStroke {
    pub tiles: std::collections::HashMap<ZoneTileCoords, Workspace>,
    height: History,
    paint: History,
    /// Rounding rest of the brushes that run on a passing window.
    rest: std::collections::HashMap<(i32, i32), f32>,
    /// Counts write-backs; `written` are the tiles of the last one.
    pub serial: u64,
    pub written: Vec<ZoneTileCoords>,
}

pub(crate) fn origin_of(coords: ZoneTileCoords) -> Vec2 {
    let centre = coords.world_center();
    Vec2::new(centre[0], centre[2])
}

impl WorldStreaming {
    /// A working copy of a loaded tile, taking over its layers from `main`.
    fn workspace(&self, coords: ZoneTileCoords, main: &mut TerrainEdit, painter: &TerrainPaint) -> Option<Workspace> {
        let tile = self.loaded_tiles.get(&coords)?;
        let grid = tile.cached_heights.as_ref()?;
        let mut space = Workspace::default();
        main.lend(&mut space.edit, &tile.path, grid, origin_of(coords));
        if let Some(weights) = tile.splat_weights.as_deref()
            && space.paint.load(&tile.raw_area, weights, origin_of(coords)).is_ok() {
            space.paint.load_weight_overlay(tile.splat_weight_overlay.clone());
            if let Some(tint) = tile.splat_tint.as_deref() {
                let _ = space.paint.load_colors(tint, &tile.raw_area);
            }
        }
        space.paint.mode = painter.mode;
        space.paint.coverage_limit = painter.coverage_limit;
        space.paint.color = painter.color;
        space.paint.color_mode = painter.color_mode;
        Some(space)
    }

    /// Give the frame's dab to every other tile it reaches, then close the
    /// height seams between all touched tiles.
    pub fn spread(&mut self, dab: Dab, edit: &mut TerrainEdit, paint: &TerrainPaint) {
        let Some(bound) = self.bound_tile else { return };
        let (at, radius) = dab.reach();
        let wanted: Vec<ZoneTileCoords> = self.loaded_tiles.keys().copied()
            .filter(|&c| c != bound && reaches(origin_of(c), at, radius)).collect();
        for coords in wanted {
            let mut space = match self.cross.tiles.remove(&coords) {
                Some(space) if !space.done => space,
                _ => match self.workspace(coords, edit, paint) {
                    Some(space) => space,
                    None => continue,
                },
            };
            match dab {
                Dab::Open { .. } => {
                    space.edit.follow_stroke(edit);
                    space.edit.mask_texture(&|id, at| space.paint.coverage(id, at));
                }
                Dab::Height { at, radius, power, hardness, falloff, dt, mode, shape, tip } => {
                    space.edit.follow_stroke(edit);
                    space.edit.options.smudge = edit.options.smudge;
                    space.edit.mask_texture(&|id, at| space.paint.coverage(id, at));
                    space.show_heights |= space.edit.brush_ext(at, radius, power, hardness, falloff, dt,
                        mode, shape, None, tip);
                }
                Dab::Stamp { radius, rise, hardness, falloff, shape, tip, .. } => {
                    space.edit.follow_stroke(edit);
                    space.show_heights |= space.edit.stamp_drag(radius, rise, hardness, falloff, shape, None, tip);
                }
                Dab::Pad { at, radius, skirt, height } => {
                    space.edit.begin_stroke(at);
                    space.show_heights |= space.edit.pad(at, radius, skirt, height);
                }
                Dab::Paint { at, id, radius, power, hardness, falloff, dt, shape, tip } => {
                    space.paint.begin();
                    mask_neighbour(&mut space, edit);
                    space.show_paint |= space.paint.brush_ext(at, id, radius, power, hardness, falloff, dt,
                        None, shape, tip);
                }
                Dab::Color { at, radius, power, hardness, falloff, dt, shape, tip } => {
                    space.paint.begin();
                    mask_neighbour(&mut space, edit);
                    space.show_paint |= space.paint.color_brush_ext(at, radius, power, hardness, falloff, dt,
                        None, shape, tip);
                }
            }
            self.cross.tiles.insert(coords, space);
        }
        if matches!(dab, Dab::Height { .. } | Dab::Stamp { .. } | Dab::Pad { .. }) {
            self.close_seams(edit, at, radius);
        }
        // Rays and clutter must see the new ground while the stroke runs.
        for (coords, space) in &self.cross.tiles {
            if space.show_heights && !space.done
                && let Some(tile) = self.loaded_tiles.get_mut(coords) {
                tile.cached_heights = space.edit.grid();
            }
        }
    }

    /// Neighbouring tiles store their border vertices twice; smoothing or
    /// erosion can pull them apart. The bound tile, then the lower
    /// coordinates, give the height.
    fn close_seams(&mut self, edit: &mut TerrainEdit, at: Vec2, radius: f32) {
        let Some(bound) = self.bound_tile else { return };
        let mut spaces: Vec<(ZoneTileCoords, Workspace)> = self.cross.tiles.drain().collect();
        spaces.sort_by_key(|(c, _)| (c.z, c.x));
        let bound_origin = origin_of(bound);
        for i in 0..spaces.len() {
            let (before, rest) = spaces.split_at_mut(i);
            let (_, space) = &mut rest[0];
            if space.done { continue; }
            space.show_heights |= space.edit.take_border(edit, bound_origin, at, radius);
            for (other, source) in before.iter() {
                if !source.done {
                    space.show_heights |= space.edit.take_border(&source.edit, origin_of(*other), at, radius);
                }
            }
        }
        self.cross.tiles.extend(spaces);
    }

    /// Run `work` on every loaded tile that the range touches, the bound one
    /// first. It says whether it changed heights and painting.
    pub fn for_tiles(&mut self, (low, high): (Vec2, Vec2), edit: &mut TerrainEdit, paint: &mut TerrainPaint,
        work: &mut dyn FnMut(&mut TerrainEdit, &mut TerrainPaint) -> (bool, bool)) {
        work(edit, paint);
        let Some(bound) = self.bound_tile else { return };
        let touches = |c: ZoneTileCoords| {
            let centre = origin_of(c);
            (centre - Vec2::splat(HALF)).cmple(high).all() && (centre + Vec2::splat(HALF)).cmpge(low).all()
        };
        let wanted: Vec<ZoneTileCoords> = self.loaded_tiles.keys().copied()
            .filter(|&c| c != bound && touches(c)).collect();
        for coords in wanted {
            let (mut space, stored) = match self.cross.tiles.remove(&coords) {
                Some(space) if !space.done => (space, true),
                old => match self.workspace(coords, edit, paint) {
                    Some(space) => (space, false),
                    None => {
                        if let Some(old) = old { self.cross.tiles.insert(coords, old); }
                        continue;
                    }
                },
            };
            let (heights, painted) = work(&mut space.edit, &mut space.paint);
            space.show_heights |= heights;
            space.show_paint |= painted;
            if heights && let Some(tile) = self.loaded_tiles.get_mut(&coords) {
                tile.cached_heights = space.edit.grid();
            }
            if stored || heights || painted {
                self.cross.tiles.insert(coords, space);
            } else {
                // Only read: hand the layers back.
                edit.reclaim(&mut space.edit);
            }
        }
    }

    /// Cut back what a dab pushed out too steeply. This looks at neighbouring
    /// points, so it runs once over all touched tiles together, never per tile:
    /// tiles computed on their own disagree along their border.
    pub fn settle(&mut self, dab: Dab, edit: &mut TerrainEdit, paint: &mut TerrainPaint) {
        // The rules every brush obeys: the Combine direction and the steepest slope.
        let shaping = edit.options.shaping;
        let (slopes, direction) = match dab {
            Dab::Height { mode, power, .. } => {
                use BrushMode::*;
                // Raise combines its shape itself.
                let direction = if mode == Raise || edit.options.shift_smooth { 0 }
                    else { shaping.mode.direction() * if power < 0.0 { -1 } else { 1 } };
                (matches!(mode, Raise | Noise | Sharpen | Pinch | Flatten | Clone | Smudge | Plane), direction)
            }
            // Shapes with walls stay as they are.
            Dab::Stamp { .. } => (!matches!(edit.stamp_shape,
                StampShape::Cliff | StampShape::Plateau | StampShape::Image), 0),
            _ => return,
        };
        let limit = shaping.max_slope.filter(|_| slopes);
        if limit.is_none() && direction == 0 && !shaping.limits() { return; }
        let (at, radius) = dab.reach();
        let low = crate::area_ops::key(at - Vec2::splat(radius + 4.0));
        let side = (radius + 4.0).ceil() as usize + 2;
        let high = (low.0 + side as i32 - 1, low.1 + side as i32 - 1);
        let range = (crate::area_ops::world(low), crate::area_ops::world(high));
        let mut points = std::collections::HashMap::new();
        self.for_tiles(range, edit, paint, &mut |e, _| {
            e.read_stroke((low, high), &mut points);
            (false, false)
        });
        // NaN marks ground that is not loaded; it limits nothing.
        let mut heights = vec![f32::NAN; side * side];
        let mut base = heights.clone();
        let index = |(x, z): (i32, i32)| (z - low.1) as usize * side + (x - low.0) as usize;
        for (&k, &(height, before)) in &points {
            heights[index(k)] = height;
            base[index(k)] = before;
        }
        for (height, &before) in heights.iter_mut().zip(&base) {
            if direction > 0 { *height = height.max(before); }
            if direction < 0 { *height = height.min(before); }
            if height.is_finite() { *height = shaping.clamp(before, *height); }
        }
        if let Some(degrees) = limit {
            crate::combine::limit_slope(&mut heights, &base, side, 2.0, degrees, (0, 0, side - 1, side - 1));
        }
        let changed: crate::area_ops::Heights = points.iter()
            .filter(|(k, p)| heights[index(**k)] != p.0).map(|(&k, _)| (k, heights[index(k)])).collect();
        if changed.is_empty() { return; }
        self.for_tiles(range, edit, paint, &mut |e, _| (e.correct_stroke(&changed, false), false));
    }

    /// Brushes that look at neighbouring points run once over all tiles in
    /// reach. Returns false for dabs that each tile can do on its own.
    pub fn brush_across(&mut self, dab: Dab, edit: &mut TerrainEdit, paint: &mut TerrainPaint) -> bool {
        let Dab::Height { at, radius, power, hardness, falloff, dt, mode, shape, tip } = dab else {
            return false;
        };
        let looks_around = matches!(mode, BrushMode::Smooth | BrushMode::Sharpen | BrushMode::Erode
            | BrushMode::Rain | BrushMode::Pinch | BrushMode::Smudge);
        // The passing tile reaches 256 m from the brush.
        if !looks_around || radius > 240.0 { return false; }
        if self.active_map.is_some() {
            self.spread(Dab::Open { at, radius }, edit, paint);
        }
        let centre = (at / 2.0).round() * 2.0;
        let reach = radius + 12.0;
        let low = crate::area_ops::key(centre - Vec2::splat(reach));
        let high = crate::area_ops::key(centre + Vec2::splat(reach));
        let range = (crate::area_ops::world(low), crate::area_ops::world(high));
        let mut points = std::collections::HashMap::new();
        self.for_tiles(range, edit, paint, &mut |e, _| {
            e.read_stroke((low, high), &mut points);
            (false, false)
        });
        let mut window = edit.window(centre, &points);
        window.begin_stroke(at);
        window.load_rest(&self.cross.rest);
        window.brush_ext(at, radius, power, hardness, falloff, dt, mode, shape, None, tip);
        window.save_rest(&mut self.cross.rest);
        let mut after = std::collections::HashMap::new();
        window.read_stroke((low, high), &mut after);
        let changed: crate::area_ops::Heights = after.iter()
            .filter(|(k, p)| points.get(k).is_some_and(|old| old.0 != p.0))
            .map(|(&k, p)| (k, p.0)).collect();
        if !changed.is_empty() {
            self.for_tiles(range, edit, paint, &mut |e, _| (e.correct_stroke(&changed, true), false));
            self.settle(dab, edit, paint);
        }
        true
    }

    /// Press the path of the path tool into every other tile it crosses.
    pub fn carve_path(&mut self, samples: &[Vec3], reach: f32, edit: &mut TerrainEdit, paint: &TerrainPaint) {
        let Some(bound) = self.bound_tile else { return };
        let wanted: Vec<ZoneTileCoords> = self.loaded_tiles.keys().copied()
            .filter(|&c| c != bound && samples.iter().any(|p| reaches(origin_of(c), Vec2::new(p.x, p.z), reach)))
            .collect();
        for coords in wanted {
            let Some(mut space) = self.workspace(coords, edit, paint) else { continue };
            space.show_heights = space.edit.apply_path(samples);
            if let Some(tile) = self.loaded_tiles.get_mut(&coords) && space.show_heights {
                tile.cached_heights = space.edit.grid();
            }
            self.cross.tiles.insert(coords, space);
        }
    }

    /// Once no stroke runs: write the neighbours back and file the undo steps.
    pub fn finish_stroke(&mut self, edit: &mut TerrainEdit, paint: &mut TerrainPaint) {
        if edit.stroking() || paint.stroking() { return; }
        self.cross.rest.clear();
        crate::area_tool::retexture(edit, paint);
        if self.active_map.is_none() { return; }
        let Some(bound) = self.bound_tile else { return };
        let mut heights: Vec<TileStep> = edit.take_steps().into_iter()
            .map(|step| TileStep { coords: bound, heights: Some(step), paint: None }).collect();
        let mut painted: Vec<TileStep> = paint.take_steps().into_iter()
            .map(|step| TileStep { coords: bound, heights: None, paint: Some(step) }).collect();
        let open: Vec<ZoneTileCoords> = self.cross.tiles.iter()
            .filter(|(_, s)| !s.done).map(|(c, _)| *c).collect();
        if !open.is_empty() {
            self.cross.serial += 1;
            self.cross.written = open.clone();
        }
        for coords in open {
            let Some(mut space) = self.cross.tiles.remove(&coords) else { continue };
            space.edit.end_stroke();
            space.paint.end();
            space.show_paint |= crate::area_tool::retexture(&mut space.edit, &mut space.paint);
            heights.extend(space.edit.take_steps().into_iter()
                .map(|step| TileStep { coords, heights: Some(step), paint: None }));
            painted.extend(space.paint.take_steps().into_iter()
                .map(|step| TileStep { coords, heights: None, paint: Some(step) }));
            self.save_tile(coords, &space.edit, &mut space.paint, &ClutterPaint::default());
            edit.reclaim(&mut space.edit);
            space.done = true;
            self.cross.tiles.insert(coords, space);
        }
        self.cross.height.push(heights, HEIGHT_DEPTH);
        self.cross.paint.push(painted, PAINT_DEPTH);
    }

    /// Strokes filed in the zone view: heights, paint.
    pub fn history_counts(&self) -> (u64, u64) {
        (self.cross.height.pushes, self.cross.paint.pushes)
    }

    /// Whether there is a step at all, even one whose tile is not loaded.
    pub fn has_step(&self, redo: bool, painting: bool) -> bool {
        let history = if painting { &self.cross.paint } else { &self.cross.height };
        if redo { !history.redo.is_empty() } else { !history.undo.is_empty() }
    }

    /// Undo (or redo) the last stroke on all the tiles it touched.
    pub fn step_back(&mut self, redo: bool, painting: bool, edit: &mut TerrainEdit, paint: &mut TerrainPaint) -> bool {
        self.finish_stroke(edit, paint);
        // A step is taken back on all its tiles or not at all.
        let history = if painting { &self.cross.paint } else { &self.cross.height };
        let missing = (if redo { history.redo.last() } else { history.undo.last() })
            .is_some_and(|group| group.iter().any(|s| !self.loaded_tiles.contains_key(&s.coords)));
        if missing { return false; }
        let history = if painting { &mut self.cross.paint } else { &mut self.cross.height };
        let Some(group) = (if redo { history.redo.pop() } else { history.undo.pop() }) else { return false };
        let mut inverse = Vec::new();
        self.cross.serial += 1;
        self.cross.written = group.iter().map(|s| s.coords).filter(|&c| Some(c) != self.bound_tile).collect();
        // Newest first, so two steps of one tile come off in order.
        for step in group.into_iter().rev() {
            let coords = step.coords;
            if self.bound_tile == Some(coords) && edit.is_ready() {
                inverse.push(TileStep { coords,
                    heights: step.heights.map(|s| edit.swap_step(s)),
                    paint: step.paint.map(|s| paint.swap_step(s)) });
                continue;
            }
            let Some(mut space) = self.workspace(coords, edit, paint) else { continue };
            space.show_heights = step.heights.is_some();
            space.show_paint = step.paint.is_some();
            inverse.push(TileStep { coords,
                heights: step.heights.map(|s| space.edit.swap_step(s)),
                paint: step.paint.map(|s| space.paint.swap_step(s)) });
            if let Some(tile) = self.loaded_tiles.get_mut(&coords) && space.show_heights {
                tile.cached_heights = space.edit.grid();
            }
            self.save_tile(coords, &space.edit, &mut space.paint, &ClutterPaint::default());
            edit.reclaim(&mut space.edit);
            space.done = true;
            self.cross.tiles.insert(coords, space);
        }
        let history = if painting { &mut self.cross.paint } else { &mut self.cross.height };
        if redo { history.undo.push(inverse) } else { history.redo.push(inverse) }
        true
    }
}

/// Which vertex of the tile at `from` lies where vertex `(x, z)` of the tile at `to` does.
pub fn shared_vertex(to: Vec2, from: Vec2, x: usize, z: usize) -> Option<usize> {
    let shift = ((to - from) / 2.0).round();
    let (fx, fz) = (x as isize + shift.x as isize, z as isize + shift.y as isize);
    let inside = |v: isize| (0..SIDE as isize).contains(&v);
    (inside(fx) && inside(fz)).then(|| fz as usize * SIDE + fx as usize)
}

/// Draw the neighbour tiles the brush changed.
pub fn show_neighbours(
    paint: Res<TerrainPaint>,
    edit: Res<TerrainEdit>,
    state: Res<crate::ParaWorldState>,
    client: Res<crate::client_data::ClientFiles>,
    mut streaming: ResMut<WorldStreaming>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<crate::terrain_splat::TerrainMaterial>>,
    mut components: Query<&mut Mesh3d>,
    handles: Query<&MeshMaterial3d<crate::terrain_splat::TerrainMaterial>>,
) {
    if streaming.cross.tiles.is_empty() { return; }
    let streaming = &mut *streaming;
    for (coords, space) in &streaming.cross.tiles {
        if !space.show_heights { continue; }
        let Some(tile) = streaming.loaded_tiles.get(coords) else { continue };
        let Some(entity) = tile.terrain_entity else { continue };
        if let Some(grid) = space.edit.grid() {
            let preview = if state.terrain_view == 5 && !tile.has_splat { 1 } else { state.terrain_view };
            if let Ok((mesh, _)) = crate::terrain::live_mesh(&tile.raw_area, preview, state.texture_index,
                &grid, Some(*coords), streaming, &edit)
                && let Ok(mut component) = components.get_mut(entity) {
                component.0 = meshes.add(mesh);
            }
        }
    }
    let mut overlays: std::collections::HashMap<_, _> = streaming.cross.tiles.iter()
        .filter(|(_, s)| s.paint.ready() && (s.show_paint || (s.done && s.paint.rebuild_pending)))
        .map(|(&coords, s)| (coords, s.paint.streamed_overlay(Some(coords), streaming, &paint)))
        .collect();
    for (coords, space) in &mut streaming.cross.tiles {
        space.show_heights = false;
        let Some(tile) = streaming.loaded_tiles.get_mut(coords) else { continue };
        let Some(entity) = tile.terrain_entity else { continue };
        // A new texture slot needs the atlas rebaked; that waits for the stroke to end.
        let rebake = space.done && space.paint.rebuild_pending;
        if !std::mem::take(&mut space.show_paint) && !rebake { continue; }
        if !tile.has_splat || !space.paint.ready() { continue; }
        let Ok(handle) = handles.get(entity) else { continue };
        let Some(mut material) = materials.get_mut(&handle.0) else { continue };
        if rebake {
            let Some(index) = client.index.as_ref() else { continue };
            let preview = space.paint.preview_area(&tile.raw_area);
            let Ok(mut atlas) = crate::terrain_material::bake(&preview, index) else { continue };
            let Some(mut data) = atlas.splat.take() else { continue };
            if space.paint.colors_ready() {
                space.paint.upload_splat_tint(&tile.raw_area, state.tint.color_source,
                    data.tint.data.get_or_insert_with(Vec::new));
            }
            material.extension = data.into_extension(&mut images, state.terrain_view == 5);
            state.tint.configure_params(&mut material.extension.params);
            tile.splat_rebuild_pending = false;
            space.paint.rebuild_pending = false;
        } else if space.paint.colors_ready()
            && let Some(tint) = material.extension.tint.as_ref()
            && let Some(mut image) = images.get_mut(tint) {
            space.paint.upload_splat_tint(&tile.raw_area, state.tint.color_source,
                image.data.get_or_insert_with(Vec::new));
        }
        material.extension.set_paint_weights(&mut images, overlays.remove(coords).flatten());
    }
    streaming.cross.tiles.retain(|_, space| !space.done);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn flat_tile(coords: ZoneTileCoords) -> crate::streaming::StreamedTile {
        use wildstar_formats::area::{HeightGrid, RawArea};
        let area = RawArea { version: 0, compressed: false, original: Vec::new(), chunks: Vec::new(),
            cells: vec![None; 256], lod_prefix: None };
        crate::streaming::StreamedTile {
            coords, path: format!("cross-test-{}.area", coords.x).into(), raw_area: std::sync::Arc::new(area),
            cached_heights: Some(HeightGrid { heights: vec![0.0; SIDE * SIDE], present: vec![true; SIDE * SIDE],
                cells: 256, min: 0.0, max: 0.0 }),
            terrain_entity: None, water_entity: None, prop_entities: Vec::new(), props: Vec::new(),
            cell_count: 256, water_count: 0, layer_status: String::new(), has_splat: false,
            splat_weights: None, splat_weight_overlay: None, splat_tint: None, splat_rebuild_pending: false,
            missing_textures: Vec::new(), layer_notes: Vec::new(), cell_skies_zones: Vec::new(),
        }
    }

    #[test]
    fn a_stroke_on_the_border_shapes_and_restores_both_tiles() {
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let mut streaming = WorldStreaming::default();
        streaming.active_map = None;
        for coords in [west, east] {
            streaming.loaded_tiles.insert(coords, flat_tile(coords));
        }
        streaming.bound_tile = Some(west);
        let border = origin_of(west) + Vec2::new(HALF, 0.0);
        assert_eq!(origin_of(east).x - origin_of(west).x, 2.0 * HALF);

        let mut edit = TerrainEdit::default();
        let grid = flat_tile(west).cached_heights.unwrap();
        edit.load_from_grid(std::path::Path::new("cross-test-64.area"), &grid, origin_of(west));
        let mut paint = TerrainPaint::default();
        edit.begin_stroke(border);
        let dab = Dab::Height { at: border, radius: 20.0, power: 8.0, hardness: 0.5, falloff: 1.0,
            dt: 0.5, mode: BrushMode::Raise, shape: 0, tip: false };
        edit.brush_ext(border, 20.0, 8.0, 0.5, 1.0, 0.5, BrushMode::Raise, 0, None, false);
        streaming.spread(dab, &mut edit, &paint);

        let middle = 128 * SIDE;
        let height = |s: &WorldStreaming, c, i: usize| s.loaded_tiles[&c].cached_heights.as_ref().unwrap().heights[i];
        let own = edit.grid().unwrap().heights[middle + 256];
        assert!(own > 1.0);
        assert_eq!(height(&streaming, east, middle), own);

        edit.end_stroke();
        // finish_stroke only runs in the zone view.
        streaming.active_map = Some(wildstar_formats::zone::MapDiscovery {
            name: String::new(), dir_path: Default::default(), tiles: Default::default(),
            min_z: 64, max_z: 64, min_x: 64, max_x: 65 });
        streaming.finish_stroke(&mut edit, &mut paint);
        assert!(streaming.step_back(false, false, &mut edit, &mut paint));
        assert_eq!(edit.grid().unwrap().heights[middle + 256], 0.0);
        assert_eq!(height(&streaming, east, middle), 0.0);
        assert!(streaming.step_back(true, false, &mut edit, &mut paint));
        assert_eq!(height(&streaming, east, middle), own);
    }

    /// A stroke of the default height brush centred at `centre`, as the
    /// viewport makes it; returns heights along a line through the centre.
    fn stroke_profile(centre: Vec2, then: Option<BrushMode>) -> Vec<f32> {
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let mut streaming = WorldStreaming::default();
        for coords in [west, east] {
            streaming.loaded_tiles.insert(coords, flat_tile(coords));
        }
        streaming.bound_tile = Some(west);
        let mut edit = TerrainEdit::default();
        let grid = flat_tile(west).cached_heights.unwrap();
        edit.load_from_grid(std::path::Path::new("cross-test-64.area"), &grid, origin_of(west));
        let mut paint = TerrainPaint::default();
        let dab = Dab::Height { at: centre, radius: 40.0, power: 8.0, hardness: 0.3, falloff: 1.0,
            dt: 0.1, mode: BrushMode::Raise, shape: 0, tip: false };
        edit.begin_stroke(centre);
        for _ in 0..40 {
            edit.brush_ext(centre, 40.0, 8.0, 0.3, 1.0, 0.1, BrushMode::Raise, 0, None, false);
            streaming.spread(dab, &mut edit, &paint);
            streaming.settle(dab, &mut edit, &mut paint);
        }
        if let Some(mode) = then {
            edit.end_stroke();
            streaming.active_map = Some(wildstar_formats::zone::MapDiscovery {
                name: String::new(), dir_path: Default::default(), tiles: Default::default(),
                min_z: 64, max_z: 64, min_x: 64, max_x: 65 });
            streaming.finish_stroke(&mut edit, &mut paint);
            let side = centre + Vec2::new(20.0, 0.0);
            let dab = Dab::Height { at: side, radius: 40.0, power: 4.0, hardness: 0.3, falloff: 1.0,
                dt: 0.1, mode, shape: 0, tip: false };
            edit.begin_stroke(side);
            for _ in 0..30 {
                assert!(streaming.brush_across(dab, &mut edit, &mut paint));
            }
        }
        let border = origin_of(west).x + HALF;
        (-18..=18).map(|i| {
            let at = centre + Vec2::new(i as f32 * 2.0, 6.0);
            if at.x <= border {
                edit.surface_height_clamped(at).unwrap()
            } else {
                let tile = &streaming.loaded_tiles[&east];
                let grid = tile.cached_heights.as_ref().unwrap();
                crate::terrain_edit::surface_height_from(&grid.heights, &grid.present, origin_of(east), at).unwrap()
            }
        }).collect()
    }

    #[test]
    fn a_tile_border_leaves_no_trace_in_a_stroke() {
        let west = origin_of(ZoneTileCoords::new(64, 64));
        for then in [None, Some(BrushMode::Smooth), Some(BrushMode::Sharpen), Some(BrushMode::Erode),
            Some(BrushMode::Pinch)] {
            let inside = stroke_profile(west + Vec2::new(HALF - 120.0, 0.0), then);
            for off in [0.0, 10.0, -14.0] {
                let across = stroke_profile(west + Vec2::new(HALF + off, 0.0), then);
                let worst = inside.iter().zip(&across).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(worst <= 0.25, "{then:?} offset {off}: {worst} m\n{inside:?}\n{across:?}");
            }
        }
    }

    #[test]
    fn a_weak_brush_still_shapes_the_ground() {
        let west = origin_of(ZoneTileCoords::new(64, 64));
        let at = west + Vec2::new(-20.0, 0.0);
        let mut streaming = WorldStreaming::default();
        let mut edit = TerrainEdit::default();
        let grid = flat_tile(ZoneTileCoords::new(64, 64)).cached_heights.unwrap();
        edit.load_from_grid(std::path::Path::new("weak-test.area"), &grid, west);
        let mut paint = TerrainPaint::default();
        // A light touch at 144 frames per second.
        let dt = 1.0 / 144.0;
        edit.begin_stroke(at);
        for _ in 0..288 {
            edit.brush_ext(at, 20.0, 0.2, 0.5, 1.0, dt, BrushMode::Raise, 0, None, false);
        }
        edit.end_stroke();
        let top = edit.surface_height(at).unwrap();
        assert!((top - 1.6).abs() < 0.3, "{top}");
        // Smoothing runs on a passing window and has to keep its rest, too.
        edit.begin_stroke(at);
        let dab = Dab::Height { at, radius: 30.0, power: 5.0, hardness: 0.5, falloff: 1.0, dt,
            mode: BrushMode::Smooth, shape: 0, tip: false };
        for _ in 0..600 { streaming.brush_across(dab, &mut edit, &mut paint); }
        let smoothed = edit.surface_height(at).unwrap();
        assert!(smoothed < top - 0.1, "{top} {smoothed}");
    }

    #[test]
    fn combine_and_slope_limit_hold_for_brushes_without_a_shape() {
        let west = origin_of(ZoneTileCoords::new(64, 64));
        let mut streaming = WorldStreaming::default();
        let mut edit = TerrainEdit::default();
        let grid = flat_tile(ZoneTileCoords::new(64, 64)).cached_heights.unwrap();
        edit.load_from_grid(std::path::Path::new("rules-test.area"), &grid, west);
        let mut paint = TerrainPaint::default();
        let flatten = Dab::Height { at: west, radius: 30.0, power: 8.0, hardness: 0.9, falloff: 0.2,
            dt: 0.1, mode: BrushMode::Flatten, shape: 0, tip: false };
        let mut stroke = |edit: &mut TerrainEdit, paint: &mut TerrainPaint| {
            edit.begin_stroke(west);
            for _ in 0..60 {
                edit.brush_ext(west, 30.0, 8.0, 0.9, 0.2, 0.1, BrushMode::Flatten, 0, None, false);
                streaming.settle(flatten, edit, paint);
            }
            edit.end_stroke();
        };
        // Raise only: flattening to below the ground changes nothing.
        edit.options.flatten_height = Some(-20.0);
        edit.options.shaping.mode = crate::combine::Combine::Raise;
        stroke(&mut edit, &mut paint);
        assert_eq!(edit.surface_height(west), Some(0.0));
        // Carve only digs, and never steeper than the limit.
        edit.options.shaping.mode = crate::combine::Combine::Carve;
        edit.options.shaping.max_slope = Some(45.0);
        stroke(&mut edit, &mut paint);
        assert!((edit.surface_height(west).unwrap() + 20.0).abs() < 0.5);
        for x in 0..30 {
            let step = edit.surface_height(west + Vec2::new(x as f32 * 2.0, 0.0)).unwrap()
                - edit.surface_height(west + Vec2::new(x as f32 * 2.0 + 2.0, 0.0)).unwrap();
            assert!(step.abs() <= 2.2, "{x}: {step}");
        }
    }

    #[test]
    fn border_vertices_are_shared_between_neighbours() {
        let west = Vec2::new(0.0, 0.0);
        let east = Vec2::new(512.0, 0.0);
        // The west column of the eastern tile is the east column of the western one.
        assert_eq!(shared_vertex(east, west, 0, 10), Some(10 * SIDE + 256));
        assert_eq!(shared_vertex(west, east, 256, 10), Some(10 * SIDE));
        assert_eq!(shared_vertex(east, west, 1, 10), None);
        assert!(reaches(east, Vec2::new(250.0, 0.0), 10.0));
        assert!(!reaches(east, Vec2::new(230.0, 0.0), 10.0));
    }
}
