//! Searchable, read-only WildStar M3/I3 prop library and viewport inspector.
//! Uses the same asset index, model cache and scene renderer as AREA props.
use std::path::PathBuf;
use bevy::prelude::*;
use bevy_egui::egui;
use wildstar_formats::assets::AssetIndex;
use crate::{OrbitCamera, godot_project, props};
use crate::collections::{Collections, FAVORITES};
use crate::thumbnails::{Thumb, Thumbnails};

const PAGE_SIZE: usize = 24;
/// Edges of the preview pictures to choose from.
const ICONS: [(f32, &str); 3] = [(64.0, "Small"), (96.0, "Medium"), (144.0, "Large")];

pub struct PreviewInfo {
    pub path: String,
    pub root: Entity,
    pub parts: Vec<Entity>,
    pub visible: Vec<bool>,
    pub min: Vec3,
    pub max: Vec3,
}
impl PreviewInfo {
    pub fn center(&self) -> Vec3 { (self.min + self.max) * 0.5 }
    pub fn diagonal(&self) -> f32 { (self.max - self.min).length().max(1.0) }
}

#[derive(Resource)]
pub struct PropViewer {
    /// The scenes of the Godot project instead of the game client.
    godot: bool,
    /// Also scenes with nothing to see.
    bare: bool,
    /// What of the Godot project `paths` was made from.
    seen: Option<(u64, bool)>,
    paths: Vec<String>,
    filtered: Vec<usize>,
    client_root: Option<PathBuf>,
    file_count: usize,
    pub search: String,
    pub kind: usize, // 0: all, 1: M3, 2: I3
    pub page: usize,
    last_search: String,
    last_kind: usize,
    /// Open folder as a path prefix ending in `/`, empty for all models.
    folder: String,
    last_folder: String,
    /// Sub folders of the open folder with their model counts.
    folders: Vec<(String, usize)>,
    /// Model shown as a large picture below the library.
    pub picked: Option<String>,
    collections: Collections,
    /// The collection shown instead of the folders.
    shown: Option<String>,
    new_collection: String,
    /// Index into `ICONS`.
    icon: usize,
    /// What went wrong with the collection file.
    problem: String,
    pub preview: Option<PreviewInfo>,
    pub spin: bool,
    pub spin_speed: f32,
    pub request_reframe: bool,
    pub request_reset_rotation: bool,
}
impl Default for PropViewer {
    fn default() -> Self {
        Self {
            godot: false, bare: false, seen: None,
            paths: Vec::new(), filtered: Vec::new(), client_root: None, file_count: 0,
            search: String::new(), kind: 0, page: 0,
            last_search: String::new(), last_kind: 0,
            folder: "art/prop/".into(), last_folder: String::new(), folders: Vec::new(), picked: None,
            collections: Collections::default(), shown: None, new_collection: String::new(), icon: 1,
            problem: String::new(),
            preview: None, spin: false, spin_speed: 20.0,
            request_reframe: false, request_reset_rotation: false,
        }
    }
}

fn accepts(path: &str, search: &str, kind: usize) -> bool {
    if godot_project::is_scene(path) { return path.to_lowercase().contains(search); }
    let is_m3 = path.ends_with(".m3");
    let is_i3 = path.ends_with(".i3");
    if !(is_m3 || is_i3) { return false; }
    if kind == 1 && !is_m3 { return false; }
    if kind == 2 && !is_i3 { return false; }
    path.contains(search)
}

/// Sub folders (with model counts) and models of `folder`. A search lists all
/// matching models below the folder; without one only its own models show.
fn browse(paths: &[String], folder: &str, query: &str, kind: usize) -> (Vec<(String, usize)>, Vec<usize>) {
    let mut folders: Vec<(String, usize)> = Vec::new();
    let mut files = Vec::new();
    let first = paths.partition_point(|p| p.as_str() < folder);
    for (i, path) in paths.iter().enumerate().skip(first) {
        let Some(rest) = path.strip_prefix(folder) else { break };
        if !accepts(path, query, kind) { continue; }
        match rest.split_once('/') {
            Some((name, _)) => {
                match folders.last_mut().filter(|f| f.0 == name) {
                    Some(last) => last.1 += 1,
                    None => folders.push((name.to_owned(), 1)),
                }
                if !query.is_empty() { files.push(i); }
            }
            None => files.push(i),
        }
    }
    (folders, files)
}

pub fn thumbnail_cell(ui: &mut egui::Ui, name: &str, thumb: Option<Thumb>, chosen: bool, edge: f32)
    -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(edge, edge + 14.0), egui::Sense::click());
    if !ui.is_rect_visible(rect) { return response; }
    let picture = egui::Rect::from_min_size(rect.min, egui::vec2(edge, edge));
    let painter = ui.painter();
    painter.rect_filled(picture, 2.0, egui::Color32::from_rgb(56, 54, 66));
    match thumb {
        Some(Thumb::Ready(id)) => {
            painter.image(id, picture, egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE);
        }
        other => {
            let text = if other.is_some() { "no preview" } else { "..." };
            painter.text(picture.center(), egui::Align2::CENTER_CENTER, text,
                egui::FontId::proportional(10.0), egui::Color32::from_gray(190));
        }
    }
    if chosen || response.hovered() {
        let color = if chosen { egui::Color32::from_rgb(255, 225, 60) } else { egui::Color32::from_gray(200) };
        painter.rect_stroke(picture, 2.0, egui::Stroke::new(2.0, color), egui::StrokeKind::Inside);
    }
    // The distinctive end of long names is more useful than the common prefix.
    let stem = name.rsplit_once('.').map_or(name, |s| s.0);
    let room = (edge / 6.0) as usize;
    let short: String = if stem.chars().count() > room {
        let tail: Vec<char> = stem.chars().rev().take(room - 1).collect();
        std::iter::once('…').chain(tail.into_iter().rev()).collect()
    } else {
        stem.into()
    };
    painter.text(egui::pos2(rect.center().x, picture.bottom() + 7.0), egui::Align2::CENTER_CENTER, short,
        egui::FontId::proportional(9.0), ui.visuals().text_color());
    response
}

/// Something to do to the collections once they are drawn.
enum Change {
    Create(String),
    Delete(String),
    Add(String, String),
    Remove(String, String),
}

impl PropViewer {
    pub fn clear_preview(&mut self) {
        self.preview = None;
        self.spin = false;
        self.request_reframe = false;
        self.request_reset_rotation = false;
    }

    pub fn set_preview(&mut self, path: String, scene: &props::PreviewScene) {
        self.preview = Some(PreviewInfo {
            path,
            root: scene.root,
            parts: scene.parts.clone(),
            visible: vec![true; scene.parts.len()],
            min: Vec3::from_array(scene.min),
            max: Vec3::from_array(scene.max),
        });
        self.spin = false;
        self.request_reframe = true;
        self.request_reset_rotation = false;
    }

    pub fn shows_scenes(&self) -> bool { self.godot }

    /// What every folder of the shown source starts with.
    fn root(&self) -> &'static str { if self.godot { "res://" } else { "" } }

    /// The scenes come in while Godot still works; the open page stays.
    fn ensure_scenes(&mut self) {
        let now = Some((godot_project::version(), self.bare));
        if self.seen == now { return; }
        self.seen = now;
        self.paths = godot_project::paths(self.bare);
        let page = self.page;
        self.rebuild_matches();
        self.page = page;
    }

    fn switch(&mut self, godot: bool) {
        self.godot = godot;
        self.seen = None;
        self.file_count = usize::MAX; // read the client list again
        self.shown = None;
        self.picked = None;
        self.search.clear();
        self.folder = if godot { "res://" } else { "art/prop/" }.into();
        self.paths.clear();
        self.rebuild_matches();
    }

    fn ensure_index(&mut self, index: &AssetIndex) {
        let root = index.roots.as_ref().map(|r|r.client_data.clone());
        if root == self.client_root && self.file_count == index.file_count() {
            return;
        }
        self.client_root = root;
        self.file_count = index.file_count();
        self.paths = index.files.keys()
            .filter(|path|path.ends_with(".m3") || path.ends_with(".i3"))
            .cloned().collect();
        self.paths.sort_unstable();
        self.last_search = String::from("\u{0}");
        self.rebuild_matches();
    }

    fn rebuild_matches(&mut self) {
        let query = self.search.trim().to_lowercase().replace('\\', "/");
        if !self.paths.iter().any(|p| p.starts_with(&self.folder)) {
            self.folder = self.root().into();
        }
        (self.folders, self.filtered) = browse(&self.paths, &self.folder, &query, self.kind);
        self.page = 0;
        self.last_folder = self.folder.clone();
        self.last_search = self.search.clone();
        self.last_kind = self.kind;
    }

    fn apply(&mut self, change: Change) {
        let result = match change {
            Change::Create(name) => self.collections.create(&name).map(|made| {
                if made {
                    self.shown = Some(name.trim().to_string());
                    self.new_collection.clear();
                    self.page = 0;
                }
            }),
            Change::Delete(name) => {
                self.shown = None;
                self.collections.delete(&name)
            }
            Change::Add(name, model) => self.collections.add(&name, &model),
            Change::Remove(name, model) => self.collections.remove(&name, &model),
        };
        self.problem = result.err().map_or_else(String::new, |e| format!("Collections not saved: {e}"));
    }

    pub fn show(
        &mut self, ui: &mut egui::Ui, index: Option<&AssetIndex>,
        report: &[String], commands: &mut Commands, pending: &mut Option<String>,
        thumbs: &mut Thumbnails, can_place: bool, brush: Option<&str>, selected: Option<&str>,
        place: &mut Option<String>, scatter: &mut Option<Vec<String>>,
    ) {
        ui.label(egui::RichText::new("Object Browser").strong());
        let mut godot = self.godot;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut godot, false, "WildStar");
            ui.selectable_value(&mut godot, true, "Godot project").on_hover_text("The scenes of your own game.");
        });
        if godot != self.godot { self.switch(godot); }
        if self.godot {
            godot_project::head(ui);
            self.ensure_scenes();
        } else {
            let Some(index) = index else {
                ui.label("First choose the WildStar ClientData root and let indexing finish.");
                return;
            };
            self.ensure_index(index);
        }
        ui.horizontal(|ui| {
            ui.label("Filter");
            ui.add(egui::TextEdit::singleline(&mut self.search)
                .hint_text("Model name / folder").desired_width(ui.available_width().max(80.0)));
            if ui.small_button("X").clicked() { self.search.clear(); }
        });
        if self.godot {
            ui.checkbox(&mut self.bare, "Also scenes without a model")
                .on_hover_text("Effects, lights and scenes that build themselves in the game.");
        } else { ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.kind, 0, "M3 + I3");
            ui.radio_value(&mut self.kind, 1, "M3");
            ui.radio_value(&mut self.kind, 2, "I3");
        }); }
        let mut wanted: Option<Change> = None;
        ui.horizontal_wrapped(|ui| {
            if ui.selectable_label(self.shown.is_none(), "All").clicked() && self.shown.take().is_some() {
                self.page = 0;
            }
            for collection in self.collections.all() {
                let chosen = self.shown.as_deref() == Some(collection.name.as_str());
                let title = format!("{} ({})", collection.name, collection.models.len());
                let tab = ui.selectable_label(chosen, title);
                if tab.clicked() && !chosen {
                    self.shown = Some(collection.name.clone());
                    self.page = 0;
                }
                if collection.name != FAVORITES {
                    tab.on_hover_text("Right-click to delete").context_menu(|ui| {
                        if ui.button("Delete this collection").clicked() {
                            wanted = Some(Change::Delete(collection.name.clone()));
                            ui.close();
                        }
                    });
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_collection).hint_text("New collection").desired_width(130.0));
            if ui.button("Create").clicked() {
                wanted = Some(Change::Create(self.new_collection.clone()));
            }
            egui::ComboBox::from_id_salt("paraworld-icon-size").selected_text(ICONS[self.icon].1).width(70.0)
                .show_ui(ui, |ui| {
                    for (i, (_, name)) in ICONS.iter().enumerate() {
                        ui.selectable_value(&mut self.icon, i, *name);
                    }
                });
        });
        if self.search != self.last_search || self.kind != self.last_kind || self.folder != self.last_folder {
            let page = self.page;
            self.rebuild_matches();
            if self.shown.is_some() { self.page = page; }
        }
        let list: Vec<String> = if let Some(name) = self.shown.clone() {
            let query = self.search.trim().to_lowercase().replace('\\', "/");
            let list: Vec<String> = self.collections.models(&name).iter()
                .filter(|p| godot_project::is_scene(p) == self.godot && accepts(p, &query, self.kind)).cloned().collect();
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled(selected.is_some(), egui::Button::new("Add selected object")).clicked()
                    && let Some(model) = selected {
                    wanted = Some(Change::Add(name.clone(), model.to_string()));
                }
                if ui.add_enabled(can_place && !list.is_empty(), egui::Button::new("Scatter all"))
                    .on_hover_text("Strew this collection with the scatter brush.").clicked() {
                    *scatter = Some(list.clone());
                }
            });
            if list.is_empty() {
                ui.small("Empty. Right-click a picture under All to add it here.");
            }
            list
        } else {
        // Path of the open folder; every part jumps back to it.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            if ui.small_button("All").clicked() { self.folder = self.root().into(); }
            let mut end = self.root().len();
            let mut jump = None;
            for part in self.folder[end.min(self.folder.len())..].split_terminator('/') {
                end += part.len() + 1;
                ui.label("/");
                if ui.small_button(part).clicked() { jump = Some(end); }
            }
            if let Some(end) = jump { self.folder.truncate(end); }
        });
        if !self.folders.is_empty() {
            egui::ScrollArea::vertical().id_salt("paraworld-prop-folders").max_height(130.0)
                .auto_shrink([false, true]).show(ui, |ui| {
                    for (name, count) in &self.folders {
                        if ui.selectable_label(false, format!("▸ {name}  ({count})")).clicked() {
                            self.folder.push_str(name);
                            self.folder.push('/');
                        }
                    }
                });
            ui.separator();
        }
            // Only the shown page is taken along.
            Vec::new()
        };
        let total = if self.shown.is_some() { list.len() } else { self.filtered.len() };
        let pages = total.div_ceil(PAGE_SIZE).max(1);
        self.page = self.page.min(pages - 1);
        ui.horizontal(|ui| {
            ui.label(format!("{total} models | page {} / {pages}", self.page + 1));
            if ui.small_button("<").clicked() && self.page > 0 { self.page -= 1; }
            if ui.small_button(">").clicked() && self.page + 1 < pages { self.page += 1; }
        });
        ui.small(if can_place { "Click a picture, then click on the ground. Right-click: collections." }
            else if self.godot { "Click: show large. Scenes can be placed in a .ParaT tile (File > Open .ParaT or New .ParaT map)." }
            else { "Click: show large. Placing needs a single tile (File > Edit this tile alone), not a streamed map." });
        let start = self.page * PAGE_SIZE;
        let end = (start + PAGE_SIZE).min(total);
        let start = start.min(end);
        let page: Vec<String> = if self.shown.is_some() {
            list[start..end].to_vec()
        } else {
            self.filtered[start..end].iter().map(|&i| self.paths[i].clone()).collect()
        };
        thumbs.want(self.picked.iter().cloned().chain(page.iter().cloned()).collect());
        let edge = ICONS[self.icon].0;
        let columns = ((ui.available_width() / (edge + 8.0)) as usize).max(1);
        let names: Vec<String> = self.collections.all().iter().map(|c| c.name.clone()).collect();
        egui::ScrollArea::vertical().id_salt(("paraworld-prop-library", &self.folder, &self.shown, self.page))
            .max_height(480.0).auto_shrink([false, true]).show(ui, |ui| {
                for row in page.chunks(columns) {
                    ui.horizontal(|ui| {
                        for path in row {
                            let leaf = path.rsplit('/').next().unwrap_or(path);
                            let chosen = brush == Some(path.as_str());
                            let thumb = thumbs.get(path);
                            let response = thumbnail_cell(ui, leaf, thumb, chosen, edge).on_hover_ui(|ui| {
                                if let Some(Thumb::Ready(id)) = thumb {
                                    ui.image(egui::load::SizedTexture::new(id, egui::vec2(192.0, 192.0)));
                                }
                                ui.label(path);
                            });
                            // The model viewer replaces the area, so placing never opens it.
                            if response.clicked() {
                                self.picked = Some(path.clone());
                                if can_place { *place = Some(path.clone()); } else { *pending = Some(path.clone()); }
                            }
                            response.context_menu(|ui| {
                                for name in &names {
                                    if Some(name) != self.shown.as_ref() && ui.button(format!("Add to {name}")).clicked() {
                                        wanted = Some(Change::Add(name.clone(), path.clone()));
                                        ui.close();
                                    }
                                }
                                if let Some(name) = &self.shown
                                    && ui.button(format!("Remove from {name}")).clicked() {
                                    wanted = Some(Change::Remove(name.clone(), path.clone()));
                                    ui.close();
                                }
                            });
                        }
                    });
                }
            });
        if let Some(change) = wanted { self.apply(change); }
        if !self.problem.is_empty() {
            ui.colored_label(egui::Color32::DARK_RED, &self.problem);
        }
        ui.separator();
        let Some(preview) = self.preview.as_mut() else {
            if let Some(path) = &self.picked {
                if let Some(Thumb::Ready(id)) = thumbs.get(path) {
                    let edge = ui.available_width().min(192.0);
                    ui.image(egui::load::SizedTexture::new(id, egui::vec2(edge, edge)));
                }
                ui.monospace(path);
            }
            return;
        };
        ui.label(egui::RichText::new("Selected Model").strong());
        ui.monospace(&preview.path);
        ui.label(format!("{} parts | bounds {:.2} x {:.2} x {:.2}",
            preview.parts.len(),
            (preview.max - preview.min).x,
            (preview.max - preview.min).y,
            (preview.max - preview.min).z));
        ui.horizontal(|ui| {
            if ui.button("Frame").clicked() { self.request_reframe = true; }
            if ui.button("Reset rotation").clicked() { self.request_reset_rotation = true; }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.spin, "Turntable");
            if self.spin { ui.add(egui::Slider::new(&mut self.spin_speed, 5.0..=120.0).suffix(" deg/s")); }
        });
        ui.collapsing(format!("Render Parts ({})", preview.parts.len()), |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Show all").clicked() {
                    for (entity, enabled) in preview.parts.iter().zip(&mut preview.visible) {
                        *enabled = true;
                        commands.entity(*entity).insert(Visibility::Visible);
                    }
                }
                if ui.small_button("Hide all").clicked() {
                    for (entity, enabled) in preview.parts.iter().zip(&mut preview.visible) {
                        *enabled = false;
                        commands.entity(*entity).insert(Visibility::Hidden);
                    }
                }
            });
            for (i, (entity, enabled)) in preview.parts.iter().zip(&mut preview.visible).enumerate() {
                if ui.checkbox(enabled, format!("Part {}", i + 1)).changed() {
                    commands.entity(*entity).insert(if *enabled {
                        Visibility::Visible
                    } else { Visibility::Hidden });
                }
            }
        });
        ui.collapsing("Model metadata / references", |ui| {
            if report.is_empty() {
                ui.label("No model metadata.");
            } else {
                for line in report { ui.monospace(line); }
            }
        });
    }
}

/// Animation updates only the current standalone root, not any world prop.
/// Reframe and reset flags are consumed once, from the main Bevy update loop.
pub fn update(
    time: Res<Time>,
    mut viewer: ResMut<PropViewer>,
    mut orbit: ResMut<OrbitCamera>,
    mut transforms: Query<&mut Transform>,
) {
    let Some(preview) = viewer.preview.as_ref() else { return; };
    let root = preview.root;
    let center = preview.center();
    let diagonal = preview.diagonal();
    let reframe = std::mem::take(&mut viewer.request_reframe);
    let reset = std::mem::take(&mut viewer.request_reset_rotation);
    let spin = viewer.spin;
    let spin_speed = viewer.spin_speed;
    if reframe {
        orbit.is_first_person = false;
        orbit.focus = center;
        orbit.distance = (diagonal * 1.75).clamp(3.0, 5000.0);
        orbit.yaw = 0.5;
        orbit.pitch = 0.25;
    }
    if let Ok(mut transform) = transforms.get_mut(root) {
        if reset { transform.rotation = Quat::IDENTITY; }
        if spin {
            transform.rotate_y(spin_speed.to_radians() * time.delta_secs());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_filter_matches_extension_and_folder() {
        assert!(accepts("art/creature/avatus.m3", "avatus", 1));
        assert!(accepts("art/building/tower.i3", "building", 2));
        assert!(!accepts("art/building/tower.i3", "building", 1));
        assert!(!accepts("art/material/avatus.tex", "avatus", 0));
    }
    #[test]
    fn folders_list_direct_models_and_search_goes_deeper() {
        let paths: Vec<String> = ["art/a.m3", "art/prop/b.m3", "art/prop/tree/c.m3", "art/prop/tree/d.i3"]
            .into_iter().map(String::from).collect();
        assert_eq!(browse(&paths, "art/", "", 0), (vec![("prop".into(), 3)], vec![0]));
        assert_eq!(browse(&paths, "art/prop/", "", 0), (vec![("tree".into(), 2)], vec![1]));
        assert_eq!(browse(&paths, "art/prop/", "tree", 1), (vec![("tree".into(), 1)], vec![2]));
    }
}
