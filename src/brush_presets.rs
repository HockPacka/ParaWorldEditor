//! The brush library: named brushes shown as a gallery of icons. A click takes
//! one, the right mouse button stores over it or removes it.
use std::path::PathBuf;

use bevy_egui::egui;

use crate::combine::{Combine, Shaping};
use crate::terrain_edit::StampShape;

pub const STAMPS: [StampShape; 8] = [StampShape::Dome, StampShape::Plateau, StampShape::Ridge,
    StampShape::Crater, StampShape::Mountain, StampShape::Cliff, StampShape::Range, StampShape::Image];

/// Terrain brushes carry their tool; paint brushes only how they apply.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Terrain, Paint }

/// Everything a click on a brush sets.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    /// Brush mode of the terrain tools; unused for paint.
    pub mode: usize,
    /// In units of 10 m.
    pub size: f32,
    pub power: f32,
    pub hardness: f32,
    pub falloff: f32,
    pub curve: usize,
    /// 0 round, 1 square.
    pub shape: usize,
    pub speckle: bool,
    /// Index into `STAMPS`.
    pub stamp: usize,
    pub shaping: Shaping,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { mode: 0, size: 2.0, power: 1.0, hardness: 0.3, falloff: 0.7, curve: 0, shape: 0,
            speckle: false, stamp: 0, shaping: Shaping::default() }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Brush {
    pub kind: Kind,
    pub name: String,
    pub settings: Settings,
}

fn defaults() -> Vec<Brush> {
    use Kind::*;
    let d = Settings::default();
    let brush = |kind, name: &str, settings| Brush { kind, name: name.to_string(), settings };
    vec![
        brush(Terrain, "Hill", Settings { size: 3.0, power: 1.0, hardness: 0.2, falloff: 1.0, ..d }),
        brush(Terrain, "Peak", Settings { size: 2.0, power: 1.6, hardness: 0.0, falloff: 0.4, curve: 3, ..d }),
        brush(Terrain, "Smooth", Settings { mode: 1, size: 2.0, power: 1.0, ..d }),
        brush(Terrain, "Plateau", Settings { mode: 2, size: 2.0, power: 1.5, hardness: 0.8, falloff: 0.4, ..d }),
        brush(Terrain, "Rough", Settings { mode: 3, size: 2.5, power: 0.6, ..d }),
        brush(Terrain, "Terrace", Settings { mode: 6, size: 3.0, hardness: 0.6, ..d }),
        brush(Terrain, "Erode", Settings { mode: 7, size: 2.5, ..d }),
        brush(Terrain, "Mountain", Settings { mode: 5, size: 8.0, stamp: 4, ..d }),
        // Added in library version 2: the basics.
        brush(Terrain, "Dig", Settings { size: 2.0, power: -1.2, hardness: 0.3, falloff: 0.8, ..d }),
        brush(Terrain, "Fine sculpt", Settings { size: 0.8, power: 0.7, hardness: 0.6, falloff: 0.5, ..d }),
        brush(Terrain, "Wide smooth", Settings { mode: 1, size: 8.0, power: 0.8, ..d }),
        brush(Terrain, "Road bed", Settings { mode: 2, size: 1.2, power: 1.5, hardness: 0.85, falloff: 0.25, ..d }),
        // Added in library version 3.
        brush(Terrain, "Strata", Settings { mode: 18, size: 4.0, power: 1.0, hardness: 0.4, ..d }),
        brush(Paint, "Soft edge", Settings { size: 1.0, hardness: 0.0, falloff: 1.0, ..d }),
        brush(Paint, "Medium edge", Settings { size: 1.0, hardness: 0.5, falloff: 0.6, ..d }),
        brush(Paint, "Hard edge", Settings { size: 1.0, hardness: 0.95, falloff: 0.1, ..d }),
        brush(Paint, "Detail", Settings { size: 0.2, hardness: 0.6, falloff: 0.5, ..d }),
        brush(Paint, "Road", Settings { size: 0.5, power: 1.6, hardness: 0.75, falloff: 0.3, ..d }),
        brush(Paint, "Speckle", Settings { size: 1.5, power: 0.6, speckle: true, ..d }),
        brush(Paint, "Blend", Settings { size: 4.0, power: 0.25, hardness: 0.0, falloff: 1.0, ..d }),
        brush(Paint, "Square", Settings { size: 1.0, hardness: 0.9, falloff: 0.1, shape: 1, ..d }),
        brush(Paint, "Pixel", Settings { size: 0.1, hardness: 1.0, falloff: 0.0, ..d }),
        brush(Paint, "Wide blend", Settings { size: 8.0, power: 0.15, hardness: 0.0, falloff: 1.0, ..d }),
    ]
}

fn line(b: &Brush) -> String {
    let (s, h) = (b.settings, b.settings.shaping);
    let numbers = [s.mode as f32, s.size, s.power, s.hardness, s.falloff, s.curve as f32, s.shape as f32,
        s.speckle as u8 as f32, s.stamp as f32, h.mode as u8 as f32, h.build_up as u8 as f32, h.height,
        h.softness, h.level.unwrap_or(-1e6), h.keep_detail, h.max_slope.unwrap_or(0.0),
        h.floor.unwrap_or(-1e6), h.ceiling.unwrap_or(1e6)];
    let numbers: Vec<String> = numbers.iter().map(f32::to_string).collect();
    format!("{}\t{}\t{}\n", if b.kind == Kind::Paint { "paint" } else { "terrain" }, b.name, numbers.join(" "))
}

fn parse_line(text: &str) -> Option<Brush> {
    let mut parts = text.split('\t');
    let kind = match parts.next()? { "terrain" => Kind::Terrain, "paint" => Kind::Paint, _ => return None };
    let name = parts.next()?.to_string();
    let v: Vec<f32> = parts.next()?.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    // Older lines end at the slope: no height limits.
    let limits = if v.len() == 18 { (v[16], v[17]) } else { (-1e6, 1e6) };
    let &[mode, size, power, hardness, falloff, curve, shape, speckle, stamp, join, build_up, height,
        softness, level, keep_detail, slope] = v.get(..16)? else { return None };
    let shaping = Shaping {
        mode: Combine::ALL.get(join as usize).map_or(Combine::Add, |m| m.0),
        build_up: build_up != 0.0, height, softness,
        // -1000 marks "no level", 0 "no limit".
        level: (level > -100_000.0).then_some(level), keep_detail,
        max_slope: (slope > 0.0).then_some(slope),
        floor: (limits.0 > -100_000.0).then_some(limits.0),
        ceiling: (limits.1 < 100_000.0).then_some(limits.1),
    };
    Some(Brush { kind, name, settings: Settings { mode: (mode as usize).min(19), size, power, hardness, falloff,
        curve: curve as usize, shape: (shape as usize).min(1), speckle: speckle != 0.0,
        stamp: (stamp as usize).min(STAMPS.len() - 1), shaping } })
}

/// The four numbered presets of earlier versions.
fn parse_old(text: &str) -> Vec<Brush> {
    text.lines().filter_map(|line| {
        let v: Vec<f32> = line.split_whitespace().filter_map(|w| w.parse().ok()).collect();
        let &[slot, size, power, hardness, falloff, curve, ref rest @ ..] = v.as_slice() else { return None };
        let shaping = match *rest {
            [mode, build_up, height, softness, level, keep_detail, slope] => Shaping {
                mode: Combine::ALL.get(mode as usize).map_or(Combine::Add, |m| m.0),
                build_up: build_up != 0.0, height, softness,
                level: (level > -100_000.0).then_some(level), keep_detail,
                max_slope: (slope > 0.0).then_some(slope), floor: None, ceiling: None,
            },
            _ => Shaping::default(),
        };
        Some(Brush { kind: Kind::Terrain, name: format!("Preset {}", slot as usize + 1),
            settings: Settings { size, power, hardness, falloff, curve: curve as usize, shaping,
                ..Default::default() } })
    }).collect()
}

#[derive(Default)]
pub struct Library {
    brushes: Option<Vec<Brush>>,
    /// Name typed for the next brush.
    draft: String,
}

fn folder() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("ParaWorldEditor"))
}

/// Version 2 brought a few basic brushes (see `NEW_IN_2`), version 3 Strata.
const LIBRARY_VERSION: u32 = 3;
const NEW_IN_2: &[&str] = &["Dig", "Fine sculpt", "Wide smooth", "Road bed", "Pixel", "Wide blend"];

/// A library saved by an earlier version gets the new brushes once; brushes
/// removed later stay removed.
fn add_new_defaults(brushes: &mut Vec<Brush>, saved_version: u32) {
    if saved_version >= LIBRARY_VERSION { return; }
    for brush in defaults() {
        let new = saved_version < 2 && NEW_IN_2.contains(&brush.name.as_str()) || brush.settings.mode == 18;
        if new && !brushes.iter().any(|b| b.name == brush.name && b.kind == brush.kind) {
            brushes.push(brush);
        }
    }
}

fn load() -> Vec<Brush> {
    let read = |name: &str| folder().and_then(|f| std::fs::read_to_string(f.join(name)).ok());
    match read("brush_library.txt") {
        Some(text) => {
            let mut all: Vec<Brush> = text.lines().filter_map(parse_line).collect();
            let version = read("brush_library_version.txt").and_then(|t| t.trim().parse().ok()).unwrap_or(1);
            if version < LIBRARY_VERSION {
                add_new_defaults(&mut all, version);
                let _ = save(&all);
            }
            all
        }
        None => {
            let mut all = defaults();
            all.extend(read("brushes.txt").map(|t| parse_old(&t)).unwrap_or_default());
            all
        }
    }
}

fn save(brushes: &[Brush]) -> Result<(), String> {
    let folder = folder().ok_or("No settings folder")?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    std::fs::write(folder.join("brush_library_version.txt"), LIBRARY_VERSION.to_string())
        .map_err(|e| e.to_string())?;
    std::fs::write(folder.join("brush_library.txt"), brushes.iter().map(line).collect::<String>())
        .map_err(|e| e.to_string())
}

/// A small picture of what the brush does.
fn icon(painter: &egui::Painter, centre: egui::Pos2, brush: &Brush, color: egui::Color32) {
    use egui::{pos2, Shape, Stroke};
    let s = brush.settings;
    let r = 12.0;
    let at = |x: f32, y: f32| pos2(centre.x + x * r, centre.y + y * r);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(points.iter().map(|&(x, y)| at(x, y)).collect(), Stroke::new(2.0, color)));
    };
    if brush.kind == Kind::Terrain {
        match s.mode {
            // Smoothing and noise: waves, gentle or jagged.
            1 | 11 => for y in [-0.35, 0.35] {
                line(&[(-1.0, y), (-0.5, y - 0.3), (0.0, y), (0.5, y + 0.3), (1.0, y)]);
            },
            3 | 7 | 9 => for y in [-0.35, 0.35] {
                line(&[(-1.0, y), (-0.6, y - 0.4), (-0.3, y + 0.2), (0.1, y - 0.3), (0.5, y + 0.3), (1.0, y - 0.1)]);
            },
            2 => line(&[(-1.0, 0.6), (-0.55, -0.4), (0.55, -0.4), (1.0, 0.6)]),
            18 => for y in [-0.6, 0.0, 0.6] {
                line(&[(-1.0, y + 0.1), (-0.3, y + 0.1), (0.0, y - 0.15), (1.0, y - 0.15)]);
            },
            6 => line(&[(-1.0, 0.7), (-0.6, 0.7), (-0.6, 0.2), (-0.1, 0.2), (-0.1, -0.3), (0.4, -0.3), (0.4, -0.7),
                (1.0, -0.7)]),
            5 => match s.stamp {
                0 => line(&[(-1.0, 0.6), (-0.6, -0.1), (0.0, -0.6), (0.6, -0.1), (1.0, 0.6)]),
                1 => line(&[(-1.0, 0.6), (-0.5, -0.4), (0.5, -0.4), (1.0, 0.6)]),
                2 => line(&[(-1.0, 0.6), (0.0, -0.8), (1.0, 0.6)]),
                3 => line(&[(-1.0, 0.2), (-0.6, -0.4), (-0.3, 0.5), (0.3, 0.5), (0.6, -0.4), (1.0, 0.2)]),
                5 => line(&[(-1.0, 0.5), (-0.1, 0.5), (-0.1, -0.5), (1.0, -0.5)]),
                6 => line(&[(-1.0, 0.6), (-0.7, -0.3), (-0.4, 0.1), (0.0, -0.7), (0.4, 0.0), (0.7, -0.4), (1.0, 0.6)]),
                _ => line(&[(-1.0, 0.6), (-0.4, -0.3), (-0.15, 0.05), (0.2, -0.8), (1.0, 0.6)]),
            },
            0 if s.power < 0.0 => line(&[(-1.0, -0.5), (-0.5, 0.2), (0.0, 0.7), (0.5, 0.2), (1.0, -0.5)]),
            0 if s.falloff < 0.5 && s.hardness < 0.2 => line(&[(-1.0, 0.6), (-0.25, 0.3), (0.0, -0.8), (0.25, 0.3),
                (1.0, 0.6)]),
            0 => line(&[(-1.0, 0.6), (-0.6, 0.4), (-0.3, -0.2), (0.0, -0.4), (0.3, -0.2), (0.6, 0.4), (1.0, 0.6)]),
            _ => dot(painter, centre, r, s, color),
        }
    } else {
        dot(painter, centre, r, s, color);
    }
}

/// A dab as it lands: a solid core and a soft rim, square or speckled.
fn dot(painter: &egui::Painter, centre: egui::Pos2, r: f32, s: Settings, color: egui::Color32) {
    if s.speckle {
        for i in 0..22 {
            let angle = i as f32 * 2.4;
            let reach = r * (i as f32 / 22.0).sqrt();
            painter.circle_filled(centre + egui::vec2(angle.cos(), angle.sin()) * reach, 1.4, color);
        }
        return;
    }
    let rings = 6;
    for i in 0..rings {
        let share = 1.0 - i as f32 / rings as f32;
        let size = r * (s.hardness + (1.0 - s.hardness) * share).clamp(0.25, 1.0);
        let shade = color.gamma_multiply(if s.hardness > 0.9 { 1.0 } else { 0.28 });
        if s.shape == 1 {
            painter.rect_filled(egui::Rect::from_center_size(centre, egui::Vec2::splat(size * 1.8)), 0.0, shade);
        } else {
            painter.circle_filled(centre, size, shade);
        }
    }
}

impl Library {
    fn brushes(&mut self) -> &mut Vec<Brush> {
        self.brushes.get_or_insert_with(load)
    }

    /// Draws the brushes of `kind`. Returns the settings to take over and
    /// writes what happened into `status`.
    pub fn gallery(&mut self, ui: &mut egui::Ui, kind: Kind, current: Settings, status: &mut String)
        -> Option<Settings> {
        self.brushes();
        let mut taken = None;
        let mut change: Option<(usize, bool)> = None;
        let brushes = self.brushes.as_ref().map_or(&[][..], Vec::as_slice);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                for (i, brush) in brushes.iter().enumerate().filter(|(_, b)| b.kind == kind) {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(60.0, 48.0), egui::Sense::click());
                    let mut wanted = current;
                    if kind == Kind::Paint { wanted.mode = brush.settings.mode; wanted.shaping = brush.settings.shaping; }
                    if kind == Kind::Paint || brush.settings.mode != 5 { wanted.stamp = brush.settings.stamp; }
                    let chosen = wanted == brush.settings;
                    let visuals = ui.visuals();
                    if chosen || response.hovered() {
                        ui.painter().rect_filled(rect, 4.0, if chosen { visuals.selection.bg_fill }
                            else { visuals.widgets.hovered.weak_bg_fill });
                    }
                    let color = visuals.text_color();
                    icon(ui.painter(), rect.center_top() + egui::vec2(0.0, 17.0), brush, color);
                    let name: String = brush.name.chars().take(12).collect();
                    ui.painter().text(rect.center_bottom() - egui::vec2(0.0, 2.0), egui::Align2::CENTER_BOTTOM,
                        name, egui::FontId::proportional(10.0), color);
                    if response.clicked() { taken = Some(brush.settings); }
                    response.on_hover_text(format!("{}\n{:.0} m, strength {:.2}\nRight-click to change",
                        brush.name, brush.settings.size * 10.0, brush.settings.power))
                        .context_menu(|ui| {
                            if ui.button("Store current brush here").clicked() { change = Some((i, false)); ui.close(); }
                            if ui.button("Remove").clicked() { change = Some((i, true)); ui.close(); }
                        });
                }
            });
        });
        let mut add = false;
        egui::CollapsingHeader::new("Save this brush").id_salt("paraworld-save-brush").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.draft).hint_text("Name").desired_width(140.0));
                add = ui.button("Save brush").on_hover_text("Keeps the current brush under this name").clicked();
            });
        });
        if add || change.is_some() {
            let draft = self.draft.replace(['\t', '\n', '\r'], " ").trim().to_string();
            let brushes = self.brushes();
            match change {
                Some((i, true)) => { *status = format!("Brush '{}' removed", brushes.remove(i).name); }
                Some((i, false)) => {
                    brushes[i].settings = current;
                    *status = format!("Brush '{}' updated", brushes[i].name);
                }
                None => {
                    let name = if draft.is_empty() { format!("Brush {}", brushes.len() + 1) } else { draft };
                    *status = format!("Brush '{name}' saved");
                    brushes.push(Brush { kind, name, settings: current });
                    self.draft.clear();
                }
            }
            if let Err(error) = save(self.brushes()) {
                *status = format!("Brushes not saved: {error}");
            }
        }
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brushes_survive_the_text_file() {
        let mut brush = Brush { kind: Kind::Paint, name: "My road".into(), settings: Settings {
            power: -0.5, speckle: true, shape: 1, stamp: 6,
            shaping: Shaping { mode: Combine::MergeDown, level: Some(-970.5), max_slope: None, ..Default::default() },
            ..Default::default() } };
        assert_eq!(parse_line(line(&brush).trim_end()), Some(brush.clone()));
        brush.kind = Kind::Terrain;
        assert_eq!(parse_line(line(&brush).trim_end()), Some(brush));
        assert!(defaults().iter().all(|b| parse_line(line(b).trim_end()).as_ref() == Some(b)));
    }

    #[test]
    fn old_presets_move_into_the_library() {
        let old = parse_old("2 12 -0.5 0.2 1 3\n");
        assert_eq!((old[0].name.as_str(), old[0].settings.size, old[0].settings.curve), ("Preset 3", 12.0, 3));
    }
}
