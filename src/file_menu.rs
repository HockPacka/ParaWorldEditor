//! The File menu: it shows what fits the thing that is open, remembers the last
//! maps, and asks before unsaved work would be lost.
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use bevy::prelude::Commands;
use bevy_egui::egui;
use wildstar_formats::zone::MapDiscovery;

use crate::{LoadedArea, ParaWorldState, clutter_paint::ClutterPaint, client_data::ClientFiles, own_materials,
    paraworld_icons::{menu_pad, menu_row}, parat, prop_edit::PropScene, prop_viewer::PropViewer,
    streaming::WorldStreaming, terrain_edit::TerrainEdit, terrain_paint::TerrainPaint};

const LIMIT: usize = 10;

/// Something that can be opened again.
#[derive(Clone, PartialEq, Debug)]
pub enum Place {
    Zone(String),
    Area(PathBuf),
    Parat(PathBuf),
}

impl Place {
    fn line(&self) -> String {
        match self {
            Place::Zone(name) => format!("zone\t{name}"),
            Place::Area(path) => format!("area\t{}", path.display()),
            Place::Parat(path) => format!("parat\t{}", path.display()),
        }
    }

    fn read(line: &str) -> Option<Self> {
        let (kind, what) = line.split_once('\t')?;
        match (kind, what.trim()) {
            (_, "") => None,
            ("zone", name) => Some(Place::Zone(name.into())),
            ("area", path) => Some(Place::Area(path.into())),
            ("parat", path) => Some(Place::Parat(path.into())),
            _ => None,
        }
    }

    /// Text in the menu, and the full place for the tooltip.
    fn label(&self) -> (String, String) {
        match self {
            Place::Zone(name) => (format!("{name}  (map)"), format!("Map {name}")),
            Place::Area(path) | Place::Parat(path) => (
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path.display().to_string()),
        }
    }
}

/// What was asked for while a map with unsaved work may be open.
#[derive(Clone, PartialEq, Debug)]
pub enum Leave {
    Open(Place),
    /// A tile file; alone, or with the map around it.
    Load { path: PathBuf, alone: bool },
    /// A command whose own dialog comes next.
    Command(&'static str),
    Close,
}

#[derive(Default)]
pub struct FileMenu {
    recent: Option<Vec<Place>>,
    /// What was open at the last look, to notice something new.
    seen: String,
    leave: Option<Leave>,
    /// "Save" was chosen in the question: go on once that worked.
    after_save: bool,
    /// Water, zone/sky and mark edits at the last save.
    saved: [u64; 3],
}

fn file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("ParaWorldEditor").join("recent.txt"))
}

/// `place` first, each place once, the oldest fall off.
fn remember(list: &mut Vec<Place>, place: Place) {
    list.retain(|p| p != &place);
    list.insert(0, place);
    list.truncate(LIMIT);
}

/// A number for the content of per-file edits, 0 for none; the order does not matter.
pub fn mark<'a>(edits: impl Iterator<Item = (&'a PathBuf, &'a Vec<u8>)>) -> u64 {
    edits.fold(0, |sum, edit| {
        let mut hasher = std::hash::DefaultHasher::new();
        edit.hash(&mut hasher);
        sum.wrapping_add(hasher.finish())
    })
}

impl FileMenu {
    pub fn ask(&mut self, leave: Leave) {
        self.leave = Some(leave);
        self.after_save = false;
    }

    fn recent(&mut self) -> &mut Vec<Place> {
        self.recent.get_or_insert_with(|| file().and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default().lines().filter_map(Place::read).take(LIMIT).collect())
    }

    fn store(&mut self) {
        let text: String = self.recent().iter().map(|p| p.line() + "\n").collect();
        if let Some(file) = file() {
            if let Some(folder) = file.parent() { let _ = std::fs::create_dir_all(folder); }
            let _ = std::fs::write(file, text);
        }
    }

    fn note(&mut self, streaming: &WorldStreaming, loaded: &LoadedArea, area_path: &str) {
        let (seen, zone) = match &streaming.active_map {
            Some(map) => (map.name.as_str(), true),
            None if loaded.tile.is_some() => (area_path, false),
            None => ("", false),
        };
        if seen == self.seen { return; }
        self.seen = seen.to_owned();
        if seen.is_empty() { return; }
        let place = if let Some(map) = streaming.own_map() { Place::Parat(map.dir_path.clone()) }
            else if zone { Place::Zone(seen.into()) } else {
            parat::linked(Path::new(seen)).map_or_else(|| Place::Area(seen.into()), Place::Parat)
        };
        remember(self.recent(), place);
        self.store();
    }
}

fn marks(state: &ParaWorldState) -> [u64; 3] {
    [state.water_tool.mark(), state.zone_sky.mark(), state.data.mark()]
}

/// The open map was written.
pub fn note_saved(state: &mut ParaWorldState) {
    state.file.saved = marks(state);
}

/// Forget water, zone, sky and mark edits of the map that is left; they would
/// otherwise be written with the next map.
pub fn forget_edits(state: &mut ParaWorldState) {
    state.water_tool.forget();
    state.zone_sky.forget();
    state.data.forget();
    state.sky_unsaved = false;
    note_saved(state);
}

/// Whether the open map holds work that is in no file yet.
pub fn unsaved(state: &ParaWorldState, edit: &TerrainEdit, paint: &TerrainPaint, clutter: &ClutterPaint,
    streaming: &WorldStreaming, props: &PropScene) -> bool {
    let changed = edit.has_changes() || paint.dirty() || clutter.dirty() || !streaming.pending.is_empty()
        || !props.edit.touched().is_empty();
    state.sky_unsaved || (changed && state.saved_change != Some(state.change)) || marks(state) != state.file.saved
}

/// The tile a map is opened with.
pub fn first_tile(client: &ClientFiles, name: &str) -> Result<PathBuf, String> {
    let root = crate::streaming::map_root(client, name).ok_or("The client files are not ready")?;
    let map = MapDiscovery::scan_dir(&root)?;
    map.tiles.get(&map.center_tile()).or_else(|| map.tiles.values().next()).cloned()
        .ok_or_else(|| format!("The map {name} has no tiles"))
}

/// Whether `path` is one of several tiles of a map the editor can stream.
fn has_neighbours(client: &ClientFiles, path: &Path) -> bool {
    let Some(folder) = path.parent() else { return false };
    let known = crate::debug_client::is_mod(path)
        || client.client_data_dir().is_some_and(|dir| folder.starts_with(dir.join("Map")));
    client.ready() && known && MapDiscovery::scan_dir(folder).is_ok_and(|map| map.tiles.len() > 1)
}

pub fn show(ui: &mut egui::Ui, state: &mut ParaWorldState, streaming: &WorldStreaming, loaded: &LoadedArea,
    client: &ClientFiles) {
    const NO_CLIENT: &str = "Choose your WildStar folder in Settings first";
    ui.set_min_width(230.0);
    let zone = streaming.active_map.as_ref();
    let tile = zone.is_none() && loaded.tile.is_some();
    let path = PathBuf::from(&state.area_path);
    let own = if tile { parat::linked(&path) } else { None };
    let own_map = streaming.own_map().is_some();
    let name = zone.map(|m| m.name.clone())
        .or_else(|| own.as_deref().or(tile.then_some(path.as_path()))
            .and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()))
        .or_else(|| loaded.preview_model.as_deref()
            .map(|m| m.rsplit(['/', '\\']).next().unwrap_or(m).to_owned()));
    let mut leave = None;

    if menu_row(ui, "New AREA...", "New map...", "Ctrl+N", true)
        .on_hover_text("A flat map of one or more tiles, or one tile alone").clicked() {
        crate::command(state, "New AREA...");
        ui.close();
    }
    if menu_row(ui, "World", "Open map...", "Ctrl+O", client.ready())
        .on_hover_text("A whole map from the client or your game folder; the tiles load as you move")
        .on_disabled_hover_text(NO_CLIENT).clicked() {
        crate::command(state, "Open Zone...");
        ui.close();
    }
    if menu_row(ui, "Open AREA...", "Open file...", "Ctrl+Shift+O", true)
        .on_hover_text("One tile (.area, .parat) or a model (.m3, .i3)").clicked() {
        crate::command(state, "Open file...");
        ui.close();
    }
    let recent = state.file.recent().clone();
    ui.add_enabled_ui(!recent.is_empty(), |ui| {
        ui.menu_button(menu_pad(ui, "Open recent"), |ui| {
            for place in recent {
                let (label, full) = place.label();
                let usable = client.ready() || !matches!(place, Place::Zone(_));
                if ui.add_enabled(usable, egui::Button::new(label)).on_hover_text(full)
                    .on_disabled_hover_text(NO_CLIENT).clicked() {
                    leave = Some(Leave::Open(place));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button("Clear list").clicked() {
                state.file.recent().clear();
                state.file.store();
                ui.close();
            }
        });
    });

    if let Some(name) = &name {
        ui.separator();
        ui.label(egui::RichText::new(name).weak());
        if zone.is_some() || tile {
            let help = if own.is_some() || own_map { "Writes back into the .ParaT file" }
                else { "Writes into the game folder, then hands it to client and server" };
            if menu_row(ui, "Save", "Save", "Ctrl+S", true).on_hover_text(help).clicked() {
                crate::command(state, "Save");
                ui.close();
            }
        }
        if tile {
            if own.is_none() && menu_row(ui, "Save As", "Save as...", "", true)
                .on_hover_text("Choose where the .area goes").clicked() {
                crate::command(state, "Save As");
                ui.close();
            }
            ui.menu_button(menu_pad(ui, "Export"), |ui| {
                if ui.button("As .ParaT...").on_hover_text("The own terrain format").clicked() {
                    crate::command(state, "Save as .ParaT...");
                    ui.close();
                }
                if ui.button("Tile with neighbours...")
                    .on_hover_text("Writes this tile and the matching borders of the tiles around it into a new folder")
                    .clicked() {
                    crate::command(state, "Export AREA Bundle...");
                    ui.close();
                }
            });
            if let Some(parat) = own.as_ref().filter(|p| client.ready() && own_materials::map_folder(p).is_some())
                && menu_row(ui, "World", "Show the whole map", "", true)
                    .on_hover_text("Open all tiles of this .ParaT map").clicked() {
                leave = Some(Leave::Open(Place::Parat(parat.clone())));
                ui.close();
            }
            if own.is_none() && has_neighbours(client, &path)
                && menu_row(ui, "World", "Show the whole map", "", true)
                    .on_hover_text("Open the map this tile belongs to").clicked() {
                leave = Some(Leave::Load { path: path.clone(), alone: false });
                ui.close();
            }
        }
        let bound = zone.and_then(|m| m.tiles.get(&streaming.bound_tile?).cloned());
        if let Some(path) = bound
            && menu_row(ui, "Land Chunk Grid", "Edit this tile alone", "", true)
                .on_hover_text(format!("Only the tile that was edited last\n{}", path.display())).clicked() {
            leave = Some(Leave::Load { path, alone: true });
            ui.close();
        }
        if menu_row(ui, "", "Close", "", true).clicked() {
            leave = Some(Leave::Close);
            ui.close();
        }
    }

    ui.separator();
    ui.menu_button(menu_pad(ui, "Own maps (.ParaT)"), |ui| {
        if ui.button("New map...").on_hover_text("In an empty folder, with its own textures").clicked() {
            leave = Some(Leave::Command("New .ParaT map..."));
            ui.close();
        }
        let open = (own.is_some() || own_map) && own_materials::folder().is_some();
        for (label, command) in [("Add texture...", "Add texture to .ParaT map..."),
            ("Textures and materials...", ".ParaT materials...")] {
            if ui.add_enabled(open, egui::Button::new(label))
                .on_disabled_hover_text("Open a .ParaT map first").clicked() {
                crate::command(state, command);
                ui.close();
            }
        }
    });
    let game = crate::debug_client::folder().map_or_else(|| "none chosen".into(), |p| p.display().to_string());
    if menu_row(ui, "Settings", "Settings...", "", true)
        .on_hover_text(format!("WildStar folder, game folder and server\nSaves go to: {game}")).clicked() {
        crate::command(state, "ClientData Settings...");
        ui.close();
    }
    if let Some(leave) = leave { state.file.ask(leave); }
}

pub fn keys(ctx: &egui::Context, state: &mut ParaWorldState) {
    if ctx.egui_wants_keyboard_input() { return; }
    let (new, open, shift) = ctx.input(|i| (i.modifiers.command && i.key_pressed(egui::Key::N),
        i.modifiers.command && i.key_pressed(egui::Key::O), i.modifiers.shift));
    if new { crate::command(state, "New AREA..."); }
    if open { crate::command(state, if shift { "Open file..." } else { "Open Zone..." }); }
}

/// The file dialog of "Open file...": what was chosen decides how it is opened.
pub fn choose_file(state: &mut ParaWorldState, client: &mut ClientFiles) {
    let mut picker = rfd::FileDialog::new().set_title("Open a tile or model")
        .add_filter("Tiles and models", &["area", "parat", "m3", "i3"])
        .add_filter("WildStar tile", &["area"]).add_filter("ParaT tile", &["parat"])
        .add_filter("WildStar model", &["m3", "i3"]);
    let beside = Path::new(&state.area_path).parent().filter(|p| p.is_dir()).map(Path::to_path_buf);
    let maps = || client.client_data_dir().map(|d| if d.join("Map").is_dir() { d.join("Map") } else { d });
    if let Some(folder) = beside.or_else(maps) { picker = picker.set_directory(folder); }
    let Some(file) = picker.pick_file() else { return };
    match file.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "m3" | "i3" if client.ready() => state.file.ask(Leave::Command("Show model")),
        "m3" | "i3" => {
            client.settings_open = true;
            state.status = "Models need the client files: choose your WildStar folder first".into();
            return;
        }
        "parat" => { state.file.ask(Leave::Open(Place::Parat(file))); return; }
        _ => { state.file.ask(Leave::Open(Place::Area(file))); return; }
    }
    state.chosen_model = Some(file.to_string_lossy().into_owned());
}

/// Asks about unsaved work and then does what was asked for. Runs after saving.
#[allow(clippy::too_many_arguments)]
pub fn run(ctx: &egui::Context, state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    clutter: &mut ClutterPaint, streaming: &mut WorldStreaming, loaded: &mut LoadedArea, viewer: &mut PropViewer,
    props: &PropScene, client: &ClientFiles, commands: &mut Commands) {
    if state.pending_load.is_none() { state.file.note(streaming, loaded, &state.area_path); }
    let Some(leave) = state.file.leave.clone() else { return };
    // The save asked for below comes first.
    if state.save_to_game { return; }
    let saved = std::mem::take(&mut state.file.after_save);
    if unsaved(state, edit, paint, clutter, streaming, props) {
        // After a failed save its report is in front; the question stays.
        let mut answer = None;
        egui::Window::new("Unsaved changes").id(egui::Id::new("paraworld-leave"))
            .collapsible(false).resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, if saved { egui::vec2(0.0, 160.0) } else { egui::Vec2::ZERO })
            .show(ctx, |ui| {
                ui.label("The open map has changes that are not saved.");
                ui.horizontal(|ui| {
                    if ui.button(egui::RichText::new("Save").strong()).clicked() { answer = Some(0); }
                    if ui.button("Don't save").clicked() { answer = Some(1); }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) { answer = Some(2); }
                });
            });
        match answer {
            Some(0) => {
                state.save_to_game = true;
                state.file.after_save = true;
                return;
            }
            Some(1) => {}
            Some(_) => {
                state.file.leave = None;
                state.chosen_model = None;
                state.status = "Nothing was closed".into();
                return;
            }
            None => return,
        }
    }
    state.file.leave = None;
    match leave {
        Leave::Command("Show model") => {
            state.pending_model_load = state.chosen_model.take();
            state.replace_with_model = true;
        }
        Leave::Command(name) => crate::command(state, name),
        Leave::Load { path, alone } => load(state, path, alone),
        Leave::Open(place) => if let Err(error) = open(state, paint, client, &place) {
            state.file.recent().retain(|p| p != &place);
            state.file.store();
            state.save_report = Some((false, format!("Not opened.\n\n{error}")));
        },
        Leave::Close => close(state, edit, paint, clutter, streaming, loaded, viewer, commands),
    }
}

/// Open a `.ParaT` map folder as a whole.
pub fn open_own(state: &mut ParaWorldState, paint: &mut TerrainPaint, client: &ClientFiles, folder: &Path) -> Result<(), String> {
    open(state, paint, client, &Place::Parat(folder.to_path_buf()))
}

fn load(state: &mut ParaWorldState, path: PathBuf, alone: bool) {
    state.area_standalone = alone;
    state.area_path = path.to_string_lossy().into_owned();
    state.pending_load = Some(state.area_path.clone());
}

fn open(state: &mut ParaWorldState, paint: &mut TerrainPaint, client: &ClientFiles, place: &Place)
    -> Result<(), String> {
    match place {
        Place::Zone(name) => {
            load(state, first_tile(client, name)?, false);
            state.show_map = true;
        }
        Place::Area(path) | Place::Parat(path) if !path.exists() =>
            return Err(format!("The file is gone: {}", path.display())),
        Place::Area(path) => load(state, path.clone(), true),
        Place::Parat(path) => {
            let folder = if path.is_dir() { Some(path.clone()) } else { own_materials::map_folder(path) };
            own_materials::set(folder.as_deref())?;
            if let Some(folder) = &folder { crate::godot_project::for_map(folder); }
            if let Some(folder) = folder.filter(|_| client.ready()) {
                let areas = parat::open_map(&folder)?;
                // The same spelling of the path as the working files use.
                let folder = areas.first().and_then(|a| parat::linked(a)).and_then(|p| own_materials::map_folder(&p)).unwrap_or(folder);
                let map = crate::own_map::discovery(&folder, areas)?;
                let first = map.tiles.values().find(|a| parat::linked(a).as_deref() == Some(path.as_path()))
                    .or_else(|| map.tiles.get(&map.center_tile())).or_else(|| map.tiles.values().next()).cloned()
                    .ok_or("The map has no tiles")?;
                state.status = format!("Opened {} with {} tile(s). M shows the tiles.", map.name, map.tiles.len());
                state.own_map = Some(map);
                paint.reload_library();
                load(state, first, false);
                state.show_map = true;
                return Ok(());
            }
            let area = parat::open(path)?;
            paint.reload_library();
            load(state, area, true);
            state.status = format!("Opened {}. Save writes back into it.", path.display());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn close(state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint, clutter: &mut ClutterPaint,
    streaming: &mut WorldStreaming, loaded: &mut LoadedArea, viewer: &mut PropViewer, commands: &mut Commands) {
    // A streamed map owns its ground and removes it itself.
    if streaming.active_map.is_some() { loaded.mesh_entity = None; }
    streaming.clear_all(commands);
    streaming.active_map = None;
    streaming.camera_tile = None;
    for entity in loaded.mesh_entity.take().into_iter().chain(loaded.water_entity.take())
        .chain(loaded.prop_entities.drain(..)) {
        if let Ok(mut entity) = commands.get_entity(entity) { entity.despawn(); }
    }
    loaded.tile = None;
    loaded.props.clear();
    loaded.preview_model = None;
    loaded.terrain_albedo = None;
    loaded.terrain_normal = None;
    loaded.terrain_splat = false;
    viewer.clear_preview();
    edit.reset();
    paint.reset();
    clutter.reset();
    forget_edits(state);
    state.area_path.clear();
    state.status = "Closed".into();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_places_are_kept_once_and_newest_first() {
        let mut list = Vec::new();
        for i in 0..12 { remember(&mut list, Place::Zone(format!("Map{i}"))); }
        assert_eq!(list.len(), LIMIT);
        remember(&mut list, Place::Zone("Map5".into()));
        remember(&mut list, Place::Parat("C:/a b/tile.parat".into()));
        assert_eq!(list[..2], [Place::Parat("C:/a b/tile.parat".into()), Place::Zone("Map5".into())]);
        assert_eq!(list.iter().filter(|p| **p == Place::Zone("Map5".into())).count(), 1);
        for place in &list { assert_eq!(Place::read(&place.line()).as_ref(), Some(place)); }
        assert_eq!(Place::read("zone\t"), None);
        assert_eq!(Place::read("rubbish"), None);
    }

    #[test]
    fn edits_have_the_same_mark_in_any_order() {
        let (a, b) = ((PathBuf::from("a"), vec![1u8]), (PathBuf::from("b"), vec![2u8]));
        let mark_of = |list: &[&(PathBuf, Vec<u8>)]| mark(list.iter().map(|e| (&e.0, &e.1)));
        assert_eq!(mark_of(&[]), 0);
        assert_eq!(mark_of(&[&a, &b]), mark_of(&[&b, &a]));
        assert_ne!(mark_of(&[&a]), mark_of(&[&b]));
    }
}
