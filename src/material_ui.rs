//! Window "Materials of this map": size, blend height, roughness and surface type of the
//! textures in a `.ParaT` map folder.
use bevy_egui::egui;
use crate::own_materials::{self, Settings};

/// Ground types a game can use (footsteps, impacts, fire).
const SURFACES: [&str; 11] = ["", "cloth", "grass", "ice", "metal", "mud", "sand", "snow", "stone", "water", "wood"];

#[derive(Default)]
pub struct MaterialWindow {
    pub open: bool,
    edited: Vec<Settings>,
    error: String,
    rescan: bool,
}

impl MaterialWindow {
    /// Returns true after changes were stored, so the preview has to be rebuilt.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        if !self.open {
            self.edited.clear();
            return false;
        }
        let stored = own_materials::settings();
        if self.edited.len() != stored.len() || self.edited.iter().zip(&stored).any(|(a, b)| a.id != b.id) {
            self.edited = stored.clone();
        }
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Materials of this map").open(&mut open).vscroll(true).show(ctx, |ui| {
            if ui.button("Rescan Textures folder")
                .on_hover_text("Takes up every <Name>_albedo.png with its _normal, _height and _roughness files.")
                .clicked() {
                self.rescan = true;
            }
            if self.edited.is_empty() {
                ui.label("No textures yet. Open a .ParaT map folder, then File > Own maps > Add texture...");
                return;
            }
            for material in &mut self.edited {
                ui.group(|ui| {
                    ui.strong(&material.name);
                    egui::Grid::new(("material", material.id)).num_columns(2).show(ui, |ui| {
                        ui.label("Size (m)").on_hover_text("The texture repeats after this many metres.");
                        ui.add(egui::Slider::new(&mut material.metres, 0.25..=64.0).logarithmic(true));
                        ui.end_row();
                        ui.label("Height strength").on_hover_text("How strongly the height (alpha) shapes the blend with other textures.");
                        ui.add(egui::Slider::new(&mut material.height_scale, 0.0..=4.0));
                        ui.end_row();
                        ui.label("Height offset").on_hover_text("Raises or lowers the whole texture in a blend.");
                        ui.add(egui::Slider::new(&mut material.height_offset, -1.0..=1.0));
                        ui.end_row();
                        ui.label("Roughness").on_hover_text("Visible in the game only.");
                        ui.add(egui::Slider::new(&mut material.roughness, 0.0..=1.0));
                        ui.end_row();
                        ui.label("Surface").on_hover_text("Ground type for footsteps and impacts in the game.");
                        egui::ComboBox::from_id_salt(("surface", material.id))
                            .selected_text(if material.surface.is_empty() { "not set" } else { material.surface.as_str() })
                            .show_ui(ui, |ui| {
                                for name in SURFACES {
                                    ui.selectable_value(&mut material.surface, name.to_string(),
                                        if name.is_empty() { "not set" } else { name });
                                }
                            });
                        ui.end_row();
                    });
                });
            }
            ui.horizontal(|ui| {
                let changed = self.edited != stored;
                apply = ui.add_enabled(changed, egui::Button::new("Apply")).clicked();
                if ui.add_enabled(changed, egui::Button::new("Revert")).clicked() {
                    self.edited = stored.clone();
                }
            });
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::RED, &self.error);
            }
        });
        self.open = open;
        let rescan = std::mem::take(&mut self.rescan);
        if !apply && !rescan {
            return false;
        }
        self.error.clear();
        let Some(folder) = own_materials::folder() else { return false };
        if rescan {
            if let Err(error) = own_materials::set(Some(&folder)) {
                self.error = error;
            }
            self.edited.clear();
            return true;
        }
        for material in self.edited.iter().filter(|m| !stored.contains(m)) {
            if let Err(error) = crate::parat::set_material(&folder, material) {
                self.error = error;
                break;
            }
        }
        true
    }
}
