//! Places in the world (`WorldLocation2.tbl`): the points quests, events and
//! lore refer to. They are set and moved here and written to the game folder
//! at once; every write can be undone.
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use bevy::prelude::{Dir3, Quat, Ray3d, Vec2, Vec3, EulerRot};
use bevy_egui::egui;
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::table_write::{append_row, set_row};
use wildstar_formats::tbl::{Table, Value};

use crate::prop_edit::{Gizmo, Mode, Mouse, Pose, View};

pub const TABLE: &str = "WorldLocation2.tbl";
/// Every step keeps the whole table file.
const UNDO: usize = 16;
const COLUMNS: [&str; 12] = ["radius", "maxVerticalDistance", "position0", "position1", "position2",
    "facing0", "facing1", "facing2", "facing3", "worldId", "worldZoneId", "phases"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub world: u32,
    pub zone: u32,
    pub at: [f32; 3],
    pub facing: [f32; 4],
    pub radius: f32,
}

impl Place {
    fn rotation(&self) -> Quat {
        let q = Quat::from_array(self.facing);
        if q.length_squared() < 1e-6 { Quat::IDENTITY } else { q.normalize() }
    }
}

/// A content entry that was given another place.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Link {
    pub table: &'static str,
    pub row: u32,
    pub before: u32,
    pub after: u32,
}

struct Step {
    file: PathBuf,
    /// `None`: the game folder had no copy of the table.
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    link: Option<Link>,
}

#[derive(Clone, Copy, PartialEq)]
enum Armed { New, Move }

/// What the panel needs to know about the zone and map it works on.
pub struct Scope<'a> {
    pub zone: u32,
    pub family: &'a BTreeSet<u32>,
    /// The worlds that use the open map.
    pub worlds: &'a [u32],
}

#[derive(Default)]
pub struct Places {
    places: HashMap<u32, Place>,
    shipped: HashMap<u32, Place>,
    loaded: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    pub pushes: u64,
    /// Clicks in the view belong to the places.
    pub active: bool,
    pub selected: Option<u32>,
    /// The selected place while it is being changed.
    draft: Option<Place>,
    armed: Option<Armed>,
    turning: bool,
    gizmo: Gizmo,
    new_radius: f32,
    listed: Vec<u32>,
    listed_for: (u32, Vec<u32>, u64),
    pub message: String,
}

fn read(table: &Table) -> HashMap<u32, Place> {
    let at = |name: &str| table.column(name);
    let columns = COLUMNS.map(at);
    let Some(id) = table.column("ID") else { return HashMap::new() };
    table.rows.iter().filter_map(|row| {
        let float = |i: usize| columns[i].and_then(|c| row[c].as_float()).unwrap_or(0.0);
        let whole = |i: usize| columns[i].and_then(|c| row[c].as_id()).unwrap_or(0);
        Some((row.get(id).and_then(Value::as_id)?, Place {
            radius: float(0),
            at: [float(2), float(3), float(4)],
            facing: [float(5), float(6), float(7), float(8)],
            world: whole(9),
            zone: whole(10),
        }))
    }).collect()
}

/// The fields of a row as the table stores them.
fn fields(table: &Table, place: &Place, new: bool) -> Result<Vec<(usize, u32)>, String> {
    let values = [place.radius.to_bits(), 0f32.to_bits(), place.at[0].to_bits(), place.at[1].to_bits(),
        place.at[2].to_bits(), place.facing[0].to_bits(), place.facing[1].to_bits(), place.facing[2].to_bits(),
        place.facing[3].to_bits(), place.world, place.zone, 1];
    // Height limit and phases of an existing row stay as they are.
    COLUMNS.iter().zip(values).filter(|(name, _)| new || !matches!(**name, "maxVerticalDistance" | "phases"))
        .map(|(name, value)| Ok((table.column(name).ok_or_else(|| format!("{TABLE}: no column {name}"))?, value)))
        .collect()
}

impl Places {
    pub fn load(&mut self, index: &AssetIndex, game: Option<&Path>) -> Result<(), String> {
        let shipped = crate::zone_content::read_table(index, None, TABLE)?;
        self.shipped = read(&shipped);
        self.places = match game.map(|g| g.join("DB").join(TABLE)).filter(|p| p.is_file()) {
            Some(own) => read(&Table::read_file(&own)?),
            None => self.shipped.clone(),
        };
        self.loaded = true;
        self.listed_for = Default::default();
        self.draft = self.selected.and_then(|id| self.places.get(&id).copied());
        Ok(())
    }

    pub fn get(&self, id: u32) -> Option<&Place> {
        self.places.get(&id)
    }

    pub fn select(&mut self, id: Option<u32>) {
        self.selected = id.filter(|id| self.places.contains_key(id));
        self.draft = self.selected.and_then(|id| self.places.get(&id).copied());
        self.armed = None;
    }

    /// Change a table of the game folder, as one undo step.
    fn write(&mut self, index: &AssetIndex, game: Option<&Path>, name: &str, link: Option<Link>,
        change: impl FnOnce(&[u8], &Table) -> Result<Vec<u8>, String>) -> Result<(), String> {
        let game = game.ok_or("No game folder (Game Folder button).")?;
        let virtual_name = format!("DB/{name}");
        let file = game.join(&virtual_name);
        let before = if file.is_file() {
            Some(std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?)
        } else {
            None
        };
        let bytes = match &before {
            Some(bytes) => bytes.clone(),
            None => crate::zone_sky::current(index, game, &virtual_name, &virtual_name)?,
        };
        let after = change(&bytes, &Table::from_bytes(&bytes)?)?;
        crate::zone_sky::save(&file, &after)?;
        self.undo.push(Step { file, before, after, link });
        if self.undo.len() > UNDO { self.undo.remove(0); }
        self.redo.clear();
        self.pushes += 1;
        Ok(())
    }

    /// Write the changes of the selected place, if there are any.
    pub fn commit(&mut self, index: &AssetIndex, game: Option<&Path>) -> bool {
        let (Some(id), Some(draft)) = (self.selected, self.draft) else { return false };
        if self.places.get(&id) == Some(&draft) { return false; }
        let result = self.write(index, game, TABLE, None,
            |bytes, table| set_row(bytes, id, &fields(table, &draft, false)?));
        match result {
            Ok(()) => {
                self.places.insert(id, draft);
                self.message = format!("Place {id} written. Play takes it to game and server.");
                true
            }
            Err(error) => {
                self.draft = self.places.get(&id).copied();
                self.message = error;
                false
            }
        }
    }

    pub fn create(&mut self, index: &AssetIndex, game: Option<&Path>, place: Place) -> Result<u32, String> {
        let template = *self.places.keys().min().ok_or("The place table is empty.")?;
        let mut new = 0;
        self.write(index, game, TABLE, None, |bytes, table| {
            let (out, id) = append_row(bytes, template, &fields(table, &place, true)?)?;
            new = id;
            Ok(out)
        })?;
        self.places.insert(new, place);
        Ok(new)
    }

    /// Point the entry `link.row` of another table at the place `link.after`.
    pub fn link(&mut self, index: &AssetIndex, game: Option<&Path>, column: &str, link: Link)
        -> Result<(), String> {
        self.write(index, game, link.table, Some(link), |bytes, table| {
            let column = table.column(column).ok_or_else(|| format!("{}: no column {column}", link.table))?;
            set_row(bytes, link.row, &[(column, link.after)])
        })
    }

    /// Undo or redo one write. The link is the one now in force.
    pub fn step(&mut self, redo: bool) -> Option<Option<Link>> {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let step = from.pop()?;
        let written = match if redo { Some(&step.after) } else { step.before.as_ref() } {
            Some(bytes) => crate::zone_sky::save(&step.file, bytes),
            None => std::fs::remove_file(&step.file).map_err(|e| e.to_string()),
        };
        if let Err(error) = written {
            self.message = error;
            from.push(step);
            return None;
        }
        if step.file.file_name().is_some_and(|n| n == TABLE) {
            self.places = match Table::read_file(&step.file) {
                Ok(table) => read(&table),
                Err(_) => self.shipped.clone(),
            };
        }
        let link = step.link.map(|l| if redo { l } else { Link { before: l.after, after: l.before, ..l } });
        to.push(step);
        self.listed_for = Default::default();
        self.select(self.selected);
        Some(link)
    }

    fn list(&mut self, scope: &Scope) {
        let wanted = (scope.zone, scope.worlds.to_vec(), self.pushes);
        if self.listed_for == wanted { return; }
        self.listed = self.places.iter()
            .filter(|(_, p)| scope.worlds.contains(&p.world) && scope.family.contains(&p.zone))
            .map(|(&id, _)| id).collect();
        self.listed.sort_unstable();
        self.listed_for = wanted;
    }

    /// The world a new place belongs to: the one with most places here.
    fn world(&self, scope: &Scope) -> Option<u32> {
        let mut count: HashMap<u32, usize> = HashMap::new();
        for id in &self.listed {
            if let Some(place) = self.places.get(id) { *count.entry(place.world).or_default() += 1; }
        }
        count.into_iter().max_by_key(|&(world, n)| (n, u32::MAX - world)).map(|c| c.0)
            .or_else(|| scope.worlds.iter().copied().min())
    }

    /// The section in the zone tool. Returns where the camera should go.
    pub fn panel(&mut self, ui: &mut egui::Ui, scope: &Scope, label: &dyn Fn(u32) -> Option<String>,
        users: &dyn Fn(u32) -> Vec<String>) -> Option<Vec3> {
        if !self.loaded { return None; }
        if self.new_radius <= 0.0 { self.new_radius = 5.0; }
        if ui.checkbox(&mut self.active, "Work on places in the view")
            .on_hover_text("Clicks then set and pick places instead of selecting cells.").changed() {
            self.armed = None;
        }
        self.list(scope);
        let mut jump = None;
        if self.active {
            ui.horizontal(|ui| {
                if ui.selectable_label(self.armed == Some(Armed::New), "New place").clicked() {
                    self.armed = (self.armed != Some(Armed::New)).then_some(Armed::New);
                }
                ui.add(egui::DragValue::new(&mut self.new_radius).range(0.5..=500.0).suffix(" m").prefix("radius "));
            });
            if self.armed.is_some() {
                ui.colored_label(egui::Color32::DARK_GREEN, "Click on the ground (Esc cancels).");
            }
        }
        if let Some(id) = self.selected
            && let Some(mut draft) = self.draft {
            ui.group(|ui| {
                let shipped = self.shipped.get(&id).copied();
                ui.strong(match shipped {
                    None => format!("Place {id} (yours)"),
                    Some(s) if s != self.places[&id] => format!("Place {id} (changed)"),
                    Some(_) => format!("Place {id}"),
                });
                egui::Grid::new("place-values").num_columns(2).show(ui, |ui| {
                    for (i, name) in ["X", "Height", "Z"].into_iter().enumerate() {
                        ui.label(name);
                        ui.add(egui::DragValue::new(&mut draft.at[i]).speed(0.2).max_decimals(2));
                        ui.end_row();
                    }
                    ui.label("Facing");
                    let (yaw, pitch, roll) = draft.rotation().to_euler(EulerRot::YXZ);
                    let mut degrees = yaw.to_degrees();
                    if ui.add(egui::DragValue::new(&mut degrees).speed(1.0).max_decimals(1).suffix("\u{b0}")).changed() {
                        draft.facing = Quat::from_euler(EulerRot::YXZ, degrees.to_radians(), pitch, roll).to_array();
                    }
                    ui.end_row();
                    ui.label("Radius");
                    ui.add(egui::DragValue::new(&mut draft.radius).speed(0.2).range(0.0..=1000.0).suffix(" m"));
                    ui.end_row();
                });
                if self.active {
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut self.turning, false, "Arrows move");
                        ui.radio_value(&mut self.turning, true, "Rings turn");
                    });
                    if ui.selectable_label(self.armed == Some(Armed::Move), "Move to the next click").clicked() {
                        self.armed = (self.armed != Some(Armed::Move)).then_some(Armed::Move);
                    }
                }
                ui.horizontal(|ui| {
                    if ui.button("Go there").clicked() { jump = Some(Vec3::from_array(draft.at)); }
                    if let Some(shipped) = shipped.filter(|s| *s != draft)
                        && ui.button("Back to shipped").clicked() {
                        draft = shipped;
                    }
                });
                let used = users(id);
                if used.is_empty() {
                    ui.small("Nothing listed uses it yet. Right-click an entry above to put it here.");
                } else {
                    ui.small(format!("Used by {}: {}{}", used.len(), used.iter().take(5).cloned().collect::<Vec<_>>()
                        .join(", "), if used.len() > 5 { ", ..." } else { "" }));
                    if shipped.is_some() {
                        ui.small("Moving it moves all of them.");
                    }
                }
            });
            self.draft = Some(draft);
        }
        let heading = format!("Places of this zone on the map ({})", self.listed.len());
        let mut chosen = None;
        egui::CollapsingHeader::new(heading).id_salt("zone-places").show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("zone-places-list").max_height(200.0).auto_shrink([false, true])
                .show_rows(ui, ui.spacing().interact_size.y, self.listed.len(), |ui, rows| {
                    for &id in &self.listed[rows] {
                        let text = label(id).unwrap_or_else(|| "unused".into());
                        if ui.selectable_label(self.selected == Some(id), format!("#{id}  {text}")).clicked() {
                            chosen = Some(id);
                        }
                    }
                });
        });
        if let Some(id) = chosen {
            self.select(Some(id));
            jump = self.places.get(&id).map(|p| Vec3::from_array(p.at));
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        jump
    }

    /// One frame in the view: markers, clicks and the gizmo. Returns whether
    /// a table was written.
    #[allow(clippy::too_many_arguments)]
    pub fn view(&mut self, view: &View, mouse: &Mouse, painter: &egui::Painter, scope: &Scope,
        hit: &dyn Fn(Ray3d) -> Option<Vec3>, zone_at: &dyn Fn(Vec3) -> Option<u32>,
        label: &dyn Fn(u32) -> Option<String>, typing: bool, escape: bool,
        index: &AssetIndex, game: &dyn Fn() -> Option<PathBuf>) -> bool {
        if !self.loaded || !self.active { return false; }
        self.list(scope);
        if escape && !typing { self.armed = None; }
        let ground = |p: Vec2| hit(Ray3d::new(Vec3::new(p.x, 8000.0, p.y), Dir3::NEG_Y)).map(|h| h.y);
        let screen = |world: Vec3| {
            let p = view.camera.world_to_viewport(view.camera_transform, world).ok()? * view.scale;
            Some(egui::pos2(p.x, p.y))
        };
        let mut written = false;
        let mut on_gizmo = false;
        if let Some(mut draft) = self.draft.filter(|d| scope.worlds.contains(&d.world)) {
            let pose = Pose { position: Vec3::from_array(draft.at), rotation: draft.rotation(), scale: 1.0 };
            let mode = if self.turning { Mode::Rotate } else { Mode::Move };
            let (moved, active) = self.gizmo.frame(view, mouse, painter, pose, mode, self.armed.is_some(),
                true, &ground);
            on_gizmo = active;
            if let Some(moved) = moved {
                draft.at = moved.position.to_array();
                if moved.rotation.angle_between(pose.rotation) > 1e-4 {
                    draft.facing = moved.rotation.to_array();
                }
                self.draft = Some(draft);
            }
        }
        let click = mouse.pointer.filter(|_| mouse.pressed && mouse.over && !mouse.alt && !on_gizmo);
        if let Some(pointer) = click {
            let ground_hit = view.camera.viewport_to_world(view.camera_transform,
                Vec2::new(pointer.x, pointer.y) / view.scale).ok().and_then(hit);
            match self.armed {
                Some(Armed::Move) => {
                    if let (Some(at), Some(draft)) = (ground_hit, self.draft.as_mut()) {
                        draft.at = at.to_array();
                        self.armed = None;
                    }
                }
                Some(Armed::New) => {
                    if let (Some(at), Some(world)) = (ground_hit, self.world(scope)) {
                        let zone = zone_at(at).filter(|z| scope.family.contains(z)).unwrap_or(scope.zone);
                        let place = Place { world, zone, at: at.to_array(), facing: [0.0, 0.0, 0.0, 1.0],
                            radius: self.new_radius };
                        match self.create(index, game().as_deref(), place) {
                            Ok(id) => {
                                self.select(Some(id));
                                self.message = format!("Place {id} set.");
                                written = true;
                            }
                            Err(error) => self.message = error,
                        }
                        self.armed = None;
                    }
                }
                None => {
                    let nearest = self.listed.iter()
                        .filter_map(|&id| Some((screen(Vec3::from_array(self.places.get(&id)?.at))?
                            .distance(pointer), id)))
                        .filter(|p| p.0 < 12.0)
                        .min_by(|a, b| a.0.total_cmp(&b.0));
                    self.select(nearest.map(|p| p.1));
                }
            }
        }
        if !mouse.down && !typing && self.selected.is_some()
            && self.draft != self.selected.and_then(|id| self.places.get(&id).copied()) {
            written |= self.commit(index, game().as_deref());
        }
        self.draw(painter, view, scope, &ground, &screen, label);
        written
    }

    fn draw(&self, painter: &egui::Painter, view: &View, scope: &Scope, ground: &dyn Fn(Vec2) -> Option<f32>,
        screen: &dyn Fn(Vec3) -> Option<egui::Pos2>, label: &dyn Fn(u32) -> Option<String>) {
        let eye = view.camera_transform.translation();
        let color = egui::Color32::from_rgb(120, 220, 255);
        for &id in &self.listed {
            let Some(place) = self.places.get(&id).filter(|_| self.selected != Some(id)) else { continue };
            let at = Vec3::from_array(place.at);
            if eye.distance(at) > 1500.0 { continue; }
            let Some(p) = screen(at) else { continue };
            painter.add(egui::Shape::convex_polygon(vec![p + egui::vec2(0.0, -5.0), p + egui::vec2(5.0, 0.0),
                p + egui::vec2(0.0, 5.0), p + egui::vec2(-5.0, 0.0)], color,
                egui::Stroke::new(1.0, egui::Color32::BLACK)));
        }
        let Some((id, draft)) = self.selected.zip(self.draft).filter(|d| scope.worlds.contains(&d.1.world))
            else { return };
        let at = Vec3::from_array(draft.at);
        let ring: Vec<egui::Pos2> = (0..=48).filter_map(|i| {
            let angle = i as f32 / 48.0 * std::f32::consts::TAU;
            let flat = Vec2::new(at.x + angle.cos() * draft.radius, at.z + angle.sin() * draft.radius);
            screen(Vec3::new(flat.x, ground(flat).unwrap_or(at.y) + 0.2, flat.y))
        }).collect();
        painter.add(egui::Shape::line(ring, egui::Stroke::new(2.0, egui::Color32::YELLOW)));
        // The way it faces.
        if let (Some(a), Some(b)) = (screen(at), screen(at + draft.rotation() * Vec3::NEG_Z * 4.0)) {
            painter.line_segment([a, b], egui::Stroke::new(3.0, egui::Color32::YELLOW));
        }
        if let Some(p) = screen(at + Vec3::Y * 2.0) {
            let text = format!("#{id} {}", label(id).unwrap_or_default());
            painter.text(p + egui::vec2(1.0, 1.0), egui::Align2::CENTER_BOTTOM, &text,
                egui::FontId::proportional(12.0), egui::Color32::BLACK);
            painter.text(p, egui::Align2::CENTER_BOTTOM, &text,
                egui::FontId::proportional(12.0), egui::Color32::YELLOW);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test --release -p ParaWorldEditor real_places -- --ignored`, with `WildStar/`
    /// present: creates, moves and links places in a temporary folder and undoes it all.
    #[test]
    #[ignore]
    fn real_places_are_written_and_undone() {
        use wildstar_formats::assets::AssetRoots;
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let game = std::env::temp_dir().join(format!("paraworld-places-{}", std::process::id()));
        let mut places = Places::default();
        places.load(&index, Some(&game)).unwrap();
        let count = places.places.len();
        let new = Place { world: 990, zone: 1414, at: [-400.0, -900.0, -3300.0], facing: [0.0, 0.0, 0.0, 1.0],
            radius: 8.0 };
        let id = places.create(&index, Some(&game), new).unwrap();
        places.select(Some(id));
        places.draft.as_mut().unwrap().at[0] = -390.0;
        assert!(places.commit(&index, Some(&game)));
        // A datacube has a text column: its place changes all the same.
        let cube = crate::zone_content::read_table(&index, None, "Datacube.tbl").unwrap();
        let row = cube.rows[0][cube.column("ID").unwrap()].as_id().unwrap();
        let link = Link { table: "Datacube.tbl", row, before: 0, after: id };
        places.link(&index, Some(&game), "worldLocation2Id", link).unwrap();

        let mut again = Places::default();
        again.load(&index, Some(&game)).unwrap();
        assert_eq!(again.places.len(), count + 1);
        assert_eq!(again.get(id), Some(&Place { at: [-390.0, -900.0, -3300.0], ..new }));
        let written = Table::read_file(&game.join("DB/Datacube.tbl")).unwrap();
        let column = written.column("worldLocation2Id").unwrap();
        assert_eq!(written.rows.len(), cube.rows.len());
        for (new, old) in written.rows.iter().zip(&cube.rows) {
            for (i, (a, b)) in new.iter().zip(old).enumerate() {
                if i == column && new[0].as_id() == Some(row) { assert_eq!(a.as_id(), Some(id)); }
                else { assert_eq!(format!("{a:?}"), format!("{b:?}")); }
            }
        }

        assert_eq!(places.step(false), Some(Some(Link { before: id, after: 0, ..link })));
        assert!(!game.join("DB/Datacube.tbl").exists());
        assert_eq!(places.step(false), Some(None));
        assert_eq!(places.get(id), Some(&new));
        assert_eq!(places.step(false), Some(None));
        assert_eq!((places.get(id), places.places.len()), (None, count));
        assert!(!game.join("DB").join(TABLE).exists());
        assert_eq!(places.step(true), Some(None));
        assert_eq!(places.get(id), Some(&new));
        std::fs::remove_dir_all(game).unwrap();
    }
}
