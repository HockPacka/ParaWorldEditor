//! Pieces of maps that are not open: a window with any map seen from above, where
//! a frame picks ground to take in hand or to learn its style from. The open map
//! stays as it is.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;

use bevy::prelude::*;
use bevy_egui::egui;
use wildstar_formats::area::{RawArea, tile_heights};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::zone::{MapDiscovery, TILE_SIZE, ZoneTileCoords};

use crate::area_ops::{self, Key};
use crate::area_tool::{self, Copied};
use crate::client_data::ClientFiles;
use crate::cross_tile::origin_of;
use crate::minimap::Baker;
use crate::streaming::{StreamedTile, WorldStreaming};
use crate::slice_view::Look;
use crate::landform::{Form, Profile};
use crate::style::{self, Likeness, Style};
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;

/// Longest side of a piece in metres.
pub const MOST: f32 = 1200.0;
/// Pixels of a tile from afar and from close by.
const SMALL: usize = 64;
const LARGE: usize = 512;
/// Pictures read at the same time.
const READERS: usize = 6;

/// Tiles of a closed map, readable like those of the open one.
struct Closed {
    edit: TerrainEdit,
    paint: TerrainPaint,
    streaming: WorldStreaming,
}

fn tile(coords: ZoneTileCoords, path: &Path) -> Result<StreamedTile, String> {
    let area = wildstar_formats::archive::read_for_index(path).and_then(RawArea::from_bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let grid = tile_heights(&area);
    let (weights, tint) = crate::terrain_material::authored(&area);
    let props = area.prop_placements().unwrap_or_default();
    Ok(StreamedTile {
        // Not the real path: layers and edits of the user belong to that.
        coords, path: format!("original-{}.area", coords.to_hex()).into(), cell_count: area.cell_count(),
        cached_heights: (grid.cells > 0).then_some(grid), raw_area: Arc::new(area),
        terrain_entity: None, water_entity: None, prop_entities: Vec::new(), props, water_count: 0,
        layer_status: String::new(), has_splat: true, splat_weights: Some(Arc::new(weights)), splat_weight_overlay: None,
        splat_tint: Some(Arc::new(tint)), splat_rebuild_pending: false, missing_textures: Vec::new(),
        layer_notes: Vec::new(), cell_skies_zones: Vec::new(),
    })
}

/// Read the tiles between two corners.
fn open(map: &MapDiscovery, low: Vec2, high: Vec2) -> Result<Closed, String> {
    let (a, b) = (ZoneTileCoords::from_world_pos(low.x, low.y), ZoneTileCoords::from_world_pos(high.x, high.y));
    let wanted: Vec<(ZoneTileCoords, &Path)> = (a.z..=b.z).flat_map(|z| (a.x..=b.x).map(move |x| ZoneTileCoords::new(z, x)))
        .filter_map(|c| Some((c, map.tiles.get(&c)?.as_path()))).collect();
    let next = AtomicUsize::new(0);
    let read: Vec<Result<StreamedTile, String>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..wanted.len().min(4)).map(|_| scope.spawn(|| {
            let mut mine = Vec::new();
            while let Some((coords, path)) = wanted.get(next.fetch_add(1, Ordering::Relaxed)) { mine.push(tile(*coords, path)); }
            mine
        })).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    let mut streaming = WorldStreaming::default();
    streaming.active_map = Some(map.clone());
    for one in read {
        let one = one?;
        streaming.loaded_tiles.insert(one.coords, one);
    }
    // The order of the tiles decides nothing that way.
    let mut order: Vec<ZoneTileCoords> = streaming.loaded_tiles.keys().copied().collect();
    order.sort_unstable();
    for (serial, coords) in order.iter().enumerate() {
        let mut props = streaming.loaded_tiles[coords].props.clone();
        crate::zone_props::reindex(&mut props, serial + 1);
        streaming.zone_props.extend(props);
    }
    let middle = (low + high) / 2.0;
    let bound = order.into_iter().filter(|c| streaming.loaded_tiles[c].cached_heights.is_some())
        .min_by(|a, b| origin_of(*a).distance(middle).total_cmp(&origin_of(*b).distance(middle)))
        .ok_or("There is no ground on this map there")?;
    let (mut edit, mut paint) = (TerrainEdit::default(), TerrainPaint::default());
    if let Some(space) = streaming.workspace(bound, &mut edit, &paint) { (edit, paint) = (space.edit, space.paint); }
    streaming.bound_tile = Some(bound);
    Ok(Closed { edit, paint, streaming })
}

/// Copy ground of a map from its files, with all that a copy of the open map brings.
pub fn piece(map: &MapDiscovery, points: HashSet<Key>, feather: f32) -> Result<Copied, String> {
    let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
    // The skies around it are read too.
    let mut closed = open(map, area_ops::world(low) - 34.0, area_ops::world(high) + 34.0)?;
    area_tool::take_closed(points, feather, &mut closed.edit, &mut closed.paint, &mut closed.streaming)
        .ok_or_else(|| "There is no ground on this map there".into())
}

pub fn find(name: &str, client: &ClientFiles) -> Result<MapDiscovery, String> {
    // The game folder may hold only the few tiles of it that were changed.
    let shipped = client.client_data_dir().map(|d| d.join("Map").join(name)).and_then(|d| MapDiscovery::scan_dir(&d).ok())
        .filter(|m| !m.tiles.is_empty());
    let mut map = match shipped {
        Some(map) => map,
        None => MapDiscovery::scan_dir(&crate::streaming::map_root(client, name).ok_or("The client files are not ready")?)?,
    };
    map.tiles.retain(|_, path| path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| !s.to_lowercase().contains("_low")));
    Ok(map)
}

/// Corners of the largest connected part: some maps have a lone tile far away.
pub fn whole(map: &MapDiscovery) -> (Vec2, Vec2) {
    let mut left: HashSet<ZoneTileCoords> = map.tiles.keys().copied().collect();
    let mut best: Vec<ZoneTileCoords> = Vec::new();
    while let Some(&first) = left.iter().next() {
        left.remove(&first);
        let mut part = vec![first];
        let mut next = 0;
        while let Some(&c) = part.get(next) {
            next += 1;
            for (dz, dx) in [(-1i32, -1i32), (-1, 0), (-1, 1), (0, -1), (0, 1), (1, -1), (1, 0), (1, 1)] {
                let (Ok(z), Ok(x)) = ((i32::from(c.z) + dz).try_into(), (i32::from(c.x) + dx).try_into()) else { continue };
                if let Some(other) = left.take(&ZoneTileCoords::new(z, x)) { part.push(other); }
            }
        }
        if part.len() > best.len() { best = part; }
    }
    best.into_iter().map(|c| Vec2::from_array(c.world_origin())).fold((Vec2::MAX, Vec2::MIN), |(a, b), c| (a.min(c), b.max(c + TILE_SIZE)))
}

/// A named region of a map and where things of the game lie in it.
#[derive(Clone)]
pub struct Spot {
    pub name: String,
    pub map: String,
    pub at: Vec2,
    /// Metres that most of it spans.
    pub size: f32,
}

/// Every region with a name that the game puts something in.
pub fn spots(index: &AssetIndex) -> Result<Vec<Spot>, String> {
    use crate::zone_content::{number, read_table, zone_info};
    use wildstar_formats::tbl::Value;
    let texts = crate::npc_data::Texts::load(index);
    let zones = zone_info(index, &read_table(index, None, "WorldZone.tbl")?, texts.as_ref())?;
    let worlds = read_table(index, None, "World.tbl")?;
    let maps: HashMap<u32, String> = worlds.rows.iter().filter_map(|row| {
        let path = worlds.get(row, "assetPath").and_then(Value::as_text)?;
        Some((number(&worlds, row, "ID"), path.rsplit(['\\', '/']).next()?.to_owned()))
    }).collect();
    let table = read_table(index, None, "WorldLocation2.tbl")?;
    let mut places: HashMap<(&str, u32), Vec<Vec2>> = HashMap::new();
    for row in &table.rows {
        let Some(map) = maps.get(&number(&table, row, "worldId")).filter(|m| !m.is_empty()) else { continue };
        let [x, z] = ["position0", "position2"].map(|c| table.get(row, c).and_then(Value::as_float).unwrap_or(0.0));
        let mut zone = number(&table, row, "worldZoneId");
        // It also lies in the regions around that one.
        for _ in 0..8 {
            if zone == 0 { break; }
            places.entry((map, zone)).or_default().push(Vec2::new(x, z));
            zone = zones.parents.get(&zone).copied().unwrap_or(0);
        }
    }
    let mut found: Vec<Spot> = places.into_iter().filter_map(|((map, zone), at)| {
        let name = zones.zone_names.get(&zone).filter(|n| !n.trim().is_empty())?;
        let sorted = |of: fn(&Vec2) -> f32| { let mut v: Vec<f32> = at.iter().map(of).collect(); v.sort_by(f32::total_cmp); v };
        let (xs, zs) = (sorted(|p| p.x), sorted(|p| p.y));
        let (few, many) = (at.len() / 10, at.len() - 1 - at.len() / 10);
        Some(Spot { name: name.clone(), map: map.to_owned(), at: Vec2::new(xs[at.len() / 2], zs[at.len() / 2]),
            size: (xs[many] - xs[few]).max(zs[many] - zs[few]).max(60.0) })
    }).collect();
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.map.cmp(&b.map)).then(b.size.total_cmp(&a.size)));
    found.dedup_by(|b, a| a.name == b.name && a.map == b.map);
    Ok(found)
}

/// The picture of a tile that the client has for its map, or one drawn from its ground.
fn picture(path: &Path, map: &str, side: usize, index: &AssetIndex) -> Option<egui::ColorImage> {
    let name = path.file_stem()?.to_str()?;
    let shipped = index.resolve(&format!("Map/{map}/{name}.tex")).and_then(|f| std::fs::read(&f.path).ok())
        .and_then(|bytes| wildstar_formats::tex::decode_tex(&bytes, side).ok());
    if let Some(image) = shipped {
        return Some(egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba));
    }
    let area = wildstar_formats::archive::read_for_index(path).and_then(RawArea::from_bytes).ok()?;
    if area.cell_count() == 0 { return None; }
    let drawn = Baker::new(index).ok()?.draw(&area);
    let every = crate::minimap::SIDE / side;
    let pixels = (0..side * side).map(|i| {
        let [r, g, b] = drawn[i / side * every * crate::minimap::SIDE + i % side * every].map(|c| c as u8);
        egui::Color32::from_rgb(r, g, b)
    }).collect();
    Some(egui::ColorImage::new([side, side], pixels))
}

/// Any part of a map from above, with the metres of a pixel.
pub fn from_above(map: &MapDiscovery, low: Vec2, high: Vec2, index: &AssetIndex) -> Result<(image::RgbImage, f32), String> {
    let size = high - low;
    let step = (size.max_element() / 1024.0).max(0.5);
    let side = [512, 256, 128, 64].into_iter().rev().find(|&s| TILE_SIZE / s as f32 <= step).unwrap_or(LARGE);
    let tiles: Vec<(&ZoneTileCoords, &std::path::PathBuf)> = map.tiles.iter().filter(|(c, _)| {
        let a = Vec2::from_array(c.world_origin());
        a.cmplt(high).all() && (a + TILE_SIZE).cmpgt(low).all()
    }).collect();
    let next = AtomicUsize::new(0);
    let pictures: HashMap<ZoneTileCoords, egui::ColorImage> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..READERS).map(|_| scope.spawn(|| {
            let mut mine = Vec::new();
            while let Some((coords, path)) = tiles.get(next.fetch_add(1, Ordering::Relaxed)) {
                if let Some(image) = picture(path, &map.name, side, index) { mine.push((**coords, image)); }
            }
            mine
        })).collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    if pictures.is_empty() { return Err("There is no ground on this map there".into()); }
    let mut sheet = image::RgbImage::from_pixel((size.x / step).ceil() as u32, (size.y / step).ceil() as u32, image::Rgb([26; 3]));
    for (x, z, pixel) in sheet.enumerate_pixels_mut() {
        let at = low + (Vec2::new(x as f32, z as f32) + 0.5) * step;
        let coords = ZoneTileCoords::from_world_pos(at.x, at.y);
        let Some(image) = pictures.get(&coords) else { continue };
        let p = (at - Vec2::from_array(coords.world_origin())) / TILE_SIZE * Vec2::new(image.size[0] as f32, image.size[1] as f32);
        let color = image.pixels[(p.y as usize).min(image.size[1] - 1) * image.size[0] + (p.x as usize).min(image.size[0] - 1)];
        *pixel = image::Rgb([color.r(), color.g(), color.b()]);
    }
    Ok((sheet, step))
}

/// A picture of the original beside own ground, and what differs.
struct Compared { name: String, image: egui::ColorImage, texture: Option<egui::TextureHandle>, like: Likeness, files: HashMap<u32, String> }

enum Done { Piece(Box<Copied>), Style(Box<Style>), Landform(Box<Profile>) }

#[derive(Default)]
pub struct Originals {
    pub open: bool,
    search: String,
    map: Option<Arc<MapDiscovery>>,
    /// Middle of the view, and points on screen for each metre.
    centre: Vec2,
    zoom: f32,
    spots: Option<Vec<Spot>>,
    spots_job: Option<JoinHandle<Result<Vec<Spot>, String>>>,
    pictures: HashMap<(ZoneTileCoords, usize), Option<egui::TextureHandle>>,
    reading: Vec<((ZoneTileCoords, usize), JoinHandle<Option<egui::ColorImage>>)>,
    frame: Option<(Vec2, Vec2)>,
    /// Where a new frame began, or how far from its corner the frame is held.
    drawing: Option<Vec2>,
    moving: Option<Vec2>,
    /// The frame keeps to the 32 m cells.
    grid: bool,
    job: Option<JoinHandle<Result<Done, String>>>,
    message: String,
    comparing: Option<JoinHandle<Result<Compared, String>>>,
    compared: Option<Result<Compared, String>>,
}

/// What the window hands to the slice tool.
pub enum Taken { Piece(Box<Copied>), Style(Box<Style>), Landform(Box<Profile>) }

impl Originals {
    /// Read the ground of the style again and set the own ground beside it.
    pub fn compare(&mut self, style: Style, own: Copied, library: Vec<wildstar_formats::tbl::WorldLayer>, client: &ClientFiles) {
        let (map, index) = (find(&style.map, client), client.index.clone());
        self.compared = None;
        self.comparing = Some(std::thread::spawn(move || {
            let points = area_ops::rectangle(Vec2::from_array(style.low), Vec2::from_array(style.high)).into_iter().collect();
            let original = piece(&map?, points, 0.0)?;
            let looks = [&original, &own].map(|c| Look::new(c, &library, index.as_deref()));
            let [Some(first), Some(second)] = &looks else { return Err("There is no textured ground to compare".into()) };
            let sheet = style::pair((&original, first), (&own, second), 380);
            let image = egui::ColorImage::from_rgb([sheet.width() as usize, sheet.height() as usize], &sheet);
            let files = library.iter().map(|l| (l.id, l.color_map.rsplit(['\\', '/']).next().unwrap_or_default().to_owned())).collect();
            Ok(Compared { name: style.name, image, texture: None, like: Likeness::new(&original, &own), files })
        }));
    }

    /// The window with the comparison.
    pub fn comparison(&mut self, ctx: &egui::Context) {
        if let Some(job) = self.comparing.take_if(|j| j.is_finished()) {
            self.compared = Some(job.join().unwrap_or_else(|_| Err("Comparing failed.".into())));
        }
        if self.comparing.is_some() { ctx.request_repaint_after(std::time::Duration::from_millis(50)); }
        if self.comparing.is_none() && self.compared.is_none() { return; }
        let mut open = true;
        egui::Window::new("Original and own ground").open(&mut open).resizable(false).show(ctx, |ui| match self.compared.as_mut() {
            None => { ui.horizontal(|ui| { ui.spinner(); ui.label("Reading the original..."); }); }
            Some(Err(error)) => { ui.label(error.as_str()); }
            Some(Ok(done)) => {
                let texture = done.texture.get_or_insert_with(|| ui.ctx().load_texture("original-compared", done.image.clone(), Default::default()));
                ui.label(format!("Left: original ({}). Right: your selection.", done.name));
                ui.image((texture.id(), texture.size_vec2()));
                ui.label(egui::RichText::new(format!("{:.0} % the same textures", done.like.same)).strong());
                egui::Grid::new("original-shares").num_columns(3).striped(true).show(ui, |ui| {
                    for title in ["Texture", "Original", "Yours"] { ui.small(title); }
                    ui.end_row();
                    for (id, a, b) in done.like.textures.iter().filter(|t| t.1.max(t.2) >= 1.0).take(10) {
                        ui.small(done.files.get(id).cloned().unwrap_or_else(|| id.to_string()));
                        ui.small(format!("{a:.0} %"));
                        ui.small(format!("{b:.0} %"));
                        ui.end_row();
                    }
                    ui.small("Ground colour");
                    for (color, spread) in done.like.colors {
                        ui.small(egui::RichText::new(format!("#{:02x}{:02x}{:02x}, spread {spread:.0}", color[0], color[1], color[2])));
                    }
                    ui.end_row();
                });
            }
        });
        if !open { (self.comparing, self.compared) = (None, None); }
    }

    fn show_map(&mut self, name: &str, client: &ClientFiles) {
        self.pictures.clear();
        self.reading.clear();
        self.frame = None;
        match find(name, client) {
            Ok(map) => {
                let (low, high) = whole(&map);
                self.centre = (low + high) / 2.0;
                self.zoom = 0.0;
                self.message.clear();
                self.map = Some(Arc::new(map));
            }
            Err(error) => { self.message = error; self.map = None; }
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<Taken> {
        if self.spots_job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.spots = Some(match self.spots_job.take().unwrap().join() {
                Ok(Ok(spots)) => spots,
                Ok(Err(error)) => { self.message = format!("Region names: {error}"); Vec::new() }
                Err(_) => Vec::new(),
            });
        }
        let (done, going): (Vec<_>, Vec<_>) = std::mem::take(&mut self.reading).into_iter().partition(|r| r.1.is_finished());
        self.reading = going;
        for (key, job) in done {
            let image = job.join().ok().flatten();
            self.pictures.insert(key, image.map(|i| ctx.load_texture(format!("original-{}-{}", key.0.to_hex(), key.1), i, Default::default())));
        }
        if self.spots_job.is_some() || !self.reading.is_empty() || self.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
        if !self.job.as_ref().is_some_and(JoinHandle::is_finished) { return None; }
        match self.job.take()?.join() {
            Ok(Ok(Done::Piece(piece))) => { self.message = "In hand: move the mouse over your map.".into(); Some(Taken::Piece(piece)) }
            Ok(Ok(Done::Style(style))) => { self.message = format!("Style {} measured.", style.name); Some(Taken::Style(style)) }
            Ok(Ok(Done::Landform(profile))) => { self.message = format!("Landform {} is on the brush.", profile.name); Some(Taken::Landform(profile)) }
            Ok(Err(error)) => { self.message = error; None }
            Err(_) => { self.message = "Reading failed.".into(); None }
        }
    }

    /// The window. Gives back what was taken from the map.
    pub fn window(&mut self, ctx: &egui::Context, maps: &[String], client: &ClientFiles) -> Option<Taken> {
        let taken = self.poll(ctx);
        if !self.open { return taken; }
        if self.spots.is_none() && self.spots_job.is_none() && let Some(index) = client.index.clone() {
            self.spots_job = Some(std::thread::spawn(move || spots(&index)));
        }
        let mut open = true;
        egui::Window::new("Original maps").open(&mut open).collapsible(true).resizable(true).default_size([640.0, 560.0])
            .min_size([420.0, 320.0]).show(ctx, |ui| {
            if client.index.is_none() { ui.label("The client files are not ready."); return; }
            self.content(ui, maps, client);
        });
        self.open = open;
        taken
    }

    fn content(&mut self, ui: &mut egui::Ui, maps: &[String], client: &ClientFiles) {
        self.chooser(ui, maps, client);
        self.bottom(ui);
        self.view(ui, client);
    }

    fn chooser(&mut self, ui: &mut egui::Ui, maps: &[String], client: &ClientFiles) {
        let mut go: Option<(String, Option<Spot>)> = None;
        ui.horizontal(|ui| {
            let shown = self.map.as_ref().map_or("Choose a map".to_owned(), |m| m.name.clone());
            egui::ComboBox::from_id_salt("originals-map").selected_text(shown).width(150.0).show_ui(ui, |ui| {
                for name in maps {
                    if ui.selectable_label(self.map.as_ref().is_some_and(|m| m.name == *name), name).clicked() { go = Some((name.clone(), None)); }
                }
            });
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Find a region, e.g. Whitevale").desired_width(200.0));
            if !self.search.is_empty() && ui.small_button("x").clicked() { self.search.clear(); }
            if self.spots.is_none() { ui.spinner(); }
        });
        let words = self.search.trim().to_lowercase();
        if words.len() >= 2 {
            let found: Vec<Spot> = self.spots.iter().flatten().filter(|s| s.name.to_lowercase().contains(&words)
                && maps.iter().any(|m| m.eq_ignore_ascii_case(&s.map))).take(60).cloned().collect();
            egui::ScrollArea::vertical().id_salt("originals-found").max_height(110.0).show(ui, |ui| {
                if found.is_empty() { ui.small("Nothing found."); }
                for spot in found {
                    if ui.selectable_label(false, format!("{}   ({})", spot.name, spot.map)).clicked() { go = Some((spot.map.clone(), Some(spot))); }
                }
            });
        }
        if let Some((name, spot)) = go {
            let name = maps.iter().find(|m| m.eq_ignore_ascii_case(&name)).cloned().unwrap_or(name);
            if self.map.as_ref().is_none_or(|m| m.name != name) { self.show_map(&name, client); }
            if let Some(spot) = spot {
                self.centre = spot.at;
                self.zoom = (500.0 / (spot.size * 1.3)).clamp(0.05, 1.0);
                self.search.clear();
            }
        }
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("originals-bottom").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let ready = self.frame.is_some() && self.job.is_none();
                let take = ui.add_enabled(ready, egui::Button::new(egui::RichText::new("Take in hand").strong()))
                    .on_hover_text("Ground, textures, objects, water, zones and sky of the frame, to place on the open map").clicked();
                let learn = ui.add_enabled(ready, egui::Button::new("Measure style"))
                    .on_hover_text("Learn which textures and ground colours it has at which slope and height, to paint your own ground like it").clicked();
                let brush = ui.add_enabled(ready, egui::Button::new("Make a landform"))
                    .on_hover_text("A brush for the Landform tool with its textures, colours, height, slope and natural objects").clicked();
                ui.checkbox(&mut self.grid, "32 m cells").on_hover_text("Keep the frame on the cells of the map: textures then stay exact.");
                if self.job.is_some() { ui.spinner(); ui.label("Reading..."); }
                if (take || learn || brush) && let Some((frame, map)) = self.frame.zip(self.map.clone()) {
                    self.message.clear();
                    self.job = Some(std::thread::spawn(move || {
                        let copied = piece(&map, area_ops::rectangle(frame.0, frame.1).into_iter().collect(), 0.0)?;
                        if take { return Ok(Done::Piece(Box::new(copied))); }
                        let name = format!("{} {:.0} {:.0}", map.name, (frame.0.x + frame.1.x) / 2.0, (frame.0.y + frame.1.y) / 2.0);
                        if brush { return Ok(Done::Landform(Box::new(Profile::learn(name, map.name.clone(), Form::Hill, &copied)?))); }
                        Ok(Done::Style(Box::new(Style::measure(name, map.name.clone(), &copied)?)))
                    }));
                }
            });
            let frame = self.frame.map_or("Drag a frame on the map.".to_owned(), |(a, b)|
                format!("{:.0} x {:.0} m around {:.0}, {:.0}", b.x - a.x, b.y - a.y, (a.x + b.x) / 2.0, (a.y + b.y) / 2.0));
            ui.small(format!("{frame}   Wheel: zoom, right drag: move the map."));
            if !self.message.is_empty() { ui.small(&self.message); }
        });
    }

    fn view(&mut self, ui: &mut egui::Ui, client: &ClientFiles) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size().max(egui::vec2(200.0, 160.0)), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::from_gray(28));
        let Some(map) = self.map.clone() else {
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "Choose a map or find a region above.", egui::FontId::proportional(14.0), egui::Color32::GRAY);
            return;
        };
        if self.zoom <= 0.0 {
            // All of it, but not from so far that nothing can be seen.
            let size = whole(&map);
            let size = size.1 - size.0;
            self.zoom = (rect.width() / size.x).min(rect.height() / size.y).clamp(0.02, 1.0);
        }
        let middle = Vec2::new(rect.center().x, rect.center().y);
        if response.dragged_by(egui::PointerButton::Secondary) || response.dragged_by(egui::PointerButton::Middle) {
            let d = response.drag_delta();
            self.centre -= Vec2::new(d.x, d.y) / self.zoom;
        }
        let pointer = response.hover_pos().or(response.interact_pointer_pos()).map(|p| Vec2::new(p.x, p.y));
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        if let Some(p) = pointer && response.hovered() && wheel != 0.0 {
            let under = self.centre + (p - middle) / self.zoom;
            self.zoom = (self.zoom * (wheel * 0.004).exp()).clamp(0.008, 4.0);
            self.centre = under - (p - middle) / self.zoom;
        }
        let (centre, zoom) = (self.centre, self.zoom);
        let screen = |at: Vec2| { let p = middle + (at - centre) * zoom; egui::pos2(p.x, p.y) };
        let ground = |p: Vec2| centre + (p - middle) / zoom;

        let mut seen: Vec<ZoneTileCoords> = map.tiles.keys().copied().filter(|&c| {
            let a = Vec2::from_array(c.world_origin());
            rect.intersects(egui::Rect::from_two_pos(screen(a), screen(a + TILE_SIZE)))
        }).collect();
        seen.sort_by(|a, b| origin_of(*a).distance_squared(centre).total_cmp(&origin_of(*b).distance_squared(centre)));
        let close = zoom * TILE_SIZE > SMALL as f32 * 1.6;
        // Large pictures only of what is in view.
        if self.pictures.keys().filter(|k| k.1 == LARGE).count() > 90 {
            self.pictures.retain(|k, _| k.1 == SMALL || seen.contains(&k.0));
        }
        for &coords in &seen {
            let a = Vec2::from_array(coords.world_origin());
            let place = egui::Rect::from_two_pos(screen(a), screen(a + TILE_SIZE));
            let sides: &[usize] = if close { &[LARGE, SMALL] } else { &[SMALL] };
            let best = sides.iter().find_map(|&side| self.pictures.get(&(coords, side))?.as_ref());
            if let Some(texture) = best {
                painter.image(texture.id(), place, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            } else {
                painter.rect_filled(place.shrink(0.5), 0.0, egui::Color32::from_gray(44));
            }
        }
        if let Some(index) = client.index.as_ref() {
            for side in if close { vec![LARGE] } else { vec![SMALL] } {
                for &coords in &seen {
                    if self.reading.len() >= READERS { break; }
                    let key = (coords, side);
                    if self.pictures.contains_key(&key) || self.reading.iter().any(|r| r.0 == key) { continue; }
                    let (path, name, index) = (map.tiles[&coords].clone(), map.name.clone(), Arc::clone(index));
                    self.reading.push((key, std::thread::spawn(move || picture(&path, &name, side, &index))));
                }
            }
        }

        // Names, large regions first, none over another.
        let mut names: Vec<&Spot> = self.spots.iter().flatten().filter(|s| s.map.eq_ignore_ascii_case(&map.name) && s.size * zoom > 45.0
            && s.size * zoom < 2500.0 && rect.contains(screen(s.at))).collect();
        names.sort_by(|a, b| b.size.total_cmp(&a.size));
        let mut taken: Vec<egui::Rect> = Vec::new();
        for spot in names.into_iter().take(80) {
            let text = painter.layout_no_wrap(spot.name.clone(), egui::FontId::proportional(12.0), egui::Color32::WHITE);
            let place = egui::Rect::from_center_size(screen(spot.at), text.size() + egui::vec2(6.0, 2.0));
            if taken.iter().any(|t| t.intersects(place)) { continue; }
            painter.rect_filled(place, 3.0, egui::Color32::from_black_alpha(130));
            painter.galley(place.min + egui::vec2(3.0, 1.0), text, egui::Color32::WHITE);
            taken.push(place);
        }

        let step = if self.grid { 32.0 } else { 2.0 };
        if response.drag_started_by(egui::PointerButton::Primary) && let Some(p) = ui.input(|i| i.pointer.press_origin()) {
            let at = ground(Vec2::new(p.x, p.y));
            match self.frame.filter(|f| at.cmpge(f.0).all() && at.cmple(f.1).all()) {
                Some(f) => self.moving = Some(at - f.0),
                None => self.drawing = Some((at / step).round() * step),
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) && let Some(p) = pointer {
            let at = ground(p);
            if let (Some(held), Some((a, b))) = (self.moving, self.frame) {
                let low = ((at - held) / step).round() * step;
                self.frame = Some((low, low + b - a));
            } else if let Some(from) = self.drawing {
                let to = (from + (at - from).clamp(Vec2::splat(-MOST), Vec2::splat(MOST))) / step;
                let to = to.round() * step;
                self.frame = ((to - from).abs().min_element() >= 8.0).then(|| (from.min(to), from.max(to)));
            }
        }
        if response.drag_stopped() { (self.drawing, self.moving) = (None, None); }
        if let Some((a, b)) = self.frame {
            let frame = egui::Rect::from_two_pos(screen(a), screen(b));
            painter.rect_filled(frame, 0.0, egui::Color32::from_rgba_unmultiplied(255, 225, 90, 30));
            painter.rect_stroke(frame, 0.0, egui::Stroke::new(2.0, egui::Color32::from_rgb(255, 225, 90)), egui::StrokeKind::Middle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::builder::AreaBuilder;

    /// Two tiles of a map on disk.
    fn map(name: &str) -> MapDiscovery {
        let folder = std::env::temp_dir().join(format!("paraworld-originals-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (hex, height) in [("4040", 10.0), ("4041", 10.0)] {
            std::fs::write(folder.join(format!("T.{hex}.area")), AreaBuilder::flat(height, 0).build().unwrap()).unwrap();
        }
        MapDiscovery::scan_dir(&folder).unwrap()
    }

    #[test]
    fn a_frame_is_drawn_moved_and_taken() {
        let map = map("window");
        let folder = map.dir_path.clone();
        let mut tool = Originals { grid: true, zoom: 0.5, centre: Vec2::new(512.0, 256.0), map: Some(Arc::new(map)), ..Default::default() };
        let (ctx, client) = (egui::Context::default(), ClientFiles::default());
        let mut time = 0.0;
        let mut frame = |tool: &mut Originals, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { events, time: Some(time), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
            let mut taken = None;
            let mut output = ctx.run_ui(input, |ui| { taken = tool.poll(ui.ctx()); tool.content(ui, &[], &client); });
            output.textures_delta.clear();
            taken
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut drag = |tool: &mut Originals, a: egui::Pos2, b: egui::Pos2| {
            for events in [vec![], vec![egui::Event::PointerMoved(a)], vec![button(a, true)], vec![egui::Event::PointerMoved(a.lerp(b, 0.5))],
                vec![egui::Event::PointerMoved(b)], vec![button(b, false)], vec![]] { frame(tool, events); }
        };
        drag(&mut tool, egui::pos2(300.0, 200.0), egui::pos2(400.0, 280.0));
        let (a, b) = tool.frame.unwrap();
        assert_eq!(((b - a) % 32.0, a % 32.0), (Vec2::ZERO, Vec2::ZERO), "{a} {b}");
        assert!((b - a - Vec2::new(200.0, 160.0)).abs().max_element() <= 32.0, "{a} {b}");
        // Held inside, it moves with its size.
        drag(&mut tool, egui::pos2(350.0, 240.0), egui::pos2(382.0, 240.0));
        assert_eq!(tool.frame.unwrap(), (a + Vec2::new(64.0, 0.0), b + Vec2::new(64.0, 0.0)));
        // The wheel zooms towards the mouse.
        let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, 2.0), phase: egui::TouchPhase::Move, modifiers: Default::default() };
        frame(&mut tool, vec![wheel]);
        for _ in 0..10 { frame(&mut tool, vec![]); }
        assert!(tool.zoom > 0.5, "{}", tool.zoom);

        // The left button of the row below takes it.
        tool.message.clear();
        for y in (500..600).step_by(4) {
            let at = egui::pos2(40.0, y as f32);
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)]] { frame(&mut tool, events); }
            if tool.job.is_some() { break; }
        }
        assert!(tool.job.is_some());
        let mut found = None;
        for _ in 0..400 {
            found = frame(&mut tool, vec![]);
            if found.is_some() { break; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let Some(Taken::Piece(piece)) = found else { panic!("{}", tool.message) };
        assert_eq!(piece.clip.centre, (a + b) / 2.0 + Vec2::new(64.0, 0.0));

        // A region of this map brings the view there.
        tool.spots = Some(vec![Spot { name: "Frost Hollow".into(), map: "nowhere".into(), at: Vec2::ZERO, size: 100.0 }]);
        tool.search = "frost".into();
        frame(&mut tool, vec![]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_lone_tile_does_not_widen_the_view() {
        let tile = |z, x| (ZoneTileCoords::new(z, x), std::path::PathBuf::new());
        let mut map = map("whole");
        map.tiles = [tile(64, 64), tile(65, 65), tile(1, 1)].into_iter().collect();
        assert_eq!(whole(&map), (Vec2::ZERO, Vec2::splat(1024.0)));
        std::fs::remove_dir_all(&map.dir_path).unwrap();
    }

    #[test]
    fn a_piece_is_read_over_a_tile_border_of_a_closed_map() {
        let map = map("border");
        let points: HashSet<Key> = area_ops::rectangle(Vec2::new(480.0, 100.0), Vec2::new(544.0, 140.0)).into_iter().collect();
        let copied = piece(&map, points.clone(), 0.0).unwrap();
        assert_eq!(copied.clip.points.len(), points.len());
        assert_eq!((copied.clip.centre, copied.clip.level), (Vec2::new(512.0, 120.0), 10.0));
        assert!(copied.textures.len() >= points.len() * 16 && copied.selection.is_empty());
        assert!(piece(&map, area_ops::rectangle(Vec2::splat(5000.0), Vec2::splat(5040.0)).into_iter().collect(), 0.0).is_err());
        std::fs::remove_dir_all(&map.dir_path).unwrap();
    }
}
