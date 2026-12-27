//! The parts of one building kit as pictures. What joins the part in hand
//! comes first, so a building grows by choosing the next piece.
use std::collections::HashMap;

use bevy_egui::egui;
use wildstar_formats::area::AreaProp;

use crate::client_data::ClientFiles;
use crate::kit_links::{self, Links};
use crate::prop_edit::PropEdit;
use crate::thumbnails::{Thumb, Thumbnails};

#[derive(Default)]
pub struct Palette {
    /// The panel is open, so the connections are wanted.
    pub open: bool,
    /// Folder of the kit shown.
    kit: String,
    search: String,
    /// The model the kit was last taken from.
    seen: String,
    /// Every kit with its models, those of the Godot project first, and what they were built from.
    kits: Vec<(String, Vec<String>)>,
    built: Option<(usize, u64, Option<u64>)>,
}

fn folder(model: &str) -> &str { model.rsplit_once('/').map_or("", |m| m.0) }

/// The last two folders say enough.
fn title(kit: &str) -> String {
    if crate::godot_project::is_scene(kit) { return crate::own_kits::title(kit); }
    kit.rmatch_indices('/').nth(1).map_or(kit, |(i, _)| &kit[i + 1..]).to_owned()
}

/// Folders whose models join each other, or that are called a kit.
fn kits<'a>(paths: impl Iterator<Item = &'a String>, links: &Links) -> Vec<(String, Vec<String>)> {
    let mut found: HashMap<&str, Vec<&String>> = HashMap::new();
    for path in paths.filter(|p| (p.ends_with(".m3") || p.ends_with(".i3")) && kit_links::joins(p)) {
        found.entry(folder(path)).or_default().push(path);
    }
    let mut found: Vec<(String, Vec<String>)> = found.into_iter()
        .filter(|(kit, models)| models.len() > 1
            && (kit.contains("kit") || models.iter().filter(|m| links.knows(m)).nth(1).is_some()))
        .map(|(kit, models)| {
            let mut models: Vec<String> = models.into_iter().cloned().collect();
            models.sort_unstable();
            (kit.to_owned(), models)
        }).collect();
    found.sort_unstable_by(|a, b| title(&a.0).cmp(&title(&b.0)));
    found
}

/// The models of a kit with how often each joins `part`, those that do first. Scenes
/// from other folders are among them when they join it.
fn ordered(models: &[String], part: &str, links: &Links) -> Vec<(String, u32)> {
    let mut list: Vec<(String, u32)> = models.iter()
        .map(|m| (m.clone(), links.of(part, m).iter().map(|l| l.count).sum())).collect();
    if crate::godot_project::is_scene(part) && !models.is_empty() && folder(&models[0]) == folder(part) {
        list.extend(links.joining(part).filter(|(m, _)| folder(m) != folder(part))
            .map(|(m, found)| (m.clone(), found.iter().map(|l| l.count).sum())));
    }
    list.sort_by(|a, b| b.1.cmp(&a.1));
    list
}

pub fn panel(ui: &mut egui::Ui, edit: &mut PropEdit, props: &[AreaProp], client: &ClientFiles, thumbs: &mut Thumbnails) {
    let shown = egui::CollapsingHeader::new("Building kits").id_salt("paraworld-kits").show(ui, |ui| {
        let own = crate::own_materials::folder().is_some();
        let index = client.index.as_deref();
        if index.is_none() && !own {
            ui.small("The client files are not ready yet.");
            return;
        }
        let state = (index.map_or(0, |i| i.file_count()), edit.kits.version(), own.then(crate::godot_project::version));
        if edit.palette.built != Some(state) {
            edit.palette.kits = if own { crate::own_kits::kits(&crate::godot_project::paths(false), edit.kits.links()) } else { Vec::new() };
            if let Some(index) = index { edit.palette.kits.extend(kits(index.files.keys(), edit.kits.links())); }
            edit.palette.built = Some(state);
        }
        if own || edit.kits.links().models() == 0 { edit.kits.panel(ui); }
        // The kit follows what is placed or selected.
        let part = edit.placement.model.clone().or_else(|| edit.selected.filter(|i| !edit.is_removed(*i))
            .and_then(|i| props.iter().find(|p| p.index == i)).and_then(|p| p.model_path.clone()))
            .map(|m| kit_links::key(&m)).unwrap_or_default();
        let palette = &mut edit.palette;
        if !part.is_empty() && palette.seen != part {
            if palette.kits.iter().any(|k| k.0 == folder(&part)) { palette.kit = folder(&part).to_owned(); }
            palette.seen = part.clone();
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut palette.search).hint_text("Find a kit").desired_width(100.0));
            let text = if palette.kit.is_empty() { "Choose a kit".to_owned() } else { title(&palette.kit) };
            egui::ComboBox::from_id_salt("paraworld-kit").selected_text(text).width(220.0).show_ui(ui, |ui| {
                let words = palette.search.to_lowercase();
                let titles: Vec<String> = palette.kits.iter().map(|k| title(&k.0)).collect();
                for (kit, models) in palette.kits.iter().filter(|k| words.split_whitespace().all(|w| k.0.to_lowercase().contains(w))) {
                    if ui.selectable_label(palette.kit == *kit, {
                        let short = title(kit);
                        let twice = titles.iter().filter(|t| **t == short).count() > 1;
                        format!("{} ({})", if twice { kit.trim_start_matches("res://") } else { &short }, models.len())
                    }).on_hover_text(kit).clicked() {
                        palette.kit = kit.clone();
                    }
                }
            });
        });
        let Some((_, models)) = palette.kits.iter().find(|k| k.0 == palette.kit) else {
            ui.small("Choose a kit, or select an object that belongs to one.");
            return;
        };
        let list = ordered(models, &part, edit.kits.links());
        let maps = if crate::godot_project::is_scene(&palette.kit) { "your maps" } else { "the original maps" };
        if list[0].1 > 0 { ui.small(format!("First the pieces that join the current one in {maps}.")); }
        thumbs.want_first(list.iter().map(|m| m.0.clone()).collect());
        let edge = 72.0;
        let columns = ((ui.available_width() / (edge + 8.0)) as usize).max(1);
        let mut chosen = None;
        egui::ScrollArea::vertical().id_salt(("paraworld-kit-parts", &palette.kit)).max_height(270.0)
            .auto_shrink([false, true]).show(ui, |ui| {
                for row in list.chunks(columns) {
                    ui.horizontal(|ui| for (model, count) in row {
                        let thumb = thumbs.get(model);
                        let leaf = model.rsplit('/').next().unwrap_or(model);
                        let cell = crate::prop_viewer::thumbnail_cell(ui, leaf, thumb, *model == part, edge);
                        if *count > 0 {
                            let corner = cell.rect.min + egui::vec2(4.0, 4.0);
                            ui.painter().text(corner, egui::Align2::LEFT_TOP, format!("{count}x"),
                                egui::FontId::proportional(10.0), egui::Color32::from_rgb(110, 240, 120));
                        }
                        let cell = cell.on_hover_ui(|ui| {
                            if let Some(Thumb::Ready(id)) = thumb {
                                ui.image(egui::load::SizedTexture::new(id, egui::vec2(192.0, 192.0)));
                            }
                            ui.label(leaf);
                            if *count > 0 { ui.label(format!("Joins the current piece {count} times in {maps}")); }
                        });
                        if cell.clicked() { chosen = Some(model.clone()); }
                    });
                }
            });
        if let Some(model) = chosen {
            // One piece to put down; L draws it as a line.
            edit.line.clear();
            edit.line.on = false;
            edit.start_placing(model);
            edit.snap.parts = true;
        }
    });
    edit.palette.open = shown.fully_open();
    if !edit.palette.open { thumbs.want_first(Vec::new()); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_with_kits_are_found() {
        let paths: Vec<String> = ["art/building_kits/osun/fort_kit/a.m3", "art/building_kits/osun/fort_kit/b.i3", "art/building_kits/osun/fort_kit/b.tex",
            "art/prop/misc/a.m3", "art/prop/misc/b.m3", "art/prop/natural/plant/a.m3", "art/prop/natural/plant/b.m3"].map(String::from).to_vec();
        let found = kits(paths.iter(), &Links::default());
        assert_eq!(found, [("art/building_kits/osun/fort_kit".to_owned(), paths[..2].to_vec())]);
        assert_eq!(title(&found[0].0), "osun/fort_kit");
        assert_eq!(title("one"), "one");
    }
}
