//! Snapping for props: a grid that can be moved and turned to fit a building,
//! height steps and turn steps, so that parts of a kit meet.
use bevy::prelude::*;
use bevy_egui::egui;

use crate::prop_edit::{Pose, PropEdit, Request, View};

/// What gives a snapped object its height.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Level {
    /// The ground under it.
    #[default]
    Ground,
    /// The nearest height step to the ground.
    Steps,
    /// The height of the grid, whatever the ground does.
    Grid,
}

#[derive(Clone, Debug)]
pub struct Snap {
    pub on: bool,
    /// Parts meet their neighbours the way the original maps join them.
    pub parts: bool,
    /// Metres along the two sides of the grid.
    pub step: [f32; 2],
    /// Metres between two height steps.
    pub rise: f32,
    /// Degrees, 0 turns freely.
    pub angle: f32,
    pub level: Level,
    pub show: bool,
    /// A point of the grid, and how far it is turned (degrees).
    pub origin: Vec3,
    pub turn: f32,
}
impl Default for Snap {
    fn default() -> Self {
        Self { on: false, parts: false, step: [1.0; 2], rise: 0.5, angle: 15.0, level: Level::Ground, show: true,
            origin: Vec3::ZERO, turn: 0.0 }
    }
}

fn nearest(value: f32, step: f32) -> f32 {
    if step > 1e-3 { (value / step).round() * step } else { value }
}

/// Shortest way round, in degrees from -180 to 180.
fn wrapped(degrees: f32) -> f32 { (degrees + 180.0).rem_euclid(360.0) - 180.0 }

/// Degrees about the upright axis.
fn yaw_of(rotation: Quat) -> f32 { rotation.to_euler(EulerRot::YXZ).0.to_degrees() }

impl Snap {
    fn frame(&self) -> Quat { Quat::from_rotation_y(self.turn.to_radians()) }

    /// The directions of the grid; those of the world while snapping is off.
    pub fn axes(&self) -> [Vec3; 3] {
        let frame = if self.on { self.frame() } else { Quat::IDENTITY };
        [frame * Vec3::X, Vec3::Y, frame * Vec3::Z]
    }

    /// `at` with only its coordinate along grid direction `axis` on the grid.
    pub fn along(&self, axis: usize, at: Vec3) -> Vec3 {
        let mut local = self.frame().inverse() * (at - self.origin);
        local[axis] = nearest(local[axis], [self.step[0], self.rise, self.step[1]][axis]);
        self.frame() * local + self.origin
    }

    /// The grid point nearest to `at`, at the same height.
    pub fn spot(&self, at: Vec3) -> Vec3 { self.along(0, self.along(2, at)) }

    /// Where an object put down at `hit` stands.
    pub fn place(&self, hit: Vec3, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec3 {
        let mut at = self.spot(hit);
        let under = ground(Vec2::new(at.x, at.z)).unwrap_or(hit.y);
        at.y = match self.level {
            Level::Ground => under,
            Level::Steps => self.along(1, at.with_y(under)).y,
            Level::Grid => self.origin.y,
        };
        at
    }

    /// Degrees about the upright axis to the nearest turn step of the grid.
    pub fn yaw(&self, degrees: f32) -> f32 {
        if self.angle > 1e-3 { nearest(degrees - self.turn, self.angle) + self.turn } else { degrees }
    }

    /// `rotation` with its turn about the upright axis on a step.
    pub fn upright(&self, rotation: Quat) -> Quat {
        let yaw = yaw_of(rotation);
        (Quat::from_rotation_y((self.yaw(yaw) - yaw).to_radians()) * rotation).normalize()
    }

    /// An angle in radians to the nearest turn step.
    pub fn angle(&self, radians: f32) -> f32 { nearest(radians, self.angle.to_radians()) }

    /// What one press of the turn key is worth, in degrees.
    pub fn key_turn(&self) -> f32 { if self.parts { 90.0 } else if self.on && self.angle > 1e-3 { self.angle } else { 15.0 } }

    /// Lay the grid through an object, turned as it is.
    pub fn align(&mut self, pose: Pose) {
        self.origin = pose.position;
        self.turn = wrapped(yaw_of(pose.rotation));
        self.on = true;
    }

    /// Take the steps from the size of an object, given by its box corners.
    pub fn fit_size(&mut self, corners: &[Vec3; 8]) {
        let frame = self.frame().inverse();
        let local = corners.map(|c| frame * c);
        let low = local.iter().fold(Vec3::MAX, |a, &c| a.min(c));
        let high = local.iter().fold(Vec3::MIN, |a, &c| a.max(c));
        self.fit(high - low);
    }

    /// Take the steps from how far two parts stand apart. Directions in which
    /// they do not differ keep their step.
    pub fn fit_gap(&mut self, from: Vec3, to: Vec3) {
        self.fit((self.frame().inverse() * (to - from)).abs());
    }

    fn fit(&mut self, size: Vec3) {
        let round = |v: f32| (v * 100.0).round() / 100.0;
        let [x, z] = &mut self.step;
        for (step, size) in [(x, size.x), (&mut self.rise, size.y), (z, size.z)] {
            if size >= 0.1 { *step = round(size.min(200.0)); }
        }
        self.on = true;
    }

    /// The steps in words.
    pub fn steps(&self) -> String {
        format!("Grid {:.2} x {:.2} m, height step {:.2} m", self.step[0], self.step[1], self.rise)
    }

    /// How far a copy goes so that it stands beside something `width` wide.
    pub fn beside(&self, width: f32) -> Vec3 {
        let step = self.step[0].max(0.01);
        // A part a hair larger than the step still goes one step on.
        self.axes()[0] * ((width / step - 0.05).ceil().max(1.0) * step)
    }

    /// The grid around `at`, drawn at its height.
    pub fn draw(&self, painter: &egui::Painter, view: &View, at: Vec3) {
        if !self.on || !self.show { return; }
        const REACH: i32 = 6;
        let centre = self.spot(at);
        let [x, _, z] = self.axes();
        let (x, z) = (x * self.step[0].max(0.05), z * self.step[1].max(0.05));
        let point = |i: i32, k: i32| view.screen(centre + x * i as f32 + z * k as f32);
        for i in -REACH..=REACH {
            for k in -REACH..REACH {
                // Fades out towards the rim.
                let far = i.abs().max((k * 2 + 1).abs() / 2) as f32 / REACH as f32;
                let shade = (190.0 * (1.0 - far * 0.85)) as u8;
                let line = egui::Stroke::new(if i == 0 { 1.5 } else { 1.0 },
                    egui::Color32::from_rgba_unmultiplied(120, 220, 255, shade));
                for (a, b) in [(point(i, k), point(i, k + 1)), (point(k, i), point(k + 1, i))] {
                    if let (Some(a), Some(b)) = (a, b) { painter.line_segment([a, b], line); }
                }
            }
        }
    }
}

/// The settings, in the objects panel.
pub fn panel(ui: &mut egui::Ui, edit: &mut PropEdit) {
    let chosen = edit.chosen().len();
    let mut request = None;
    let (snap, kits) = (&mut edit.snap, &mut edit.kits);
    egui::CollapsingHeader::new("Snapping").id_salt("paraworld-prop-snap").default_open(true).show(ui, |ui| {
        ui.checkbox(&mut snap.on, "Snap to grid (G)")
            .on_hover_text("Placing, dragging and turning go in steps. Hold Ctrl for the opposite.");
        ui.checkbox(&mut snap.parts, "Join parts (J)")
            .on_hover_text("A part put down or dragged near another one of its kit goes to where the original maps \
                (or your own, for scenes of your Godot project) put it, or side against side. R picks another direction. Hold Ctrl to place freely.");
        if snap.parts { kits.panel(ui); }
        if !snap.on { return; }
        egui::Grid::new("paraworld-prop-snap-grid").num_columns(2).show(ui, |ui| {
            ui.label("Grid");
            ui.horizontal(|ui| {
                for step in &mut snap.step {
                    ui.add(egui::DragValue::new(step).range(0.05..=200.0).speed(0.05).max_decimals(3).suffix(" m"));
                }
            });
            ui.end_row();
            ui.label("");
            ui.horizontal(|ui| {
                for size in [0.5, 1.0, 2.0, 4.0, 8.0] {
                    if ui.small_button(format!("{size}")).clicked() { snap.step = [size; 2]; }
                }
            });
            ui.end_row();
            ui.label("Height step");
            ui.add(egui::DragValue::new(&mut snap.rise).range(0.05..=200.0).speed(0.05).max_decimals(3).suffix(" m"));
            ui.end_row();
            ui.label("Turn");
            ui.horizontal(|ui| {
                for (angle, name) in [(0.0, "free"), (5.0, "5\u{b0}"), (15.0, "15\u{b0}"), (45.0, "45\u{b0}"), (90.0, "90\u{b0}")] {
                    ui.selectable_value(&mut snap.angle, angle, name);
                }
            });
            ui.end_row();
            ui.label("Stands on");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut snap.level, Level::Ground, "ground");
                ui.selectable_value(&mut snap.level, Level::Steps, "steps")
                    .on_hover_text("The height step nearest to the ground");
                ui.selectable_value(&mut snap.level, Level::Grid, "grid height")
                    .on_hover_text("All parts at one height, also over a slope");
            });
            ui.end_row();
            ui.label("Grid height");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut snap.origin.y).speed(0.05).max_decimals(3).suffix(" m"));
                if ui.small_button("-").on_hover_text("One height step down").clicked() { snap.origin.y -= snap.rise; }
                if ui.small_button("+").on_hover_text("One height step up, for the next floor").clicked() { snap.origin.y += snap.rise; }
            });
            ui.end_row();
            ui.label("Grid turned");
            ui.add(egui::DragValue::new(&mut snap.turn).speed(0.5).max_decimals(2).suffix("\u{b0}"));
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(chosen > 0, egui::Button::new("Align to selected"))
                .on_hover_text("Lays the grid through the selected object, turned as it is.").clicked() {
                request = Some(Request::GridAlign);
            }
            if ui.add_enabled(chosen > 0, egui::Button::new("Step from size"))
                .on_hover_text("Grid and height step as large as the selected object. Parts that are meant to \
                    overlap need a little less.").clicked() {
                request = Some(Request::GridSize);
            }
            if ui.add_enabled(chosen == 2, egui::Button::new("Step from 2 parts"))
                .on_hover_text("Select two neighbouring parts: their distance becomes the step.").clicked() {
                request = Some(Request::GridGap);
            }
        });
        ui.checkbox(&mut snap.show, "Show the grid");
    });
    if request.is_some() { edit.request = request; }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned() -> Snap {
        Snap { on: true, step: [2.0, 3.0], rise: 0.5, angle: 90.0, origin: Vec3::new(10.0, 5.0, 20.0), turn: 30.0,
            ..default() }
    }

    #[test]
    fn a_turned_grid_catches_points_along_its_own_sides() {
        let snap = turned();
        let [x, _, z] = snap.axes();
        let wanted = snap.origin + x * 4.0 - z * 6.0;
        let near = wanted + x * 0.9 - z * 1.4 + Vec3::Y * 0.2;
        assert!(snap.spot(near).abs_diff_eq(wanted + Vec3::Y * 0.2, 1e-4));
        // One direction alone leaves the others as they are.
        assert!(snap.along(0, near).abs_diff_eq(near - x * 0.9, 1e-4));
        assert!((snap.along(1, near).y - 5.0).abs() < 1e-4);
    }

    #[test]
    fn height_comes_from_ground_steps_or_grid() {
        let mut snap = turned();
        let ground = |_: Vec2| Some(7.2);
        let y = |snap: &Snap| snap.place(Vec3::new(11.0, 7.0, 21.0), &ground).y;
        assert_eq!(y(&snap), 7.2);
        snap.level = Level::Steps;
        assert!((y(&snap) - 7.0).abs() < 1e-4);
        snap.level = Level::Grid;
        assert_eq!(y(&snap), 5.0);
    }

    #[test]
    fn turns_follow_the_grid_and_keep_a_lean() {
        let snap = turned();
        assert_eq!(snap.yaw(100.0), 120.0);
        let lean = Quat::from_euler(EulerRot::YXZ, 1.0, 0.3, 0.1);
        let (yaw, pitch, roll) = snap.upright(lean).to_euler(EulerRot::YXZ);
        assert!((yaw.to_degrees() - 30.0).abs() < 1e-2);
        assert!((pitch - 0.3).abs() < 1e-4 && (roll - 0.1).abs() < 1e-4);
    }

    #[test]
    fn steps_are_taken_from_parts() {
        let mut snap = turned();
        let [x, _, z] = snap.axes();
        snap.fit_gap(snap.origin, snap.origin - x * 9.75);
        assert_eq!((snap.step, snap.rise), ([9.75, 3.0], 0.5));
        let corners = std::array::from_fn(|i| snap.origin
            + x * if i & 1 == 0 { 0.0 } else { 6.5 } + Vec3::Y * if i & 2 == 0 { 0.0 } else { 4.0 }
            + z * if i & 4 == 0 { 0.0 } else { 5.5 });
        snap.fit_size(&corners);
        assert_eq!((snap.step, snap.rise), ([6.5, 5.5], 4.0));
        // A copy goes on by whole steps.
        assert!((snap.beside(6.52).length() - 6.5).abs() < 1e-4);
        assert!((snap.beside(8.0).length() - 13.0).abs() < 1e-4);
    }
}
