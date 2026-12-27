//! The "Zone & Sky" window: assign WorldZones (sub zones are zones with a
//! parent) and WorldSkies to the cells of the open tile.
//!
//! A change is put into the tile in memory at once, so the sky preview follows,
//! and applied again to the bytes when saving.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy_egui::egui;
use wildstar_formats::area::RawArea;
use wildstar_formats::area::zone_write::{CellAssign, ZoneSkyBlocks};
use wildstar_formats::table_write::{append_row, append_text};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::{Table, world_skies, world_zones};

/// What is written into a cell: old blocks put back by an undo, then the assignment.
#[derive(Default, Clone)]
struct CellEdit {
    base: ZoneSkyBlocks,
    assign: CellAssign,
}

/// The blocks that cells had before a step, by tile, oldest first.
type Before = Vec<(PathBuf, BTreeMap<usize, ZoneSkyBlocks>)>;

struct TileEdit {
    cells: BTreeMap<usize, CellEdit>,
    /// The tile with the edits, and as it was before the first one.
    bytes: Vec<u8>,
    before: Arc<RawArea>,
}

struct Entry {
    id: u32,
    parent: u32,
    name: String,
}

#[derive(Default)]
struct Catalog {
    /// Parents first, each followed by its sub zones.
    zones: Vec<(usize, Entry)>,
    skies: Vec<Entry>,
    info: crate::zone_content::Content,
    kits: Vec<(u32, String)>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page { #[default] Zones, Paint, Sky, Music, More }

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Scope { #[default] Map, Tile, All }

#[derive(Default)]
pub struct ZoneSky {
    pub open: bool,
    catalog: Option<Catalog>,
    filter: String,
    sky_filter: String,
    music_filter: String,
    music_draft: Option<(u32, u32)>,
    game: Option<PathBuf>,
    whole_tile: bool,
    include_children: bool,
    all_loaded: bool,
    map: crate::zone_map::MapIndex,
    scope: Scope,
    all_skies: bool,
    pub page: Page,
    pub brush_radius: f32,
    pub erase: bool,
    hide_overlay: bool,
    pub last_point: Option<bevy::math::Vec2>,
    zone: Option<u32>,
    sky: Option<u32>,
    radius: usize,
    edits: HashMap<PathBuf, TileEdit>,
    undo: Vec<Before>,
    redo: Vec<Before>,
    running: Before,
    /// Counts the steps, for the history.
    pub pushes: u64,
    message: String,
    new_name: String,
    new_is_sub: bool,
}

impl ZoneSky {
    /// Changes with the content of the edits, 0 for none.
    pub fn mark(&self) -> u64 { crate::file_menu::mark(self.edits.iter().map(|(p, e)| (p, &e.bytes))) }
    pub fn forget(&mut self) {
        self.edits.clear();
        for steps in [&mut self.undo, &mut self.redo] { steps.clear(); }
        self.running.clear();
    }

    /// File what was changed since the last call as one undo step.
    pub fn end_step(&mut self) {
        if self.running.is_empty() { return; }
        self.undo.push(std::mem::take(&mut self.running));
        if self.undo.len() > 64 { self.undo.remove(0); }
        self.redo.clear();
        self.pushes += 1;
    }

    /// Put old blocks back into a tile, as a part of the running step.
    fn put_back(&mut self, path: &Path, area: &RawArea, cells: BTreeMap<usize, ZoneSkyBlocks>) -> Result<RawArea, String> {
        let after = crate::data_tool::reread(area, area.with_zone_sky_blocks(&cells)?)?;
        let edit = tile_edit(&mut self.edits, path, area);
        let mut before = BTreeMap::new();
        for (i, blocks) in cells {
            if let Some(cell) = &area.cells[i] { before.insert(i, cell.zone_sky_blocks(blocks.sky.is_some(), blocks.zone.is_some())); }
            let now = edit.cells.entry(i).or_default();
            if blocks.sky.is_some() { (now.base.sky, now.assign.sky, now.assign.corners) = (blocks.sky, None, [None; 4]); }
            if blocks.zone.is_some() { (now.base.zone, now.assign.zone) = (blocks.zone, None); }
        }
        edit.bytes = after.original.clone();
        self.running.push((path.to_owned(), before));
        Ok(after)
    }

    pub fn navigation(&mut self, ui: &mut egui::Ui) {
        let before = self.page;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 4.0;
            for (page, name) in [(Page::Zones,"Zones"), (Page::Paint,"Paint"), (Page::Sky,"Sky"),
                (Page::Music,"Music"), (Page::More,"More")] {
                ui.selectable_value(&mut self.page, page, name);
            }
        });
        if before != self.page { self.message.clear(); self.last_point = None; }
    }

    pub fn painting(&self) -> bool { self.open && self.page == Page::Paint }
    pub fn overlay_zone(&self) -> Option<u32> {
        (self.painting() && !self.hide_overlay).then_some(self.zone.unwrap_or(0))
    }
    pub fn pick(&mut self, id: u32) {
        if id != 0 { self.zone = Some(id); self.filter.clear(); self.erase = false; }
    }

    pub fn resize_brush(&mut self, factor: f32) {
        self.brush_radius = (self.brush_radius * factor).clamp(0.5, 64.0);
    }

    pub fn stroke_to(&mut self, data: &mut crate::data_tool::DataTool,
        streaming: &crate::streaming::WorldStreaming, loaded: &crate::LoadedArea,
        edit: &crate::terrain_edit::TerrainEdit, world: bevy::math::Vec2, erase: bool) {
        if !self.painting() { return; }
        let Some(id) = self.zone.or(erase.then_some(0)) else { return };
        let last = self.last_point.replace(world).unwrap_or(world);
        let old = (data.kind, data.zone);
        data.kind = crate::data_tool::DataKind::Zone;
        data.zone = id;
        if !data.stroking() { data.message.clear(); }
        let radius = self.brush_radius.clamp(0.5,64.0);
        let steps = (last.distance(world) / (radius*0.5)).ceil() as usize;
        // Don't draw a long bridge across a raycast jump.
        let steps = if steps > 96 { 1 } else { steps.max(1) };
        for n in 1..=steps {
            let at = last.lerp(world, n as f32 / steps as f32);
            data.brush(streaming, loaded, edit, at, radius, erase);
        }
        (data.kind, data.zone) = old;
    }

    /// Change zones and skies of single cells of a tile.
    pub fn set_cells(&mut self, path: &Path, area: &RawArea, cells: BTreeMap<usize, CellAssign>) -> Result<RawArea, String> {
        assign(&mut self.edits, &mut self.running, path, area, cells)
    }

    /// Read the tables again: a zone was made or changed elsewhere.
    pub fn reload(&mut self) { self.catalog = None; }

    /// A new zone or sub zone in the game folder's tables, shown in the lists of the open map.
    pub fn add_zone(&mut self, index: &AssetIndex, game: &Path, name: &str, parent: Option<u32>) -> Result<u32, String> {
        let id = create_zone(index, game, name, parent)?;
        self.map.created.insert(id);
        self.catalog = None;
        Ok(id)
    }

    /// All zones as (id, parent, name), parents first.
    pub fn zones(&mut self, index: &AssetIndex) -> Result<impl Iterator<Item = (u32, u32, &str)>, String> {
        zone_names(self, Some(index)).ok_or("The zone tables could not be read")?;
        Ok(self.catalog.iter().flat_map(|c| c.zones.iter().map(|(_, z)| (z.id, z.parent, z.name.as_str()))))
    }

    /// What the zone tables say beside the names; after `zones` or `zone_names`.
    pub fn zone_facts(&self) -> Option<&crate::zone_content::Content> { self.catalog.as_ref().map(|c| &c.info) }

    /// Sound kits and the zones that use them.
    pub fn kits(&self) -> &[(u32, String)] { self.catalog.as_ref().map_or(&[], |c| &c.kits) }

    /// The zone chosen in the list, if any.
    pub fn chosen_zone(&self) -> Option<u32> {
        self.zone
    }

    pub(crate) fn restored_tile(&self, path: &Path, area: &RawArea) -> Option<Result<RawArea, String>> {
        let edit = self.edits.get(path)?;
        Some(written(area, &edit.cells).and_then(RawArea::from_bytes))
    }

    /// Apply the assignments to composed tiles, and add edited tiles that have
    /// no other change.
    pub fn add_to_tiles(&self, tiles: &mut Vec<(PathBuf, Vec<u8>, String)>,
        errors: &mut Vec<String>) {
        for (path, edit) in &self.edits {
            if !tiles.iter().any(|t| &t.0 == path) {
                tiles.push((path.clone(), edit.bytes.clone(), String::new()));
            }
            let tile = tiles.iter_mut().find(|t| &t.0 == path).unwrap();
            match patch(&tile.1, &edit.cells) {
                Ok(bytes) => {
                    tile.1 = bytes;
                    if !tile.2.is_empty() {
                        tile.2.push_str(", ");
                    }
                    tile.2.push_str(&format!("zone/sky of {} cells", edit.cells.len()));
                }
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
    }

    /// The same for a single tile being saved.
    pub fn apply(&self, source: &Path, bytes: Vec<u8>, summary: &mut String)
        -> Result<Vec<u8>, String> {
        let Some(edit) = self.edits.get(source) else { return Ok(bytes) };
        summary.push_str(&format!(", zone/sky of {} cells", edit.cells.len()));
        patch(&bytes, &edit.cells)
    }
}

fn patch(bytes: &[u8], cells: &BTreeMap<usize, CellEdit>) -> Result<Vec<u8>, String> {
    written(&RawArea::from_bytes(bytes.to_vec())?, cells)
}

fn written(area: &RawArea, cells: &BTreeMap<usize, CellEdit>) -> Result<Vec<u8>, String> {
    let assigns = cells.iter().map(|(&i, c)| (i, c.assign)).collect();
    if cells.values().all(|c| c.base == ZoneSkyBlocks::default()) { return area.with_zone_sky(&assigns); }
    let bases = cells.iter().map(|(&i, c)| (i, c.base.clone())).collect();
    RawArea::from_bytes(area.with_zone_sky_blocks(&bases)?)?.with_zone_sky(&assigns)
}

/// The loaded tiles in memory, whether one is open for editing, and their low corners.
pub fn tiles(edit: &crate::terrain_edit::TerrainEdit, streaming: &crate::streaming::WorldStreaming, loaded: &crate::LoadedArea)
    -> Vec<(PathBuf, Arc<RawArea>, bool, bevy::math::Vec2)> {
    let open = edit.source.as_deref();
    let bound = |path: &Path| open == Some(path) && (streaming.active_map.is_none() || streaming.bound_tile.is_some());
    if streaming.active_map.is_none() {
        return edit.source.clone().zip(loaded.tile.clone()).map(|(path, area)| (path, Arc::new(area), true, edit.origin - 256.0)).into_iter().collect();
    }
    streaming.loaded_tiles.iter().map(|(c, t)| (t.path.clone(), t.raw_area.clone(), bound(&t.path),
        bevy::math::Vec2::from_array(c.world_origin()))).collect()
}

/// Show a tile whose zones or skies were changed.
pub fn put(path: &Path, after: RawArea, open: bool, streaming: &mut crate::streaming::WorldStreaming, loaded: &mut crate::LoadedArea) {
    streaming.replace_area(path, &after);
    if open { loaded.tile = Some(after); }
}

/// Take the last change of zones or skies of whole cells back, or bring it again.
pub fn step(forward: bool, state: &mut crate::ParaWorldState, edit: &crate::terrain_edit::TerrainEdit,
    streaming: &mut crate::streaming::WorldStreaming, loaded: &mut crate::LoadedArea) -> crate::history::Outcome {
    use crate::history::Outcome;
    let tool = &mut state.zone_sky;
    tool.end_step();
    let Some(group) = (if forward { tool.redo.pop() } else { tool.undo.pop() }) else { return Outcome::Gone };
    let there = tiles(edit, streaming, loaded);
    if !group.iter().all(|(path, _)| there.iter().any(|t| &t.0 == path)) {
        if forward { tool.redo.push(group) } else { tool.undo.push(group) }
        return Outcome::Blocked;
    }
    for (path, cells) in group.into_iter().rev() {
        // Read again: a tile can be in the step twice.
        let Some((_, area, open, _)) = tiles(edit, streaming, loaded).into_iter().find(|t| t.0 == path) else { continue };
        match tool.put_back(&path, &area, cells) {
            Ok(after) => put(&path, after, open, streaming, loaded),
            Err(error) => tool.message = error,
        }
    }
    let inverse = std::mem::take(&mut tool.running);
    if forward { tool.undo.push(inverse) } else { tool.redo.push(inverse) }
    Outcome::Done
}

/// The cells a change covers: a square around `centre`, or all of them.
fn covered(centre: usize, radius: Option<usize>) -> Vec<usize> {
    let (cx, cz) = (centre % 16, centre / 16);
    (0..256_usize)
        .filter(|i| radius.is_none_or(|r| (i % 16).abs_diff(cx) <= r && (i / 16).abs_diff(cz) <= r))
        .collect()
}

const ZONE_TABLE: &str = "DB/WorldZone.tbl";
const TEXTS: &str = "ClientDataEN/en-US.bin";
/// Everstar Grove: an ordinary open world zone to copy the other fields from.
const TEMPLATE_ZONE: u32 = 1414;

/// The game folder's own copy of `file`, if it has one.
fn changed(game: Option<&Path>, file: &str) -> Option<PathBuf> {
    game.map(|g| g.join(file)).filter(|p| p.is_file())
}

/// The bytes of `file` as the game folder has them, else as shipped.
pub(crate) fn current(index: &AssetIndex, game: &Path, file: &str, virtual_name: &str)
    -> Result<Vec<u8>, String> {
    let path = changed(Some(game), file).or_else(|| index.resolve(virtual_name)
            .or_else(|| index.find_name(virtual_name.rsplit('/').next().unwrap_or("")).into_iter().next())
            .map(|a| a.path.clone()))
        .ok_or_else(|| format!("{virtual_name} not found"))?;
    std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(fail)?;
    // The packer ignores `.tmp`.
    let partial = path.with_extension("tmp");
    std::fs::write(&partial, bytes).map_err(fail)?;
    std::fs::rename(&partial, path).map_err(fail)
}

/// A new zone for a map that is made now (name in the language file, row in WorldZone.tbl).
pub fn create_map_zone(index: &AssetIndex, game: &Path, name: &str) -> Result<u32, String> {
    create_zone(index, game, name, None)
}

/// All skies as (id, file name), read from the tables when first asked for.
pub fn sky_choices<'a>(this: &'a mut ZoneSky, index: Option<&AssetIndex>)
    -> Option<impl Iterator<Item = (u32, &'a str)>> {
    zone_names(this, index)?;
    this.catalog.as_ref().map(|c| c.skies.iter().map(|s| (s.id, s.name.as_str())))
}

/// Add a zone with its name to the game folder's table and language file.
fn create_zone(index: &AssetIndex, game: &Path, name: &str, parent: Option<u32>)
    -> Result<u32, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err("Give the zone a name of 1 to 64 characters.".into());
    }
    let (texts, text_id) = append_text(&current(index, game, TEXTS, "en-US.bin")?, name)?;
    let bytes = current(index, game, ZONE_TABLE, ZONE_TABLE)?;
    let fields = Table::from_bytes(&bytes)?;
    let title = fields.column("localizedTextIdName").ok_or("Missing zone name column")?;
    let parent_id = fields.column("parentZoneId").ok_or("Missing parent zone column")?;
    let (table, id) = append_row(&bytes, parent.unwrap_or(TEMPLATE_ZONE),
        &[(title, text_id), (parent_id, parent.unwrap_or(0))])?;
    // Text first: a table row must never point at a missing name.
    save(&game.join(TEXTS), &texts)?;
    save(&game.join(ZONE_TABLE), &table)?;
    Ok(id)
}

fn catalog(index: &AssetIndex, game: Option<&Path>) -> Result<Catalog, String> {
    let read = |name: &str| {
        if let Some(own) = changed(game, &format!("DB/{name}")) {
            return Table::read_file(&own);
        }
        let asset = index.resolve(&format!("DB/{name}"))
            .or_else(|| index.find_name(name).into_iter().next())
            .ok_or_else(|| format!("{name} not found"))?;
        Table::read_file(&asset.path)
    };
    let texts = match changed(game, TEXTS) {
        Some(own) => std::fs::read(own).ok().and_then(crate::npc_data::Texts::parse),
        None => crate::npc_data::Texts::load(index),
    };
    let table = read("WorldZone.tbl")?;
    let info = crate::zone_content::zone_info(index, &table, texts.as_ref())?;
    let kits = info.used_kits();
    let mut zones: Vec<Entry> = world_zones(&table)?.into_values()
        .map(|z| Entry {
            id: z.id,
            parent: z.parent_zone_id,
            name: info.zone_names.get(&z.id).cloned()
                .unwrap_or_else(|| "(no name)".into()),
        })
        .collect();
    // Unnamed zones go to the end.
    zones.sort_by_key(|z| (z.name.starts_with('('), z.name.clone(), z.id));
    let mut skies: Vec<Entry> = world_skies(&read("WorldSky.tbl")?)?.into_values()
        .map(|s| Entry {
            id: s.id,
            parent: 0,
            name: s.asset_path.rsplit(['\\', '/']).next().unwrap_or("").to_string(),
        })
        .filter(|s| !s.name.is_empty())
        .collect();
    skies.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
    Ok(Catalog { zones: tree(zones), skies, info, kits })
}

/// Order zones as a tree and give each its depth.
fn tree(zones: Vec<Entry>) -> Vec<(usize, Entry)> {
    let ids: std::collections::HashSet<u32> = zones.iter().map(|z| z.id).collect();
    let mut children: BTreeMap<u32, Vec<Entry>> = BTreeMap::new();
    for zone in zones {
        let parent = if ids.contains(&zone.parent) && zone.parent != zone.id { zone.parent } else { 0 };
        children.entry(parent).or_default().push(zone);
    }
    let mut ordered = Vec::new();
    let mut open: Vec<(usize, Entry)> = children.remove(&0).unwrap_or_default()
        .into_iter().rev().map(|z| (0, z)).collect();
    while let Some((depth, zone)) = open.pop() {
        if let Some(sub) = children.remove(&zone.id) {
            open.extend(sub.into_iter().rev().map(|z| (depth + 1, z)));
        }
        ordered.push((depth, zone));
    }
    ordered
}

fn list(ui: &mut egui::Ui, id: &str, entries: Vec<(usize, &Entry)>, chosen: &mut Option<u32>) {
    ui.push_id(id, |ui| {
        egui::ScrollArea::vertical().max_height(176.0).auto_shrink([false, true])
            .show_rows(ui, ui.spacing().interact_size.y, entries.len(), |ui, rows| {
                for (depth, entry) in &entries[rows] {
                    ui.horizontal(|ui| {
                        ui.add_space((*depth).min(4) as f32 * 10.0);
                        let text = format!("{}  [{}]", entry.name, entry.id);
                        if ui.add(egui::Button::selectable(*chosen == Some(entry.id), &text).truncate())
                            .on_hover_text(&text).clicked() { *chosen = Some(entry.id); }
                    });
                }
            });
    });
}

/// What the window wants done with the open tile.
pub enum Change {
    Assigned(RawArea),
    Reverted(Arc<RawArea>),
}

fn zone_at(cell: &wildstar_formats::area::AreaCell) -> Option<u32> {
    cell.zone_id_at(32, 32).or_else(|| cell.zones().map(|z| z[0])).filter(|&id| id != 0)
}

/// Sky is stored per corner of a whole cell. Don't overwrite a boundary
/// shared with another zone, even when the centre lies inside the target.
fn sky_targets(area: &RawArea, ids: &BTreeSet<u32>, sky: u32) -> (BTreeMap<usize, CellAssign>, usize) {
    let mut cells = BTreeMap::new();
    let mut mixed = 0;
    for (i, cell) in area.cells.iter().enumerate() {
        let Some(cell) = cell else { continue };
        let Some(zones) = cell.zones() else { continue };
        if !zones.iter().any(|id| ids.contains(id)) { continue; }
        let mut used = [false; 4];
        if let Some(flags) = cell.block(16) {
            for byte in flags { used[((byte >> 3) & 3) as usize] = true; }
        } else {
            used[0] = true;
        }
        let mut inside = false;
        let mut outside = false;
        for (used, id) in used.into_iter().zip(zones) {
            if used {
                if ids.contains(&id) { inside = true; } else { outside = true; }
            }
        }
        if inside && outside { mixed += 1; }
        if inside && !outside { cells.insert(i, CellAssign { sky: Some(sky), ..Default::default() }); }
    }
    (cells, mixed)
}

fn tile_edit<'a>(edits: &'a mut HashMap<PathBuf, TileEdit>, path: &Path, area: &RawArea) -> &'a mut TileEdit {
    edits.entry(path.to_owned()).or_insert_with(|| TileEdit {
        cells: BTreeMap::new(), bytes: Vec::new(), before: Arc::new(area.clone()),
    })
}

fn assign(edits: &mut HashMap<PathBuf, TileEdit>, running: &mut Before, path: &Path, area: &RawArea,
    cells: BTreeMap<usize, CellAssign>) -> Result<RawArea, String> {
    if cells.is_empty() { return Err("No editable cells selected.".into()); }
    let after = crate::data_tool::reread(area, area.with_zone_sky(&cells)?)?;
    running.push((path.to_owned(), cells.iter().filter_map(|(&i, a)|
        Some((i, area.cells[i].as_ref()?.zone_sky_blocks(a.sets_sky(), a.zone.is_some())))).collect()));
    let edit = tile_edit(edits, path, area);
    for (i, a) in cells { edit.cells.entry(i).or_default().assign.merge(a); }
    edit.bytes = after.original.clone();
    Ok(after)
}

fn cell_map(ui: &mut egui::Ui, area: &RawArea, selected: &mut usize, zone: Option<u32>, radius: Option<usize>) {
    let side = ui.available_width().min(224.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click_and_drag());
    let step = side / 16.0;
    if let Some(pos) = response.interact_pointer_pos() {
        let d = (pos - rect.min) / step;
        *selected = (d.y as usize).min(15) * 16 + (d.x as usize).min(15);
    }
    let painter = ui.painter();
    for (i, cell) in area.cells.iter().enumerate() {
        let min = rect.min + egui::vec2((i % 16) as f32, (i / 16) as f32) * step;
        let r = egui::Rect::from_min_size(min, egui::Vec2::splat(step)).shrink(0.6);
        let id = cell.as_ref().and_then(zone_at);
        let color = if cell.is_none() { egui::Color32::from_gray(24) }
            else if id.is_some() && id == zone { egui::Color32::from_rgb(39, 174, 151) }
            else if id.is_some() { egui::Color32::from_rgb(82, 102, 132) }
            else { egui::Color32::from_gray(60) };
        painter.rect_filled(r, 1.0, color);
        if i == *selected { painter.circle_filled(r.center(), step * 0.22, egui::Color32::WHITE); }
    }
    let (x, y) = (*selected % 16, *selected / 16);
    let n = radius.unwrap_or(16);
    let lo = egui::vec2(x.saturating_sub(n) as f32, y.saturating_sub(n) as f32);
    let hi = egui::vec2((x+n+1).min(16) as f32, (y+n+1).min(16) as f32);
    painter.rect_stroke(egui::Rect::from_min_max(rect.min + lo*step, rect.min + hi*step),
        0.0, egui::Stroke::new(1.5, egui::Color32::YELLOW), egui::StrokeKind::Inside);
    ui.small("Green: chosen zone at cell centre. Yellow: assignment area.");
}

fn music(ui: &mut egui::Ui, catalog: &Catalog, zone: u32, filter: &mut String,
    draft: &mut Option<(u32, u32)>) -> Option<u32> {
    let now = *catalog.info.kits.get(&zone)?;
    let parent = catalog.info.parents.get(&zone).copied().unwrap_or(0);
    let mut kit = draft.filter(|d| d.0 == zone).map_or(now, |d| d.1);
    let mut save = None;
    ui.strong(format!("Music & ambience · Kit {now}"));
    ui.push_id("zone-music", |ui| {
        ui.small("Choose a sound kit by source zone or kit ID.");
        ui.add(egui::TextEdit::singleline(filter).desired_width(f32::INFINITY).hint_text("Search music"));
        let query = filter.trim().to_lowercase();
        let matches: BTreeSet<_> = catalog.info.zone_names.iter()
            .filter(|(_, name)| !query.is_empty() && name.to_lowercase().contains(&query))
            .filter_map(|(id, _)| catalog.info.shipped.get(id).copied()).collect();
        let found: Vec<_> = catalog.kits.iter().filter(|(id, _)| query.is_empty()
            || id.to_string() == query || matches.contains(id)).collect();
        egui::ScrollArea::vertical().id_salt("kits").max_height(136.0)
            .show_rows(ui, ui.spacing().interact_size.y, found.len(), |ui, rows| {
                for (id, names) in &found[rows] {
                    let text = format!("[{id}] {names}");
                        if ui.add(egui::Button::selectable(kit == *id, &text).truncate()).on_hover_text(&text).clicked() {
                            kit = *id;
                        }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if parent != 0 && let Some(&p) = catalog.info.kits.get(&parent)
                && ui.button(format!("Copy parent ({p})")).clicked() { kit = p; }
            if let Some(&original) = catalog.info.shipped.get(&zone)
                && ui.button(format!("Original ({original})")).clicked() { kit = original; }
            if ui.button("No own kit").clicked() { kit = 0; }
        });
        ui.small(format!("Writes WorldZone.tbl immediately for zone {zone} everywhere. Child kits stay unchanged."));
        if ui.add_enabled(kit != now, egui::Button::new(format!("Save kit {kit} to zone {zone}"))).clicked() {
            save = Some(kit);
        }
    });
    *draft = Some((zone, kit));
    save
}

/// Names of all zones, read from the tables when first asked for.
pub fn zone_names<'a>(this: &'a mut ZoneSky, index: Option<&AssetIndex>)
    -> Option<&'a std::collections::HashMap<u32, String>> {
    if this.catalog.is_none() {
        let game = crate::debug_client::folder();
        this.catalog = catalog(index?, game.as_deref()).ok();
        this.game = game;
    }
    this.catalog.as_ref().map(|c| &c.info.zone_names)
}

pub fn panel(ui: &mut egui::Ui, this: &mut ZoneSky, selected: &mut usize,
    tile: Option<(&Path, &RawArea)>, index: Option<&AssetIndex>,
    streaming: &mut crate::streaming::WorldStreaming, content: &mut crate::zone_content::ZoneContent,
    data: &mut crate::data_tool::DataTool) -> Option<Change> {
    if !this.open { return None; }
    let Some(index) = index else { ui.label("Choose ClientData first."); return None; };
    let game = crate::debug_client::folder();
    if this.game != game {
        this.catalog = None;
        this.music_draft = None;
        this.game = game.clone();
        this.map = Default::default();
        this.zone = None;
        this.sky = None;
    }
    if this.catalog.is_none() {
        match catalog(index, game.as_deref()) {
            Ok(catalog) => {
                content.refresh_zones(&catalog.info);
                this.catalog = Some(catalog);
            }
            Err(error) => { ui.label(error); return None; }
        }
    }
    if this.map.update(streaming.active_map.as_ref(), tile, data.serial, game.as_deref()) {
        this.zone = None;
        this.sky = None;
        this.scope = Scope::Map;
        this.all_skies = false;
        this.music_draft = None;
        this.filter.clear();
        this.music_filter.clear();
        this.sky_filter.clear();
        this.new_name.clear();
        this.message.clear();
        this.whole_tile = false;
        this.include_children = false;
        this.all_loaded = false;
        this.radius = 0;
        this.erase = false;
        this.last_point = None;
        this.page = Page::Zones;
        content.places.active = false;
    }
    let catalog = this.catalog.as_ref()?;
    if let Some(id) = this.zone && !catalog.info.parents.contains_key(&id)
        && !this.map.used.zones.contains(&id) { this.zone = None; }
    let label = |id: u32| format!("{} [{id}]", catalog.info.zone_names.get(&id).map_or("Unnamed", String::as_str));
    let sky_name = |id: u32| format!("{} [{id}]", catalog.skies.iter().find(|e| e.id == id)
        .map_or("Unknown sky", |e| e.name.as_str()));
    *selected = (*selected).min(255);
    let cell = tile.and_then(|(_,area)| area.cells[*selected].as_ref());
    let here = cell.and_then(zone_at);
    let current_sky = cell.and_then(|c| c.sky_ids()).and_then(|c| c.into_iter().flatten().find(|&id| id != 0));
    if this.zone.is_none() {
        this.zone = here.or_else(|| this.map.current.zones.first().copied());
    }
    if this.sky.is_none() { this.sky = current_sky; }
    if this.map.title.is_empty() {
        ui.small("Open a map or AREA to edit terrain.");
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&this.map.title);
            if this.map.done < this.map.total {
                ui.spinner();
                ui.small(format!("{} / {} tiles", this.map.done, this.map.total));
            } else {
                let count = this.map.used.zones.len();
                ui.small(format!("· {count} {}", if count == 1 { "zone" } else { "zones" }));
            }
        });
        if this.map.failed > 0 { ui.small(format!("{} unreadable tiles", this.map.failed)); }
    }
    let mut reload = false;
    let choose = matches!(this.page, Page::Zones | Page::Paint);
    let mut sole_selection = false;
    if choose {
        ui.horizontal(|ui| {
            for (scope, text) in [(Scope::Map,"This map"), (Scope::Tile,"Tile"), (Scope::All,"All")] {
                if ui.selectable_value(&mut this.scope, scope, text).changed() { this.filter.clear(); }
            }
        });
        ui.add(egui::TextEdit::singleline(&mut this.filter).desired_width(f32::INFINITY).hint_text("Find zone or subzone"));
        let query = this.filter.trim().to_lowercase();
        let mut local = match this.scope {
            Scope::Map => this.map.used.zones.clone(),
            Scope::Tile => this.map.current.zones.clone(),
            Scope::All => BTreeSet::new(),
        };
        if this.scope == Scope::Map {
            local.extend(&this.map.created);
            // Keep the hierarchy even when a parent has no samples of its own.
            for id in local.clone() {
                let mut at = id;
                while let Some(&parent) = catalog.info.parents.get(&at) {
                    if parent == 0 || !local.insert(parent) { break; }
                    at = parent;
                }
            }
        }
        let unknown: Vec<_> = local.iter().filter(|id| !catalog.info.parents.contains_key(id))
            .map(|&id| Entry { id, parent: 0, name: "Unlisted zone".into() }).collect();
        let entries: Vec<_> = catalog.zones.iter()
            .filter(|(_,z)| (this.scope == Scope::All || local.contains(&z.id))
                && (query.is_empty() || z.id.to_string() == query || z.name.to_lowercase().contains(&query)))
            .map(|(d,z)| (if query.is_empty() && this.scope != Scope::Tile { *d } else { 0 },z))
            .chain(unknown.iter().filter(|e| query.is_empty() || e.id.to_string() == query).map(|e| (0,e)))
            .collect();
        if entries.is_empty() {
            ui.small(if query.is_empty() { "No assigned zones here. Create one or choose All." }
                else { "No matching zones in this view." });
        } else {
            let before = this.zone;
            list(ui, "zones", entries, &mut this.zone);
            sole_selection = this.scope == Scope::Map && local.len() == 1
                && this.zone.is_some_and(|id| local.contains(&id));
            if before != this.zone { this.erase = false; this.message.clear(); data.message.clear(); }
        }
    }
    ui.separator();
    if !sole_selection {
        ui.horizontal_wrapped(|ui| {
            ui.strong(this.zone.map_or("No zone selected".into(), label));
            if !choose && ui.small_button("Change").clicked() { this.page = Page::Zones; }
        });
    }
    if this.brush_radius == 0.0 { this.brush_radius = 8.0; }
    if this.page == Page::Paint {

        ui.horizontal(|ui| {
            ui.selectable_value(&mut this.erase, false, "Paint");
            ui.selectable_value(&mut this.erase, true, "Erase");
        });
        ui.add(egui::Slider::new(&mut this.brush_radius, 0.5..=64.0).logarithmic(true).suffix(" m").text("Radius"));
        let mut overlay = !this.hide_overlay;
        if ui.checkbox(&mut overlay, "Show zone colours").changed() { this.hide_overlay = !overlay; }
        ui.small("Drag to paint · Shift to erase · Alt-click to pick");
        if this.zone.is_none() && !this.erase { ui.small("Choose a zone above to paint."); }
        ui.small("Ctrl+Z undo · Ctrl+S save");
        if !data.message.is_empty() { ui.label(&data.message); }
        if let Some(cell) = cell {
            let slots = cell.zones().unwrap_or_default();
            ui.separator();
            ui.small(format!("Cell {} · {}/4 zone slots", selected, slots.iter().filter(|&&id| id != 0).count()));
            ui.small(format!("Base: {}", if slots[0] == 0 { "Unassigned".into() } else { label(slots[0]) }));
        }
    }
    if this.page == Page::Zones {
        if let Some(zone) = this.zone {
            if let Some(&parent) = catalog.info.parents.get(&zone).filter(|&&id| id != 0)
                && ui.link(format!("Parent · {}", label(parent))).clicked() {
                this.zone = Some(parent);
                this.filter.clear();
            }
            if ui.button("Paint on terrain").clicked() {
                this.page = Page::Paint;
                this.erase = false;
                data.message.clear();
            }
        }
        if let Some(id) = here && this.zone != Some(id)
            && ui.small_button(format!("Pick cell {} · {}", selected, label(id))).clicked() { this.zone = Some(id); this.filter.clear(); this.erase = false; }
        ui.collapsing("Create zone or subzone", |ui| {
            ui.add(egui::TextEdit::singleline(&mut this.new_name).hint_text("New name"));
            ui.checkbox(&mut this.new_is_sub, "Child of selected zone");
            ui.small("Creates the name and zone in the game folder immediately.");
            if ui.add_enabled(!this.new_is_sub || this.zone.is_some(), egui::Button::new("Create")).clicked() {
                let parent = this.zone.filter(|_| this.new_is_sub);
                match game.as_deref().ok_or_else(|| "Choose a game folder first.".to_string())
                    .and_then(|g| create_zone(index, g, &this.new_name, parent)) {
                    Ok(id) => {
                        this.zone = Some(id);
                        this.scope = Scope::Map;
                        this.map.created.insert(id);
                        this.new_name.clear();
                        this.filter.clear();
                        reload = true;
                        this.message = format!("Created zone {id}. Assign it to terrain below.");
                    }
                    Err(error) => this.message = error,
                }
            }
        });
    }
    if this.page == Page::Music && this.zone.is_some_and(|id| !catalog.info.kits.contains_key(&id)) {
        ui.small("No WorldZone table entry for this ID.");
    }
    if this.page == Page::Music && this.zone.is_none() {
        ui.small("Select a zone first.");
    }
    if this.page == Page::Music && let Some(zone) = this.zone
        && let Some(kit) = music(ui, catalog, zone, &mut this.music_filter, &mut this.music_draft) {
        match game.as_deref().ok_or_else(|| "Choose a game folder first.".to_string())
            .and_then(|g| crate::zone_content::set_music(index, g, zone, kit)) {
            Ok(()) => {
                reload = true;
                this.message = format!("Saved kit {kit} for {}. Restart the game to hear it.", label(zone));
            }
            Err(error) => this.message = error,
        }
    }
    if this.page == Page::Sky {
        ui.strong("Skybox");
        if let Some(id) = current_sky && ui.small_button(format!("Pick from cell {}", selected))
            .on_hover_text(sky_name(id)).clicked() { this.sky = Some(id); }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut this.all_skies, false, "This map");
            ui.selectable_value(&mut this.all_skies, true, "All skies");
        });
        ui.add(egui::TextEdit::singleline(&mut this.sky_filter).desired_width(f32::INFINITY).hint_text("Sky name or ID"));
        let query = this.sky_filter.trim().to_lowercase();
        let skies: Vec<_> = catalog.skies.iter().filter(|e| (this.all_skies || this.map.used.skies.contains(&e.id))
            && (query.is_empty() || e.id.to_string() == query || e.name.to_lowercase().contains(&query)))
            .map(|e| (0,e)).collect();
        if skies.is_empty() { ui.small("No matches. Browse All skies."); }
        else { list(ui, "skies", skies, &mut this.sky); }
        if let Some(sky) = this.sky { ui.label(sky_name(sky)); }
    }
    let mut change = None;
    if let Some((path, area)) = tile {
        if matches!(this.page, Page::Zones | Page::Sky) {
            let mut requested = None;
            ui.collapsing("Assign whole cells", |ui| {
                ui.small("Click terrain or the map to select a cell.");
                ui.checkbox(&mut this.whole_tile, "Whole tile");
                if !this.whole_tile {
                    ui.add(egui::Slider::new(&mut this.radius, 0..=7).text("Cell radius"));
                }
                cell_map(ui, area, selected, this.zone, (!this.whole_tile).then_some(this.radius));
                let targets: Vec<_> = covered(*selected, (!this.whole_tile).then_some(this.radius))
                    .into_iter().filter(|&i| area.cells[i].is_some()).collect();
                ui.label(format!("Cell {} · {} cells affected", selected, targets.len()));
                ui.horizontal_wrapped(|ui| {
                    for (title, zone, sky, enabled) in [
                        ("Zone only", this.zone, None, this.zone.is_some()),
                        ("Sky only", None, this.sky, this.sky.is_some()),
                        ("Zone + sky", this.zone, this.sky, this.zone.is_some() && this.sky.is_some()),
                    ] {
                        if title != "Zone only" && this.page != Page::Sky { continue; }
                        if ui.add_enabled(enabled && !targets.is_empty(), egui::Button::new(title)).clicked() {
                            requested = Some(targets.iter().map(|&i| (i, CellAssign {zone,sky,..Default::default()})).collect());
                        }
                    }
                });
            });
            if let Some(cells) = requested {
                match assign(&mut this.edits, &mut this.running, path, area, cells) {
                    Ok(after) => {
                        change = Some(Change::Assigned(after));
                        this.message = "Cells assigned. Save with Ctrl+S.".into();
                    }
                    Err(error) => this.message = error,
                }
            }
        }
        if this.page == Page::Sky && let (Some(zone), Some(sky)) = (this.zone, this.sky) {
            ui.separator();
            ui.strong("Sky for existing zone");
            ui.label(format!("{} → {}", label(zone), sky_name(sky)));
            ui.checkbox(&mut this.include_children, "Include subzones");
            let streamed = streaming.active_map.is_some();
            if streamed { ui.checkbox(&mut this.all_loaded, "Across all currently loaded tiles"); }
            ui.small("Keeps zone boundaries. Skips cells shared with other zones.");
            if ui.button("Apply sky to matching cells").clicked() {
                let ids = if this.include_children { catalog.info.family(zone) } else { BTreeSet::from([zone]) };
                let mut count = 0;
                let mut skipped = 0;
                let mut errors = Vec::new();
                let mut others = Vec::new();
                if streamed && this.all_loaded {
                    others.extend(streaming.loaded_tiles.values().filter(|t| t.path != path)
                        .map(|t| (t.path.clone(), t.raw_area.clone())));
                }
                for (file, raw) in std::iter::once((path, area)).chain(others.iter().map(|(p,a)| (p.as_path(), a.as_ref()))) {
                    let (cells, mixed) = sky_targets(raw, &ids, sky);
                    skipped += mixed;
                    let n = cells.len();
                    if n == 0 { continue; }
                    match assign(&mut this.edits, &mut this.running, file, raw, cells) {
                        Ok(after) => {
                            count += n;
                            if file == path { change = Some(Change::Assigned(after)); }
                            else { streaming.replace_area(file, &after); }
                        }
                        Err(e) => errors.push(format!("{}: {e}", file.display())),
                    }
                }
                this.message = format!("Sky set on {count} cells. Skipped {skipped} mixed cells. Ctrl+S saves. {}", errors.join(", "));
            }
        }
        if this.page == Page::Zones && this.edits.contains_key(path) && ui.small_button("Revert cell assignments on this tile").clicked()
            && let Some(edit) = this.edits.remove(path) {
            this.running.push((path.to_owned(), edit.cells.iter().filter_map(|(&i, c)| Some((i, area.cells[i].as_ref()?
                .zone_sky_blocks(c.assign.sets_sky() || c.base.sky.is_some(), c.assign.zone.is_some() || c.base.zone.is_some())))).collect()));
            this.message = "Reverted this tile in memory.".into();
            change = Some(Change::Reverted(edit.before));
        }
    } else { ui.small("Open an AREA to assign cells."); }
    if !this.message.is_empty() { ui.label(&this.message); }

    if reload { this.catalog = None; }
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painter_draws_a_continuous_stroke_and_preserves_terrain_tool() {
        use bevy::math::Vec2;
        use crate::data_tool::{zone_at_point, DataKind, DataTool};
        use wildstar_formats::area::builder::AreaBuilder;
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0,0).build().unwrap()).unwrap();
        let base = BTreeMap::from([(0,CellAssign { zone: Some(12), sky: Some(620), ..Default::default() })]);
        let area = RawArea::from_bytes(area.with_zone_sky(&base).unwrap()).unwrap();
        let mut edit = crate::terrain_edit::TerrainEdit::default();
        edit.load(Path::new("T.4040.area"), &area, Vec2::splat(256.0));
        let mut loaded = crate::LoadedArea {tile: Some(area), ..Default::default()};
        let mut streaming = crate::streaming::WorldStreaming::default();
        let mut tool = DataTool::default();
        tool.kind = DataKind::Road;
        let mut window = ZoneSky {open: true, page: Page::Paint, brush_radius: 1.0, ..Default::default()};
        window.pick(77);
        let middle = Vec2::new(9.0,5.0);
        for x in [2.0,16.0] {
            window.stroke_to(&mut tool, &streaming, &loaded, &edit, Vec2::new(x,5.0), false);
        }
        tool.end_stroke();
        tool.refresh(&mut streaming, &mut loaded, &edit);
        assert_eq!(tool.kind, DataKind::Road);
        assert_eq!(zone_at_point(&streaming,&loaded,&edit,middle), Some(77));
        assert_eq!(zone_at_point(&streaming,&loaded,&edit,Vec2::splat(16.0)), Some(12));
        assert!(tool.step(false));
        tool.refresh(&mut streaming, &mut loaded, &edit);
        assert_eq!(zone_at_point(&streaming,&loaded,&edit,middle), Some(12));
        assert!(tool.step(true));
        tool.refresh(&mut streaming, &mut loaded, &edit);
        assert_eq!(zone_at_point(&streaming,&loaded,&edit,middle), Some(77));
        window.last_point = None;
        window.stroke_to(&mut tool,&streaming,&loaded,&edit,middle,true);
        tool.end_stroke();
        tool.refresh(&mut streaming, &mut loaded, &edit);
        assert_eq!(zone_at_point(&streaming,&loaded,&edit,middle), Some(12));
    }

    #[test]
    fn sky_respects_subzones_and_survives_reload() {
        use wildstar_formats::area::builder::AreaBuilder;
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut editor = ZoneSky::default();
        let path = Path::new("test.area");
        let cells = [(0, 10), (1, 11), (2, 20)].into_iter().map(|(i, id)|
            (i, CellAssign { zone: Some(id), sky: Some(5), ..Default::default() })).collect();
        let assigned = editor.set_cells(path, &area, cells).unwrap();
        let (only_parent, _) = sky_targets(&assigned, &BTreeSet::from([10]), 99);
        assert_eq!(only_parent.len(), 1);
        let after = editor.set_cells(path, &assigned, only_parent).unwrap();
        let restored = editor.restored_tile(path, &area).unwrap().unwrap();
        assert_eq!(after.original, restored.original);
        let mut saved = Vec::new();
        editor.add_to_tiles(&mut saved, &mut Vec::new());
        assert_eq!(saved[0].1, after.original);
        for (i, zone, sky) in [(0, 10, 99), (1, 11, 5), (2, 20, 5)] {
            let cell = restored.cells[i].as_ref().unwrap();
            assert_eq!(zone_at(cell), Some(zone));
            assert_eq!(cell.sky_ids().unwrap()[0][3], sky);
        }
        // Back by one step: as it was, in the tile and in what is saved.
        editor.end_step();
        let changed: BTreeSet<usize> = editor.undo[0].iter().flat_map(|(_, c)| c.keys().copied()).collect();
        assert_eq!((editor.pushes, changed), (1, BTreeSet::from([0, 1, 2])));
        let mut now = after.clone();
        for (_, cells) in editor.undo.pop().unwrap().into_iter().rev() { now = editor.put_back(path, &now, cells).unwrap(); }
        assert_eq!(now.original, area.original);
        // Even over a file that was saved with the skies in it.
        assert_eq!(editor.restored_tile(path, &after).unwrap().unwrap().original, area.original);
        for (_, cells) in std::mem::take(&mut editor.running).into_iter().rev() { now = editor.put_back(path, &now, cells).unwrap(); }
        assert_eq!(now.original, after.original);

        let mut mixed = restored;
        let cell = mixed.cells[0].as_mut().unwrap();
        cell.blocks[28].as_mut().unwrap()[4..8].copy_from_slice(&11u32.to_le_bytes());
        cell.blocks[16] = Some(vec![0; 4096]);
        cell.blocks[16].as_mut().unwrap()[0] = 8;
        let (targets, skipped) = sky_targets(&mixed, &BTreeSet::from([10]), 88);
        assert!(targets.is_empty());
        assert_eq!(skipped, 1);
        let (targets, skipped) = sky_targets(&mixed, &BTreeSet::from([10, 11]), 88);
        assert_eq!((targets.len(), skipped), (2, 0));
    }

    #[test]
    fn sub_zones_follow_their_parent() {
        let entry = |id, parent| Entry { id, parent, name: String::new() };
        let ordered = tree(vec![entry(2, 1), entry(1, 0), entry(3, 2), entry(4, 99)]);
        let ids: Vec<(usize, u32)> = ordered.iter().map(|(d, e)| (*d, e.id)).collect();
        assert_eq!(ids, [(0, 1), (1, 2), (2, 3), (0, 4)]);
    }

    #[test]
    fn the_covered_square_is_cut_at_the_tile_edge() {
        assert_eq!(covered(0, Some(1)), [0, 1, 16, 17]);
        assert_eq!(covered(40, Some(0)), [40]);
        assert_eq!(covered(40, None).len(), 256);
    }

    /// `cargo test --release -p ParaWorldEditor real_catalog -- --ignored`, with `WildStar/` present.
    #[test]
    #[ignore]
    fn real_zone_window_pages() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let client = root.join("WildStar/Client64").canonicalize().unwrap();
        let index = AssetIndex::build(AssetRoots::discover(&client).unwrap());
        let path = root.join("WildStarDebug/Map/Test/Test.4040.area");
        let area = RawArea::from_path(&path).unwrap();
        let mut window = ZoneSky { open: true, ..Default::default() };
        let mut streaming = crate::streaming::WorldStreaming::default();
        let mut content = crate::zone_content::ZoneContent::default();
        let mut data = crate::data_tool::DataTool::default();
        let mut selected = 116;
        let ctx = egui::Context::default();
        for page in [Page::Zones, Page::Paint, Page::Sky, Page::Music, Page::More, Page::Zones] {
            window.page = page;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(220.0);
                window.navigation(ui);
                assert!(panel(ui, &mut window, &mut selected, Some((&path, &area)), Some(&index),
                    &mut streaming, &mut content, &mut data).is_none());
                println!("{page:?} width {} · {:?} · {:?}", ui.min_size().x, window.zone, window.map.used);
                assert!(ui.min_size().x <= 225.0);
            });
            output.textures_delta.clear();
            assert_eq!(window.page, page);
            assert!(window.scope == Scope::Map);
            assert_eq!(window.painting(), page == Page::Paint);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(window.map.done, window.map.total);
        assert_eq!(window.map.failed, 0);
    }

    #[test]
    #[ignore]
    fn real_eastern_zone_samples() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (cache, _) = wildstar_formats::archive::mount(&root.join("WildStar/Patch/ClientData")).unwrap();
        let mut counts = [0usize; 5];
        for name in ["3747", "3647", "3848"] {
            let area = RawArea::from_path(&cache.join(format!("Map/Eastern/Eastern.{name}.area"))).unwrap();
            for cell in area.cells.iter().flatten() {
                let Some(ids) = cell.zones() else { continue };
                let mut used = BTreeSet::new();
                if let Some(flags) = cell.block(16) {
                    for &byte in flags { used.insert(ids[((byte >> 3) & 3) as usize]); }
                } else { used.insert(ids[0]); }
                used.remove(&0);
                counts[used.len()] += 1;
            }
        }
        println!("Eastern: cells using 0 to 4 distinct nonzero zones {counts:?}");
        assert!(counts.iter().sum::<usize>() > 0);
    }

    #[test]
    #[ignore]
    fn real_catalog_has_names() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let catalog = catalog(&index, None).unwrap();
        let grove = catalog.zones.iter().find(|z| z.1.id == 1414).unwrap();
        println!("{} zones, {} skies; 1414 = {} (depth {})",
            catalog.zones.len(), catalog.skies.len(), grove.1.name, grove.0);
        assert_eq!(grove.1.name, "Everstar Grove");
        assert!(catalog.skies.iter().any(|s| s.id == 216));
    }

    /// `cargo test --release -p ParaWorldEditor real_new_zone -- --ignored`: writes into a
    /// temporary folder and reads the zone back with its name.
    #[test]
    #[ignore]
    fn real_new_zone_gets_its_name() {
        use wildstar_formats::assets::{AssetIndex, AssetRoots};
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let game = std::env::temp_dir().join(format!("paraworld-zone-{}", std::process::id()));
        let first = create_zone(&index, &game, "Testwiese", None).unwrap();
        let second = create_zone(&index, &game, "Kleiner Hain", Some(first)).unwrap();
        let catalog = catalog(&index, Some(&game)).unwrap();
        let find = |id| catalog.zones.iter().find(|z| z.1.id == id).unwrap();
        assert_eq!((find(first).0, find(first).1.name.as_str()), (0, "Testwiese"));
        assert_eq!((find(second).0, find(second).1.name.as_str()), (1, "Kleiner Hain"));
        assert!(catalog.zones.iter().any(|z| z.1.name == "Everstar Grove"));
        let parent_kit = catalog.info.kits[&first];
        let child_kit = catalog.kits.iter().find(|k| k.0 != parent_kit).unwrap().0;
        crate::zone_content::set_music(&index, &game, second, child_kit).unwrap();
        let reread = super::catalog(&index, Some(&game)).unwrap();
        assert_eq!(reread.info.kits[&first], parent_kit);
        assert_eq!(reread.info.kits[&second], child_kit);
        assert_eq!(reread.info.parents[&second], first);
        std::fs::remove_dir_all(game).unwrap();
    }
}
