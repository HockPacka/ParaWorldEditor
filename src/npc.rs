//! NPCs in the zone view: spawned around the camera from `npc_data`, with names,
//! walking paths and the NPC tool, which places them through `npc_write`.
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

use bevy::prelude::*;
use bevy_egui::egui;

use crate::npc_data::{Kind, Npc, NpcData, kind_name};
use crate::npc_write;
use crate::prop_edit::{self, Gizmo, Mode, Mouse, Pose, PropEdit, View};

/// Most entities shown at once, the nearest first.
const SHOWN: usize = 400;
/// The camera has to move this far before the shown set is chosen again.
const STEP: f32 = 32.0;
const NAME_DISTANCE: f32 = 150.0;
const NAMES: usize = 60;
const PICK: f32 = 18.0;

/// Marks the entity of an NPC, so the prop editor leaves it alone.
#[derive(Component)]
pub struct NpcModel;

/// What a click on the ground does.
#[derive(Clone, Copy, PartialEq, Default)]
enum Click {
    #[default]
    Select,
    Place,
}

/// The creature being placed and the edit fields of the selected one.
#[derive(Default)]
struct Editor {
    click: Click,
    search: String,
    /// Creatures matching `searched`, as indices into the catalog.
    found: Vec<usize>,
    searched: Option<String>,
    kind: Option<u32>,
    level: u32,
    yaw: f32,
    /// Entity the three fields below belong to.
    of: Option<u32>,
    edit_level: u32,
    edit_health: u32,
    delete_asked: bool,
    message: String,
    opened: bool,
}

#[derive(Resource)]
pub struct NpcLayer {
    editor: Editor,
    gizmo: Gizmo,
    /// The creature as the database still has it, while it is being moved.
    pending: Option<Npc>,
    pub visible: bool,
    pub selected: Option<u32>,
    pub radius: f32,
    filter: String,
    world: Option<u32>,
    data: NpcData,
    /// Map the data belongs to (or is being read for).
    map: Option<String>,
    loading: Option<Mutex<Receiver<Result<NpcData, String>>>>,
    error: Option<String>,
    spawned: HashMap<u32, Entity>,
    /// Camera position of the last choice; `None` asks for a new one.
    chosen_at: Option<Vec3>,
    focus: Option<[f32; 3]>,
    camera: Vec3,
}

impl Default for NpcLayer {
    fn default() -> Self {
        Self {
            editor: Editor { level: 10, ..Editor::default() },
            gizmo: Gizmo::default(), pending: None,
            // PARAWORLD_NPCS=1 shows them from the start, for measurements.
            visible: std::env::var_os("PARAWORLD_NPCS").is_some(), selected: None, radius: 300.0, filter: String::new(), world: None,
            data: NpcData::default(), map: None, loading: None, error: None,
            spawned: HashMap::new(), chosen_at: None, focus: None, camera: Vec3::ZERO,
        }
    }
}

fn marker_color(kind: u32) -> egui::Color32 {
    match kind {
        0 => egui::Color32::from_rgb(90, 220, 110),
        10 => egui::Color32::from_rgb(120, 180, 255),
        5 | 8 => egui::Color32::from_rgb(255, 190, 70),
        _ => egui::Color32::from_rgb(220, 220, 220),
    }
}

impl NpcLayer {
    fn shown_world(&self) -> Option<u32> {
        self.world.or_else(|| self.data.worlds.first().map(|w| w.0))
            .or_else(|| self.data.map_worlds.first().copied())
    }

    fn in_world(&self) -> impl Iterator<Item = &Npc> {
        let world = self.shown_world();
        self.data.npcs.iter().filter(move |n| Some(n.world) == world)
    }

    fn selection(&self) -> Option<&Npc> {
        self.data.npcs.iter().find(|n| Some(n.id) == self.selected)
    }

    /// Where the panel asked the camera to go.
    pub fn take_focus(&mut self) -> Option<Vec3> {
        self.focus.take().map(Vec3::from_array)
    }

    /// Whether the next click in the view is a position, not a selection.
    pub fn wants_ground(&self) -> bool {
        self.visible && self.editor.click == Click::Place
    }

    /// Place a creature at `at`; `area` is the zone of that cell.
    pub fn ground_click(&mut self, at: Vec3, area: u32) {
        if self.editor.click == Click::Place {
            self.place(at, area);
        }
    }

    /// The gizmo and the manipulator bar of the selected creature. Returns
    /// whether the pointer is on the gizmo.
    pub fn manipulate(&mut self, ctx: &egui::Context, view_rect: egui::Rect, painter: &egui::Painter,
        view: &View, mouse: &Mouse, tools: &mut PropEdit, typing: bool,
        ground: &dyn Fn(Vec2) -> Option<f32>, area_at: &dyn Fn(Vec3) -> u32,
        commands: &mut Commands) -> bool {
        let mut used = false;
        let selected = self.selection().filter(|_| self.editor.click == Click::Select).cloned();
        if let Some(npc) = selected {
            if self.pending.as_ref().is_some_and(|p| p.id != npc.id) {
                self.store(area_at);
            }
            let [yaw, pitch, roll] = npc.rotation;
            let shown = Pose { position: Vec3::from_array(npc.position),
                rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll), scale: npc.scale };
            let mut pose = shown;
            let typed = prop_edit::manipulator(ctx, view_rect, tools, &mut pose, false);
            // The size belongs to the creature, so there is nothing to scale.
            let mode = if tools.mode == Mode::Scale { Mode::Move } else { tools.mode };
            let (dragged, on_handle) = self.gizmo.frame(view, mouse, painter, pose, mode,
                tools.locked, tools.stick_to_ground, ground);
            used = on_handle;
            if let Some(dragged) = dragged {
                pose = dragged;
            }
            if (typed || dragged.is_some()) && pose != shown {
                if self.pending.is_none() {
                    self.pending = Some(npc.clone());
                }
                let (yaw, pitch, roll) = pose.rotation.to_euler(EulerRot::YXZ);
                if let Some(live) = self.data.npcs.iter_mut().find(|n| n.id == npc.id) {
                    live.position = pose.position.to_array();
                    live.rotation = [yaw, pitch, roll];
                }
                self.follow(npc.id, commands);
            }
        }
        // Written once, when the mouse and the keyboard let go.
        if !mouse.down && !typing && !self.gizmo.dragging() {
            self.store(area_at);
        }
        used
    }

    fn store(&mut self, area_at: &dyn Fn(Vec3) -> u32) {
        let Some(before) = self.pending.take() else { return };
        let Some(npc) = self.data.npcs.iter_mut().find(|n| n.id == before.id) else { return };
        let area = area_at(Vec3::from_array(npc.position));
        match npc_write::set_position(npc.id, area, npc.position, npc.rotation) {
            Ok(()) => {
                npc.area = area;
                self.editor.message = "Saved in the database. Press Play to see it in game.".into();
            }
            Err(error) => {
                (npc.position, npc.rotation) = (before.position, before.rotation);
                self.editor.message = error;
                self.chosen_at = None;
            }
        }
    }

    /// Move the shown model to where its data now says it is.
    fn follow(&mut self, id: u32, commands: &mut Commands) {
        let Some(npc) = self.data.npcs.iter().find(|n| n.id == id) else { return };
        let [yaw, pitch, roll] = npc.rotation;
        if let Some(&entity) = self.spawned.get(&id)
            && let Ok(mut entity) = commands.get_entity(entity) {
            entity.insert(Transform {
                translation: Vec3::from_array(npc.position),
                rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll),
                scale: Vec3::splat(npc.scale),
            });
        }
    }

    fn place(&mut self, at: Vec3, area: u32) {
        let Some(kind) = self.editor.kind.and_then(|k| self.data.kinds.iter().find(|c| c.creature == k)).cloned()
        else {
            self.editor.message = "Choose a creature in the list first.".into();
            return;
        };
        let Some(world) = self.shown_world() else {
            self.editor.message = "No world uses this map.".into();
            return;
        };
        let spawn = npc_write::Spawn { world, creature: kind.creature, area, position: at.to_array(),
            yaw: self.editor.yaw.to_radians(), level: self.editor.level, faction: kind.faction };
        match npc_write::place(&spawn) {
            Ok(id) => {
                let Kind { name, display, model, scale, creature, faction } = kind;
                self.editor.message = format!("{name} placed. Press Play to see it in game.");
                self.data.npcs.push(Npc {
                    id, creature, world, area, position: spawn.position,
                    rotation: [spawn.yaw, 0.0, 0.0], display, name, model, scale,
                    factions: [faction, faction], level: Some(spawn.level),
                    health: Some(spawn.level * 200), ..Npc::default()
                });
                self.selected = Some(id);
                self.chosen_at = None;
            }
            Err(error) => self.editor.message = error,
        }
    }

    /// Keep the shown data in step with a database change.
    fn change(&mut self, result: Result<(), String>, id: u32, apply: impl FnOnce(&mut Npc)) {
        match result {
            Ok(()) => {
                if let Some(npc) = self.data.npcs.iter_mut().find(|n| n.id == id) {
                    apply(npc);
                }
                self.editor.message = "Saved in the database. Press Play to see it in game.".into();
            }
            Err(error) => self.editor.message = error,
        }
    }

    fn respawn(&mut self, id: u32, commands: &mut Commands) {
        if let Some(entity) = self.spawned.remove(&id)
            && let Ok(mut entity) = commands.get_entity(entity) {
            entity.despawn();
        }
        self.chosen_at = None;
    }

    pub fn panel(&mut self, ui: &mut egui::Ui, zone: bool, commands: &mut Commands) {
        if !zone {
            ui.small("Open a zone (File > Open Zone) to work with NPCs.");
            return;
        }
        if !self.editor.opened {
            self.editor.opened = true;
            self.visible = true;
        }
        if ui.checkbox(&mut self.visible, "Show NPCs").changed() {
            self.chosen_at = None;
        }
        if !self.visible {
            return;
        }
        if self.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the database and client tables...");
            });
            return;
        }
        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::DARK_RED, error);
            if ui.button("Reload").clicked() {
                self.map = None;
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.editor.click, Click::Select, "Select");
            ui.selectable_value(&mut self.editor.click, Click::Place, "Place");
        });
        if !self.editor.message.is_empty() {
            ui.label(&self.editor.message);
        }
        ui.separator();
        match self.editor.click {
            Click::Place => self.catalog(ui),
            _ => {
                self.selected_panel(ui, commands);
                self.list(ui);
            }
        }
        ui.separator();
        ui.collapsing("View", |ui| {
            let Some(world) = self.shown_world() else { return };
            egui::ComboBox::from_label("world id").selected_text(world.to_string()).show_ui(ui, |ui| {
                for &id in &self.data.map_worlds {
                    let count = self.data.worlds.iter().find(|w| w.0 == id).map_or(0, |w| w.1);
                    if ui.selectable_label(id == world, format!("{id} ({count})")).clicked() {
                        self.world = Some(id);
                        self.selected = None;
                        self.chosen_at = None;
                    }
                }
            });
            if ui.add(egui::Slider::new(&mut self.radius, 50.0..=1000.0).text("radius (m)")).changed() {
                self.chosen_at = None;
            }
            ui.small(format!("{} shown around the camera", self.spawned.len()));
            if ui.button("Reload").clicked() {
                self.map = None;
            }
        });
    }

    fn catalog(&mut self, ui: &mut egui::Ui) {
        ui.small("Choose a creature, then click on the ground.");
        ui.add(egui::Slider::new(&mut self.editor.level, 1..=50).text("level"));
        ui.add(egui::Slider::new(&mut self.editor.yaw, -180.0..=180.0).suffix("°").text("facing"));
        ui.add(egui::TextEdit::singleline(&mut self.editor.search)
            .hint_text("Creature name or id...")
            .desired_width(ui.available_width().max(80.0)));
        let query = self.editor.search.trim().to_lowercase();
        if self.editor.searched.as_ref() != Some(&query) {
            self.editor.found = self.data.kinds.iter().enumerate()
                .filter(|(_, k)| query.is_empty() || k.name.to_lowercase().contains(&query)
                    || k.creature.to_string() == query)
                .map(|(i, _)| i).collect();
            self.editor.searched = Some(query);
        }
        ui.small(format!("{} creatures", self.editor.found.len()));
        egui::ScrollArea::vertical().id_salt("npc-catalog").max_height(320.0).show(ui, |ui| {
            for kind in self.editor.found.iter().take(150).filter_map(|&i| self.data.kinds.get(i)) {
                let chosen = self.editor.kind == Some(kind.creature);
                if ui.selectable_label(chosen, format!("{} [{}]", kind.name, kind.creature)).clicked() {
                    self.editor.kind = Some(kind.creature);
                }
            }
        });
    }

    fn selected_panel(&mut self, ui: &mut egui::Ui, commands: &mut Commands) {
        let Some(npc) = self.selection().cloned() else {
            ui.small("Click a marker or a name in the list.");
            return;
        };
        if self.editor.of != Some(npc.id) {
            self.editor.of = Some(npc.id);
            self.editor.edit_level = npc.level.unwrap_or(1);
            self.editor.edit_health = npc.health.unwrap_or(100);
            self.editor.delete_asked = false;
        }
        ui.label(egui::RichText::new(&npc.name).strong());
        ui.small(format!("{} | entity {} | creature {}", kind_name(npc.kind), npc.id, npc.creature));
        ui.add(egui::Slider::new(&mut self.editor.edit_level, 1..=50).text("level"));
        ui.horizontal(|ui| {
            ui.label("health");
            ui.add(egui::DragValue::new(&mut self.editor.edit_health).range(1..=10_000_000).speed(10));
        });
        ui.horizontal(|ui| {
            let (level, health) = (self.editor.edit_level, self.editor.edit_health);
            let differs = npc.level != Some(level) || npc.health != Some(health);
            if ui.add_enabled(differs, egui::Button::new("Apply")).clicked() {
                self.change(npc_write::set_stats(npc.id, level, health), npc.id,
                    |n| (n.level, n.health) = (Some(level), Some(health)));
            }
            if ui.button("Focus").clicked() {
                self.focus = Some(npc.position);
            }
            let delete = if self.editor.delete_asked { "Really delete?" } else { "Delete" };
            if ui.button(delete).clicked() {
                if !self.editor.delete_asked {
                    self.editor.delete_asked = true;
                } else {
                    match npc_write::delete(npc.id) {
                        Ok(()) => {
                            self.data.npcs.retain(|n| n.id != npc.id);
                            self.selected = None;
                            self.respawn(npc.id, commands);
                            self.editor.message = format!("{} deleted.", npc.name);
                        }
                        Err(error) => self.editor.message = error,
                    }
                }
            }
        });
        ui.collapsing("Details", |ui| {
            ui.monospace(format!("Faction {} ({}/{})", npc.faction, npc.factions[0], npc.factions[1]));
            ui.monospace(format!("Display {} | outfit {}", npc.display, npc.outfit));
            ui.monospace(format!("XYZ {:.1} / {:.1} / {:.1} | area {}",
                npc.position[0], npc.position[1], npc.position[2], npc.area));
            if npc.spline != 0 {
                ui.monospace(format!("Path: spline {} ({} points)", npc.spline, npc.path.len()));
            }
            if npc.vendor_items != 0 {
                ui.monospace(format!("Vendor: {} items", npc.vendor_items));
            }
            if let Some(model) = &npc.model {
                ui.small(model);
            }
        });
        ui.separator();
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.filter)
            .hint_text("Filter by name, type or creature id...")
            .desired_width(ui.available_width().max(80.0)));
        let query = self.filter.trim().to_lowercase();
        let camera = self.camera;
        let mut list: Vec<(f32, u32, String)> = self.in_world()
            .filter(|n| query.is_empty() || n.name.to_lowercase().contains(&query)
                || kind_name(n.kind).to_lowercase().contains(&query) || n.creature.to_string() == query)
            .map(|n| (camera.distance(Vec3::from_array(n.position)), n.id, format!("{} ({})", n.name, kind_name(n.kind))))
            .collect();
        ui.small(format!("Placed: {}", list.len()));
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        egui::ScrollArea::vertical().id_salt("npc-list").max_height(280.0).show(ui, |ui| {
            for (distance, id, label) in list.iter().take(100) {
                let text = format!("{distance:>5.0} m  {label}");
                if ui.selectable_label(self.selected == Some(*id), text).clicked() {
                    self.selected = Some(*id);
                    self.focus = self.data.npcs.iter().find(|n| n.id == *id).map(|n| n.position);
                }
            }
        });
    }

    /// Markers, names and the selected path over the 3D view; `click` selects.
    pub fn overlay(&mut self, painter: &egui::Painter, camera: &Camera, transform: &GlobalTransform,
        scale: f32, click: Option<egui::Pos2>) {
        let screen = |world: Vec3| {
            let p = camera.world_to_viewport(transform, world).ok()? * scale;
            Some(egui::pos2(p.x, p.y))
        };
        let eye = transform.translation();
        let mut near: Vec<(f32, &Npc)> = self.in_world()
            .filter(|n| self.spawned.contains_key(&n.id))
            .map(|n| (eye.distance(Vec3::from_array(n.position)), n))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut picked: Option<(f32, u32)> = None;
        for (order, (distance, npc)) in near.iter().enumerate() {
            let feet = Vec3::from_array(npc.position);
            let Some(at) = screen(feet + Vec3::Y * 0.2) else { continue };
            if let Some(pointer) = click {
                let head = screen(feet + Vec3::Y * 2.0).unwrap_or(at);
                let away = pointer.distance(at).min(pointer.distance(head));
                if away < PICK && picked.is_none_or(|p| away < p.0) {
                    picked = Some((away, npc.id));
                }
            }
            painter.circle_filled(at, 3.5, marker_color(npc.kind));
            let selected = self.selected == Some(npc.id);
            if selected || (order < NAMES && *distance < NAME_DISTANCE) {
                let above = screen(feet + Vec3::Y * 2.4).unwrap_or(at);
                let color = if selected { egui::Color32::YELLOW } else { marker_color(npc.kind) };
                painter.text(above + egui::vec2(1.0, 1.0), egui::Align2::CENTER_BOTTOM, &npc.name,
                    egui::FontId::proportional(11.0), egui::Color32::BLACK);
                painter.text(above, egui::Align2::CENTER_BOTTOM, &npc.name,
                    egui::FontId::proportional(11.0), color);
            }
        }
        if let Some(npc) = self.selection() {
            let stroke = egui::Stroke::new(2.0, egui::Color32::YELLOW);
            if let Some(at) = screen(Vec3::from_array(npc.position)) {
                painter.circle_stroke(at, 9.0, stroke);
            }
            for pair in npc.path.windows(2) {
                if let (Some(a), Some(b)) = (screen(Vec3::from_array(pair[0])), screen(Vec3::from_array(pair[1]))) {
                    painter.line_segment([a, b], stroke);
                }
            }
        }
        if click.is_some() {
            self.selected = picked.map(|p| p.1);
        }
    }
}

/// Read the data of the open zone and keep the entities around the camera.
pub fn update_npcs(
    mut commands: Commands,
    mut layer: ResMut<NpcLayer>,
    streaming: Res<crate::streaming::WorldStreaming>,
    client: Res<crate::client_data::ClientFiles>,
    orbit: Res<crate::OrbitCamera>,
) {
    let layer = &mut *layer;
    let map = streaming.active_map.as_ref().map(|m| m.name.clone());
    let show = layer.visible && map.is_some();
    layer.camera = orbit.origin();

    if let Some(result) = layer.loading.as_ref().and_then(|r| r.lock().ok()?.try_recv().ok()) {
        layer.loading = None;
        layer.chosen_at = None;
        match result {
            Ok(data) => layer.data = data,
            Err(error) => layer.error = Some(error),
        }
    }
    if show && layer.loading.is_none() && layer.map != map
        && let Some(index) = client.index.as_ref().filter(|_| client.ready())
    {
        let (sender, receiver) = channel();
        let (index, name) = (index.clone(), map.clone().unwrap_or_default());
        std::thread::spawn(move || {
            let _ = sender.send(crate::npc_data::load(&name, &index));
        });
        layer.loading = Some(Mutex::new(receiver));
        layer.map = map.clone();
        layer.data = NpcData::default();
        layer.world = None;
        layer.editor.searched = None;
        layer.selected = None;
        layer.error = None;
        layer.chosen_at = None;
    }

    let stale = layer.chosen_at.is_none_or(|at| at.distance(layer.camera) > STEP);
    let usable = show && layer.map == map && layer.loading.is_none();
    if usable && !stale {
        return;
    }
    let mut wanted: Vec<(f32, Npc)> = Vec::new();
    if usable {
        layer.chosen_at = Some(layer.camera);
        // Distance over the ground, so flying high still shows what is below.
        let flat = |v: Vec3| Vec2::new(v.x, v.z);
        wanted = layer.in_world()
            .map(|n| (flat(Vec3::from_array(n.position)).distance(flat(layer.camera)), n))
            .filter(|n| n.0 <= layer.radius)
            .map(|(d, n)| (d, n.clone()))
            .collect();
        wanted.sort_by(|a, b| a.0.total_cmp(&b.0));
        wanted.truncate(SHOWN);
    }
    let keep: std::collections::HashSet<u32> = wanted.iter().map(|w| w.1.id).collect();
    layer.spawned.retain(|id, entity| {
        let stays = keep.contains(id);
        if !stays && let Ok(mut entity) = commands.get_entity(*entity) {
            entity.despawn();
        }
        stays
    });
    for (_, npc) in wanted {
        layer.spawned.entry(npc.id).or_insert_with(|| {
            let [yaw, pitch, roll] = npc.rotation;
            let transform = Transform {
                translation: Vec3::from_array(npc.position),
                rotation: Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll),
                scale: Vec3::splat(npc.scale),
            };
            let mut entity = commands.spawn((transform, Visibility::Hidden, NpcModel,
                crate::props::PropMarker { index: npc.id as usize, model_path: npc.model.clone() },
                crate::prop_tint::PropTint(0xFF7F_7F7F)));
            if npc.model.is_some() {
                entity.insert(crate::props::PendingPropModel);
            }
            entity.id()
        });
    }
}
