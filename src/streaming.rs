//! Dynamic World Streaming and Multi-Tile Zone Loader for WildStar .area maps.
//!
//! WildStar zones consist of multiple 512m x 512m .area tiles on a 256x256 grid.
//! WorldStreaming maintains active tiles around the camera focus position, loads
//! missing tiles via background threads with cached textures, and despawns distant
//! tiles beyond the streaming radius.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use bevy::prelude::*;
use wildstar_formats::area::{AreaProp, RawArea};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::WorldLayer;
use wildstar_formats::zone::{MapDiscovery, ZoneTileCoords};

use crate::client_data::ClientFiles;
use crate::props;
use crate::terrain;
use crate::terrain_material::{self, AtlasResult, TextureCache};
use crate::terrain_splat::{fallback_extension, TerrainMaterial};
use bevy::pbr::ExtendedMaterial;
use crate::water;
use crate::{ParaWorldState, OrbitCamera};

/// Request sent to the background streaming worker thread.
pub struct TileLoadRequest {
    pub coords: ZoneTileCoords,
    pub path: PathBuf,
    pub preview: usize,
    pub layer_index: usize,
    /// Edited content that waits to be saved; read instead of the file.
    pub bytes: Option<Vec<u8>>,
}

/// Cell-level sky and zone data for dynamic atmospheric and zone evaluation.
#[derive(Clone, Default, Debug)]
pub struct CellSkyZoneData {
    pub sky_ids: Option<[[u32; 4]; 4]>,
    pub sky_weights: Option<[[u8; 4]; 4]>,
    pub zones: Option<[u32; 4]>,
    pub zone_flags: Option<Vec<u8>>,
}

/// Baked data produced in the background thread without main-thread blocking.
#[allow(dead_code)]
pub struct TileBakedData {
    pub coords: ZoneTileCoords,
    pub path: PathBuf,
    pub raw_area: Arc<RawArea>,
    pub cached_heights: Option<wildstar_formats::area::HeightGrid>,
    pub terrain_mesh: Option<Mesh>,
    pub visual_mid: Option<f32>,
    pub atlas: Option<AtlasResult>,
    pub water_mesh: Option<water::WaterSurfaces>,
    pub props: Vec<AreaProp>,
    pub cell_count: usize,
    pub water_count: usize,
    pub layer_status: String,
    pub cell_skies_zones: Vec<Option<CellSkyZoneData>>,
}

/// Response returned from the background worker.
pub struct TileLoadResponse {
    pub coords: ZoneTileCoords,
    pub result: Result<TileBakedData, String>,
}

/// An actively rendered tile in the Bevy ECS.
#[allow(dead_code)]
pub struct StreamedTile {
    pub coords: ZoneTileCoords,
    pub path: PathBuf,
    pub raw_area: Arc<RawArea>,
    pub cached_heights: Option<wildstar_formats::area::HeightGrid>,
    pub terrain_entity: Option<Entity>,
    pub water_entity: Option<Entity>,
    pub prop_entities: Vec<Entity>,
    pub props: Vec<AreaProp>,
    pub cell_count: usize,
    pub water_count: usize,
    pub layer_status: String,
    pub has_splat: bool,
    pub splat_weights: Option<Arc<Vec<u8>>>,
    pub splat_weight_overlay: Option<Arc<Vec<u8>>>,
    pub splat_tint: Option<Arc<Vec<u8>>>,
    /// A stroke ended on another tile before its WorldLayer atlas could rebake.
    pub splat_rebuild_pending: bool,
    pub missing_textures: Vec<String>,
    pub layer_notes: Vec<String>,
    pub cell_skies_zones: Vec<Option<CellSkyZoneData>>,
}

/// The folder of a map: the editor's own copy in the game folder wins over ClientData.
pub fn map_root(client_files: &ClientFiles, map_name: &str) -> Option<std::path::PathBuf> {
    if let Some(own) = crate::debug_client::folder().map(|g| g.join("Map").join(map_name)) {
        if MapDiscovery::list_maps(own.parent()?).iter().any(|m| m == map_name) {
            return Some(own);
        }
    }
    Some(client_files.client_data_dir()?.join("Map").join(map_name))
}

/// Path, AREA bytes and the summary of what went into them.
pub type Composed = (PathBuf, Vec<u8>, String);

#[derive(Resource)]
#[allow(dead_code)]
pub struct WorldStreaming {
    pub active_map: Option<MapDiscovery>,
    pub loaded_tiles: HashMap<ZoneTileCoords, StreamedTile>,
    pub in_flight: HashSet<ZoneTileCoords>,
    pub failed_tiles: HashSet<ZoneTileCoords>,
    pub streaming_radius: i32,
    pub unload_hysteresis: i32,
    pub camera_tile: Option<ZoneTileCoords>,
    pub bound_tile: Option<ZoneTileCoords>,
    pub cross: crate::cross_tile::CrossStroke,
    /// Tiles whose edge may have to be lit anew, as a tile beside them was loaded.
    pub joins: Vec<ZoneTileCoords>,
    pub zone: crate::zone_layers::ZoneLayers,
    pub status_message: String,
    pub zone_browser_open: bool,
    pub available_maps: Vec<String>,
    pub map_search: String,
    pub total_streamed_count: usize,
    /// Native AREA bytes of edited tiles the editor has moved away from.
    /// Path, bytes and the summary of what went into them.
    pub pending: HashMap<ZoneTileCoords, (PathBuf, Vec<u8>, String)>,
    pub edit_errors: HashMap<ZoneTileCoords, String>,
    /// Tiles whose bytes for `pending` are still being put together on a thread.
    composing: HashMap<ZoneTileCoords, thread::JoinHandle<Result<Composed, String>>>,
    /// The bytes of the edited tile for the next autosave.
    pub ahead: crate::area_save::Ahead,
    /// Props of all loaded tiles, the list the prop editor works on. A tile's own
    /// `props` stay as loaded.
    pub zone_props: Vec<AreaProp>,
    /// Entities of props placed in the zone view.
    pub zone_entities: Vec<Entity>,
    /// Tiles with prop edits; they stay loaded.
    pub prop_pinned: HashSet<ZoneTileCoords>,
    /// Tiles whose water or sky was changed; their file does not show it yet.
    area_pinned: HashSet<ZoneTileCoords>,
    /// Tiles whose saved file has its own props.
    pub prop_saved: HashSet<ZoneTileCoords>,
    prop_serial: usize,
    /// Counts zone resets, so the prop editor forgets its history.
    pub generation: u64,

    // Background thread channels (Mutex allows Receiver to be Sync as required by Bevy Resource)
    sender: Option<Sender<TileLoadRequest>>,
    receiver: Option<Mutex<Receiver<TileLoadResponse>>>,
    _workers: Vec<thread::JoinHandle<()>>,
    cached_layers: Option<Arc<HashMap<u32, WorldLayer>>>,
    cached_index: Option<Arc<AssetIndex>>,
}

impl Default for WorldStreaming {
    fn default() -> Self {
        Self {
            active_map: None,
            loaded_tiles: HashMap::new(),
            in_flight: HashSet::new(),
            failed_tiles: HashSet::new(),
            streaming_radius: 1, // 3x3 tiles = 1536m x 1536m active area
            unload_hysteresis: 1, // Unload at radius + 1
            camera_tile: None,
            bound_tile: None,
            cross: Default::default(),
            joins: Vec::new(),
            zone: Default::default(),
            pending: HashMap::new(),
            edit_errors: HashMap::new(),
            composing: HashMap::new(),
            ahead: Default::default(),
            zone_props: Vec::new(),
            zone_entities: Vec::new(),
            prop_pinned: HashSet::new(),
            area_pinned: HashSet::new(),
            prop_saved: HashSet::new(),
            prop_serial: 0,
            generation: 0,
            status_message: "World streaming idle. Open a zone to start.".to_string(),
            zone_browser_open: false,
            available_maps: Vec::new(),
            map_search: String::new(),
            total_streamed_count: 0,
            sender: None,
            receiver: None,
            _workers: Vec::new(),
            cached_layers: None,
            cached_index: None,
        }
    }
}

fn compose_on(path: PathBuf, base: Vec<u8>, heights: &[(usize, usize, f32)],
    paint: &mut crate::terrain_paint::TerrainPaint, clutter: &crate::clutter_paint::ClutterPaint)
    -> Result<Composed, String> {
    match RawArea::from_bytes(base).and_then(|area| crate::area_save::compose(&area, heights, paint, clutter)) {
        Ok((bytes, summary)) => Ok((path, bytes, summary)),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

impl WorldStreaming {
    /// Initialize or restart the background streaming worker thread with current index and tables.
    pub fn ensure_worker(&mut self, index: &AssetIndex) {
        if self.sender.is_some() && self.cached_index.is_some() {
            return;
        }

        let arc_index = Arc::new(index.clone());
        let layers = match terrain_material::decode_layers(index) {
            Ok(l) => Arc::new(l),
            Err(e) => {
                self.status_message = format!("WorldLayer.tbl decode failed: {e}");
                Arc::new(HashMap::new())
            }
        };

        self.cached_index = Some(arc_index.clone());
        self.cached_layers = Some(layers.clone());

        let (req_tx, req_rx) = mpsc::channel::<TileLoadRequest>();
        let (resp_tx, resp_rx) = mpsc::channel::<TileLoadResponse>();

        self.sender = Some(req_tx);
        self.receiver = Some(Mutex::new(resp_rx));

        let shared_rx = Arc::new(Mutex::new(req_rx));
        // Streaming keeps many tiles resident: 256 px layer arrays keep their memory bounded.
        let shared_cache = Arc::new(Mutex::new(TextureCache { splat_side: 256, ..Default::default() }));

        // Leave CPU headroom for Bevy rendering and brush input instead of
        // saturating every core with concurrent terrain decompression/baking.
        let worker_count = thread::available_parallelism()
            .map(|n| n.get().saturating_sub(2))
            .unwrap_or(2)
            .clamp(1, 4);

        let mut workers = Vec::with_capacity(worker_count);
        for id in 0..worker_count {
            let rx = Arc::clone(&shared_rx);
            let tx = resp_tx.clone();
            let thread_index = Arc::clone(&arc_index);
            let thread_layers = Arc::clone(&layers);
            let cache = Arc::clone(&shared_cache);

            let handle = thread::Builder::new()
                .name(format!("paraworld-streamer-{id}"))
                .spawn(move || {
                    loop {
                        let req = {
                            let Ok(lock) = rx.lock() else { break; };
                            match lock.recv() {
                                Ok(r) => r,
                                Err(_) => break,
                            }
                        };
                        let result = Self::load_and_bake_tile(
                            &req,
                            &thread_index,
                            &thread_layers,
                            &cache,
                        );
                        let _ = tx.send(TileLoadResponse {
                            coords: req.coords,
                            result,
                        });
                    }
                })
                .expect("Failed to spawn area streaming worker thread");
            workers.push(handle);
        }

        self._workers = workers;
    }

    /// Background worker function: reads file, generates geometry, bakes textures with caching.
    fn load_and_bake_tile(
        req: &TileLoadRequest,
        index: &AssetIndex,
        layers: &HashMap<u32, WorldLayer>,
        cache: &Mutex<TextureCache>,
    ) -> Result<TileBakedData, String> {
        let area = req.bytes.clone().map_or_else(|| RawArea::from_path(&req.path), RawArea::from_bytes)
            .map_err(|e| format!("AREA parse error in {}: {e}", req.path.display()))?;

        // 1. Terrain Mesh (border/prop-only tiles may contain 0 heightmap blocks)
        let (terrain_mesh, visual_mid) = match terrain::terrain_mesh(&area, req.preview, req.layer_index) {
            Ok((mesh, focus)) => (Some(mesh), Some(focus.y)),
            Err(_) => (None, None),
        };
        let cached_heights = terrain_mesh
            .is_some()
            .then(|| wildstar_formats::area::tile_heights(&area));

        // 2. Material Atlas (Albedo + Tangent Normal Map)
        let (atlas, layer_status) = if terrain_mesh.is_some() {
            match terrain_material::bake_with_cache(&area, index, layers, cache) {
                Ok(a) => {
                    let msg = format!(
                        "WorldLayer: {} IDs, {} decoded ({} unresolved)",
                        a.layers,
                        a.textures,
                        a.unresolved.len()
                    );
                    (Some(a), msg)
                }
                Err(err) => (None, format!("WorldLayer unavailable: {err}")),
            }
        } else {
            (None, String::from("Prop/sky-only tile (no heightmap cells)"))
        };

        // 3. Water Mesh
        let water_bodies = area.all_water_bodies();
        let water_count = water_bodies.len();
        let water_mesh = water::water_surfaces(&water_bodies);

        // 4. Props
        let props = area.prop_placements().unwrap_or_default();
        let cell_count = area.cell_count();

        // 5. Sky & Zone Cell Data
        let cell_skies_zones = Self::sky_cells(&area);

        Ok(TileBakedData {
            coords: req.coords,
            path: req.path.clone(),
            raw_area: Arc::new(area),
            cached_heights,
            terrain_mesh,
            visual_mid,
            atlas,
            water_mesh,
            props,
            cell_count,
            water_count,
            layer_status,
            cell_skies_zones,
        })
    }

    /// Open a zone map by name, discovery all its tiles, and set camera focus to center.
    pub fn open_map(
        &mut self,
        map_name: &str,
        client_files: &ClientFiles,
        orbit: &mut OrbitCamera,
        commands: &mut Commands,
    ) -> Result<(), String> {
        let Some(index) = client_files.index.as_ref() else {
            return Err("ClientData is not indexed yet".into());
        };

        let map_root = map_root(client_files, map_name)
            .ok_or("ClientData directory not resolved")?;

        let discovery = MapDiscovery::scan_dir(&map_root)?;
        self.ensure_worker(index);
        self.show_map(discovery, orbit, commands);
        Ok(())
    }

    /// Open all tiles of a `.ParaT` map folder.
    pub fn open_own(&mut self, map: MapDiscovery, client_files: &ClientFiles, orbit: &mut OrbitCamera, commands: &mut Commands)
        -> Result<(), String> {
        let index = client_files.index.as_ref().ok_or("ClientData is not indexed yet")?;
        self.restart_workers();
        self.ensure_worker(index);
        self.show_map(map, orbit, commands);
        Ok(())
    }

    /// The open map if it is a `.ParaT` map folder.
    pub fn own_map(&self) -> Option<&MapDiscovery> {
        self.active_map.as_ref().filter(|m| crate::own_materials::folder().is_some_and(|f| f == m.dir_path))
    }

    /// The loading threads keep the material list they were started with: start them again.
    pub fn restart_workers(&mut self) {
        let Some(index) = self.cached_index.take() else { return };
        (self.sender, self.receiver, self.cached_layers) = (None, None, None);
        self.in_flight.clear();
        self.ensure_worker(&index);
    }

    fn show_map(&mut self, discovery: MapDiscovery, orbit: &mut OrbitCamera, commands: &mut Commands) {
        let map_name = discovery.name.clone();

        // Unload any previously loaded tiles
        self.clear_all(commands);

        let center_tile = discovery.center_tile();
        let center_pos = center_tile.world_center();

        orbit.eye = Vec3::new(center_pos[0], 120.0, center_pos[2] + 40.0);
        orbit.focus = Vec3::new(center_pos[0], 0.0, center_pos[2]);
        orbit.distance = 730.0;

        self.active_map = Some(discovery);
        self.camera_tile = Some(center_tile);
        self.bound_tile = None;
        self.cross = Default::default();
        self.failed_tiles.clear();
        self.status_message = format!(
            "Opened map '{map_name}' ({} tiles). Streaming around {:?}.",
            self.active_map.as_ref().unwrap().tiles.len(),
            center_tile.to_hex()
        );
    }

    /// Clear all loaded tiles and despawn their entities.
    pub fn clear_all(&mut self, commands: &mut Commands) {
        self.pending.clear();
        self.composing.clear();
        self.edit_errors.clear();
        self.zone_props.clear();
        self.prop_pinned.clear();
        self.prop_saved.clear();
        self.generation += 1;
        for entity in self.zone_entities.drain(..) {
            if let Ok(mut entity) = commands.get_entity(entity) {
                entity.despawn();
            }
        }
        self.area_pinned.clear();
        for (_, tile) in self.loaded_tiles.drain() {
            if let Some(t) = tile.terrain_entity {
                if let Ok(mut ent) = commands.get_entity(t) {
                    ent.despawn();
                }
            }
            if let Some(w) = tile.water_entity {
                if let Ok(mut ent) = commands.get_entity(w) {
                    ent.despawn();
                }
            }
            for p in tile.prop_entities {
                if let Ok(mut ent) = commands.get_entity(p) {
                    ent.despawn();
                }
            }
        }
        self.in_flight.clear();
        self.failed_tiles.clear();
        self.bound_tile = None;
        self.cross = Default::default();
        self.zone = Default::default();
    }

    /// Scan and refresh the list of all available zones in ClientData/Map.
    pub fn refresh_available_maps(&mut self, client_files: &ClientFiles) {
        if let Some(client_dir) = client_files.client_data_dir() {
            let map_dir = client_dir.join("Map");
            self.available_maps = MapDiscovery::list_maps(&map_dir);
        }
        // Maps made with the editor live loose in the game folder.
        if let Some(game) = crate::debug_client::folder() {
            for name in MapDiscovery::list_maps(&game.join("Map")) {
                if !self.available_maps.contains(&name) {
                    self.available_maps.push(name);
                }
            }
            self.available_maps.sort();
        }
    }

    /// Sample blended skies and zone ID at continuous world coordinates (X, Z).
    pub fn sample_sky_and_zone_at(&self, world_x: f32, world_z: f32) -> (Vec<(u32, f32)>, Option<u32>) {
        let coords = ZoneTileCoords::from_world_pos(world_x, world_z);
        let Some(tile) = self.loaded_tiles.get(&coords) else {
            return (Vec::new(), None);
        };
        let [min_x, min_z] = coords.world_origin();
        let rel_x = (world_x - min_x).clamp(0.0, 511.999);
        let rel_z = (world_z - min_z).clamp(0.0, 511.999);
        let cx = (rel_x / 32.0).floor().clamp(0.0, 15.0) as usize;
        let cz = (rel_z / 32.0).floor().clamp(0.0, 15.0) as usize;
        let cell_idx = cz * 16 + cx;
        let u = (rel_x - cx as f32 * 32.0) / 32.0;
        let v = (rel_z - cz as f32 * 32.0) / 32.0;

        let Some(Some(cell)) = tile.cell_skies_zones.get(cell_idx) else {
            return (Vec::new(), None);
        };

        let skies = if let (Some(ids), Some(weights)) = (&cell.sky_ids, &cell.sky_weights) {
            wildstar_formats::sky::blend_cell_sky_weights(ids, weights, u, v)
        } else {
            Vec::new()
        };

        let sub_x = (u * 64.0).floor().clamp(0.0, 63.0) as usize;
        let sub_z = (v * 64.0).floor().clamp(0.0, 63.0) as usize;
        let zone = if let (Some(flags), Some(zones)) = (&cell.zone_flags, &cell.zones) {
            let slot = flags.get(sub_z * 64 + sub_x).map(|f| ((f >> 3) & 3) as usize).unwrap_or(0);
            zones.get(slot).copied().filter(|&id| id != 0)
        } else {
            cell.zones.as_ref().and_then(|z| z.iter().copied().find(|&id| id != 0))
        };

        (skies, zone)
    }

    /// Return any active sky ID found in loaded streaming tiles as a fallback.
    pub fn fallback_sky_id(&self) -> Option<u32> {
        for tile in self.loaded_tiles.values() {
            for cell_opt in &tile.cell_skies_zones {
                if let Some(cell) = cell_opt {
                    if let Some(ids) = &cell.sky_ids {
                        for corner in ids {
                            for &id in corner {
                                if id != 0 {
                                    return Some(id);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    /// Persist any in-memory height, texture, color, or clutter edits from the active editor
    /// resources back into the bound `StreamedTile` so switching between tiles in a streamed
    /// zone never loses edits.
    pub fn save_active_edits(
        &mut self,
        edit: &crate::terrain_edit::TerrainEdit,
        paint: &mut crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint,
    ) {
        let Some(coords) = self.bound_tile else {
            return;
        };
        self.save_tile(coords, edit, paint, clutter_paint);
    }

    /// The same for any tile with a working copy.
    pub(crate) fn save_tile(
        &mut self,
        coords: ZoneTileCoords,
        edit: &crate::terrain_edit::TerrainEdit,
        paint: &mut crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint,
    ) {
        // Later edits build on earlier ones.
        self.settle_save(coords);
        paint.end();
        if let Some((path, base)) = self.compose_base(coords, edit, paint, clutter_paint) {
            // Packing and checking takes a tenth of a second per tile.
            let (heights, mut paint, clutter) = (edit.changes(), paint.export_copy(), clutter_paint.export_copy());
            self.composing.insert(coords, thread::spawn(move ||
                compose_on(path, base, &heights, &mut paint, &clutter)));
        }
        let Some(tile) = self.loaded_tiles.get_mut(&coords) else {
            return;
        };
        tile.splat_rebuild_pending |= paint.rebuild_pending;
        let edit_dirty = edit.has_changes();
        let paint_dirty = paint.dirty();
        let clutter_dirty = clutter_paint.dirty();
        if !edit_dirty && !paint_dirty && !clutter_dirty {
            return;
        }
        if edit_dirty {
            if let Some(grid) = edit.grid() {
                tile.cached_heights = Some(grid);
            }
        }
        // Several megabytes each, side by side so that the end of a stroke does not show.
        let paint = &*paint;
        let old = Arc::clone(&tile.raw_area);
        let (weights, overlay, tint, area) = thread::scope(|scope| {
            let weights = scope.spawn(|| paint_dirty.then(|| {
                let mut weights = Vec::new();
                paint.upload_splat_weights(&mut weights);
                Arc::new(weights)
            }));
            let overlay = scope.spawn(|| paint_dirty.then(|| paint.render_weight_overlay().map(Arc::new)));
            let tint = scope.spawn(|| (paint_dirty && paint.colors_ready()).then(|| {
                let mut tint = Vec::new();
                paint.upload_splat_tint(&old, 0, &mut tint);
                Arc::new(tint)
            }));
            let area = (paint_dirty || clutter_dirty).then(|| {
                let mut area = if paint_dirty { paint.preview_area(&old) } else { (*old).clone() };
                if clutter_dirty {
                    clutter_paint.apply_preview(&mut area);
                }
                Arc::new(area)
            });
            (weights.join().unwrap(), overlay.join().unwrap(), tint.join().unwrap(), area)
        });
        if weights.is_some() { tile.splat_weights = weights; }
        if let Some(overlay) = overlay { tile.splat_weight_overlay = overlay; }
        if tint.is_some() { tile.splat_tint = tint; }
        if let Some(area) = area { tile.raw_area = area; }
    }

    /// Wait for the bytes of one tile and file them.
    fn settle_save(&mut self, coords: ZoneTileCoords) {
        let Some(job) = self.composing.remove(&coords) else { return };
        match job.join().unwrap_or_else(|_| Err(format!("{}: packing the tile failed", coords.to_hex()))) {
            Ok(tile) => {
                self.edit_errors.remove(&coords);
                self.pending.insert(coords, tile);
            }
            Err(error) => {
                self.edit_errors.insert(coords, error);
            }
        }
    }

    /// Wait until `pending` holds every tile that was left with edits.
    pub fn settle_saves(&mut self) {
        for coords in self.composing.keys().copied().collect::<Vec<_>>() {
            self.settle_save(coords);
        }
    }

    /// Whether `edited_tiles` can answer without packing the edited tile first.
    /// The first call starts that on a thread.
    pub fn ready_ahead(&mut self, edit: &crate::terrain_edit::TerrainEdit, paint: &crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint, open: Option<&RawArea>) -> bool {
        if self.composing.values().any(|job| !job.is_finished()) { return false; }
        self.settle_saves();
        let key = crate::area_save::Ahead::key(edit, paint, clutter_paint);
        if let Some(ready) = self.ahead.ready(&key) { return ready; }
        let bytes = match self.bound_tile.filter(|_| self.active_map.is_some()) {
            Some(coords) => self.compose_base(coords, edit, paint, clutter_paint),
            None => open.filter(|_| edit.has_changes() || paint.dirty() || clutter_paint.dirty())
                .map(|area| (PathBuf::new(), area.original.clone())),
        };
        let Some((path, base)) = bytes else { return true };
        let (heights, mut paint, clutter) = (edit.changes(), paint.export_copy(), clutter_paint.export_copy());
        self.ahead.start(key, move || compose_on(path, base, &heights, &mut paint, &clutter));
        false
    }

    /// The bound tile with its unsaved edits as AREA bytes, built on what was
    /// collected for it earlier.
    fn compose_bound(
        &mut self,
        edit: &crate::terrain_edit::TerrainEdit,
        paint: &mut crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint,
    ) -> Option<Result<(ZoneTileCoords, Composed), String>> {
        let coords = self.bound_tile?;
        let (path, base) = self.compose_base(coords, edit, paint, clutter_paint)?;
        let composed = self.ahead.take(&crate::area_save::Ahead::key(edit, paint, clutter_paint))
            .unwrap_or_else(|| compose_on(path, base, &edit.changes(), paint, clutter_paint));
        Some(composed.map(|tile| (coords, tile)))
    }

    /// What the edits of a tile are written into; `None` without edits.
    fn compose_base(
        &self,
        coords: ZoneTileCoords,
        edit: &crate::terrain_edit::TerrainEdit,
        paint: &crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint,
    ) -> Option<(PathBuf, Vec<u8>)> {
        let tile = self.loaded_tiles.get(&coords)?;
        if !edit.has_changes() && !paint.dirty() && !clutter_paint.dirty() {
            return None;
        }
        let base = self.pending.get(&coords)
            .map_or_else(|| tile.raw_area.original.clone(), |(_, bytes, _)| bytes.clone());
        Some((tile.path.clone(), base))
    }

    pub(crate) fn sky_cells(area: &RawArea) -> Vec<Option<CellSkyZoneData>> {
        let mut cell_skies_zones = Vec::with_capacity(256);
        for cell_opt in &area.cells {
            if let Some(cell) = cell_opt {
                cell_skies_zones.push(Some(CellSkyZoneData {
                    sky_ids: cell.sky_ids(),
                    sky_weights: cell.sky_weights(),
                    zones: cell.zones(),
                    zone_flags: cell.block(16).map(|b| b.to_vec()),
                }));
            } else {
                cell_skies_zones.push(None);
            }
        }
        cell_skies_zones
    }

    pub fn replace_area(&mut self, path: &std::path::Path, area: &wildstar_formats::area::RawArea) {
        if let Some((coords, tile)) = self.loaded_tiles.iter_mut().find(|(_, t)| t.path == path) {
            self.area_pinned.insert(*coords);
            tile.cell_skies_zones = Self::sky_cells(area);
            tile.raw_area = std::sync::Arc::new(area.clone());
        }
    }

    /// Draw the water of the tile with this file again.
    pub fn replace_water(&mut self, path: &std::path::Path, commands: &mut Commands,
        meshes: &mut Assets<Mesh>) {
        let Some(tile) = self.loaded_tiles.values_mut().find(|t| t.path == path) else { return };
        if let Some(old) = tile.water_entity.take()
            && let Ok(mut entity) = commands.get_entity(old) {
            entity.despawn();
        }
        let bodies = tile.raw_area.all_water_bodies();
        tile.water_count = bodies.len();
        tile.water_entity = water::water_surfaces(&bodies)
            .map(|surfaces| water::spawn_water(commands, meshes, surfaces));
    }

    /// Keep the native 19x19 lighting halo in sync when exporting adjacent edited tiles.
    /// Only write hidden samples. The visible border belongs to the sculpt stroke.
    fn sync_height_halos(&self, tiles: &mut HashMap<ZoneTileCoords, (PathBuf, Vec<u8>, String)>)
        -> Result<(), String> {
        use wildstar_formats::area::{tile_heights, height_border::{
            HeightBorderSample, route_source_height_edges, plan_cross_tile_height_edits,
        }};
        if tiles.len() < 2 { return Ok(()); }
        let mut jobs: HashMap<_, std::collections::BTreeMap<_, HeightBorderSample>> = HashMap::new();
        for (&coords, (_, bytes, _)) in tiles.iter() {
            let Some(tile) = self.loaded_tiles.get(&coords) else { continue };
            let original = tile_heights(&tile.raw_area);
            let current = tile_heights(&RawArea::from_bytes(bytes.clone())?);
            let mut changes = Vec::new();
            for (j, &h) in current.heights.iter().enumerate() {
                let (x,z) = (j%257, j/257);
                if (matches!(x, 1 | 255) || matches!(z, 1 | 255))
                    && current.present[j] && h != original.heights[j] {
                    changes.push((x,z,h));
                }
            }
            for ((dx,dz), samples) in route_source_height_edges(&changes)? {
                let (Some(x), Some(z)) = (coords.x.checked_add_signed(dx), coords.z.checked_add_signed(dz))
                    else { continue };
                let target = ZoneTileCoords::new(z,x);
                if !tiles.contains_key(&target) { continue; }
                let job = jobs.entry(target).or_default();
                for s in samples {
                    // Each halo point has a unique owner, including diagonal corners.
                    if matches!(s.x, -1 | 257) == (dx != 0) && matches!(s.z, -1 | 257) == (dz != 0) {
                        job.insert((s.x,s.z), s);
                    }
                }
            }
        }
        for (target, job) in jobs {
            let Some((_, bytes, _)) = tiles.get_mut(&target) else { continue };
            let area = RawArea::from_bytes(bytes.clone())?;
            // Sparse tiles may have no block at a requested position.
            let samples: Vec<_> = job.into_values().filter(|s| {
                let cx = (s.x.clamp(0,255) / 16) as usize;
                let cz = (s.z.clamp(0,255) / 16) as usize;
                area.cells[cz*16+cx].as_ref().is_some_and(|c| c.block(0).is_some())
            }).collect();
            if samples.is_empty() { continue; }
            let patches = plan_cross_tile_height_edits(&area, &samples)?;
            if patches.is_empty() { continue; }
            let next = area.with_cell_block_changes(&patches)?;
            let check = RawArea::from_bytes(next.clone())?;
            if !plan_cross_tile_height_edits(&check, &samples)?.is_empty() {
                return Err(format!("{}: height halo verification failed", target.to_hex()));
            }
            *bytes = next;
        }
        Ok(())
    }

    pub fn edited_tiles(
        &mut self,
        edit: &crate::terrain_edit::TerrainEdit,
        paint: &mut crate::terrain_paint::TerrainPaint,
        clutter_paint: &crate::clutter_paint::ClutterPaint,
    ) -> (Vec<(PathBuf, Vec<u8>, String)>, Vec<String>) {
        self.settle_saves();
        let mut tiles = self.pending.clone();
        let mut failed = self.edit_errors.clone();
        match self.compose_bound(edit, paint, clutter_paint) {
            Some(Ok((coords, tile))) => {
                failed.remove(&coords);
                tiles.insert(coords, tile);
            }
            Some(Err(error)) => {
                failed.extend(self.bound_tile.map(|coords| (coords, error)));
            }
            None => {}
        }
        let mut errors: Vec<String> = failed.into_values().collect();
        if let Err(e) = self.sync_height_halos(&mut tiles) { errors.push(e); }
        if tiles.is_empty() && errors.is_empty()
            && let Some((coords, tile)) = self.bound_tile
                .and_then(|c| self.loaded_tiles.get(&c).map(|t| (c, t)))
        {
            tiles.insert(coords, (tile.path.clone(), tile.raw_area.original.clone(),
                "no changes, content as loaded".into()));
        }
        let mut tiles: Vec<_> = tiles.into_values().collect();
        tiles.sort_by(|a, b| a.0.cmp(&b.0));
        (tiles, errors)
    }

    /// Bind a specific `StreamedTile` into `LoadedArea`, `TerrainEdit`, `TerrainPaint`, and
    /// `ClutterPaint`, preserving active brush settings (selected layer, brush color, mode)
    /// and any prior edits on the previous tile.
    pub fn bind_tile(
        &mut self,
        coords: ZoneTileCoords,
        state: &mut ParaWorldState,
        loaded: &mut crate::LoadedArea,
        edit: &mut crate::terrain_edit::TerrainEdit,
        paint: &mut crate::terrain_paint::TerrainPaint,
        clutter_paint: &mut crate::clutter_paint::ClutterPaint,
    ) -> bool {
        if self.bound_tile == Some(coords) && edit.is_ready() {
            return true;
        }
        self.save_active_edits(edit, paint, clutter_paint);
        self.ahead = Default::default();
        self.draw_left_tile(edit);

        let Some(tile) = self.loaded_tiles.get(&coords) else {
            return false;
        };
        if tile.cell_count == 0 {
            return false;
        }

        let area = Arc::clone(&tile.raw_area);
        let world_center = coords.world_center();
        let origin = Vec2::new(world_center[0], world_center[2]);

        loaded.tile = None;
        loaded.mesh_entity = tile.terrain_entity;
        loaded.terrain_splat = tile.has_splat;
        loaded.props.clear();
        loaded.prop_issue = None;
        loaded.water_count = tile.water_count;
        loaded.layer_status = tile.layer_status.clone();
        loaded.missing_textures = tile.missing_textures.clone();
        loaded.layer_notes = tile.layer_notes.clone();

        state.area_path = tile.path.to_string_lossy().into_owned();
        state.selected_cell = first_active_cell(&area);

        let prev_flatten = edit.flatten_target;
        let prev_clone = edit.clone_anchor;
        let prev_stamp_shape = edit.stamp_shape;
        if let Some(ref grid) = tile.cached_heights {
            edit.load_from_grid(&tile.path, grid, origin);
        } else {
            edit.load(&tile.path, &area, origin);
        }
        edit.flatten_target = prev_flatten;
        edit.clone_anchor = prev_clone;
        edit.stamp_shape = prev_stamp_shape;

        let prev_selected_id = paint.selected_id;
        let prev_color = paint.color;
        let prev_color_mode = paint.color_mode;
        let prev_paint_mode = paint.mode;
        let coverage_limit = paint.coverage_limit;
        let prev_query = paint.query.clone();
        let prev_page = paint.page;

        // The three copies side by side: this happens while the mouse moves on.
        let area = thread::scope(|scope| {
            let copy = scope.spawn(|| (*area).clone());
            scope.spawn(|| clutter_paint.load(&tile.path, &area, origin));
            if let Some(weights) = tile.splat_weights.as_deref() {
                if paint.load(&area, weights, origin).is_ok() && paint.ready() {
                    paint.load_weight_overlay(tile.splat_weight_overlay.clone());
                    if let Some(tint) = tile.splat_tint.as_deref() {
                        let _ = paint.load_colors(tint, &area);
                    }
                }
            } else {
                paint.reset();
            }
            copy.join().unwrap()
        });
        paint.rebuild_pending=tile.splat_rebuild_pending;
        if prev_selected_id.is_some() {
            paint.selected_id = prev_selected_id;
        }
        paint.color = prev_color;
        paint.color_mode = prev_color_mode;
        paint.mode = prev_paint_mode;
        paint.coverage_limit = coverage_limit;
        paint.query = prev_query;
        paint.page = prev_page;

        // Move the workspace into LoadedArea only after all loaders borrowed it;
        // this avoids cloning the complete AREA a second time on every switch.
        loaded.tile = Some(area);
        state.clutter_preview_request = state.clutter_preview_request.wrapping_add(1);
        self.bound_tile = Some(coords);
        true
    }

    pub fn raycast_zone(&self, edit: &crate::terrain_edit::TerrainEdit, ray: Ray3d) -> Option<Vec3> {
        self.raycast_zone_tile(edit, ray).map(|(_, hit)| hit)
    }

    /// The nearest terrain under `ray` and its tile. The tile being edited is
    /// tested with its live heights: its stored ones are from loading it.
    pub fn raycast_zone_tile(&self, edit: &crate::terrain_edit::TerrainEdit, ray: Ray3d)
        -> Option<(ZoneTileCoords, Vec3)> {
        let bound = self.bound_tile.filter(|_| edit.is_ready());
        let live = bound.and_then(|bound| {
            let hit = edit.raycast(ray)?;
            (ZoneTileCoords::from_world_pos(hit.x, hit.z) == bound).then_some((bound, hit))
        });
        live.into_iter().chain(self.raycast_tiles(ray, bound))
            .min_by(|a, b| ray.origin.distance_squared(a.1).total_cmp(&ray.origin.distance_squared(b.1)))
    }

    /// Keep the tiles of the edited props loaded: where they came from and where they are.
    pub fn pin_props(&mut self, touched: &std::collections::BTreeSet<usize>) {
        self.prop_pinned.clear();
        if touched.is_empty() {
            return;
        }
        for (coords, tile) in &self.loaded_tiles {
            if tile.props.iter().any(|p| touched.contains(&p.index)) {
                self.prop_pinned.insert(*coords);
            }
        }
        for prop in self.zone_props.iter().filter(|p| touched.contains(&p.index)) {
            self.prop_pinned.insert(ZoneTileCoords::from_world_pos(prop.position_xyz[0], prop.position_xyz[2]));
        }
    }

    /// The closest hit among the stored heights of the loaded tiles other than `skip`.
    fn raycast_tiles(&self, ray: Ray3d, skip: Option<ZoneTileCoords>) -> Option<(ZoneTileCoords, Vec3)> {
        let mut best: Option<(f32, ZoneTileCoords, Vec3)> = None;
        for (coords, tile) in &self.loaded_tiles {
            if skip == Some(*coords) {
                continue;
            }
            let Some(ref grid) = tile.cached_heights else {
                continue;
            };
            let center = coords.world_center();
            let origin = Vec2::new(center[0], center[2]);
            if let Some(hit) = crate::terrain_edit::raycast_height_grid(
                &grid.heights,
                &grid.present,
                origin,
                ray,
            ) {
                let dist_sq = ray.origin.distance_squared(hit);
                if best.is_none_or(|(best_d, _, _)| dist_sq < best_d) {
                    best = Some((dist_sq, *coords, hit));
                }
            }
        }
        best.map(|(_, coords, hit)| (coords, hit))
    }
}

/// Bevy system that continuously processes worker responses, schedules tiles in range,
/// and unloads tiles out of range.
pub fn update_world_streaming(
    mut streaming: ResMut<WorldStreaming>,
    client: Res<ClientFiles>,
    state: Res<ParaWorldState>,
    mut orbit: ResMut<OrbitCamera>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered_materials: ResMut<Assets<crate::m3_layers::M3LayerMaterial>>,
    mut terrain_materials: ResMut<Assets<TerrainMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    if !client.ready() {
        return;
    }

    // 1. Process responses from background workers (budget of 1 tile per frame eliminates frame-time spikes)
    let mut processed_this_frame = 0;
    while processed_this_frame < 1 {
        let resp = match streaming
            .receiver
            .as_ref()
            .and_then(|m| m.lock().ok())
            .and_then(|rx| rx.try_recv().ok())
        {
            Some(r) => r,
            None => break,
        };

        // Dropped/old requests may still finish after switching maps or opening
        // a standalone M3/I3 preview. Never let those replies re-spawn old tiles.
        let expected = streaming.in_flight.remove(&resp.coords);
        processed_this_frame += 1;
        if !expected || streaming.active_map.is_none() {
            continue;
        }

        match resp.result {
            Ok(mut baked) => {
                streaming.prop_serial += 1;
                crate::zone_props::reindex(&mut baked.props, streaming.prop_serial);
                // Check if tile is still within unload range of camera origin
                let cam_origin = orbit.origin();
                let current_cam = ZoneTileCoords::from_world_pos(cam_origin.x, cam_origin.z);
                let dist = baked.coords.chebyshev_distance(&current_cam);
                if dist > streaming.streaming_radius + streaming.unload_hysteresis {
                    continue; // Skip spawning, camera has moved away
                }

                if let Some(result) = state.zone_sky.restored_tile(&baked.path, &baked.raw_area) {
                    match result {
                        Ok(area) => {
                            baked.cell_skies_zones = WorldStreaming::sky_cells(&area);
                            baked.raw_area = Arc::new(area);
                        }
                        Err(e) => streaming.status_message = format!("Cannot restore zone changes: {e}"),
                    }
                }
                if let Some(visual_mid) = baked.visual_mid {
                    if !streaming.loaded_tiles.values().any(|t| t.terrain_entity.is_some()) {
                        // First terrain tile for zone: snap camera origin elevation above terrain surface
                        orbit.focus.y = visual_mid;
                        if orbit.is_first_person && (orbit.eye.y - 120.0).abs() < 1.0 {
                            orbit.eye.y = visual_mid + 35.0;
                        }
                    }
                }

                let mut has_splat = false;
                let mut splat_weights = None;
                let mut splat_tint = None;
                let mut missing_textures = Vec::new();
                let mut layer_notes = Vec::new();
                if let Some(atlas) = baked.atlas.as_ref() {
                    missing_textures = atlas.unresolved.clone();
                    layer_notes = atlas.notes.clone();
                }

                let terrain_entity = baked.terrain_mesh.map(|tmesh| {
                    let albedo_handle = baked
                        .atlas
                        .as_ref()
                        .map(|a| images.add(a.albedo_image.clone()));
                    let normal_handle = baked
                        .atlas
                        .as_ref()
                        .and_then(|a| a.normal_image.as_ref().map(|img| images.add(img.clone())));

                    let mut splat = baked.atlas.as_mut().and_then(|a| a.splat.take());
                    has_splat = splat.is_some();
                    if let Some(data) = splat.as_mut() {
                        splat_weights = Some(Arc::new(std::mem::take(&mut data.authoring_weights)));
                        splat_tint = data.tint.data.as_ref().map(|t| Arc::new(t.clone()));
                    }
                    let extension = match splat {
                        Some(data) => data.into_extension(&mut images, state.terrain_view == 5),
                        None => fallback_extension(&mut images),
                    };
                    let terrain_mat = terrain_materials.add(ExtendedMaterial {
                        base: StandardMaterial {
                            base_color: Color::WHITE,
                            base_color_texture: if state.terrain_view == 5 && !has_splat {
                                albedo_handle
                            } else {
                                None
                            },
                            normal_map_texture: if state.terrain_view == 5 && !has_splat {
                                normal_handle
                            } else {
                                None
                            },
                            perceptual_roughness: 0.85,
                            reflectance: 0.2,
                            cull_mode: None,
                            ..default()
                        },
                        extension,
                    });

                    let world_center = baked.coords.world_center();
                    commands
                        .spawn((
                            Mesh3d(meshes.add(tmesh)),
                            MeshMaterial3d(terrain_mat),
                            Transform::from_xyz(world_center[0], 0.0, world_center[2]),
                        ))
                        .id()
                });

                let water_entity = baked.water_mesh
                    .map(|surfaces| water::spawn_water(&mut commands, &mut meshes, surfaces));

                let prop_entities = if !baked.props.is_empty() {
                    props::spawn_props(&mut commands, &baked.props, &mut meshes, &mut materials, &mut layered_materials, &mut images,
                        client.index.as_deref(), &client.prop_models)
                } else {
                    Vec::new()
                };

                streaming.total_streamed_count += 1;
                for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let (Some(z), Some(x)) = (baked.coords.z.checked_add_signed(dz), baked.coords.x.checked_add_signed(dx))
                        else { continue };
                    let near = ZoneTileCoords::new(z, x);
                    if !streaming.joins.contains(&near) { streaming.joins.push(near); }
                }
                streaming.zone_props.extend(baked.props.iter().cloned());
                streaming.loaded_tiles.insert(
                    baked.coords,
                    StreamedTile {
                        coords: baked.coords,
                        path: baked.path,
                        raw_area: baked.raw_area,
                        cached_heights: baked.cached_heights,
                        terrain_entity,
                        water_entity,
                        prop_entities,
                        props: baked.props,
                        cell_count: baked.cell_count,
                        water_count: baked.water_count,
                        layer_status: baked.layer_status,
                        has_splat,
                        splat_weights,
                        splat_weight_overlay: None,
                        splat_tint,
                        splat_rebuild_pending:false,
                        missing_textures,
                        layer_notes,
                        cell_skies_zones: baked.cell_skies_zones,
                    },
                );
            }
            Err(e) => {
                eprintln!("Streaming error for {:?}: {e}", resp.coords);
                streaming.failed_tiles.insert(resp.coords);
            }
        }
    }

    // 2. Check if an active map is loaded
    let Some(discovery) = streaming.active_map.clone() else {
        return;
    };

    let cam_origin = orbit.origin();
    let cam_tile = ZoneTileCoords::from_world_pos(cam_origin.x, cam_origin.z);
    streaming.camera_tile = Some(cam_tile);

    let finished: Vec<_> = streaming.composing.iter().filter(|(_, job)| job.is_finished()).map(|(c, _)| *c).collect();
    for coords in finished { streaming.settle_save(coords); }

    // 3. Unload tiles outside (radius + hysteresis)
    let max_dist = streaming.streaming_radius + streaming.unload_hysteresis;
    let tiles_to_unload: Vec<ZoneTileCoords> = streaming
        .loaded_tiles
        .keys()
        // Edited tiles stay loaded, so what is on screen is what gets saved.
        .filter(|coords| coords.chebyshev_distance(&cam_tile) > max_dist
            && streaming.bound_tile != Some(**coords)
            && !streaming.pending.contains_key(*coords)
            && !streaming.composing.contains_key(*coords)
            && !streaming.area_pinned.contains(*coords)
            && !streaming.prop_pinned.contains(*coords))
        .copied()
        .collect();

    for coords in tiles_to_unload {
        if streaming.bound_tile == Some(coords) {
            streaming.bound_tile = None;
        }
        if let Some(tile) = streaming.loaded_tiles.remove(&coords) {
            let gone: HashSet<usize> = tile.props.iter().map(|p| p.index).collect();
            streaming.zone_props.retain(|p| !gone.contains(&p.index));
            if let Some(t) = tile.terrain_entity {
                if let Ok(mut ent) = commands.get_entity(t) {
                    ent.despawn();
                }
            }
            if let Some(w) = tile.water_entity {
                if let Ok(mut ent) = commands.get_entity(w) {
                    ent.despawn();
                }
            }
            for p in tile.prop_entities {
                if let Ok(mut ent) = commands.get_entity(p) {
                    ent.despawn();
                }
            }
        }
    }
    streaming.failed_tiles.retain(|coords| coords.chebyshev_distance(&cam_tile) <= max_dist);

    // 4. Determine missing tiles within streaming radius, prioritized by distance to camera
    let wanted_tiles = discovery.tiles_in_radius(cam_tile, streaming.streaming_radius);
    let mut missing: Vec<ZoneTileCoords> = wanted_tiles
        .into_iter()
        .filter(|c| !streaming.loaded_tiles.contains_key(c) && !streaming.in_flight.contains(c) && !streaming.failed_tiles.contains(c))
        .collect();

    missing.sort_by(|a, b| {
        let da = a.distance_squared_to(cam_origin.x, cam_origin.z);
        let db = b.distance_squared_to(cam_origin.x, cam_origin.z);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });

    // Send requests to worker threads (up to 12 in queue across parallel workers)
    if let Some(sender) = streaming.sender.clone() {
        for coords in missing.into_iter().take(12) {
            if let Some(path) = discovery.tiles.get(&coords) {
                streaming.settle_save(coords);
                let bytes = streaming.pending.get(&coords).map(|(_, bytes, _)| bytes.clone());
                streaming.in_flight.insert(coords);
                let _ = sender.send(TileLoadRequest {
                    coords,
                    path: path.clone(),
                    preview: state.terrain_view,
                    layer_index: state.texture_index,
                    bytes,
                });
            }
        }
    }
}

/// Returns the first cell index in an `.area` that has active WorldLayer IDs or heightmap data.
pub fn first_active_cell(area: &RawArea) -> usize {
    area.cells
        .iter()
        .enumerate()
        .find(|(_, c)| {
            c.as_ref().is_some_and(|cell| {
                cell.layers().is_some_and(|ids| ids.iter().any(|&id| id != 0))
            })
        })
        .or_else(|| {
            area.cells
                .iter()
                .enumerate()
                .find(|(_, c)| c.is_some())
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// Keeps ParaWorld editor state (`LoadedArea`, `TerrainEdit`, `TerrainPaint`, `ClutterPaint`,
/// and `ClutterPreview`) synchronized with the active streamed tile under the camera.
pub fn sync_streamed_tile_to_editor(
    mut streaming: ResMut<WorldStreaming>,
    mut state: ResMut<ParaWorldState>,
    mut loaded: ResMut<crate::LoadedArea>,
    mut edit: ResMut<crate::terrain_edit::TerrainEdit>,
    mut paint: ResMut<crate::terrain_paint::TerrainPaint>,
    mut clutter_paint: ResMut<crate::clutter_paint::ClutterPaint>,
    orbit: Res<OrbitCamera>,
) {
    if streaming.active_map.is_none() {
        return;
    }
    // If a valid tile with terrain cells is already bound, keep it bound until either it is
    // unloaded or the cursor raycast in viewport() binds a different tile under the mouse.
    if let Some(bound) = streaming.bound_tile {
        if streaming
            .loaded_tiles
            .get(&bound)
            .is_some_and(|t| t.cell_count > 0)
            && edit.is_ready()
            && bound.chebyshev_distance(&ZoneTileCoords::from_world_pos(
                orbit.origin().x, orbit.origin().z)) <= streaming.streaming_radius
        {
            return;
        }
    }

    let cam_origin = orbit.origin();
    let cam_tile = ZoneTileCoords::from_world_pos(cam_origin.x, cam_origin.z);

    // Prefer the camera tile if it is loaded and has cells; otherwise pick the closest loaded tile with cells.
    let target_coords = if streaming
        .loaded_tiles
        .get(&cam_tile)
        .is_some_and(|t| t.cell_count > 0)
    {
        Some(cam_tile)
    } else {
        streaming
            .loaded_tiles
            .values()
            .filter(|t| t.cell_count > 0)
            .min_by(|a, b| {
                let da = a.coords.distance_squared_to(cam_origin.x, cam_origin.z);
                let db = b.coords.distance_squared_to(cam_origin.x, cam_origin.z);
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|t| t.coords)
    };

    if let Some(coords) = target_coords {
        streaming.bind_tile(
            coords,
            &mut state,
            &mut loaded,
            &mut edit,
            &mut paint,
            &mut clutter_paint,
        );
    }
}

#[cfg(test)]
mod zone_save_tests {
    use super::*;
    use wildstar_formats::area::builder::AreaBuilder;

    fn tile(coords: ZoneTileCoords, name: &str) -> StreamedTile {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        StreamedTile {
            coords, path: PathBuf::from(name), raw_area: Arc::new(area), cached_heights: None,
            terrain_entity: None, water_entity: None, prop_entities: Vec::new(), props: Vec::new(),
            cell_count: 256, water_count: 0, layer_status: String::new(), has_splat: false,
            splat_weights: None, splat_weight_overlay: None, splat_tint: None,
            splat_rebuild_pending: false, missing_textures: Vec::new(), layer_notes: Vec::new(),
            cell_skies_zones: Vec::new(),
        }
    }

    fn visit(streaming: &mut WorldStreaming, coords: ZoneTileCoords,
        edit: &mut crate::terrain_edit::TerrainEdit, paint: &mut crate::terrain_paint::TerrainPaint,
        clutter: &crate::clutter_paint::ClutterPaint) {
        streaming.save_active_edits(edit, paint, clutter);
        let tile = &streaming.loaded_tiles[&coords];
        match &tile.cached_heights {
            Some(grid) => edit.load_from_grid(&tile.path, grid, Vec2::ZERO),
            None => edit.load(&tile.path, &tile.raw_area, Vec2::ZERO),
        }
        streaming.bound_tile = Some(coords);
    }

    fn raise(edit: &mut crate::terrain_edit::TerrainEdit, at: Vec2) {
        edit.begin_stroke(at);
        edit.brush(at, 20.0, 1.0, 0.5, 0.5, 1.0, crate::terrain_edit::BrushMode::Raise);
        edit.end_stroke();
        assert!(edit.has_changes());
    }

    #[test]
    fn sky_and_zone_cache_follows_cell_assignment() {
        let coords = ZoneTileCoords::from_world_pos(0.0, 0.0);
        let mut streaming = WorldStreaming::default();
        let tile = tile(coords, "zone.area");
        let cells = (0..256).map(|i| (i, wildstar_formats::area::zone_write::CellAssign {
            zone: Some(42), sky: Some(216), ..Default::default()
        })).collect();
        let after = RawArea::from_bytes(tile.raw_area.with_zone_sky(&cells).unwrap()).unwrap();
        streaming.loaded_tiles.insert(coords, tile);
        streaming.replace_area(std::path::Path::new("zone.area"), &after);
        let (sky, zone) = streaming.sample_sky_and_zone_at(0.0, 0.0);
        assert_eq!(zone, Some(42));
        assert_eq!(sky, vec![(216, 1.0)]);
    }

    #[test]
    fn exported_neighbours_store_the_live_slope_on_both_sides() {
        let mut streaming = WorldStreaming::default();
        let west = ZoneTileCoords::new(4,4);
        let east = ZoneTileCoords::new(4,5);
        let mut tiles = HashMap::new();
        for (coords, name, x, height) in [(west, "w.area", 255, 18.0), (east, "e.area", 1, 22.0)] {
            let tile = tile(coords, name);
            let bytes = tile.raw_area.with_height_changes(&[(x, 24, height)]).unwrap();
            tiles.insert(coords, (tile.path.clone(), bytes, String::new()));
            streaming.loaded_tiles.insert(coords, tile);
        }
        streaming.sync_height_halos(&mut tiles).unwrap();
        for (coords, index, x, height) in [(west,31,17,22.0), (east,16,-1,18.0)] {
            let area = RawArea::from_bytes(tiles[&coords].1.clone()).unwrap();
            assert_eq!(area.cells[index].as_ref().unwrap().height_with_border(x, 8), Some(height));
        }
    }

    #[test]
    fn every_edited_tile_of_a_zone_is_saved() {
        let first = ZoneTileCoords::from_world_pos(0.0, 0.0);
        let second = ZoneTileCoords::from_world_pos(600.0, 0.0);
        let mut streaming = WorldStreaming::default();
        streaming.loaded_tiles.insert(first, tile(first, "a.area"));
        streaming.loaded_tiles.insert(second, tile(second, "b.area"));
        let original = streaming.loaded_tiles[&first].raw_area.original.clone();
        let mut edit = crate::terrain_edit::TerrainEdit::default();
        let mut paint = crate::terrain_paint::TerrainPaint::default();
        let clutter = crate::clutter_paint::ClutterPaint::default();

        visit(&mut streaming, first, &mut edit, &mut paint, &clutter);
        raise(&mut edit, Vec2::new(-100.0, -100.0));
        visit(&mut streaming, second, &mut edit, &mut paint, &clutter);
        raise(&mut edit, Vec2::new(0.0, 0.0));
        let (tiles, errors) = streaming.edited_tiles(&edit, &mut paint, &clutter);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(tiles.len(), 2);
        assert!(tiles.iter().all(|(_, bytes, _)| *bytes != original));

        // Going back and editing elsewhere keeps the first stroke.
        let after_one = tiles[0].1.clone();
        visit(&mut streaming, first, &mut edit, &mut paint, &clutter);
        raise(&mut edit, Vec2::new(100.0, 100.0));
        let (tiles, _) = streaming.edited_tiles(&edit, &mut paint, &clutter);
        let grid = |bytes: &[u8]| {
            wildstar_formats::area::tile_heights(&RawArea::from_bytes(bytes.to_vec()).unwrap()).heights
        };
        let changed = |bytes: &[u8]| {
            grid(bytes).iter().zip(grid(&original)).filter(|(a, b)| (**a - *b).abs() > 0.01).count()
        };
        assert!(changed(&tiles[0].1) > changed(&after_one));
    }

    /// `cargo test -p ParaWorldEditor painted_zone -- --ignored`: colour painting on real
    /// Algoroc tiles survives leaving the tile and coming back.
    #[test]
    #[ignore]
    fn painted_zone_tiles_are_saved() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let client = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let load = |coords: ZoneTileCoords, name: &str| {
            let path = index.resolve(name).expect(name).path.clone();
            let area = RawArea::from_path(&path).unwrap();
            let data = crate::terrain_material::bake(&area, &index).unwrap().splat.expect("splat");
            let mut t = tile(coords, "x.area");
            t.path = path;
            t.splat_tint = data.tint.data.clone().map(Arc::new);
            t.splat_weights = Some(Arc::new(data.authoring_weights));
            t.raw_area = Arc::new(area);
            t
        };
        let first = ZoneTileCoords::from_world_pos(0.0, 0.0);
        let second = ZoneTileCoords::from_world_pos(600.0, 0.0);
        let mut streaming = WorldStreaming::default();
        streaming.loaded_tiles.insert(first, load(first, "map/eastern/eastern.3647.area"));
        streaming.loaded_tiles.insert(second, load(second, "map/eastern/eastern.3848.area"));
        let original = streaming.loaded_tiles[&first].raw_area.original.clone();
        let mut edit = crate::terrain_edit::TerrainEdit::default();
        let mut paint = crate::terrain_paint::TerrainPaint::default();
        let clutter = crate::clutter_paint::ClutterPaint::default();

        let go = |streaming: &mut WorldStreaming, coords,
            edit: &mut crate::terrain_edit::TerrainEdit, paint: &mut crate::terrain_paint::TerrainPaint| {
            visit(streaming, coords, edit, paint, &clutter);
            let t = &streaming.loaded_tiles[&coords];
            paint.load(&t.raw_area, t.splat_weights.as_deref().unwrap(), Vec2::ZERO).unwrap();
            paint.load_colors(t.splat_tint.as_deref().expect("tint"), &t.raw_area).unwrap();
        };
        let dab = |paint: &mut crate::terrain_paint::TerrainPaint, at: Vec2| {
            paint.color = [0, 255, 0];
            paint.begin();
            assert!(paint.color_brush_ext(at, 25.0, 1.0, 0.8, 0.5, 1.0, None, 0, false));
            paint.end();
            assert!(paint.dirty());
        };
        go(&mut streaming, first, &mut edit, &mut paint);
        dab(&mut paint, Vec2::new(-100.0, -100.0));
        go(&mut streaming, second, &mut edit, &mut paint);
        dab(&mut paint, Vec2::ZERO);
        go(&mut streaming, first, &mut edit, &mut paint);
        dab(&mut paint, Vec2::new(100.0, 100.0));
        let (tiles, errors) = streaming.edited_tiles(&edit, &mut paint, &clutter);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(tiles.len(), 2);
        for (path, bytes, _) in &tiles {
            let before = std::fs::read(path).unwrap();
            assert!(*bytes != before, "{}", path.display());
            let differing = bytes.iter().zip(&before).filter(|(a, b)| a != b).count();
            println!("{}: {} -> {} bytes, {differing} differ", path.display(), before.len(), bytes.len());
        }
        let both = tiles.iter().find(|(p, _, _)| p.ends_with("Eastern.3647.area")).unwrap();
        assert!(both.1 != original);
    }

    /// `cargo test -- --ignored --nocapture painting_costs`: what a texture stroke costs on real tiles.
    #[test]
    #[ignore]
    fn painting_costs() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let client = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        fn time<T>(name: &str, work: impl FnOnce() -> T) -> T {
            let start = std::time::Instant::now();
            let out = work();
            println!("{name}: {:.1} ms", start.elapsed().as_secs_f32() * 1000.0);
            out
        }
        let path = index.resolve("map/eastern/eastern.3848.area").unwrap().path.clone();
        let area = RawArea::from_path(&path).unwrap();
        let data = time("full bake of the tile", || crate::terrain_material::bake(&area, &index)).unwrap().splat.unwrap();
        println!("{} textures", data.layer_count);
        let coords = ZoneTileCoords::from_world_pos(0.0, 0.0);
        let origin = crate::cross_tile::origin_of(coords);
        let mut t = tile(coords, "x.area");
        t.path = path;
        t.splat_tint = data.tint.data.clone().map(Arc::new);
        t.splat_weights = Some(Arc::new(data.authoring_weights));
        t.cached_heights = Some(wildstar_formats::area::tile_heights(&area));
        t.raw_area = Arc::new(area);
        let mut streaming = WorldStreaming::default();
        streaming.loaded_tiles.insert(coords, t);
        let mut edit = crate::terrain_edit::TerrainEdit::default();
        let clutter = crate::clutter_paint::ClutterPaint::default();
        let paint = crate::terrain_paint::TerrainPaint::default();
        let mut space = time("working copy of a neighbour", || streaming.workspace(coords, &mut edit, &paint)).unwrap();
        let paint = &mut space.paint;
        let id = paint.slots.iter().flatten().copied().find(|&id| id != 0).unwrap();
        time("begin", || paint.begin());
        for radius in [8.0, 30.0, 80.0] {
            time(&format!("dab r={radius}"), || paint.brush_ext(origin, id, radius, 1.0, 0.6, 0.5, 0.016, None, 0, false));
        }
        time("weights for the GPU", || paint.streamed_overlay(Some(coords), &streaming, &crate::terrain_paint::TerrainPaint::default()));
        time("tint for the GPU", || paint.upload_splat_tint(&streaming.loaded_tiles[&coords].raw_area, 0, &mut Vec::new()));
        time("end", || paint.end());
        time("dirty", || paint.dirty());
        time("preview area", || paint.preview_area(&streaming.loaded_tiles[&coords].raw_area));
        let raw = streaming.loaded_tiles[&coords].raw_area.clone();
        let base = time("  parse", || RawArea::from_bytes(raw.original.clone())).unwrap();
        let (patches, cells) = time("  texture blocks", || paint.native_texture_edits(&base)).unwrap();
        println!("  {cells} cells, {} patches, {} bytes", patches.len(), raw.original.len());
        time("  colour blocks", || paint.native_color_edits(&base)).unwrap();
        time("  write blocks", || base.with_cell_block_changes(&patches)).unwrap();
        time("  whole build", || paint.build_native_bytes(&base, &[])).unwrap();
        time("copy for the thread", || paint.export_copy());
        time("overlay", || paint.render_weight_overlay());
        time("end of the stroke: save tile", || streaming.save_tile(coords, &space.edit, &mut space.paint, &clutter));
        time("  waiting for its bytes", || streaming.settle_saves());
        assert!(streaming.pending.contains_key(&coords), "{:?}", streaming.edit_errors);
        time("edited tiles (autosave)", || streaming.edited_tiles(&edit, &mut space.paint, &clutter));
    }
}
