//! Palettes of favourite textures and named colours, kept in one text file.
//! Each set has its own list; Alt + 1..9 picks the entry that has that key.
use std::path::PathBuf;

use bevy_egui::egui;

pub const SAMPLE: &str = "Genesis sample";

#[derive(Clone, PartialEq, Debug)]
pub struct TextureEntry {
    pub id: u32,
    /// 1..9, 0 for none.
    pub key: u8,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ColorEntry {
    pub name: String,
    pub rgb: [u8; 3],
    pub key: u8,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Set {
    pub name: String,
    pub textures: Vec<TextureEntry>,
    pub colors: Vec<ColorEntry>,
}

#[derive(Default)]
pub struct Palettes {
    sets: Option<Vec<Set>>,
    /// Those of the parts folder as they came; only changed ones go into the user's file.
    supplied: Vec<Set>,
    pub current: usize,
    pub new_set: String,
    pub new_color: String,
    pub message: String,
}

fn file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("ParaWorldEditor").join("palettes.txt"))
}

fn clean(name: &str) -> String {
    name.replace(['\t', '\n', '\r'], " ").trim().to_string()
}

fn sample() -> Set {
    let colors = [([220, 130, 172], "Grass (corrupted)"), ([208, 124, 174], "Grass light 1"),
        ([227, 169, 185], "Grass light 3"), ([215, 154, 132], "Grass mid 1"), ([127, 121, 170], "Grass mid 2"),
        ([112, 108, 178], "Grass shadow 1"), ([93, 77, 165], "Grass shadow 2"),
        ([122, 99, 154], "Corrupted ground"), ([159, 125, 165], "Boulder dark"), ([81, 110, 139], "Dirt blue")];
    Set { name: SAMPLE.into(), textures: Vec::new(),
        colors: colors.iter().map(|&(rgb, name)| ColorEntry { name: name.into(), rgb, key: 0 }).collect() }
}

/// `set<TAB>name`, then `tex<TAB>id<TAB>key` and `col<TAB>name<TAB>r g b<TAB>key` lines of that set.
fn parse(text: &str) -> Vec<Set> {
    let mut sets: Vec<Set> = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.as_slice() {
            ["set", name] => sets.push(Set { name: (*name).into(), ..Default::default() }),
            ["tex", id, key] => {
                if let (Some(set), Ok(id), Ok(key)) = (sets.last_mut(), id.parse(), key.parse::<u8>()) {
                    set.textures.push(TextureEntry { id, key: key.min(9) });
                }
            }
            ["col", name, rgb, key] => {
                let v: Vec<u8> = rgb.split_whitespace().filter_map(|w| w.parse().ok()).collect();
                if let (Some(set), [r, g, b], Ok(key)) = (sets.last_mut(), v.as_slice(), key.parse::<u8>()) {
                    set.colors.push(ColorEntry { name: (*name).into(), rgb: [*r, *g, *b], key: key.min(9) });
                }
            }
            _ => {}
        }
    }
    if sets.is_empty() {
        sets.push(Set { name: "Favourites".into(), ..Default::default() });
        sets.push(sample());
    }
    sets
}

fn text(sets: &[Set]) -> String {
    let mut out = String::new();
    for set in sets {
        out += &format!("set\t{}\n", set.name);
        for t in &set.textures { out += &format!("tex\t{}\t{}\n", t.id, t.key); }
        for c in &set.colors { out += &format!("col\t{}\t{} {} {}\t{}\n", c.name, c.rgb[0], c.rgb[1], c.rgb[2], c.key); }
    }
    out
}

/// A key belongs to one entry of a set: giving it away takes it from the other.
fn free_key(keys: impl Iterator<Item = u8>, key: u8) -> Vec<u8> {
    keys.map(|k| if key != 0 && k == key { 0 } else { k }).collect()
}

impl Palettes {
    fn sets_mut(&mut self) -> &mut Vec<Set> {
        if self.sets.is_none() {
            let mut sets = parse(&file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default());
            self.supplied = crate::parts::files("Palettes", "txt").iter().filter_map(|p| std::fs::read_to_string(p).ok()).flat_map(|t| parse(&t))
                .filter(|s| !sets.iter().any(|own| own.name.eq_ignore_ascii_case(&s.name))).collect();
            sets.extend(self.supplied.iter().cloned());
            self.sets = Some(sets);
        }
        self.sets.as_mut().unwrap()
    }

    pub fn current_set(&mut self) -> &mut Set {
        let at = self.current.min(self.sets_mut().len() - 1);
        self.current = at;
        &mut self.sets_mut()[at]
    }

    fn save(&mut self) {
        self.message = match (|| -> Result<(), String> {
            let file = file().ok_or("No settings folder")?;
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let own: Vec<Set> = self.sets_mut().clone().into_iter().filter(|s| !self.supplied.contains(s)).collect();
            std::fs::write(file, text(&own)).map_err(|e| e.to_string())
        })() {
            Ok(()) => String::new(),
            Err(e) => format!("Palette not saved: {e}"),
        };
    }

    pub fn add_set(&mut self, name: &str) -> bool {
        let name = clean(name);
        if name.is_empty() || self.sets_mut().iter().any(|s| s.name.eq_ignore_ascii_case(&name)) { return false; }
        self.sets_mut().push(Set { name, ..Default::default() });
        self.current = self.sets_mut().len() - 1;
        self.save();
        true
    }

    /// The last set stays.
    pub fn delete_current(&mut self) {
        let at = self.current;
        if self.sets_mut().len() > 1 && at < self.sets_mut().len() {
            self.sets_mut().remove(at);
            self.current = 0;
            self.save();
        }
    }

    pub fn add_texture(&mut self, id: u32) {
        let set = self.current_set();
        if !set.textures.iter().any(|t| t.id == id) { set.textures.push(TextureEntry { id, key: 0 }); }
        self.save();
    }

    pub fn remove_texture(&mut self, id: u32) {
        self.current_set().textures.retain(|t| t.id != id);
        self.save();
    }

    pub fn set_texture_key(&mut self, id: u32, key: u8) {
        let set = self.current_set();
        let keys = free_key(set.textures.iter().map(|t| t.key), key);
        for (t, k) in set.textures.iter_mut().zip(keys) { t.key = if t.id == id { key } else { k }; }
        self.save();
    }

    pub fn add_color(&mut self, name: &str, rgb: [u8; 3]) {
        let name = clean(name);
        let name = if name.is_empty() { format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]) } else { name };
        self.current_set().colors.push(ColorEntry { name, rgb, key: 0 });
        self.save();
    }

    pub fn remove_color(&mut self, at: usize) {
        let set = self.current_set();
        if at < set.colors.len() { set.colors.remove(at); }
        self.save();
    }

    pub fn set_color_key(&mut self, at: usize, key: u8) {
        let set = self.current_set();
        let keys = free_key(set.colors.iter().map(|c| c.key), key);
        for (i, (c, k)) in set.colors.iter_mut().zip(keys).enumerate() { c.key = if i == at { key } else { k }; }
        self.save();
    }

    pub fn texture_for_key(&mut self, key: u8) -> Option<u32> {
        self.current_set().textures.iter().find(|t| t.key == key && key != 0).map(|t| t.id)
    }

    pub fn color_for_key(&mut self, key: u8) -> Option<[u8; 3]> {
        self.current_set().colors.iter().find(|c| c.key == key && key != 0).map(|c| c.rgb)
    }

    /// The set choice with new and delete.
    pub fn set_picker(&mut self, ui: &mut egui::Ui) {
        let names: Vec<String> = self.sets_mut().iter().map(|s| s.name.clone()).collect();
        let at = self.current.min(names.len() - 1);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("palette-set").selected_text(&names[at]).show_ui(ui, |ui| {
                for (i, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut self.current, i, name);
                }
            });
            if ui.small_button("Delete set").clicked() { self.delete_current(); }
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.new_set).hint_text("New set, e.g. zone name").desired_width(120.0));
            if ui.small_button("Create").clicked() {
                let name = std::mem::take(&mut self.new_set);
                if !self.add_set(&name) { self.new_set = name; }
            }
        });
    }
}

/// The key of an entry as a small chooser.
pub fn key_chooser(ui: &mut egui::Ui, id: egui::Id, key: u8) -> Option<u8> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(id).width(46.0)
        .selected_text(if key == 0 { "-".to_string() } else { format!("Alt+{key}") })
        .show_ui(ui, |ui| {
            for k in 0..=9u8 {
                if ui.selectable_label(key == k, if k == 0 { "none".to_string() } else { format!("Alt+{k}") }).clicked() {
                    picked = Some(k);
                }
            }
        });
    picked
}

/// Alt + 1..9 of this frame, if any.
pub fn pressed_key(ui: &egui::Ui) -> Option<u8> {
    if ui.ctx().egui_wants_keyboard_input() { return None; }
    use egui::Key::*;
    ui.input(|i| i.modifiers.alt.then(|| [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9]
        .iter().position(|&k| i.key_pressed(k)).map(|p| p as u8 + 1)).flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palettes_survive_the_text_file() {
        let mut sets = parse("");
        assert_eq!(sets.len(), 2);
        sets[0].textures.push(TextureEntry { id: 808, key: 3 });
        sets[0].colors.push(ColorEntry { name: "Moss".into(), rgb: [1, 2, 3], key: 1 });
        assert_eq!(parse(&text(&sets)), sets);
    }

    #[test]
    fn a_key_belongs_to_one_entry() {
        let mut p = Palettes::default();
        p.sets = Some(vec![Set { name: "A".into(), ..Default::default() }]);
        p.current_set().textures = vec![TextureEntry { id: 1, key: 2 }, TextureEntry { id: 2, key: 0 }];
        // Keep the test off the real settings file.
        let sets = p.sets_mut();
        let keys = free_key(sets[0].textures.iter().map(|t| t.key), 2);
        assert_eq!(keys, vec![0, 0]);
        sets[0].textures[1].key = 2;
        sets[0].textures[0].key = keys[0];
        assert_eq!(p.texture_for_key(2), Some(2));
        assert_eq!(p.texture_for_key(0), None);
    }
}
