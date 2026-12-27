//! Window "Plants": which scenes of the Godot project grow on a texture of a `.ParaT` map.
use bevy_egui::egui;

use crate::own_materials::{self, Plant, PlantSet, PLANTS, SETS};

/// Tries per 32 m cell for one plant on 100 m².
const PER_100: f32 = 1024.0 / 100.0;

#[derive(Default)]
pub struct PlantsWindow {
    material: Option<u32>,
    slot: usize,
    edited: Vec<Option<PlantSet>>,
    stored: Vec<Option<PlantSet>>,
    query: String,
    error: String,
}

fn short(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |n| n.0)
}

/// Likely plants come first in the list.
fn looks_like_plant(path: &str) -> bool {
    let path = path.to_lowercase();
    ["plant", "grass", "clutter", "flower", "bush", "fern", "mushroom", "foliage", "weed", "moss"].iter().any(|w| path.contains(w))
        && !path.contains("vfx")
}

/// Store the sets; the uid keeps a plant when its file moves.
pub fn store(material: u32, sets: &[Option<PlantSet>]) -> Result<(), String> {
    let folder = own_materials::folder().ok_or("Open a .ParaT map first")?;
    let mut sets = sets.to_vec();
    for plant in sets.iter_mut().flatten().flat_map(|s| &mut s.plants) {
        if let Some(scene) = crate::godot_project::scene(&plant.asset) { plant.uid = scene.uid; }
    }
    crate::parat::set_plants(&folder, material, &serde_json::to_string(&sets).map_err(|e| e.to_string())?)
}

impl PlantsWindow {
    pub fn open(&mut self, material: u32) { *self = Self { material: Some(material), ..Default::default() }; }

    /// Returns a status text when something was stored.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<String> {
        let id = self.material?;
        let Some(name) = own_materials::settings().into_iter().find(|s| s.id == id).map(|s| s.name) else {
            self.material = None;
            return None;
        };
        let now = own_materials::plant_sets(id);
        if self.stored != now {
            self.edited.clone_from(&now);
            self.stored = now;
        }
        let (mut open, mut apply) = (true, false);
        egui::Window::new(format!("Plants on {name}")).id(egui::Id::new("paraworld-plants"))
            .open(&mut open).default_width(380.0).vscroll(true).show(ctx, |ui| {
            ui.small("They grow wherever this texture lies on top. The four sets can be painted in Paint > Clutter; without that, the first one grows.");
            ui.horizontal(|ui| for slot in 0..SETS {
                let count = self.edited[slot].as_ref().map_or(0, |s| s.plants.len());
                let label = if count == 0 { format!("Set {}", slot + 1) } else { format!("Set {} ({count})", slot + 1) };
                ui.selectable_value(&mut self.slot, slot, label);
            });
            ui.separator();
            let set = &mut self.edited[self.slot];
            if let Some(set) = set {
                let mut number = set.density / PER_100;
                if ui.add(egui::Slider::new(&mut number, 0.1..=780.0).logarithmic(true).text("plants per 100 m²"))
                    .on_hover_text("The preview thins out plants with a lot of detail; the game shows all of them.").changed() {
                    set.density = number * PER_100;
                }
                ui.add(egui::Slider::new(&mut set.max_slope, 0.0..=90.0).suffix("°").text("steepest ground"))
                    .on_hover_text("0 = any slope");
                let mut gone = None;
                for (i, plant) in set.plants.iter_mut().enumerate() {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(short(&plant.asset)).on_hover_text(&plant.asset);
                            if crate::godot_project::scene(&plant.asset).is_none() {
                                ui.colored_label(egui::Color32::from_rgb(170, 60, 30), "not in the project");
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui|
                                if ui.small_button("Remove").clicked() { gone = Some(i); });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Size");
                            ui.add(egui::DragValue::new(&mut plant.min_scale).speed(0.01).range(0.01..=20.0));
                            ui.label("to");
                            ui.add(egui::DragValue::new(&mut plant.max_scale).speed(0.01).range(0.01..=20.0));
                            ui.label("Share").on_hover_text("How often compared to the other plants of this set");
                            ui.add(egui::DragValue::new(&mut plant.weight).speed(0.05).range(0.0..=100.0));
                            ui.checkbox(&mut plant.align, "tilt").on_hover_text("Lean with the ground instead of standing upright");
                        });
                    });
                }
                if let Some(i) = gone { set.plants.remove(i); }
            }
            if set.as_ref().is_some_and(|s| s.plants.is_empty()) { *set = None; }
            if set.as_ref().is_none_or(|s| s.plants.len() < PLANTS) {
                ui.menu_button("Add plant...", |ui| {
                    ui.set_min_width(300.0);
                    ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search name or folder, for example grass"));
                    let query = self.query.trim().to_lowercase();
                    let mut found: Vec<String> = crate::godot_project::paths(false).into_iter()
                        .filter(|p| query.split_whitespace().all(|w| p.to_lowercase().contains(w))).collect();
                    found.sort_by_key(|p| !looks_like_plant(p));
                    if found.is_empty() {
                        ui.label("Nothing found. The scenes come from Objects > Godot project.");
                    }
                    egui::ScrollArea::vertical().max_height(320.0).show_rows(ui, ui.spacing().interact_size.y, found.len(), |ui, rows| {
                        for path in &found[rows] {
                            if ui.add(egui::Button::new(short(path)).truncate()).on_hover_text(path).clicked() {
                                set.get_or_insert_default().plants.push(Plant { asset: path.clone(), uid: String::new(),
                                    weight: 1.0, min_scale: 0.8, max_scale: 1.2, align: false });
                                ui.close();
                            }
                        }
                    });
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                let changed = self.edited != self.stored;
                apply = ui.add_enabled(changed, egui::Button::new("Apply")).clicked();
                if ui.add_enabled(changed, egui::Button::new("Revert")).clicked() { self.edited.clone_from(&self.stored); }
            });
            if !self.error.is_empty() { ui.colored_label(egui::Color32::RED, &self.error); }
        });
        if !open { self.material = None; }
        if !apply { return None; }
        match store(id, &self.edited) {
            Ok(()) => { self.error.clear(); Some(format!("Plants on {name} stored in the map folder")) }
            Err(error) => { self.error = error; None }
        }
    }
}
