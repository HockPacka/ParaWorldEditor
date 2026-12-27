//! Named areas for gameplay planning (biome, safe zone, spawns, triggers).
//! They are the editor's own data: the game does not read them. Kept as one
//! text file per map, one region per line.
use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bevy_egui::egui;

pub const KINDS: [(&str, [f32; 3]); 6] = [
    ("Biome", [0.3, 0.9, 0.3]),
    ("Safe zone", [0.3, 0.7, 1.0]),
    ("PvP", [1.0, 0.3, 0.3]),
    ("Spawn", [1.0, 0.85, 0.2]),
    ("Trigger", [0.9, 0.4, 1.0]),
    ("Note", [0.9, 0.9, 0.9]),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub kind: usize,
    pub centre: Vec3,
    pub radius: f32,
    pub name: String,
}

#[derive(Default)]
pub struct Regions {
    pub list: Vec<Region>,
    file: Option<PathBuf>,
    /// A click on the ground adds a region.
    pub placing: bool,
    pub kind: usize,
    pub radius: f32,
    pub name: String,
    message: String,
}

pub fn to_text(list: &[Region]) -> String {
    list.iter().map(|r| format!("{}\t{}\t{}\t{}\t{}\t{}\n", KINDS[r.kind].0, r.centre.x, r.centre.y,
        r.centre.z, r.radius, r.name.replace(['\t', '\n'], " "))).collect()
}

pub fn from_text(text: &str) -> Vec<Region> {
    text.lines().filter_map(|line| {
        let mut part = line.splitn(6, '\t');
        let kind = part.next()?;
        let kind = KINDS.iter().position(|k| k.0 == kind)?;
        let mut number = || part.next()?.parse::<f32>().ok();
        let centre = Vec3::new(number()?, number()?, number()?);
        let radius = number()?;
        Some(Region { kind, centre, radius, name: part.next().unwrap_or("").to_string() })
    }).collect()
}

/// `<map folder>.regions` in the mods folder of the map.
pub fn file_for(tile: &Path) -> Option<PathBuf> {
    let folder = match crate::parat::linked(tile) {
        Some(parat) => crate::own_materials::map_folder(&parat)?,
        None => crate::debug_client::mods_folder(tile)?,
    };
    let map = folder.file_name()?.to_owned();
    Some(folder.join(map).with_extension("regions"))
}

impl Regions {
    /// Load the file of the open map when it changes.
    pub fn follow(&mut self, tile: Option<&Path>) {
        let file = tile.and_then(file_for);
        if file == self.file { return; }
        self.list = file.as_deref().and_then(|f| std::fs::read_to_string(f).ok())
            .map(|text| from_text(&text)).unwrap_or_default();
        self.file = file;
    }

    fn save(&mut self) {
        let Some(file) = &self.file else {
            self.message = "Open a map tile first.".into();
            return;
        };
        let written = file.parent().map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(file, to_text(&self.list)));
        self.message = match written {
            Ok(()) => String::new(),
            Err(error) => format!("{}: {error}", file.display()),
        };
    }

    pub fn add(&mut self, centre: Vec3) {
        self.list.push(Region { kind: self.kind, centre, radius: self.radius.max(2.0), name: self.name.clone() });
        self.save();
    }

    pub fn panel(&mut self, ui: &mut egui::Ui) {
        ui.small("Editor notes only, the game does not read them.");
        ui.horizontal_wrapped(|ui| {
            for (i, (name, _)) in KINDS.iter().enumerate() {
                ui.selectable_value(&mut self.kind, i, *name);
            }
        });
        if self.radius < 2.0 { self.radius = 30.0; }
        ui.add(egui::Slider::new(&mut self.radius, 2.0..=500.0).logarithmic(true).suffix(" m").text("Radius"));
        ui.horizontal(|ui| {
            ui.label("Name");
            ui.text_edit_singleline(&mut self.name);
        });
        ui.checkbox(&mut self.placing, "Click on the ground to add");
        let mut gone = None;
        for (i, r) in self.list.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("x").clicked() { gone = Some(i); }
                ui.small(format!("{} {} ({:.0} m)", KINDS[r.kind].0, r.name, r.radius));
            });
        }
        if let Some(i) = gone {
            self.list.remove(i);
            self.save();
        }
        if !self.message.is_empty() {
            ui.small(self.message.as_str());
        }
    }

    pub fn draw(&self, gizmos: &mut Gizmos) {
        for r in &self.list {
            let [red, green, blue] = KINDS[r.kind].1;
            let colour = Color::srgb(red, green, blue);
            for lift in [1.0, 6.0] {
                gizmos.circle(Isometry3d::new(r.centre + Vec3::Y * lift,
                    Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)), r.radius, colour);
            }
            gizmos.line(r.centre, r.centre + Vec3::Y * 12.0, colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_survive_the_text_file() {
        let list = vec![Region { kind: 2, centre: Vec3::new(1.5, -970.0, 3.0), radius: 40.0, name: "Arena west".into() }];
        assert_eq!(from_text(&to_text(&list)), list);
    }
}
