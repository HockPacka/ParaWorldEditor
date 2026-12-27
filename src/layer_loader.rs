//! Keeps the texture arrays of a tile up to date while it is painted. A texture
//! new to the tile is read on a thread and added to the arrays; until it is
//! there, the ground keeps showing what it showed before.
use crate::client_data::ClientFiles;
use crate::terrain_material::{decode_layers, LayerArrays, LoadedLayer};
use crate::terrain_paint::TerrainPaint;
use crate::terrain_splat::{SplatExt, TerrainMaterial, NO_LAYER};
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{mpsc, Arc, Mutex};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::WorldLayer;

/// Textures no cell uses any more stay in the arrays up to this many.
const KEEP: usize = 48;

type Table = Arc<HashMap<u32, WorldLayer>>;
type Shown = [Option<u32>; 4];

struct Added {
    arrays: LayerArrays,
    table: Table,
    failed: Vec<(u32, String)>,
}

/// What one tile is to show.
struct Tile {
    slots: Vec<[u32; 4]>,
    /// How much of each cell its slots cover, for the choice of a stand-in.
    totals: Vec<[u32; 4]>,
    /// The layer drawn for each slot, which can be a stand-in.
    shown: Vec<Shown>,
    /// The texture chosen for painting, read before the first stroke needs it.
    next: Option<u32>,
    /// The map's own materials changed: read them again.
    reload: bool,
    dirty: bool,
    job: Option<Mutex<mpsc::Receiver<Added>>>,
}

#[derive(Resource, Default)]
pub struct LayerLoader {
    tiles: HashMap<AssetId<TerrainMaterial>, Tile>,
    table: Option<Table>,
    root: String,
    /// Textures that cannot be read, so they are not tried in every frame.
    failed: HashSet<u32>,
}

impl LayerLoader {
    /// Draw the layers the cells of `paint` have now, with `next` ready to be painted.
    pub fn show(&mut self, id: AssetId<TerrainMaterial>, paint: &TerrainPaint, next: Option<u32>) {
        if !paint.ready() { return; }
        let next = next.filter(|&id| id != 0);
        if let Some(tile) = self.tiles.get_mut(&id) && tile.slots == paint.slots {
            if next.is_some() && tile.next != next {
                tile.next = next;
                tile.dirty = true;
            }
            return;
        }
        let totals = paint.slot_totals();
        match self.tiles.get_mut(&id) {
            Some(tile) => {
                tile.slots.clone_from(&paint.slots);
                tile.totals = totals;
                tile.next = next.or(tile.next);
                tile.dirty = true;
            }
            None => {
                self.tiles.insert(id, Tile { slots: paint.slots.clone(), totals, shown: Vec::new(),
                    next, reload: false, dirty: true, job: None });
            }
        }
    }

    /// The same for a tile that is not being painted; `slots` are the layers of its cells.
    pub fn reload_other(&mut self, id: AssetId<TerrainMaterial>, slots: Vec<[u32; 4]>) {
        self.tiles.entry(id).or_insert_with(|| Tile { totals: vec![[1; 4]; slots.len()], slots, shown: Vec::new(),
            next: None, reload: false, dirty: true, job: None });
        self.reload(id);
    }

    /// The map's own materials were edited: read them again for this tile.
    pub fn reload(&mut self, id: AssetId<TerrainMaterial>) {
        (self.table, self.failed) = (None, HashSet::new());
        if let Some(tile) = self.tiles.get_mut(&id) {
            (tile.reload, tile.dirty) = (true, true);
        }
    }
}

/// The layer to draw in each slot of a cell. A slot whose texture is not in the
/// arrays shows what lies there most: its own previous layer or another slot.
fn stand_ins(slots: [u32; 4], totals: [u32; 4], before: Shown, has: &dyn Fn(u32) -> bool) -> Shown {
    std::array::from_fn(|i| {
        if has(slots[i]) { return Some(slots[i]); }
        let other = (0..4).filter(|&k| k != i && has(slots[k])).max_by_key(|&k| totals[k]);
        let old = before[i].filter(|&id| has(id));
        match (other, old) {
            (Some(k), Some(old)) => Some(if totals[k] >= totals[i] { slots[k] } else { old }),
            (Some(k), None) => Some(slots[k]),
            (None, old) => old,
        }
    })
}

fn draw_cells(tile: &mut Tile, ext: &SplatExt, images: &mut Assets<Image>) {
    let place: HashMap<u32, u8> = ext.layer_bases.iter().enumerate().map(|(i, &(id, _))| (id, i as u8)).collect();
    if tile.shown.is_empty() {
        // Before the first change the arrays held every layer of the tile.
        tile.shown = tile.slots.iter().map(|s| s.map(Some)).collect();
    }
    let mut bytes = Vec::with_capacity(tile.slots.len() * 4);
    for ((&slots, &totals), shown) in tile.slots.iter().zip(&tile.totals).zip(&mut tile.shown) {
        *shown = stand_ins(slots, totals, *shown, &|id| place.contains_key(&id));
        bytes.extend(shown.map(|id| id.and_then(|id| place.get(&id).copied()).unwrap_or(NO_LAYER)));
    }
    if let Some(mut image) = ext.cell_layers.as_ref().and_then(|handle| images.get_mut(handle)) {
        image.data = Some(bytes);
    }
}

/// Reads what is missing and lines it up with the layers that are there.
fn add(mut layers: Vec<LoadedLayer>, missing: Vec<u32>, side: usize, index: &AssetIndex, table: Option<Table>) -> Added {
    let table = table.unwrap_or_else(|| Arc::new(decode_layers(index).unwrap_or_default()));
    let mut failed = Vec::new();
    for id in missing {
        match LoadedLayer::load(id, side, index, &table) {
            Ok(layer) => match layers.iter_mut().find(|l| l.info.world_layer == id) {
                Some(old) => *old = layer,
                None => layers.push(layer),
            },
            Err(error) => failed.push((id, error)),
        }
    }
    Added { arrays: LayerArrays::new(layers, side), table, failed }
}

pub fn run(
    client: Res<ClientFiles>,
    paint: Res<TerrainPaint>,
    mut loader: ResMut<LayerLoader>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let loader = &mut *loader;
    if loader.root != client.root_text {
        loader.root.clone_from(&client.root_text);
        (loader.table, loader.failed) = (None, HashSet::new());
    }
    loader.tiles.retain(|id, _| materials.contains(*id));
    for (id, tile) in &mut loader.tiles {
        let done = tile.job.as_ref().map(|job| job.lock().unwrap().try_recv());
        let added = match done {
            Some(Ok(added)) => Some(added),
            Some(Err(mpsc::TryRecvError::Empty)) => None,
            // The thread ended without a result; do not try the same again.
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                loader.failed.extend(tile.slots.iter().flatten().copied().chain(tile.next));
                tile.job = None;
                None
            }
            None => None,
        };
        if added.is_none() && !tile.dirty { continue; }
        let Some(mut material) = materials.get_mut(*id) else { continue };
        let ext = &mut material.extension;
        if let Some(added) = added {
            tile.job = None;
            loader.table = Some(added.table);
            for (id, error) in added.failed {
                warn!("texture not loaded: {error}");
                loader.failed.insert(id);
            }
            let side = ext.layer_data.side;
            ext.set_layers(&mut images, added.arrays, side);
            ext.apply_layer_scale(&paint.layer_scale);
        }
        draw_cells(tile, ext, &mut images);
        tile.dirty = false;
        if tile.job.is_some() { continue; }

        let used: HashSet<u32> = tile.slots.iter().flatten().copied().chain(tile.next).filter(|&id| id != 0).collect();
        let has: HashSet<u32> = ext.layer_bases.iter().map(|b| b.0).collect();
        let mut missing: Vec<u32> = used.difference(&has).copied().filter(|id| !loader.failed.contains(id)).collect();
        if std::mem::take(&mut tile.reload) {
            missing.extend(crate::own_materials::layers().iter().map(|l| l.id).filter(|id| has.contains(id)));
        }
        let Some(index) = client.index.clone().filter(|_| !missing.is_empty() && ext.layer_data.side > 0) else { continue };
        let mut layers = ext.layer_data.layers.clone();
        if layers.len() + missing.len() > KEEP {
            layers.retain(|l| l.info.world_layer == 0 || used.contains(&l.info.world_layer));
        }
        missing.truncate(crate::terrain_splat::MAX_LAYERS.saturating_sub(layers.len()));
        if missing.is_empty() { continue; }
        let (side, table) = (ext.layer_data.side, loader.table.clone());
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || { let _ = send.send(add(layers, missing, side, &index, table)); });
        tile.job = Some(Mutex::new(receive));
    }
}

/// Changed materials of a `.ParaT` map show on all its tiles, and on those that load later.
pub fn follow_materials(
    mut streaming: ResMut<crate::streaming::WorldStreaming>,
    mut loader: ResMut<LayerLoader>,
    handles: Query<&MeshMaterial3d<TerrainMaterial>>,
    mut seen: Local<Option<(u64, u64)>>,
) {
    if streaming.own_map().is_none() { *seen = None; return; }
    let now = (streaming.generation, crate::own_materials::version());
    let before = seen.replace(now);
    if before == Some(now) { return; }
    // A map that was just opened starts with them, but the list kept for painting is of the map before.
    if before.is_none_or(|b| b.0 != now.0) {
        (loader.table, loader.failed) = (None, HashSet::new());
        return;
    }
    streaming.restart_workers();
    for tile in streaming.loaded_tiles.values().filter(|t| t.has_splat) {
        let Some(handle) = tile.terrain_entity.and_then(|e| handles.get(e).ok()) else { continue };
        let slots = tile.raw_area.cells.iter().map(|c| c.as_ref().and_then(|c| c.layers()).unwrap_or_default()).collect();
        loader.reload_other(handle.0.id(), slots);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_that_is_still_loading_shows_the_ground_around_it() {
        let has = |id: u32| id == 7 || id == 8;
        // A new texture took an empty slot: the main texture of the cell stands in.
        assert_eq!(stand_ins([7, 8, 99, 0], [900, 100, 5, 0], [Some(7), Some(8), Some(0), Some(0)], &has),
            [Some(7), Some(8), Some(7), Some(7)]);
        // A texture that covered the cell was swapped: it stays until the new one is there.
        assert_eq!(stand_ins([99, 8, 0, 0], [900, 100, 0, 0], [Some(7), Some(8), None, None], &has)[..2],
            [Some(7), Some(8)]);
        // Once loaded, the slot shows its own texture.
        assert_eq!(stand_ins([99, 8, 0, 0], [900, 100, 0, 0], [Some(7), Some(8), None, None], &|_| true)[0], Some(99));
        // Nothing to show at all.
        assert_eq!(stand_ins([99, 0, 0, 0], [900, 0, 0, 0], [None; 4], &has), [None; 4]);
    }
}
