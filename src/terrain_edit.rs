//! Editable WildStar AREA height workspace.
//! One session per standalone AREA. World-streamed tiles remain read-only.
use crate::combine::{self, Combine};
use crate::area_ops::{self, Heights, Key};
use bevy::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use wildstar_formats::area::{HeightGrid, RawArea, tile_heights};

use crate::terrain_layers::{LayerStack, PathShape, quantize};
use crate::terrain_tools::{self, ToolOptions};

const GRID: usize = 257;
const UNDO_LIMIT: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BrushMode { Raise, Smooth, Flatten, Noise, Clone, Stamp, Terrace, Erode, Rain,
    Sharpen, Pinch, Smudge, Plane }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StampShape { #[default] Dome, Plateau, Ridge, Crater, Mountain, Cliff, Range, Image }

/// One undo step: the heights and the layers that made them.
pub(crate) type Step = (Vec<f32>, LayerStack);

/// The side file of an AREA.
pub fn layer_file(area: &Path) -> PathBuf {
    let mut name = area.as_os_str().to_owned();
    name.push(".layers");
    PathBuf::from(name)
}

#[derive(Resource, Default)]
pub struct TerrainEdit {
    pub source: Option<PathBuf>,
    pub origin: Vec2,
    heights: Vec<f32>,
    baseline: Vec<f32>,
    present: Vec<bool>,
    pub cell_count: usize,
    before_stroke: Option<Vec<f32>>,
    pub flatten_target: Option<f32>,
    pub clone_anchor: Option<Vec2>,
    clone_offset: Option<Vec2>,
    pub stamp_anchor: Option<Vec2>,
    pub stamp_shape: StampShape,
    /// Where the running stroke may act, see `shaping::Masks`.
    pub mask: Option<std::sync::Arc<Vec<f32>>>,
    texture_masked: bool,
    /// Ground height where the stroke began.
    start_height: f32,
    /// Strongest influence each point got in this stroke.
    cover: Vec<f32>,
    /// What rounding to height units left over in this stroke. A slow brush
    /// moves less than one unit per frame, which would otherwise be lost.
    rest: Vec<f32>,
    /// Small bumps of the ground before this stroke.
    detail: Vec<f32>,
    changed: std::collections::HashSet<Key>,
    undo: Vec<Step>,
    /// Undo steps filed so far, for the shared history.
    pub pushes: u64,
    redo: Vec<Step>,
    pub layers: LayerStack,
    before_layers: LayerStack,
    /// Changed since the side file was written.
    layers_dirty: bool,
    /// Layers of the other tiles visited since the area was opened.
    stash: HashMap<PathBuf, (LayerStack, bool)>,
    /// Something to tell the user about the layer file.
    pub layer_note: Option<String>,
    pub revision: u64,
    pub mesh_revision: u64,
    /// Heights and revision the objects standing on the terrain last saw.
    followed_heights: Vec<f32>,
    followed_revision: u64,
    pub options: ToolOptions,
}

impl TerrainEdit {
    pub fn reset(&mut self) {
        *self = Self { options: std::mem::take(&mut self.options), pushes: self.pushes,
            ..Self::default() };
    }
    pub fn is_ready(&self) -> bool { self.source.is_some() && self.heights.len() == GRID * GRID }
    pub fn stroking(&self)->bool{self.before_stroke.is_some()}
    pub fn load(&mut self, source: &Path, area: &RawArea, origin: Vec2) {
        let grid = tile_heights(area);
        self.load_from_grid(source, &grid, origin);
    }
    pub fn load_from_grid(&mut self, source: &Path, grid: &HeightGrid, origin: Vec2) {
        if let Some(previous) = self.source.take()
            && (!self.layers.is_empty() || self.layers_dirty) {
            self.stash.insert(previous, (std::mem::take(&mut self.layers), self.layers_dirty));
        }
        *self = Self {
            options: std::mem::take(&mut self.options),
            stash: std::mem::take(&mut self.stash),
            source: Some(source.to_owned()), origin,
            heights: grid.heights.clone(),
            baseline: grid.heights.clone(),
            followed_heights: grid.heights.clone(),
            followed_revision: 1,
            present: grid.present.clone(),
            cell_count: grid.cells,
            revision: 1,
            mesh_revision: 1,
            ..default()
        };
        self.restore_layers(source);
    }
    /// The layers of this tile: kept from before in this session, else from its file.
    fn restore_layers(&mut self, source: &Path) {
        let (stack, dirty) = match self.stash.remove(source) {
            Some(kept) => kept,
            None => {
                let beside = crate::debug_client::mods_folder(source).zip(source.file_name())
                    .map(|(folder, name)| layer_file(&folder.join(name)));
                let Some(bytes) = std::fs::read(layer_file(source)).ok()
                    .or_else(|| std::fs::read(beside?).ok()) else { return };
                match LayerStack::from_bytes(&bytes, self.origin) {
                    Some(stack) => (stack, false),
                    None => {
                        self.layer_note = Some("The layer file of this tile is damaged and was not used.".into());
                        return;
                    }
                }
            }
        };
        let mut stack = stack;
        if stack.active_path().is_some() || stack.active_generator().is_some() {
            // The path tool is not filled with its points, so brushes start on the base.
            stack.active = 0;
        }
        if stack.is_empty() || stack.adopt(&self.heights, &self.present) {
            self.layers = stack;
            self.layers_dirty = dirty;
        } else {
            self.layer_note = Some("The layers of this tile belong to another terrain and were not used.".into());
        }
    }
    /// Write the side files of every tile whose layers changed, next to the
    /// files `target` names for the tiles.
    pub fn save_layers(&mut self, target: &dyn Fn(&Path) -> Option<PathBuf>) -> Result<(), String> {
        let write = |source: &Path, stack: &LayerStack| -> Result<(), String> {
            let Some(area) = target(source) else { return Ok(()) };
            let file = layer_file(&area);
            let fail = |e: std::io::Error| format!("{}: {e}", file.display());
            if stack.is_empty() {
                return match std::fs::remove_file(&file) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(fail(e)),
                    _ => Ok(()),
                };
            }
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder).map_err(fail)?;
            }
            let mut partial = file.clone().into_os_string();
            partial.push(".tmp");
            std::fs::write(&partial, stack.to_bytes()).map_err(fail)?;
            std::fs::rename(&partial, &file).map_err(fail)
        };
        if let Some(source) = &self.source && self.layers_dirty {
            write(source, &self.layers)?;
            self.layers_dirty = false;
        }
        for (source, (stack, dirty)) in &mut self.stash {
            if *dirty {
                write(source, stack)?;
                *dirty = false;
            }
        }
        Ok(())
    }
    /// Recompute the heights after the layers changed.
    fn compose(&mut self) {
        if self.layers.is_empty() { return; }
        for i in 0..self.heights.len() {
            if self.present[i] {
                self.heights[i] = self.layers.height(i);
            }
        }
    }
    /// Hand what a brush just changed to the active layer.
    fn absorb(&mut self, before: &[f32]) {
        if self.layers.is_empty() { return; }
        for i in 0..self.heights.len() {
            if self.heights[i] != before[i] {
                self.heights[i] = self.layers.absorb(i, before[i], self.heights[i]);
                self.layers_dirty = true;
            }
        }
    }
    /// One change of the layers themselves. `new_step` is false while a slider is
    /// still being dragged, so the drag is a single undo step.
    pub fn change_layers(&mut self, new_step: bool, change: impl FnOnce(&mut LayerStack, &[f32], Vec2)) {
        if !self.is_ready() { return; }
        self.end_stroke();
        let step = (self.heights.clone(), self.layers.clone());
        let heights = &step.0;
        let was_layered = !self.layers.is_empty();
        change(&mut self.layers, heights, self.origin);
        if was_layered && self.layers.is_empty() {
            // The last layer is gone: the base is what remains.
            for i in 0..self.heights.len() {
                if self.present[i] { self.heights[i] = self.layers.height(i); }
            }
        } else {
            self.compose();
        }
        self.layers_dirty = true;
        if new_step { self.push_undo(step); } else { self.note_changes(&step.0); }
        self.revision = self.revision.wrapping_add(1);
    }
    /// Keep the ground as it is and drop all layers.
    pub fn flatten_layers(&mut self) {
        if self.layers.is_empty() { return; }
        self.end_stroke();
        let step = (self.heights.clone(), self.layers.clone());
        self.layers = LayerStack::default();
        self.layers_dirty = true;
        self.push_undo(step);
    }
    /// Remember reshaped points while texture rules follow the ground.
    fn note_changes(&mut self, before: &[f32]) {
        if self.options.follow_rules.is_none() || before.len() != self.heights.len() { return; }
        for i in 0..self.heights.len() {
            if before[i] == self.heights[i] { continue; }
            // With the ring around it: its slope changed too.
            let (x, z) = area_ops::key(self.world_of(i));
            for dz in -1..=1 {
                for dx in -1..=1 { self.changed.insert((x + dx, z + dz)); }
            }
        }
    }
    pub fn take_changed(&mut self) -> std::collections::HashSet<Key> {
        std::mem::take(&mut self.changed)
    }
    fn push_undo(&mut self, step: Step) {
        self.note_changes(&step.0);
        self.pushes += 1;
        self.undo.push(step);
        if self.undo.len() > UNDO_LIMIT { self.undo.remove(0); }
        self.redo.clear();
    }
    /// The heights before the last reshaping (stroke, undo or redo), once per change.
    pub fn take_reshaped(&mut self) -> Option<Vec<f32>> {
        if !self.is_ready() || self.revision == self.followed_revision { return None; }
        self.followed_revision = self.revision;
        Some(std::mem::replace(&mut self.followed_heights, self.heights.clone()))
    }
    /// How far the ground at `at` rose since `before`.
    pub fn rise_since(&self, before: &[f32], at: Vec2) -> Option<f32> {
        Some(self.surface_height(at)? - surface_height_from(before, &self.present, self.origin, at)?)
    }
    /// Reserved for enabling/disabling context-sensitive Undo in a future inspector.
    #[allow(dead_code)]
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    /// Reserved for enabling/disabling context-sensitive Redo in a future inspector.
    #[allow(dead_code)]
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
    /// Reserved for the pending-changes indicator and save-state UI.
    #[allow(dead_code)]
    pub fn has_changes(&self) -> bool {
        self.is_ready() && self.heights != self.baseline
    }
    pub fn set_clone_anchor(&mut self, point: Vec2) {
        if self.is_ready() {
            self.clone_anchor = Some(point);
        }
    }
    pub fn clear_clone_anchor(&mut self) {
        self.clone_anchor = None;
        self.clone_offset = None;
    }
    /// The ground height at a world position of the open tile.
    pub fn height_at(&self, world: Vec2) -> Option<f32> {
        self.height_bilinear(world)
    }
    pub fn cell_at(&self, world: Vec2) -> Option<usize> {
        if !self.is_ready() { return None; }
        let x = world.x - self.origin.x + 256.0;
        let z = world.y - self.origin.y + 256.0;
        if !(0.0..=512.0).contains(&x) || !(0.0..=512.0).contains(&z) { return None; }
        let cx = ((x / 32.0).floor() as usize).min(15);
        let cz = ((z / 32.0).floor() as usize).min(15);
        Some(cz * 16 + cx)
    }
    pub(crate) fn vertex_height(&self, index: usize) -> Option<f32> {
        self.present.get(index).copied().unwrap_or(false).then(|| self.heights[index])
    }

    pub fn grid(&self) -> Option<HeightGrid> {
        if !self.is_ready() { return None; }
        let mut min = f32::MAX;
        let mut max = f32::MIN;
        for (&h, &present) in self.heights.iter().zip(&self.present) {
            if present { min = min.min(h); max = max.max(h); }
        }
        Some(HeightGrid {
            heights: self.heights.clone(), present: self.present.clone(),
            cells: self.cell_count,
            min: if min.is_finite() { min } else { 0.0 },
            max: if max.is_finite() { max } else { 0.0 },
        })
    }
    /// Sample precisely the same diagonal triangle surface as the rendered
    /// 257x257 height mesh, instead of bilinear heights that could float
    /// above or sink below steep terrain between vertices.
    pub fn surface_height(&self,world:Vec2)->Option<f32>{
        if !self.is_ready(){return None;}
        surface_height_from(&self.heights, &self.present, self.origin, world)
    }

    /// Sample surface height, clamping points that extend slightly across the tile border
    /// to the nearest valid edge vertex so the 3D brush decal ring stays unbroken at borders.
    pub fn surface_height_clamped(&self, world: Vec2) -> Option<f32> {
        if let Some(h) = self.surface_height(world) {
            return Some(h);
        }
        if !self.is_ready() {
            return None;
        }
        let clamped = Vec2::new(
            world.x.clamp(self.origin.x - 255.99, self.origin.x + 255.99),
            world.y.clamp(self.origin.y - 255.99, self.origin.y + 255.99),
        );
        if let Some(h) = self.surface_height(clamped) {
            return Some(h);
        }
        let x0 = (((clamped.x - self.origin.x + 256.0) * 0.5).round() as usize).min(256);
        let z0 = (((clamped.y - self.origin.y + 256.0) * 0.5).round() as usize).min(256);
        let idx = z0 * GRID + x0;
        if self.present.get(idx).copied().unwrap_or(false) {
            return Some(self.heights[idx]);
        }
        None
    }

    fn height_bilinear_from(&self, heights: &[f32], world: Vec2) -> Option<f32> {
        let x = (world.x - self.origin.x + 256.0) * 0.5;
        let z = (world.y - self.origin.y + 256.0) * 0.5;
        if !(0.0..=256.0).contains(&x) || !(0.0..=256.0).contains(&z) { return None; }
        let x0 = (x.floor() as usize).min(255);
        let z0 = (z.floor() as usize).min(255);
        let tx = (x - x0 as f32).clamp(0.0, 1.0);
        let tz = (z - z0 as f32).clamp(0.0, 1.0);
        let ids = [z0*GRID+x0,z0*GRID+x0+1,(z0+1)*GRID+x0,(z0+1)*GRID+x0+1];
        if ids.iter().any(|&i| !self.present[i]) { return None; }
        let h0 = heights[ids[0]] + (heights[ids[1]]-heights[ids[0]])*tx;
        let h1 = heights[ids[2]] + (heights[ids[3]]-heights[ids[2]])*tx;
        Some(h0 + (h1-h0)*tz)
    }

    fn height_bilinear(&self, world: Vec2) -> Option<f32> {
        self.height_bilinear_from(&self.heights, world)
    }

    /// Ray march against the height field, refine the first entry crossing.
    pub fn raycast(&self, ray: Ray3d) -> Option<Vec3> {
        if !self.is_ready() { return None; }
        raycast_height_grid(&self.heights, &self.present, self.origin, ray)
    }
}

/// Move towards `goal`. In the core of the brush every step is at least one
/// height unit, or rounding would leave the ground just short of the goal.
fn approach(old: f32, goal: f32, share: f32, influence: f32) -> f32 {
    let step = (goal - old) * share;
    if influence > 0.99 && share > 0.0 && step.abs() < 0.125 {
        old + (goal - old).clamp(-0.125, 0.125)
    } else {
        old + step
    }
}

pub fn surface_height_from(heights: &[f32], present: &[bool], origin: Vec2, world: Vec2) -> Option<f32> {
    if heights.len() != GRID * GRID || present.len() != GRID * GRID {
        return None;
    }
    let x = (world.x - origin.x + 256.0) * 0.5;
    let z = (world.y - origin.y + 256.0) * 0.5;
    if !(0.0..=256.0).contains(&x) || !(0.0..=256.0).contains(&z) {
        return None;
    }
    let x0 = (x.floor() as usize).min(255);
    let z0 = (z.floor() as usize).min(255);
    let tx = (x - x0 as f32).clamp(0.0, 1.0);
    let tz = (z - z0 as f32).clamp(0.0, 1.0);
    let a = z0 * GRID + x0;
    let b = a + 1;
    let c = a + GRID;
    let d = c + 1;
    if [a, b, c, d].iter().any(|&i| !present[i]) {
        return None;
    }
    let (ha, hb, hc, hd) = (heights[a], heights[b], heights[c], heights[d]);
    Some(if tx + tz <= 1.0 {
        ha + (hb - ha) * tx + (hc - ha) * tz
    } else {
        hd + (hc - hd) * (1.0 - tx) + (hb - hd) * (1.0 - tz)
    })
}

pub fn raycast_height_grid(heights: &[f32], present: &[bool], origin: Vec2, ray: Ray3d) -> Option<Vec3> {
    if heights.len() != GRID * GRID || present.len() != GRID * GRID {
        return None;
    }
    let direction = *ray.direction;

    // Compute horizontal X/Z slab intersection with [origin - 256, origin + 256]
    let min_x = origin.x - 256.0;
    let max_x = origin.x + 256.0;
    let min_z = origin.y - 256.0;
    let max_z = origin.y + 256.0;

    let (tx0, tx1) = if direction.x.abs() > 1e-6 {
        let a = (min_x - ray.origin.x) / direction.x;
        let b = (max_x - ray.origin.x) / direction.x;
        (a.min(b), a.max(b))
    } else if ray.origin.x >= min_x && ray.origin.x <= max_x {
        (0.0, 6000.0)
    } else {
        return None;
    };

    let (tz0, tz1) = if direction.z.abs() > 1e-6 {
        let a = (min_z - ray.origin.z) / direction.z;
        let b = (max_z - ray.origin.z) / direction.z;
        (a.min(b), a.max(b))
    } else if ray.origin.z >= min_z && ray.origin.z <= max_z {
        (0.0, 6000.0)
    } else {
        return None;
    };

    let t_start = tx0.max(tz0).max(0.0);
    let t_end = tx1.min(tz1).min(6000.0);
    if t_start > t_end {
        return None;
    }

    // Short enough that a grazing ray does not step over the crest of a hill.
    let step = 0.5f32;
    let steps = (((t_end - t_start) / step).ceil() as usize).clamp(1, 12_000);
    let mut last = None::<(f32, f32)>;
    for i in 0..=steps {
        let t = (t_start + i as f32 * step).min(t_end);
        let point = ray.origin + direction * t;
        let delta = surface_height_from(heights, present, origin, Vec2::new(point.x, point.z))
            .map(|height| point.y - height);
        if let Some(current) = delta {
            if let Some((previous_t, previous_delta)) = last {
                if previous_delta >= 0.0 && current <= 0.0 {
                    let mut a = previous_t;
                    let mut b = t;
                    for _ in 0..12 {
                        let mid = (a + b) * 0.5;
                        let p = ray.origin + direction * mid;
                        let d = surface_height_from(heights, present, origin, Vec2::new(p.x, p.z))
                            .map(|h| p.y - h)
                            .unwrap_or(1.0);
                        if d > 0.0 { a = mid; } else { b = mid; }
                    }
                    return Some(ray.origin + direction * ((a + b) * 0.5));
                }
            } else if t_start > 0.0 && current <= 0.0 && current >= -12.0 {
                // Ray entered the side of the tile slightly below an elevated edge
                let h = point.y - current;
                return Some(Vec3::new(point.x, h, point.z));
            }
            last = Some((t, current));
        } else {
            last = None;
        }
    }
    None
}

impl TerrainEdit {

    /// Set up `other` as the working copy of a second tile.
    pub(crate) fn lend(&mut self, other: &mut TerrainEdit, source: &Path, grid: &HeightGrid, origin: Vec2) {
        other.options = self.options.clone();
        other.stamp_shape = self.stamp_shape;
        if let Some(kept) = self.stash.remove(source) {
            other.stash.insert(source.to_owned(), kept);
        }
        other.load_from_grid(source, grid, origin);
    }
    /// Keep the layers of a working copy until they are saved.
    pub(crate) fn reclaim(&mut self, other: &mut TerrainEdit) {
        if let Some(note) = other.layer_note.take() {
            self.layer_note = Some(note);
        }
        let Some(source) = other.source.take() else { return };
        if !other.layers.is_empty() || other.layers_dirty {
            self.stash.insert(source, (std::mem::take(&mut other.layers), other.layers_dirty));
        }
    }
    /// Start the stroke that `main` is making, from the same point and settings.
    pub(crate) fn follow_stroke(&mut self, main: &TerrainEdit) {
        let Some(start) = main.stamp_anchor else { return };
        if self.stroking() { return; }
        self.clone_anchor = main.clone_anchor;
        self.start_height = main.start_height;
        self.options = main.options.clone();
        self.begin_stroke(start);
        self.flatten_target = main.flatten_target;
    }
    /// Take over the border vertices shared with the tile of `other` under the brush.
    pub(crate) fn take_border(&mut self, other: &TerrainEdit, other_origin: Vec2, at: Vec2, radius: f32) -> bool {
        if !self.is_ready() || !other.is_ready() { return false; }
        let previous = self.heights.clone();
        let reach = radius + 2.0;
        let edge = (0..GRID).flat_map(|i| [(i, 0), (i, GRID - 1), (0, i), (GRID - 1, i)]);
        for (x, z) in edge {
            let world = self.origin - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 2.0;
            if (world - at).abs().max_element() > reach { continue; }
            let i = z * GRID + x;
            if let Some(j) = crate::cross_tile::shared_vertex(self.origin, other_origin, x, z)
                && self.present[i] && other.present[j] {
                self.heights[i] = other.heights[j];
            }
        }
        if self.heights == previous { return false; }
        self.absorb(&previous);
        self.revision = self.revision.wrapping_add(1);
        true
    }
    /// Hand the undo steps to a history that spans several tiles, oldest first.
    pub(crate) fn take_steps(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.undo)
    }
    /// Restore a step and return the one that reverses it.
    pub(crate) fn swap_step(&mut self, (heights, layers): Step) -> Step {
        self.end_stroke();
        self.layers_dirty |= !self.layers.is_empty() || !layers.is_empty();
        self.revision = self.revision.wrapping_add(1);
        (std::mem::replace(&mut self.heights, heights), std::mem::replace(&mut self.layers, layers))
    }

    pub fn begin_stroke(&mut self, point: Vec2) {
        if !self.is_ready() || self.before_stroke.is_some() { return; }
        self.before_stroke = Some(self.heights.clone());
        self.before_layers = self.layers.clone();
        self.flatten_target = self.options.flatten_height.or_else(|| self.height_bilinear(point));
        self.clone_offset = self.clone_anchor.map(|anchor| anchor - point);
        self.stamp_anchor = Some(point);
        self.start_height = self.height_bilinear(point).or_else(|| self.surface_height_clamped(point)).unwrap_or(0.0);
        self.rest.clear();
        self.rest.resize(self.heights.len(), 0.0);
        self.cover.clear();
        self.cover.resize(self.heights.len(), 0.0);
        self.detail.clear();
        let shaping = self.options.shaping;
        if shaping.keep_detail > 0.0 && shaping.mode != Combine::Add {
            self.detail = combine::detail(&self.heights, GRID);
        }
        self.mask = self.options.masks.grid(&self.heights, self.origin).map(std::sync::Arc::new);
        self.texture_masked = false;
    }

    /// Limit the running stroke to a texture, once the painting is at hand.
    pub fn mask_texture(&mut self, coverage: &dyn Fn(u32, Vec2) -> f32) {
        if self.texture_masked || !self.options.masks.texture_on { return; }
        let Some(mask) = self.mask.as_mut() else { return };
        self.options.masks.with_texture(&mut std::sync::Arc::make_mut(mask)[..], self.origin, coverage);
        self.texture_masked = true;
    }

    /// Take back the part of the last dab that the mask does not allow. With a
    /// `base` the dab is measured from there (stamps), else from `previous`.
    fn apply_mask(&mut self, previous: &[f32], from_base: bool) {
        let Some(mask) = self.mask.clone() else { return };
        let dabbed = self.heights.clone();
        let base = if from_base { self.before_stroke.as_deref() } else { None };
        for (i, height) in self.heights.iter_mut().enumerate() {
            let from = base.map_or(previous[i], |b| b[i]);
            if mask[i] < 1.0 && *height != from {
                *height = quantize(from + (*height - from) * mask[i]);
            }
        }
        if self.heights != dabbed { self.absorb(&dabbed); }
    }

    /// Interactive click-hold-drag Stamp tool: keeps the stamp anchored at the initial
    /// click position and scales the geometry height directly from the mouse drag strength.
    pub fn stamp_drag(&mut self, radius: f32, delta_height: f32,
        hardness: f32, falloff: f32, shape_mode: usize,
        restricted_cell: Option<usize>, custom_tip: bool) -> bool {
        let (Some(anchor), Some(base)) = (self.stamp_anchor, self.before_stroke.as_ref()) else {
            return false;
        };
        if !self.is_ready() { return false; }
        let radius_grid = (radius * 0.5).max(0.5);
        let centres: Vec<Vec2> = self.options.symmetry.points(anchor, self.origin).into_iter()
            .map(|p| (p - self.origin + Vec2::splat(256.0)) * 0.5).collect();
        let low = centres.iter().fold(Vec2::MAX, |a, &c| a.min(c)) - Vec2::splat(radius_grid);
        let high = centres.iter().fold(Vec2::MIN, |a, &c| a.max(c)) + Vec2::splat(radius_grid);
        if high.x < 0.0 || high.y < 0.0 || low.x > 256.0 || low.y > 256.0 { return false; }
        let (x0, z0) = (low.x.floor().max(0.0) as usize, low.y.floor().max(0.0) as usize);
        let (x1, z1) = (high.x.ceil().min(256.0) as usize, high.y.ceil().min(256.0) as usize);
        let turn = Vec2::from_angle(-self.options.angle.to_radians());
        let stamp_shape = self.stamp_shape;
        let tip = |u: f32, v: f32| crate::brush_profile::sample_tip_uv(u, v);
        let previous = self.heights.clone();
        for z in z0..=z1 {
            for x in x0..=x1 {
                let i = z * GRID + x;
                if !self.present[i] { continue; }
                let cell = (z.min(255) / 16) * 16 + (x.min(255) / 16);
                if restricted_cell.is_some_and(|c| c != cell) { continue; }
                // Where images overlap, the strongest one counts.
                let mut rise = 0.0_f32;
                for &centre in &centres {
                    let offset = Vec2::new(x as f32, z as f32) - centre;
                    let d = if shape_mode == 1 { offset.abs().max_element() } else { offset.length() };
                    if d >= radius_grid { continue; }
                    let mut influence = if shape_mode == 2 {
                        1.0
                    } else {
                        crate::brush_profile::influence(d, radius_grid, hardness, falloff)
                    };
                    // The image shape is its own tip.
                    if custom_tip && stamp_shape != StampShape::Image {
                        let uv = offset / radius_grid * 0.5 + Vec2::splat(0.5);
                        influence *= tip(uv.x, uv.y);
                    }
                    let local = turn.rotate(offset / radius_grid);
                    let part = crate::shaping::stamp_profile(stamp_shape, local, &tip) * influence;
                    if part.abs() > rise.abs() { rise = part; }
                }
                let shaping = self.options.shaping;
                let mode = if delta_height < 0.0 { shaping.mode.flipped() } else { shaping.mode };
                self.heights[i] = quantize(shaping.height_at(mode, base[i], self.start_height,
                    delta_height * rise, rise.abs() * 6.0, self.detail.get(i).copied().unwrap_or(0.0)));
            }
        }
        self.absorb(&previous);
        self.apply_mask(&previous, true);
        let modified = self.heights != previous;
        if modified { self.revision = self.revision.wrapping_add(1); }
        modified
    }

    /// Heights of the points of this tile inside a range, by world position.
    pub fn read_points(&self, (low, high): (Key, Key), out: &mut Heights) {
        if !self.is_ready() { return; }
        for i in self.indices(low, high) {
            out.insert(area_ops::key(self.world_of(i)), self.heights[i]);
        }
    }

    /// Set the listed points, as part of a stroke. Protected ground stays.
    pub fn write_points(&mut self, points: &Heights) -> bool {
        if !self.is_ready() { return false; }
        let Some((low, high)) = area_ops::bounds(points.keys()) else { return false };
        self.begin_stroke(self.origin);
        let previous = self.heights.clone();
        for i in self.indices(low, high) {
            let at = self.world_of(i);
            if self.options.masks.is_protected(at) { continue; }
            if let Some(&height) = points.get(&area_ops::key(at)) {
                self.heights[i] = quantize(height);
            }
        }
        if self.heights == previous { return false; }
        self.absorb(&previous);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    fn world_of(&self, i: usize) -> Vec2 {
        self.origin - Vec2::splat(256.0) + Vec2::new((i % GRID) as f32, (i / GRID) as f32) * 2.0
    }

    /// Present points of this tile whose position lies in the range.
    fn indices(&self, low: Key, high: Key) -> Vec<usize> {
        let corner = area_ops::key(self.origin - Vec2::splat(256.0));
        let range = |a: i32, b: i32, c: i32| (a - c).max(0)..=(b - c).min(GRID as i32 - 1);
        range(low.1, high.1, corner.1)
            .flat_map(|z| range(low.0, high.0, corner.0).map(move |x| z as usize * GRID + x as usize))
            .filter(|&i| self.present[i]).collect()
    }

    /// A passing tile of 512 m around `centre` holding the loaded `points`, so
    /// a brush that looks at neighbours does not stop at tile borders.
    pub fn window(&self, centre: Vec2, points: &std::collections::HashMap<Key, (f32, f32)>) -> TerrainEdit {
        let mut window = TerrainEdit { options: self.options.clone(), ..Default::default() };
        // Masks and texture rules belong to the real tiles.
        window.options.masks = Default::default();
        window.options.follow_rules = None;
        let mut grid = HeightGrid { heights: vec![0.0; GRID * GRID], present: vec![false; GRID * GRID],
            cells: 256, min: 0.0, max: 0.0 };
        for i in 0..GRID * GRID {
            let at = centre - Vec2::splat(256.0) + Vec2::new((i % GRID) as f32, (i / GRID) as f32) * 2.0;
            if let Some(&(height, _)) = points.get(&area_ops::key(at)) {
                grid.heights[i] = height;
                grid.present[i] = true;
            }
        }
        window.load_from_grid(Path::new("brush-window"), &grid, centre);
        // Rain falls differently with every change.
        window.revision = self.revision;
        window
    }

    /// Height now and before the running stroke for every point in a range.
    pub fn read_stroke(&self, (low, high): (Key, Key), out: &mut std::collections::HashMap<Key, (f32, f32)>) {
        if !self.is_ready() { return; }
        for i in self.indices(low, high) {
            let base = self.before_stroke.as_ref().map_or(self.heights[i], |b| b[i]);
            out.entry(area_ops::key(self.world_of(i))).or_insert((self.heights[i], base));
        }
    }

    /// Correct points of the running stroke; a tile without one is left alone.
    pub fn correct_stroke(&mut self, points: &Heights, masked: bool) -> bool {
        if !self.is_ready() || self.before_stroke.is_none() { return false; }
        let Some((low, high)) = area_ops::bounds(points.keys()) else { return false };
        let previous = self.heights.clone();
        for i in self.indices(low, high) {
            if let Some(&height) = points.get(&area_ops::key(self.world_of(i))) {
                let share = self.mask.as_ref().filter(|_| masked).map_or(1.0, |m| m[i]);
                self.heights[i] = quantize(previous[i] + (height - previous[i]) * share);
            }
        }
        if self.heights == previous { return false; }
        self.absorb(&previous);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Change the in-memory height grid only; native AREA bytes are not mutated here.
    #[allow(dead_code)]
    pub fn brush(&mut self, point: Vec2, radius: f32, strength: f32,
        hardness: f32, falloff: f32, dt: f32, mode: BrushMode) -> bool {
        self.brush_ext(point, radius, strength, hardness, falloff, dt, mode, 0, None, false)
    }

    pub fn brush_ext(&mut self, point: Vec2, radius: f32, strength: f32,
        hardness: f32, falloff: f32, dt: f32, mode: BrushMode,
        shape_mode: usize, restricted_cell: Option<usize>, custom_tip: bool) -> bool {
        let Some(previous) = self.mask.is_some().then(|| self.heights.clone()) else {
            return self.dab(point, radius, strength, hardness, falloff, dt, mode, shape_mode,
                restricted_cell, custom_tip);
        };
        let revision = self.revision;
        self.dab(point, radius, strength, hardness, falloff, dt, mode, shape_mode, restricted_cell, custom_tip);
        if mode != BrushMode::Raise || self.options.shaping.plain() {
            self.apply_mask(&previous, false);
        }
        let modified = self.heights != previous;
        // Rain needs a new revision every frame to fall differently.
        if !modified && mode != BrushMode::Rain { self.revision = revision; }
        modified
    }

    #[allow(clippy::too_many_arguments)]
    fn dab(&mut self, point: Vec2, radius: f32, strength: f32,
        hardness: f32, falloff: f32, dt: f32, mode: BrushMode,
        shape_mode: usize, restricted_cell: Option<usize>, custom_tip: bool) -> bool {
        if !self.is_ready() || self.before_stroke.is_none() { return false; }
        let cx = (point.x - self.origin.x + 256.0) * 0.5;
        let cz = (point.y - self.origin.y + 256.0) * 0.5;
        let radius_grid = (radius * 0.5).max(0.5);
        let x0 = ((cx-radius_grid).floor() as isize).max(0) as usize;
        let x1 = ((cx+radius_grid).ceil() as isize).min(256) as usize;
        let z0 = ((cz-radius_grid).floor() as isize).max(0) as usize;
        let z1 = ((cz+radius_grid).ceil() as isize).min(256) as usize;
        if cx+radius_grid < 0.0 || cz+radius_grid < 0.0 || x0 > x1 || z0 > z1 { return false; }
        if mode == BrushMode::Rain {
            return self.rain(Vec2::new(cx, cz), radius_grid, (x0, x1, z0, z1), strength * dt, hardness, falloff,
                shape_mode, restricted_cell, custom_tip);
        }
        if mode == BrushMode::Erode {
            return self.erode(cx, cz, radius_grid, (x0, x1, z0, z1), strength, hardness, falloff,
                shape_mode, restricted_cell, custom_tip);
        }
        let source = matches!(mode, BrushMode::Smooth | BrushMode::Sharpen | BrushMode::Pinch | BrushMode::Smudge)
            .then(|| self.heights.clone());
        let (smudge, plane) = (self.options.smudge, self.options.plane);
        let reach = self.options.smooth_reach.clamp(1, 3);
        let (step, mix) = (self.options.terrace_step.max(0.25), self.options.terrace_mix.clamp(0.0, 1.0));
        let (noise_kind, noise_size) = (self.options.noise_kind, self.options.noise_size);
        let stroke_base = self.before_stroke.clone();
        let stamp_shape = self.stamp_shape;
        let clone_off = self.clone_offset.unwrap_or(Vec2::ZERO);
        let flatten_target = self.flatten_target;
        let shaping = self.options.shaping;
        let previous = (!self.layers.is_empty()).then(|| self.heights.clone());
        let mut modified = false;
        for z in z0..=z1 {
            for x in x0..=x1 {
                let i = z*GRID+x;
                if !self.present[i] { continue; }
                let cell = (z.min(255) / 16) * 16 + (x.min(255) / 16);
                if restricted_cell.is_some_and(|c| c != cell) { continue; }
                let dx = x as f32 - cx;
                let dz = z as f32 - cz;
                let d = if shape_mode == 1 {
                    dx.abs().max(dz.abs())
                } else {
                    Vec2::new(dx, dz).length()
                };
                if d >= radius_grid { continue; }
                let mut influence = if shape_mode == 2 {
                    1.0
                } else {
                    crate::brush_profile::influence(d, radius_grid, hardness, falloff)
                };
                if custom_tip {
                    let u = (dx / radius_grid) * 0.5 + 0.5;
                    let v = (dz / radius_grid) * 0.5 + 0.5;
                    influence *= crate::brush_profile::sample_tip_uv(u, v);
                }
                let old = self.heights[i];
                let amount = strength.abs().clamp(0.0, 30.0)*dt.clamp(0.0, 0.1)*influence;
                let new = match mode {
                    // A shape drawn along the stroke, joined to the ground it started on.
                    BrushMode::Raise if !shaping.plain() => {
                        self.cover[i] = self.cover[i].max(influence);
                        let join = if strength < 0.0 { shaping.mode.flipped() } else { shaping.mode };
                        let base = stroke_base.as_ref().map_or(old, |b| b[i]);
                        let rise = shaping.height * strength.signum() * self.cover[i];
                        let joined = shaping.height_at(join, base, self.start_height, rise,
                            self.cover[i] * 3.0, self.detail.get(i).copied().unwrap_or(0.0));
                        // Masked from the stroke base: masking again each frame would creep.
                        base + (joined - base) * self.mask.as_ref().map_or(1.0, |m| m[i])
                    }
                    BrushMode::Raise => old + strength.signum()*amount*4.0,
                    BrushMode::Flatten => {
                        approach(old, flatten_target.unwrap_or(old), amount.clamp(0.0, 1.0), influence)
                    }
                    BrushMode::Smooth => {
                        let src = source.as_ref().unwrap();
                        let mut sum = 0.0;
                        let mut count = 0.0;
                        for nz in z.saturating_sub(reach)..=(z+reach).min(256) {
                            for nx in x.saturating_sub(reach)..=(x+reach).min(256) {
                                let ni=nz*GRID+nx;
                                if !self.present[ni] { continue; }
                                let weight = self.options.smooth_limit.map_or(1.0, |limit| {
                                    let delta = (src[ni] - old) / limit.max(0.125);
                                    (1.0 - delta * delta).max(0.0).powi(2)
                                });
                                sum += src[ni] * weight;
                                count += weight;
                            }
                        }
                        if count > 0.0 {
                            old + (sum/count-old)*amount.clamp(0.0,1.0)
                        } else { old }
                    }
                    BrushMode::Noise => {
                        let at = self.origin - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 2.0;
                        old+terrain_tools::noise(at, noise_size, noise_kind)*amount*8.0
                    }
                    BrushMode::Terrace => {
                        let base_h = stroke_base.as_ref().map(|b| b[i]).unwrap_or(old);
                        let origin = self.options.terrace_origin;
                        let stepped = origin + ((base_h - origin) / step).floor() * step;
                        let goal = base_h + (stepped - base_h) * mix;
                        approach(old, goal, (amount * 4.0).clamp(0.0, 1.0), influence)
                    }
                    BrushMode::Erode | BrushMode::Rain => old,
                    BrushMode::Clone => {
                        let wx = self.origin.x - 256.0 + x as f32 * 2.0;
                        let wz = self.origin.y - 256.0 + z as f32 * 2.0;
                        let sample_pos = Vec2::new(wx, wz) + clone_off;
                        let target_h = stroke_base.as_ref()
                            .and_then(|base| self.height_bilinear_from(base, sample_pos))
                            .unwrap_or(old);
                        old + (target_h - old) * (amount * 2.5).clamp(0.0, 1.0)
                    }
                    BrushMode::Sharpen => {
                        let src = source.as_ref().unwrap();
                        let (mut sum, mut count) = (0.0, 0.0);
                        for nz in z.saturating_sub(2)..=(z+2).min(256) {
                            for nx in x.saturating_sub(2)..=(x+2).min(256) {
                                let ni=nz*GRID+nx;
                                if self.present[ni] { sum+=src[ni]; count+=1.0; }
                            }
                        }
                        // Heights step by 1/8 m, so a gentle change would round away.
                        old + (old - sum/count)*(amount*8.0).min(1.0)
                    }
                    BrushMode::Pinch => {
                        // Heights from further out move inwards; Ctrl pushes them apart.
                        let wx = self.origin.x - 256.0 + x as f32 * 2.0;
                        let wz = self.origin.y - 256.0 + z as f32 * 2.0;
                        let pull = Vec2::new(dx, dz) * 2.0 * strength.signum() * (amount * 1.5).min(0.5);
                        source.as_ref()
                            .and_then(|src| self.height_bilinear_from(src, Vec2::new(wx, wz) + pull))
                            .unwrap_or(old)
                    }
                    BrushMode::Smudge => {
                        let wx = self.origin.x - 256.0 + x as f32 * 2.0;
                        let wz = self.origin.y - 256.0 + z as f32 * 2.0;
                        let back = smudge * influence * strength.abs().min(1.0);
                        source.as_ref()
                            .and_then(|src| self.height_bilinear_from(src, Vec2::new(wx, wz) - back))
                            .unwrap_or(old)
                    }
                    BrushMode::Plane => {
                        let [Some(a), Some(b)] = plane else { continue };
                        let at = self.origin - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 2.0;
                        let along = Vec2::new(b.x - a.x, b.z - a.z);
                        let t = (at - Vec2::new(a.x, a.z)).dot(along) / along.length_squared().max(0.01);
                        approach(old, a.y + (b.y - a.y) * t, amount.clamp(0.0, 1.0), influence)
                    }
                    BrushMode::Stamp => {
                        let local = Vec2::new(dx, dz) / radius_grid;
                        let profile = crate::shaping::stamp_profile(stamp_shape, local,
                            &|u, v| crate::brush_profile::sample_tip_uv(u, v));
                        let base_h = stroke_base.as_ref().map(|b| b[i]).unwrap_or(old);
                        let target_h = base_h + strength * 6.0 * profile * influence;
                        old + (target_h - old) * (dt.clamp(0.0, 0.1) * 12.0).clamp(0.0, 1.0)
                    }
                };
                // Native heights are u16 with 1/8 meter resolution.
                // A drawn shape is a fixed goal; everything else adds up over frames.
                let envelope = mode == BrushMode::Raise && !shaping.plain();
                let new = if envelope { new } else { new + self.rest[i] };
                let quantized = quantize(new);
                if !envelope { self.rest[i] = (new - quantized).clamp(-0.0625, 0.0625); }
                if (old-quantized).abs()>0.00001 {
                    self.heights[i]=quantized;
                    modified=true;
                }
            }
        }
        if let Some(previous) = previous { self.absorb(&previous); }
        if modified { self.revision = self.revision.wrapping_add(1); }
        modified
    }

    #[allow(clippy::too_many_arguments)]
    fn rain(&mut self, centre: Vec2, radius: f32, bounds: (usize, usize, usize, usize), amount: f32,
        hardness: f32, falloff: f32, shape_mode: usize, restricted_cell: Option<usize>, custom_tip: bool) -> bool {
        let (x0, x1, z0, z1) = bounds;
        let mut mask = vec![0.0_f32; GRID * GRID];
        for z in z0..=z1 {
            for x in x0..=x1 {
                let i = z * GRID + x;
                let cell = (z.min(255) / 16) * 16 + (x.min(255) / 16);
                if !self.present[i] || restricted_cell.is_some_and(|c| c != cell) { continue; }
                let (dx, dz) = (x as f32 - centre.x, z as f32 - centre.y);
                let d = if shape_mode == 1 { dx.abs().max(dz.abs()) } else { Vec2::new(dx, dz).length() };
                if d >= radius { continue; }
                mask[i] = if shape_mode == 2 { 1.0 } else {
                    crate::brush_profile::influence(d, radius, hardness, falloff)
                };
                if custom_tip {
                    mask[i] *= crate::brush_profile::sample_tip_uv(dx / radius * 0.5 + 0.5, dz / radius * 0.5 + 0.5);
                }
            }
        }
        let drops = ((radius * radius * amount.abs() * 2.0) as usize).clamp(2, 300);
        let before = self.heights.clone();
        terrain_tools::rain(&mut self.heights, GRID, &mask, centre, radius, drops, self.revision);
        self.round_changes(&before);
        self.absorb(&before);
        // The next frame must rain differently even if this one changed nothing.
        self.revision = self.revision.wrapping_add(1);
        self.heights != before
    }

    fn round_changes(&mut self, before: &[f32]) {
        for ((height, rest), old) in self.heights.iter_mut().zip(&mut self.rest).zip(before) {
            if height != old {
                let value = *height + *rest;
                *height = quantize(value);
                *rest = (value - *height).clamp(-0.0625, 0.0625);
            }
        }
    }

    /// Keep the rounding rest of a passing window from frame to frame.
    pub fn load_rest(&mut self, from: &std::collections::HashMap<Key, f32>) {
        for i in 0..self.rest.len() {
            if self.present[i] {
                self.rest[i] = from.get(&area_ops::key(self.world_of(i))).copied().unwrap_or(0.0);
            }
        }
    }
    pub fn save_rest(&self, to: &mut std::collections::HashMap<Key, f32>) {
        for (i, &rest) in self.rest.iter().enumerate() {
            if self.present[i] && rest != 0.0 { to.insert(area_ops::key(self.world_of(i)), rest); }
        }
    }

    /// Level the ground into a flat pad of `radius` with a slope of `skirt`
    /// metres around it.
    pub fn pad(&mut self, centre: Vec2, radius: f32, skirt: f32, height: f32) -> bool {
        if !self.is_ready() || self.before_stroke.is_none() { return false; }
        let before = self.heights.clone();
        for z in 0..GRID {
            for x in 0..GRID {
                let i = z * GRID + x;
                if !self.present[i] { continue; }
                let at = self.origin - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 2.0;
                let weight = terrain_tools::path_weight(at.distance(centre), radius * 2.0, skirt);
                if weight > 0.0 {
                    self.heights[i] = quantize(self.heights[i] + (height - self.heights[i]) * weight);
                }
            }
        }
        if self.heights == before { return false; }
        self.absorb(&before);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    /// Replace the heights of the tile with an imported raster, as one undo step.
    pub fn import_heights(&mut self, heights: &[f32]) -> bool {
        if !self.is_ready() || heights.len() != GRID * GRID { return false; }
        self.end_stroke();
        let point = self.origin;
        self.begin_stroke(point);
        let before = self.heights.clone();
        for (i, height) in heights.iter().enumerate() {
            if self.present[i] {
                self.heights[i] = quantize(*height);
            }
        }
        let changed = self.heights != before;
        if changed {
            self.absorb(&before);
            self.revision = self.revision.wrapping_add(1);
        }
        self.end_stroke();
        changed
    }

    fn erode(&mut self, cx: f32, cz: f32, radius: f32, bounds: (usize, usize, usize, usize),
        strength: f32, hardness: f32, falloff: f32, shape_mode: usize,
        restricted_cell: Option<usize>, custom_tip: bool) -> bool {
        let (x0, x1, z0, z1) = bounds;
        let mut mask = Vec::new();
        for z in z0..=z1 {
            for x in x0..=x1 {
                let i = z * GRID + x;
                let cell = (z.min(255) / 16) * 16 + (x.min(255) / 16);
                if !self.present[i] || restricted_cell.is_some_and(|c| c != cell) { continue; }
                let (dx, dz) = (x as f32 - cx, z as f32 - cz);
                let d = if shape_mode == 1 { dx.abs().max(dz.abs()) } else { Vec2::new(dx, dz).length() };
                if d >= radius { continue; }
                let mut influence = if shape_mode == 2 { 1.0 } else {
                    crate::brush_profile::influence(d, radius, hardness, falloff)
                };
                if custom_tip {
                    influence *= crate::brush_profile::sample_tip_uv(dx / radius * 0.5 + 0.5, dz / radius * 0.5 + 0.5);
                }
                mask.push((i, influence * strength.abs().min(1.0)));
            }
        }
        let before = self.heights.clone();
        for _ in 0..4 {
            terrain_tools::erode(&mut self.heights, &self.present, GRID, 2.0, self.options.talus, &mask);
        }
        self.round_changes(&before);
        self.absorb(&before);
        let modified = self.heights != before;
        if modified { self.revision = self.revision.wrapping_add(1); }
        modified
    }

    /// Press the ground onto the path spline, as one undo step.
    /// Give the active path layer the points and settings of the path tool.
    pub fn update_path_layer(&mut self) {
        if !self.is_ready() || self.options.path.len() < 2 || self.layers.active_path().is_none() { return; }
        let shape = PathShape::of(&self.options);
        self.change_layers(true, |stack, _, origin| { stack.set_path(shape, origin); });
    }

    /// Choose the layer the brushes write to; a path layer also fills the path tool.
    pub fn select_layer(&mut self, active: usize) {
        self.end_stroke();
        self.layers.active = active.min(self.layers.layers.len());
        if let Some(shape) = self.layers.active_path().cloned() {
            shape.load_into(&mut self.options);
        }
    }

    /// The path as its own layer, which can be moved or removed later.
    pub fn add_path_layer(&mut self) {
        if !self.is_ready() || self.options.path.len() < 2 { return; }
        let shape = PathShape::of(&self.options);
        self.change_layers(true, |stack, heights, origin| stack.add_path(heights, shape, origin));
    }

    /// Press the ground onto the path spline, as one undo step.
    pub fn apply_path(&mut self, samples: &[Vec3]) -> bool {
        if !self.is_ready() || samples.len() < 2 { return false; }
        self.end_stroke();
        let before = self.heights.clone();
        let o = &self.options;
        let widths = terrain_tools::sample_widths(&o.path, &o.path_widths, o.path_width, samples.len());
        for i in 0..self.heights.len() {
            if !self.present[i] { continue; }
            let at = self.origin - Vec2::splat(256.0) + Vec2::new((i % GRID) as f32, (i / GRID) as f32) * 2.0;
            let Some((distance, height, width)) = terrain_tools::nearest_width(samples, &widths, at)
                else { continue; };
            let weight = terrain_tools::path_weight(distance, width, o.path_falloff);
            if weight > 0.0 {
                let old = self.heights[i];
                self.heights[i] = quantize(old + (height + o.path_offset - old) * weight);
            }
        }
        let step = (before, self.layers.clone());
        self.absorb(&step.0);
        if step.0 == self.heights { return false; }
        self.push_undo(step);
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn end_stroke(&mut self) {
        let Some(before) = self.before_stroke.take() else { return; };
        self.flatten_target = None;
        self.clone_offset = None;
        self.stamp_anchor = None;
        self.mask = None;
        let layers = std::mem::take(&mut self.before_layers);
        if before == self.heights { return; }
        self.push_undo((before, layers));
    }

    pub fn undo(&mut self) -> bool {
        self.end_stroke();
        let Some((heights, layers)) = self.undo.pop() else { return false; };
        self.layers_dirty |= !self.layers.is_empty() || !layers.is_empty();
        self.redo.push((std::mem::replace(&mut self.heights, heights),
            std::mem::replace(&mut self.layers, layers)));
        self.revision=self.revision.wrapping_add(1);
        true
    }
    pub fn redo(&mut self) -> bool {
        self.end_stroke();
        let Some((heights, layers)) = self.redo.pop() else { return false; };
        self.layers_dirty |= !self.layers.is_empty() || !layers.is_empty();
        self.undo.push((std::mem::replace(&mut self.heights, heights),
            std::mem::replace(&mut self.layers, layers)));
        self.revision=self.revision.wrapping_add(1);
        true
    }

    pub fn changes(&self) -> Vec<(usize,usize,f32)> {
        if !self.is_ready() { return Vec::new(); }
        self.heights.iter().zip(&self.baseline).enumerate()
            .filter(|(i,(a,b))| self.present[*i] && (*a-*b).abs() >= 0.0625)
            .map(|(i,(h,_))| (i%GRID,i/GRID,*h))
            .collect()
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_smooth_and_offset_terraces() {
        let mut grid = HeightGrid { heights: vec![5.0; GRID * GRID], present: vec![true; GRID * GRID],
            cells: 256, min: 5.0, max: 30.0 };
        let centre = 128 * GRID + 128;
        grid.heights[centre] = 6.0;
        grid.heights[centre + 1] = 30.0;
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(Path::new("test.area"), &grid, Vec2::ZERO);
        edit.options.smooth_reach = 3;
        edit.options.smooth_limit = Some(3.0);
        edit.begin_stroke(Vec2::ZERO);
        edit.brush(Vec2::ZERO, 20.0, 10.0, 1.0, 0.0, 0.1, BrushMode::Smooth);
        edit.end_stroke();
        assert_eq!(edit.heights[centre + 1], 30.0);
        assert_eq!(edit.heights[centre], 5.0);
        edit.options.terrace_origin = 2.0;
        edit.options.terrace_mix = 1.0;
        edit.begin_stroke(Vec2::ZERO);
        edit.brush(Vec2::ZERO, 20.0, 10.0, 1.0, 0.0, 0.1, BrushMode::Terrace);
        edit.end_stroke();
        assert_eq!(edit.heights[centre], 2.0);
        assert!(edit.undo());
        assert_eq!(edit.heights[centre], 5.0);
    }

    #[test]
    fn terrace_path_and_picked_height() {
        let grid = HeightGrid { heights: vec![5.0; GRID * GRID], present: vec![true; GRID * GRID], cells: 256, min: 5.0, max: 5.0 };
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(Path::new("a.area"), &grid, Vec2::ZERO);
        edit.options.terrace_step = 4.0;
        edit.options.terrace_mix = 1.0;
        edit.begin_stroke(Vec2::ZERO);
        for _ in 0..20 { edit.brush(Vec2::ZERO, 20.0, 2.0, 1.0, 0.0, 0.1, BrushMode::Terrace); }
        edit.end_stroke();
        assert_eq!(edit.surface_height(Vec2::ZERO), Some(4.0));

        edit.options.flatten_height = Some(12.0);
        edit.begin_stroke(Vec2::ZERO);
        for _ in 0..20 { edit.brush(Vec2::ZERO, 20.0, 2.0, 1.0, 0.0, 0.1, BrushMode::Flatten); }
        edit.end_stroke();
        assert_eq!(edit.surface_height(Vec2::ZERO), Some(12.0));

        let ramp = terrain_tools::spline(&[Vec3::new(-100.0, 5.0, 100.0), Vec3::new(100.0, 25.0, 100.0)]);
        assert!(edit.apply_path(&ramp));
        assert_eq!(edit.surface_height(Vec2::new(0.0, 100.0)), Some(15.0));
        assert_eq!(edit.surface_height(Vec2::new(0.0, 130.0)), Some(5.0));
        assert!(edit.undo());
        assert_eq!(edit.surface_height(Vec2::new(0.0, 100.0)), Some(5.0));
        // Settings survive loading another tile.
        edit.load_from_grid(Path::new("b.area"), &grid, Vec2::ZERO);
        assert_eq!(edit.options.flatten_height, Some(12.0));
    }

    #[test]
    fn brushes_write_into_layers_that_survive_tiles_and_saving() {
        let grid = HeightGrid { heights: vec![0.0; GRID * GRID], present: vec![true; GRID * GRID], cells: 256, min: 0.0, max: 0.0 };
        let folder = std::env::temp_dir().join(format!("paraworld-layers-{}", std::process::id()));
        let tile = folder.join("a.area");
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(&tile, &grid, Vec2::ZERO);
        let raise = |edit: &mut TerrainEdit| {
            edit.begin_stroke(Vec2::ZERO);
            assert!(edit.brush(Vec2::ZERO, 20.0, 2.0, 1.0, 0.0, 0.1, BrushMode::Raise));
            edit.end_stroke();
        };
        edit.change_layers(true, |stack, heights, _| stack.add_sculpt(heights));
        raise(&mut edit);
        let top = edit.surface_height(Vec2::ZERO).unwrap();
        assert!(top > 0.0);
        edit.change_layers(true, |stack, _, _| stack.layers[0].visible = false);
        assert_eq!(edit.surface_height(Vec2::ZERO), Some(0.0));
        assert!(edit.undo());
        assert_eq!(edit.surface_height(Vec2::ZERO), Some(top));

        edit.load_from_grid(&folder.join("b.area"), &grid, Vec2::ZERO);
        assert!(edit.layers.is_empty());
        edit.save_layers(&|source| Some(source.to_owned())).unwrap();
        let stack = LayerStack::from_bytes(&std::fs::read(layer_file(&tile)).unwrap(), Vec2::ZERO).unwrap();
        let saved = HeightGrid { heights: (0..GRID * GRID).map(|i| stack.height(i)).collect(), ..grid };
        let mut again = TerrainEdit::default();
        again.load_from_grid(&tile, &saved, Vec2::ZERO);
        assert_eq!(again.layers.layers.len(), 1);
        again.flatten_layers();
        assert_eq!(again.surface_height(Vec2::ZERO), Some(top));
        again.save_layers(&|source| Some(source.to_owned())).unwrap();
        assert!(!layer_file(&tile).exists());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn missing_session_rejects_strokes_and_writes() {
        let mut session=TerrainEdit::default();
        assert!(!session.brush(Vec2::ZERO, 10.0, 1.0, 0.58, 0.5, 0.1, BrushMode::Raise));
        assert_eq!(session.changes().len(),0);
        assert!(!session.undo());
    }
    #[test]
    fn clone_and_stamp_modes_modify_heights_and_undo() {
        use wildstar_formats::area::builder::AreaBuilder;
        let mut heights = vec![0.0f32; GRID * GRID];
        for z in 20..40 {
            for x in 20..40 {
                heights[z * GRID + x] = 12.0;
            }
        }
        let raw = AreaBuilder::flat(0.0, 0).with_heights(heights).build().unwrap();
        let area = RawArea::from_bytes(raw).unwrap();
        let mut session = TerrainEdit::default();
        session.load(Path::new("test.4040.area"), &area, Vec2::ZERO);

        // Click-hold-drag Stamp test
        let target = Vec2::new(50.0, 50.0);
        session.begin_stroke(target);
        assert!(session.stamp_drag(16.0, 8.0, 0.5, 0.5, 0, None, false));
        let peak_8 = session.surface_height(target).unwrap();
        assert!(peak_8 > 5.0);
        // Dragging further increases strength; dragging negative carves below baseline
        assert!(session.stamp_drag(16.0, 16.0, 0.5, 0.5, 0, None, false));
        let peak_16 = session.surface_height(target).unwrap();
        assert!(peak_16 > peak_8);
        assert!(session.stamp_drag(16.0, -6.0, 0.5, 0.5, 0, None, false));
        assert!(session.surface_height(target).unwrap() < 0.0);
        session.end_stroke();
        assert!(session.has_changes());
        assert!(session.undo());
        assert!(!session.has_changes());

        // Clone test: sample from (20..40) grid -> world (-256 + 30*2 = -196)
        let src_world = Vec2::new(-196.0, -196.0);
        session.set_clone_anchor(src_world);
        session.begin_stroke(Vec2::ZERO);
        assert!(session.brush(Vec2::ZERO, 16.0, 2.0, 0.8, 0.5, 0.08, BrushMode::Clone));
        session.end_stroke();
        assert!(session.has_changes());
    }
}

#[cfg(test)]
mod raycast_tests {
    use super::*;

    #[test]
    fn reshaping_is_reported_once_and_undo_reverses_it() {
        let grid = HeightGrid { heights: vec![0.0; GRID * GRID], present: vec![true; GRID * GRID], cells: 256, min: 0.0, max: 0.0 };
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(Path::new("a.area"), &grid, Vec2::ZERO);
        assert!(edit.take_reshaped().is_none());
        edit.begin_stroke(Vec2::ZERO);
        assert!(edit.brush(Vec2::ZERO, 20.0, 1.0, 0.5, 0.5, 0.1, BrushMode::Raise));
        edit.end_stroke();
        let before = edit.take_reshaped().unwrap();
        let rise = edit.rise_since(&before, Vec2::ZERO).unwrap();
        assert!(rise > 0.0 && edit.take_reshaped().is_none());
        assert_eq!(edit.rise_since(&before, Vec2::new(200.0, 0.0)), Some(0.0));
        assert!(edit.undo());
        let before = edit.take_reshaped().unwrap();
        assert_eq!(edit.rise_since(&before, Vec2::ZERO), Some(-rise));
    }

    /// A grazing ray that cuts only the top of a one-vertex-wide ridge.
    #[test]
    fn a_thin_crest_is_not_stepped_over() {
        let mut heights = vec![0.0; GRID * GRID];
        for z in 0..GRID {
            heights[z * GRID + 128] = 20.0;
        }
        let present = vec![true; GRID * GRID];
        // The ridge stands at x = 0; the ray passes it at height 17 and falls slowly.
        let direction = Dir3::new(Vec3::new(1.0, -0.02, 0.0)).unwrap();
        for start in 0..15 {
            let x = -100.0 - start as f32 * 0.1;
            let ray = Ray3d::new(Vec3::new(x, 17.0 - x * 0.02, 1.0), direction);
            let hit = raycast_height_grid(&heights, &present, Vec2::ZERO, ray).unwrap();
            assert!(hit.x.abs() < 0.5, "start {start}: {hit}");
        }
    }
}

#[cfg(test)]
mod combine_tests {
    use super::*;
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn overlapping_strokes_neither_stack_nor_spike() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(Path::new("combine-test.area"), &area, Vec2::splat(256.0));
        let at = Vec2::new(100.0, 100.0);
        let stroke = |edit: &mut TerrainEdit, at: Vec2| {
            edit.begin_stroke(at);
            for _ in 0..30 { edit.brush_ext(at, 30.0, 2.0, 0.2, 1.0, 0.1, BrushMode::Raise, 0, None, false); }
            edit.end_stroke();
        };
        // Building up with a slope limit stays below that slope.
        edit.options.shaping.max_slope = Some(45.0);
        stroke(&mut edit, at);
        let rise = edit.surface_height(at).unwrap() - edit.surface_height(at + Vec2::X * 2.0).unwrap();
        assert!(rise <= 2.2, "{rise}");
        assert!(edit.undo());
        // Two merged hills from the same level do not add up where they cross.
        edit.options.shaping = crate::combine::Shaping { mode: Combine::Raise, height: 8.0, level: Some(10.0),
            max_slope: None, ..Default::default() };
        stroke(&mut edit, at);
        stroke(&mut edit, at + Vec2::X * 20.0);
        for x in 0..=10 {
            let h = edit.surface_height(at + Vec2::X * x as f32 * 2.0).unwrap();
            assert!(h <= 18.01, "{h}");
        }
        assert!((edit.surface_height(at).unwrap() - 18.0).abs() < 0.2);
    }
}
