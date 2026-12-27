//! Sculpt layers that span a whole zone. Every tile holds its own part of such
//! a layer in its layer stack, tagged with the layer's id; the list of the map
//! (`zone.layers` beside the tiles) says how the layer looks everywhere. Loaded
//! tiles follow a change at once, all others when they are loaded or the zone
//! is saved. Zone layers lie above the layers that belong to a single tile.
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy_egui::egui;
use wildstar_formats::area::RawArea;
use wildstar_formats::zone::ZoneTileCoords;

use crate::clutter_paint::ClutterPaint;
use crate::cross_tile::origin_of;
use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_layers::{Blend, LayerStack};
use crate::terrain_paint::TerrainPaint;

const MAGIC: &[u8; 4] = b"PWZL";
const FILE: &str = "zone.layers";

/// What became of a layer that is no longer in the list. Tiles that were not
/// loaded at the time still have to follow.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gone {
    Removed,
    /// Its shape stays as part of the ground below it.
    Baked,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ZoneLayer {
    pub id: u64,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub locked: bool,
    pub blend: Blend,
    pub gone: Option<Gone>,
}

impl ZoneLayer {
    pub fn blocked(&self) -> Option<&'static str> {
        if self.locked { Some("The chosen zone layer is locked.") }
        else if !self.visible || self.opacity < 0.05 { Some("The chosen zone layer is hidden.") }
        else { None }
    }
}

#[derive(Default)]
pub struct ZoneLayers {
    /// Bottom first, with those that are gone.
    list: Vec<ZoneLayer>,
    /// Folder of the map the list was read for.
    of: Option<PathBuf>,
    /// The list differs from its file, so tiles that are not loaded may lag behind.
    changed: bool,
    /// Loaded tiles known to follow the list.
    checked: HashSet<ZoneTileCoords>,
    pub note: Option<String>,
}

impl ZoneLayers {
    pub fn living(&self) -> impl DoubleEndedIterator<Item = &ZoneLayer> {
        self.list.iter().filter(|l| l.gone.is_none())
    }
    fn find(&self, id: u64) -> Option<&ZoneLayer> { self.list.iter().find(|l| l.id == id) }
    fn alive(&mut self, id: u64) -> Option<&mut ZoneLayer> {
        self.list.iter_mut().find(|l| l.id == id && l.gone.is_none())
    }

    /// Whether the ground of a tile would change, or its layers are unknown here.
    fn differs(&self, stack: &LayerStack) -> bool {
        stack.layers.iter().filter(|l| l.zone != 0).any(|l| self.find(l.zone).is_none_or(|e|
            e.gone.is_some() || e.visible != l.visible || e.opacity != l.opacity || e.blend != l.blend))
    }

    /// Take in layers of a tile that the list does not know, for example of a
    /// tile copied from another map or after the list was lost.
    fn adopt(&mut self, stack: &LayerStack) {
        for layer in stack.layers.iter().filter(|l| l.zone != 0) {
            if self.find(layer.zone).is_some() || layer.is_flat() { continue; }
            self.list.push(ZoneLayer { id: layer.zone, name: layer.name.clone(), visible: layer.visible,
                opacity: layer.opacity, locked: layer.locked, blend: layer.blend, gone: None });
            self.changed = true;
        }
    }

    /// Bring the zone layers of one tile in line with the list.
    fn apply(&self, stack: &mut LayerStack) {
        for i in (0..stack.layers.len()).rev() {
            let layer = &mut stack.layers[i];
            if layer.zone == 0 { continue; }
            let Some(entry) = self.find(layer.zone) else {
                if layer.is_flat() { stack.remove(i); }
                continue;
            };
            (layer.visible, layer.opacity, layer.blend) = (entry.visible, entry.opacity, entry.blend);
            layer.locked = entry.locked;
            layer.name.clone_from(&entry.name);
            match entry.gone {
                Some(Gone::Removed) => stack.remove(i),
                Some(Gone::Baked) => stack.bake(i),
                None => {}
            }
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(1u32.to_le_bytes());
        out.extend((self.list.len() as u32).to_le_bytes());
        for layer in &self.list {
            out.extend(layer.id.to_le_bytes());
            out.extend((layer.name.len() as u32).to_le_bytes());
            out.extend(layer.name.as_bytes());
            out.extend(layer.opacity.to_le_bytes());
            out.extend([layer.visible as u8, layer.locked as u8, layer.blend as u8,
                match layer.gone { None => 0, Some(Gone::Removed) => 1, Some(Gone::Baked) => 2 }]);
        }
        out
    }

    fn from_bytes(bytes: &[u8]) -> Option<Vec<ZoneLayer>> {
        let mut at = 0usize;
        let mut take = |n: usize| {
            let part = bytes.get(at..at.checked_add(n)?)?;
            at += n;
            Some(part)
        };
        if take(4)? != MAGIC || take(4)? != 1u32.to_le_bytes() { return None; }
        let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
        if count > 4096 { return None; }
        (0..count).map(|_| {
            let id = u64::from_le_bytes(take(8)?.try_into().ok()?);
            let length = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
            let name = String::from_utf8(take(length)?.to_vec()).ok()?;
            let opacity = f32::from_le_bytes(take(4)?.try_into().ok()?);
            let flags = take(4)?;
            Some(ZoneLayer { id, name, opacity, visible: flags[0] != 0, locked: flags[1] != 0,
                blend: *[Blend::Add, Blend::RaiseOnly, Blend::LowerOnly].get(flags[2] as usize)?,
                gone: *[None, Some(Gone::Removed), Some(Gone::Baked)].get(flags[3] as usize)? })
        }).collect()
    }

    /// Read the list of the map in `folder`; the editor's own copy wins.
    fn open(&mut self, folder: &Path) {
        *self = Self { of: Some(folder.to_owned()), ..default() };
        let own = crate::debug_client::folder().zip(folder.file_name())
            .map(|(game, name)| game.join("Map").join(name).join(FILE));
        let Some(bytes) = own.and_then(|f| std::fs::read(f).ok())
            .or_else(|| std::fs::read(folder.join(FILE)).ok()) else { return };
        match Self::from_bytes(&bytes) {
            Some(list) => self.list = list,
            None => self.note = Some("The list of zone layers is damaged; it is built again from the tiles.".into()),
        }
    }

    /// Write the list into `folder`, once the tiles that follow it are written.
    pub fn save(&mut self, folder: &Path) -> Result<(), String> {
        if !self.changed { return Ok(()); }
        let file = folder.join(FILE);
        let partial = folder.join("zone.layers.tmp");
        std::fs::write(&partial, self.to_bytes()).and_then(|()| std::fs::rename(&partial, &file))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        self.changed = false;
        Ok(())
    }
}

/// What the panel asked for.
#[derive(Clone, PartialEq, Debug)]
pub enum Request {
    Add,
    Select(u64),
    Show(u64, bool),
    Strength(u64, f32),
    Blend(u64, Blend),
    Rename(u64, String),
    Lock(u64, bool),
    Shift(u64, bool),
    Remove(u64),
    Bake(u64),
}

/// What the panel shows; refreshed every frame.
#[derive(Default)]
pub struct Panel {
    list: Vec<ZoneLayer>,
    /// A zone is open, so layers over all tiles are possible.
    pub zone: bool,
    request: Option<Request>,
    /// The strength slider while it is held.
    held: Option<(u64, f32)>,
}

impl WorldStreaming {
    /// Change the list and let every loaded tile follow. `step` files it as one
    /// undo step; without it the change must not touch the ground.
    fn change_zone(&mut self, step: bool, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
        change: impl FnOnce(&mut ZoneLayers)) {
        edit.end_stroke();
        paint.end();
        self.finish_stroke(edit, paint);
        while self.check_tile(edit) {}
        let before = self.zone.list.clone();
        change(&mut self.zone);
        if self.zone.list == before { return; }
        self.zone.changed = true;
        if step {
            for coords in self.layered_tiles(edit) {
                self.follow(coords, true, edit, paint);
            }
            self.cross.zone_before = Some(before);
            self.finish_stroke(edit, paint);
        }
        self.aim(edit);
    }

    /// Keep the chosen zone layer of the brushes up to date.
    pub(crate) fn aim(&self, edit: &mut TerrainEdit) {
        if let Some(id) = edit.zone_target.as_ref().map(|t| t.id) {
            edit.zone_target = self.zone.living().find(|l| l.id == id).cloned();
        }
    }

    /// The loaded tiles that may have layers at all.
    fn layered_tiles(&self, edit: &TerrainEdit) -> Vec<ZoneTileCoords> {
        self.loaded_tiles.iter().filter(|(c, tile)| tile.cached_heights.is_some()
            && (self.bound_tile == Some(**c) || edit.may_have_layers(&tile.path))).map(|(c, _)| *c).collect()
    }

    /// Bring one loaded tile in line with the list.
    fn follow(&mut self, coords: ZoneTileCoords, step: bool, edit: &mut TerrainEdit, paint: &TerrainPaint) {
        if self.bound_tile == Some(coords) && edit.is_ready() {
            if self.zone.differs(&edit.layers) { edit.change_layers(step, |stack, _, _| self.zone.apply(stack)); }
            return;
        }
        let Some(mut space) = self.workspace(coords, edit, paint) else { return };
        if !self.zone.differs(&space.edit.layers) {
            edit.reclaim(&mut space.edit);
            return;
        }
        space.edit.change_layers(step, |stack, _, _| self.zone.apply(stack));
        space.show_heights = true;
        if let Some(tile) = self.loaded_tiles.get_mut(&coords) { tile.cached_heights = space.edit.grid(); }
        self.cross.tiles.insert(coords, space);
    }

    /// Look at one loaded tile that was not compared with the list yet. A tile
    /// that lags behind follows without an undo step: the change was filed when
    /// it was made. Returns false when there is none left.
    fn check_tile(&mut self, edit: &mut TerrainEdit) -> bool {
        let next = self.loaded_tiles.iter().find(|(c, tile)| tile.cached_heights.is_some()
            && !self.zone.checked.contains(*c)).map(|(c, tile)| (*c, tile.path.clone()));
        let Some((coords, path)) = next else { return false };
        self.zone.checked.insert(coords);
        if self.bound_tile == Some(coords) && edit.is_ready() {
            self.zone.adopt(&edit.layers);
        } else if edit.may_have_layers(&path) {
            let mut other = TerrainEdit::default();
            if let Some(grid) = self.loaded_tiles[&coords].cached_heights.as_ref() {
                edit.lend(&mut other, &path, grid, origin_of(coords));
            }
            self.zone.adopt(&other.layers);
            let differs = self.zone.differs(&other.layers);
            edit.reclaim(&mut other);
            if !differs { return true; }
        } else {
            return true;
        }
        self.follow(coords, false, edit, &TerrainPaint::default());
        self.finish_quietly(edit);
        true
    }

    /// After undo or redo put another list in place.
    pub(crate) fn swap_zone(&mut self, list: Vec<ZoneLayer>, edit: &mut TerrainEdit) -> Vec<ZoneLayer> {
        let old = std::mem::replace(&mut self.zone.list, list);
        self.zone.changed = true;
        // Tiles loaded since then are not part of the step.
        self.zone.checked.clear();
        self.aim(edit);
        old
    }

    /// Between strokes: read the list of a newly opened map and look after new tiles.
    pub fn tend_zone(&mut self, edit: &mut TerrainEdit, paint: &TerrainPaint) {
        let Some(map) = self.active_map.as_ref() else {
            if self.zone.of.is_some() { self.zone = default(); }
            edit.zone_target = None;
            return;
        };
        if edit.stroking() || paint.stroking() || self.cross.tiles.values().any(|s| !s.done) { return; }
        if self.zone.of.as_ref() != Some(&map.dir_path) {
            let folder = map.dir_path.clone();
            self.zone.open(&folder);
            edit.zone_target = None;
        }
        let loaded = &self.loaded_tiles;
        self.zone.checked.retain(|c| loaded.contains_key(c));
        self.check_tile(edit);
        self.aim(edit);
    }

    /// Before saving: every tile of the map that is not loaded and lags behind
    /// the list is computed again from its file.
    pub fn settle_zone(&mut self, edit: &mut TerrainEdit) -> Vec<String> {
        let mut errors = Vec::new();
        while self.check_tile(edit) {}
        self.settle_saves();
        if !self.zone.changed { return errors; }
        let Some(map) = self.active_map.as_ref() else { return errors };
        let mut waiting: Vec<_> = map.tiles.iter().filter(|(c, path)| !self.loaded_tiles.contains_key(*c)
            && edit.may_have_layers(path)).map(|(c, p)| (*c, p.clone())).collect();
        waiting.sort_by_key(|(c, _)| (c.z, c.x));
        for (coords, path) in waiting {
            if let Err(error) = self.settle_tile(coords, &path, edit) {
                errors.push(format!("{}: {error}", path.display()));
            }
        }
        errors
    }

    fn settle_tile(&mut self, coords: ZoneTileCoords, path: &Path, edit: &mut TerrainEdit) -> Result<(), String> {
        let area = match self.pending.get(&coords) {
            Some((_, bytes, _)) => RawArea::from_bytes(bytes.clone())?,
            None => RawArea::from_path(path)?,
        };
        let grid = wildstar_formats::area::tile_heights(&area);
        let mut other = TerrainEdit::default();
        edit.lend(&mut other, path, &grid, origin_of(coords));
        self.zone.adopt(&other.layers);
        if self.zone.differs(&other.layers) {
            let before = other.snapshot();
            other.change_layers(false, |stack, _, _| self.zone.apply(stack));
            let changes = other.changes();
            if !changes.is_empty() {
                match crate::area_save::compose(&area, &changes, &mut TerrainPaint::default(), &ClutterPaint::default()) {
                    Ok((bytes, summary)) => {
                        self.pending.insert(coords, (path.to_owned(), bytes, format!("zone layers, {summary}")));
                    }
                    Err(error) => {
                        // Keep the layers that fit the file.
                        other.swap_step(before);
                        edit.reclaim(&mut other);
                        return Err(error);
                    }
                }
            }
        }
        edit.reclaim(&mut other);
        Ok(())
    }
}

/// Carry out what the panel asked for. Returns a name for the undo step.
pub fn run(state: &mut crate::ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> Option<&'static str> {
    streaming.tend_zone(edit, paint);
    if let Some(note) = streaming.zone.note.take() { state.status = note; }
    let mut request = state.zone_layers.request.take();
    if request.is_some() && (!edit.is_ready() || streaming.bound_tile.is_none()) {
        state.status = "Move the mouse over the terrain first.".into();
        request = None;
    }
    let label = request.and_then(|request| carry_out(request, edit, paint, streaming));
    state.zone_layers.zone = streaming.active_map.is_some();
    if !streaming.zone.living().eq(state.zone_layers.list.iter()) {
        state.zone_layers.list = streaming.zone.living().cloned().collect();
    }
    label
}

pub(crate) fn carry_out(request: Request, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming)
    -> Option<&'static str> {
    let step = !matches!(request, Request::Rename(..) | Request::Lock(..) | Request::Shift(..));
    let label = match &request {
        Request::Select(id) => {
            edit.end_stroke();
            edit.zone_target = streaming.zone.find(*id).cloned();
            return None;
        }
        Request::Add => "New zone layer",
        Request::Remove(_) => "Zone layer deleted",
        Request::Bake(_) => "Zone layer merged",
        _ => "Zone layer",
    };
    let mut added = None;
    streaming.change_zone(step, edit, paint, |zone| match request {
        Request::Add => {
            let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64);
            let layer = ZoneLayer { id, name: format!("Zone layer {}", zone.living().count() + 1), visible: true,
                opacity: 1.0, locked: false, blend: Blend::Add, gone: None };
            added = Some(layer.clone());
            zone.list.push(layer);
        }
        Request::Select(_) => {}
        Request::Show(id, visible) => if let Some(l) = zone.alive(id) { l.visible = visible; },
        Request::Strength(id, opacity) => if let Some(l) = zone.alive(id) { l.opacity = opacity.clamp(0.0, 1.0); },
        Request::Blend(id, blend) => if let Some(l) = zone.alive(id) { l.blend = blend; },
        Request::Rename(id, name) => if let Some(l) = zone.alive(id) { l.name = name; },
        Request::Lock(id, locked) => if let Some(l) = zone.alive(id) { l.locked = locked; },
        Request::Remove(id) => if let Some(l) = zone.alive(id) { l.gone = Some(Gone::Removed); },
        Request::Bake(id) => if let Some(l) = zone.alive(id) { l.gone = Some(Gone::Baked); },
        Request::Shift(id, up) => {
            let living: Vec<usize> = (0..zone.list.len()).filter(|&i| zone.list[i].gone.is_none()).collect();
            if let Some(at) = living.iter().position(|&i| zone.list[i].id == id) {
                let other = if up { at + 1 } else { at.wrapping_sub(1) };
                if let Some(&other) = living.get(other) { zone.list.swap(living[at], other); }
            }
        }
    });
    if added.is_some() { edit.zone_target = added; }
    step.then_some(label)
}

/// For pictures: a new layer with ground in it around `at`, at half strength if `half`.
pub fn try_layer(at: Vec2, half: bool, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
    streaming.tend_zone(edit, paint);
    carry_out(Request::Add, edit, paint, streaming);
    let range = (crate::area_ops::key(at - 140.0), crate::area_ops::key(at + 140.0));
    let mut heights = crate::area_tool::gather(range, edit, paint, streaming);
    for (key, height) in &mut heights {
        let near = 1.0 - crate::area_ops::world(*key).distance(at) / 130.0;
        if near > 0.0 { *height += 45.0 * near * near * (3.0 - 2.0 * near); }
    }
    crate::area_tool::write_heights(&heights, edit, paint, streaming);
    edit.end_stroke();
    streaming.finish_stroke(edit, paint);
    if half && let Some(id) = edit.zone_target.as_ref().map(|t| t.id) {
        carry_out(Request::Strength(id, 0.5), edit, paint, streaming);
    }
}

pub fn panel(ui: &mut egui::Ui, panel: &mut Panel, edit: &TerrainEdit) {
    if !panel.zone { return; }
    let target = edit.zone_target.as_ref().map(|t| t.id);
    let count = panel.list.len();
    let mut request = None;
    for (i, layer) in panel.list.iter().enumerate().rev() {
        let id = layer.id;
        ui.horizontal(|ui| {
            if ui.radio(target == Some(id), "").on_hover_text("Brush into this layer, on every tile").clicked() {
                request = Some(Request::Select(id));
            }
            let mut visible = layer.visible;
            if ui.checkbox(&mut visible, "").changed() { request = Some(Request::Show(id, visible)); }
            let mut name = layer.name.clone();
            if ui.add(egui::TextEdit::singleline(&mut name).id_salt(("zone-layer", id)).desired_width(96.0)).changed() {
                request = Some(Request::Rename(id, name));
            }
            if ui.add_enabled(i + 1 < count, egui::Button::new("^").small()).clicked() {
                request = Some(Request::Shift(id, true));
            }
            if ui.add_enabled(i > 0, egui::Button::new("v").small()).clicked() {
                request = Some(Request::Shift(id, false));
            }
            if ui.small_button("x").on_hover_text("Delete the layer on all tiles (Undo brings it back)").clicked() {
                request = Some(Request::Remove(id));
            }
        });
        if target != Some(id) { continue; }
        ui.horizontal(|ui| {
            let mut opacity = panel.held.filter(|h| h.0 == id).map_or(layer.opacity, |h| h.1);
            let slider = ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0).text("Strength"))
                .on_hover_text("All tiles follow when you let go.");
            if slider.dragged() {
                panel.held = Some((id, opacity));
            } else {
                panel.held = None;
                if opacity != layer.opacity { request = Some(Request::Strength(id, opacity)); }
            }
        });
        ui.horizontal(|ui| {
            let mut locked = layer.locked;
            if ui.checkbox(&mut locked, "Locked").changed() { request = Some(Request::Lock(id, locked)); }
            if ui.add_enabled(layer.visible && !layer.locked, egui::Button::new("Merge down").small())
                .on_hover_text("Keep the ground as it is on all tiles and drop the layer.").clicked() {
                request = Some(Request::Bake(id));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Blend");
            for (mode, name) in [(Blend::Add, "add"), (Blend::RaiseOnly, "raise only"), (Blend::LowerOnly, "lower only")] {
                if ui.selectable_label(layer.blend == mode, name).clicked() && layer.blend != mode {
                    request = Some(Request::Blend(id, mode));
                }
            }
        });
    }
    if ui.button("+ Zone layer").on_hover_text("A sculpt layer over all tiles of the zone.").clicked() {
        request = Some(Request::Add);
    }
    if request.is_some() { panel.request = request; }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cross_tile::Dab;
    use crate::terrain_edit::BrushMode;

    type Zone = (WorldStreaming, TerrainEdit, TerrainPaint, ZoneTileCoords, ZoneTileCoords);

    fn zone() -> Zone {
        let (mut streaming, edit, west, east) = crate::adjust::tests::zone();
        streaming.zone.of = Some(Default::default());
        (streaming, edit, TerrainPaint::default(), west, east)
    }

    fn ask(z: &mut Zone, request: Request) -> Option<&'static str> { carry_out(request, &mut z.1, &mut z.2, &mut z.0) }

    /// A hill on the border between the two tiles.
    fn hill(z: &mut Zone) -> Vec2 {
        let at = origin_of(z.3) + Vec2::new(256.0, 0.0);
        let dab = Dab::Height { at, radius: 30.0, power: 8.0, hardness: 0.3, falloff: 1.0, dt: 0.1,
            mode: BrushMode::Raise, shape: 0, tip: false };
        z.1.begin_stroke(at);
        for _ in 0..5 {
            z.1.brush(at, 30.0, 8.0, 0.3, 1.0, 0.1, BrushMode::Raise);
            z.0.spread(dab, &mut z.1, &z.2);
        }
        z.1.end_stroke();
        z.0.finish_stroke(&mut z.1, &mut z.2);
        at
    }

    /// Heights of the shared border vertex on both tiles.
    fn border(z: &Zone) -> (f32, f32) {
        let side = z.0.loaded_tiles[&z.4].cached_heights.as_ref().unwrap().heights[128 * 257];
        (z.1.grid().unwrap().heights[128 * 257 + 256], side)
    }

    fn id(z: &Zone) -> u64 { z.0.zone.living().next().unwrap().id }

    #[test]
    fn one_layer_spans_both_tiles_and_follows_every_change() {
        let mut z = zone();
        assert_eq!(ask(&mut z, Request::Add), Some("New zone layer"));
        let layer = id(&z);
        hill(&mut z);
        let (high, other) = border(&z);
        assert!(high > 2.0 && high == other, "{high} {other}");
        // The mouse reaches the other tile before this one was drawn again.
        z.0.save_active_edits(&z.1, &mut z.2, &ClutterPaint::default());
        z.0.draw_left_tile(&z.1);
        let left = &z.0.cross.tiles[&z.3];
        assert!(left.show_heights && left.done);
        assert_eq!(left.drawn(&z.0.loaded_tiles[&z.3]).unwrap().heights[128 * 257 + 256], high);

        let pushes = z.0.history_counts().0;
        ask(&mut z, Request::Show(layer, false));
        assert_eq!(border(&z), (0.0, 0.0));
        assert_eq!(z.0.history_counts().0, pushes + 1, "one step for all tiles");
        assert!(z.1.blocked().is_some());
        hill(&mut z);
        assert_eq!(border(&z), (0.0, 0.0), "a hidden layer takes no strokes");
        assert!(z.0.step_back(false, false, &mut z.1, &mut z.2));
        assert_eq!(border(&z), (high, high));
        assert!(z.0.zone.living().next().unwrap().visible && z.1.blocked().is_none());

        ask(&mut z, Request::Strength(layer, 0.5));
        let (a, b) = border(&z);
        assert!(a == b && (a - high / 2.0).abs() <= 0.125, "{a} {b} {high}");
        ask(&mut z, Request::Remove(layer));
        assert_eq!(border(&z), (0.0, 0.0));
        assert!(z.1.zone_target.is_none());
        for _ in 0..2 { assert!(z.0.step_back(false, false, &mut z.1, &mut z.2)); }
        assert_eq!(border(&z), (high, high));
        assert!(z.0.step_back(true, false, &mut z.1, &mut z.2));
        assert_eq!(border(&z), (a, a));

        // Merging keeps the ground, and the layer is gone from both tiles.
        ask(&mut z, Request::Bake(layer));
        assert_eq!(border(&z), (a, a));
        assert_eq!(z.0.zone.living().count(), 0);
        assert!(z.1.layers.layers.iter().all(|l| l.zone == 0));
    }

    #[test]
    fn strokes_on_the_base_stay_out_of_the_zone_layer() {
        let mut z = zone();
        ask(&mut z, Request::Add);
        let layer = id(&z);
        hill(&mut z);
        let (high, _) = border(&z);
        z.1.select_layer(0);
        hill(&mut z);
        let (both, other) = border(&z);
        assert!(both > high && both == other);
        ask(&mut z, Request::Show(layer, false));
        let (base, other) = border(&z);
        assert!(base == other && (base - (both - high)).abs() <= 0.125, "{base} {both} {high}");
    }

    #[test]
    fn a_tile_that_was_not_loaded_follows_when_it_comes_back() {
        let mut z = zone();
        ask(&mut z, Request::Add);
        let layer = id(&z);
        hill(&mut z);
        while z.0.check_tile(&mut z.1) {}
        let high = border(&z).0;
        let away = z.0.loaded_tiles.remove(&z.4).unwrap();
        z.0.zone.checked.remove(&z.4);
        ask(&mut z, Request::Show(layer, false));
        z.0.loaded_tiles.insert(z.4, away);
        assert_eq!(border(&z), (0.0, high));
        let pushes = z.0.history_counts().0;
        while z.0.check_tile(&mut z.1) {}
        assert_eq!(border(&z), (0.0, 0.0));
        assert_eq!(z.0.history_counts().0, pushes, "no step of its own");
        assert!(z.0.step_back(false, false, &mut z.1, &mut z.2));
        while z.0.check_tile(&mut z.1) {}
        assert_eq!(border(&z), (high, high));
    }

    #[test]
    fn saving_computes_tiles_that_are_not_loaded_and_the_list_survives() {
        let folder = std::env::temp_dir().join(format!("paraworld-zone-layers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut z = zone();
        // Give the second tile a real file.
        let path = folder.join("east.area");
        let bytes = wildstar_formats::area::builder::AreaBuilder::flat(0.0, 0).build().unwrap();
        {
            let tile = z.0.loaded_tiles.get_mut(&z.4).unwrap();
            let area = RawArea::from_bytes(bytes).unwrap();
            tile.path.clone_from(&path);
            tile.cached_heights = Some(wildstar_formats::area::tile_heights(&area));
            tile.raw_area = std::sync::Arc::new(area);
        }
        let east = z.4;
        z.0.active_map.as_mut().unwrap().tiles.insert(east, path.clone());
        ask(&mut z, Request::Add);
        let layer = id(&z);
        hill(&mut z);
        let height = |bytes: &[u8]| wildstar_formats::area::tile_heights(&RawArea::from_bytes(bytes.to_vec()).unwrap())
            .heights[128 * 257];
        z.0.settle_saves();
        let saved = z.0.pending[&east].1.clone();
        assert!(height(&saved) > 2.0);
        std::fs::write(&path, &saved).unwrap();
        z.1.save_layers(&|p| (p == path).then(|| p.to_owned())).unwrap();
        z.0.settle_zone(&mut z.1);
        z.0.zone.save(&folder).unwrap();

        // A new session in which the second tile is never loaded.
        let mut again = zone();
        again.0.zone.open(&folder);
        again.0.zone.of = Some(Default::default());
        assert_eq!(again.0.zone.living().next().unwrap().id, layer);
        again.0.loaded_tiles.remove(&east);
        again.0.active_map.as_mut().unwrap().tiles.insert(east, path.clone());
        ask(&mut again, Request::Show(layer, false));
        assert!(again.0.settle_zone(&mut again.1).is_empty());
        assert_eq!(height(&again.0.pending[&east].1), 0.0);
        // And back, from what is waiting to be saved.
        assert!(again.0.step_back(false, false, &mut again.1, &mut again.2));
        assert!(again.0.settle_zone(&mut again.1).is_empty());
        assert_eq!(height(&again.0.pending[&east].1), height(&saved));

        // Without the list the tile brings its layer back.
        let mut lost = zone();
        lost.0.loaded_tiles.remove(&east);
        lost.0.active_map.as_mut().unwrap().tiles.insert(east, path.clone());
        lost.0.zone.changed = true;
        assert!(lost.0.settle_zone(&mut lost.1).is_empty());
        assert_eq!(id(&lost), layer);
        assert!(!lost.0.pending.contains_key(&east));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn merging_over_a_locked_or_path_layer_keeps_the_ground() {
        let mut z = zone();
        z.1.change_layers(true, |stack, heights, _| stack.add_sculpt(heights));
        z.1.change_layers(true, |stack, _, _| stack.layers[0].locked = true);
        ask(&mut z, Request::Add);
        let layer = id(&z);
        hill(&mut z);
        let (high, other) = border(&z);
        assert!(high > 2.0 && high == other);
        ask(&mut z, Request::Bake(layer));
        assert_eq!(border(&z), (high, high));
        assert_eq!(z.1.layers.layers.len(), 2);
        assert!(z.1.layers.layers.iter().all(|l| l.zone == 0));
    }
}
