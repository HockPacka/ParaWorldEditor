//! Editing AREA props: triangle picking, a screen-space move / rotate / scale
//! gizmo, placing, duplicating, deleting and undo.
//! The edits change the loaded records and their entities; `zone_props` turns
//! them into the records that are saved into each AREA.
use bevy::camera::primitives::Aabb;
use bevy::ecs::system::SystemParam;
use bevy::mesh::{Indices, VertexAttributeValues};
use std::collections::BTreeSet;
use bevy::prelude::*;
use bevy_egui::egui;
use wildstar_formats::area::AreaProp;

use crate::prop_tint::PropTint;
use crate::props::{AtmosphericCard, PendingPropModel, PropMarker};

/// Gizmo arm length as a share of the distance to the camera.
const GIZMO_SIZE: f32 = 0.12;
/// Screen distance (egui points) at which a handle reacts.
const GRAB: f32 = 8.0;
/// Marker index of the placement preview, which is not a record.
const GHOST: usize = usize::MAX;
const NEUTRAL_TINT: u32 = 0xFF7F_7F7F;
use crate::zone_props::TEMPORARY_ID;
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const AXIS_COLORS: [egui::Color32; 3] = [
    egui::Color32::from_rgb(230, 70, 60),
    egui::Color32::from_rgb(90, 210, 80),
    egui::Color32::from_rgb(70, 130, 240),
];
const HIGHLIGHT: egui::Color32 = egui::Color32::from_rgb(255, 225, 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    Select,
    #[default]
    Move,
    Rotate,
    Scale,
}
impl Mode {
    pub const ALL: [(Mode, &'static str); 4] = [
        (Mode::Select, "Select (F1)"),
        (Mode::Move, "Move (F2)"),
        (Mode::Rotate, "Rotate (F3)"),
        (Mode::Scale, "Scale (F4)"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: f32,
}
impl Pose {
    pub fn of(prop: &AreaProp) -> Self {
        let q = Quat::from_array(prop.rotation_xyzw);
        Self {
            position: Vec3::from_array(prop.position_xyz),
            rotation: if q.length_squared() > 1e-4 { q.normalize() } else { Quat::IDENTITY },
            scale: prop.scale,
        }
    }

    /// Where `self` ends up when the pose it hangs on moves from `from` to `to`.
    pub fn follow(self, from: Pose, to: Pose) -> Pose {
        let factor = if from.scale.abs() > 1e-6 { to.scale / from.scale } else { 1.0 };
        let turn = (to.rotation * from.rotation.inverse()).normalize();
        Pose {
            position: to.position + turn * ((self.position - from.position) * factor),
            rotation: (turn * self.rotation).normalize(),
            scale: self.scale * factor,
        }
    }
}

/// A prop entity hidden because its record is deleted.
#[derive(Component)]
pub struct Removed;

/// The record `root` and everything grouped below it.
pub fn members(props: &[AreaProp], root: usize) -> Vec<usize> {
    let mut found = vec![root];
    let mut ids: Vec<u32> = props.iter().filter(|p| p.index == root).map(|p| p.id()).collect();
    loop {
        let before = found.len();
        for prop in props {
            // A prop over a tile border is stored in both tiles under one id.
            let child = prop.parent_id() != 0 && ids.contains(&prop.parent_id());
            let copy = prop.id() != 0 && ids.contains(&prop.id());
            if (child || copy) && !found.contains(&prop.index) {
                found.push(prop.index);
                ids.push(prop.id());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

#[derive(Clone)]
enum Change {
    Transform(Vec<(usize, Pose, Pose)>),
    Added(Vec<usize>),
    Removed(Vec<usize>),
}

/// How the next placed model is turned and sized.
pub struct Placement {
    pub model: Option<String>,
    pub align_to_slope: bool,
    pub random_yaw: bool,
    /// Degrees, added to the random yaw.
    pub yaw: f32,
    pub scale: f32,
    /// Random size variation as a share of `scale`.
    pub vary: f32,
    /// A saved arrangement put down as a whole; `model` is then its first object.
    pub set: Option<crate::prop_sets::PropSet>,
    seed: u64,
    roll: [f32; 2],
}
impl Default for Placement {
    fn default() -> Self {
        let mut placement = Self {
            model: None, align_to_slope: false, random_yaw: true, yaw: 0.0, scale: 1.0, vary: 0.0, set: None,
            seed: 0x9E37_79B9_7F4A_7C15, roll: [0.0; 2],
        };
        placement.reroll();
        placement
    }
}
impl Placement {
    /// New random values; they stay fixed until a prop is placed, so the preview is exact.
    fn reroll(&mut self) {
        for value in &mut self.roll {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 7;
            self.seed ^= self.seed << 17;
            *value = (self.seed >> 40) as f32 / (1u64 << 24) as f32;
        }
    }

    fn turn(&self) -> f32 {
        self.yaw.to_radians() + if self.random_yaw { self.roll[0] * std::f32::consts::TAU } else { 0.0 }
    }

    fn pose(&self, position: Vec3, normal: Vec3) -> Pose {
        let yaw = self.turn();
        let tilt = if self.align_to_slope { Quat::from_rotation_arc(Vec3::Y, normal) } else { Quat::IDENTITY };
        Pose {
            position,
            rotation: (tilt * Quat::from_rotation_y(yaw)).normalize(),
            scale: (self.scale * (1.0 + self.vary * (self.roll[1] * 2.0 - 1.0))).clamp(0.05, 100.0),
        }
    }
}

/// Brush that strews props over the ground.
pub struct Scatter {
    pub enabled: bool,
    pub erase: bool,
    pub radius: f32,
    /// No two props of the mix stand closer than this.
    pub spacing: f32,
    /// Degrees; steeper ground stays empty.
    pub max_slope: f32,
    /// Models to choose from; empty means the model being placed.
    pub mix: Vec<String>,
    /// Props of the running stroke, one undo step when the button is let go.
    stroke: Vec<usize>,
}
impl Default for Scatter {
    fn default() -> Self {
        Self { enabled: false, erase: false, radius: 16.0, spacing: 5.0, max_slope: 35.0,
            mix: Vec::new(), stroke: Vec::new() }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Handle {
    Axis(usize),
    Ground,
    Ring(usize),
    Scale, Stretch,
}

#[derive(Clone, Copy)]
struct Drag {
    handle: Handle,
    start: Pose,
    pointer: egui::Pos2,
    /// Axis parameter or first hit point, depending on the handle.
    along: f32,
    hit: Vec3,
}

/// Work the side panel asks the viewport to do.
#[derive(Clone, Copy)]
pub enum Request {
    Select(usize),
    Deselect,
    Set(Pose),
    Focus,
    Reset,
    Undo,
    Redo,
    Delete,
    Duplicate,
    /// Stand it on the ground, leaning with the slope if wanted.
    Ground { lean: bool },
}

#[derive(Resource)]
pub struct PropEdit {
    /// The object with the gizmo; `others` are selected along with it.
    pub selected: Option<usize>,
    others: BTreeSet<usize>,
    /// Turning and resizing treats the selection as one solid thing.
    pub as_group: bool,
    /// Turn asked for by the mouse wheel, radians.
    pub spin: f32,
    /// Frames for which wheel turns still count as the same change.
    spin_hold: u8,
    /// Where the selection rectangle started.
    frame_from: Option<egui::Pos2>,
    pub mode: Mode,
    /// Dragging the centre keeps the height above the terrain.
    pub stick_to_ground: bool,
    /// Objects keep their height above the ground when the terrain is reshaped.
    pub follow_terrain: bool,
    /// Records moved that way.
    followed: BTreeSet<usize>,
    /// The selection cannot be dragged or typed over.
    pub locked: bool,
    pub request: Option<Request>,
    drag: Option<Drag>,
    /// A change in progress (object, pose before it), committed once mouse
    /// and keyboard let go.
    open: Vec<(usize, Pose)>,
    undo: Vec<Change>,
    /// Undo steps filed so far, for the shared history.
    pub pushes: u64,
    redo: Vec<Change>,
    pub placement: Placement,
    pub scatter: Scatter,
    /// Position, turn and size taken with Copy.
    copied_pose: Option<Pose>,
    adjust: Adjust,
    /// Deleted records; they stay in the list so undo can bring them back.
    removed: BTreeSet<usize>,
    ghost: Option<(Entity, String)>,
    /// Previews of the objects of a set being placed.
    set_ghosts: Vec<Entity>,
    set_ghost_key: String,
    /// Alt+drag in the view: where it started and the scale then.
    ghost_scale: Option<(egui::Pos2, f32)>,
    pub sets: crate::prop_sets::PropSets,
    created: u32,
    /// Identifies the loaded area or zone; a reload drops selection and history.
    key: Option<(Option<Entity>, u64)>,
}
impl Default for PropEdit {
    fn default() -> Self {
        Self {
            selected: None, mode: Mode::Move, stick_to_ground: true, locked: false, follow_terrain: false, followed: BTreeSet::new(), request: None,
            others: BTreeSet::new(), as_group: false, spin: 0.0, spin_hold: 0, frame_from: None,
            drag: None, open: Vec::new(), pushes: 0, undo: Vec::new(), redo: Vec::new(), key: None,
            placement: Placement::default(), scatter: Scatter::default(), copied_pose: None, adjust: Adjust::default(), removed: BTreeSet::new(), ghost: None, set_ghosts: Vec::new(),
            set_ghost_key: String::new(), ghost_scale: None, sets: Default::default(), created: 0,
        }
    }
}
impl PropEdit {
    pub fn changes(&self) -> usize { self.undo.len() }
    pub fn is_removed(&self, index: usize) -> bool { self.removed.contains(&index) }
    pub fn start_placing(&mut self, model: String) {
        self.placement.model = Some(model);
        self.placement.set = None;
        self.select_only(None);
    }
    /// Put down a saved arrangement with every click.
    pub fn start_placing_set(&mut self, set: crate::prop_sets::PropSet) {
        let Some(first) = set.items.first().map(|i| i.model.clone()) else { return };
        self.placement.model = Some(first);
        self.placement.set = Some(set);
        self.select_only(None);
    }
    fn select_only(&mut self, index: Option<usize>) {
        self.selected = index;
        self.others.clear();
    }
    /// Every selected object, the one with the gizmo first.
    pub fn chosen(&self) -> Vec<usize> {
        self.selected.iter().chain(self.others.iter().filter(|&&i| Some(i) != self.selected))
            .copied().filter(|i| !self.removed.contains(i)).collect()
    }
    /// Shift+click: take an object into the selection, or out of it.
    fn toggle(&mut self, index: usize) {
        if self.selected == Some(index) {
            self.selected = self.others.pop_first();
        } else if !self.others.remove(&index) {
            if let Some(before) = self.selected.replace(index) {
                self.others.insert(before);
            }
        }
    }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
    pub fn removed(&self) -> &BTreeSet<usize> { &self.removed }
    /// Records named by any change, also the undone ones.
    pub fn touched(&self) -> BTreeSet<usize> {
        let mut found = self.removed.clone();
        found.extend(&self.followed);
        found.extend(&self.scatter.stroke);
        for change in self.undo.iter().chain(&self.redo) {
            match change {
                Change::Transform(moves) => found.extend(moves.iter().map(|m| m.0)),
                Change::Added(indices) | Change::Removed(indices) => found.extend(indices),
            }
        }
        found
    }
}

/// What the viewport knows about mouse and camera in one frame.
pub struct View<'a> {
    pub camera: &'a Camera,
    pub camera_transform: &'a GlobalTransform,
    /// egui points per camera logical pixel.
    pub scale: f32,
}
impl View<'_> {
    fn ray(&self, pointer: egui::Pos2) -> Option<Ray3d> {
        self.camera.viewport_to_world(self.camera_transform,
            Vec2::new(pointer.x, pointer.y) / self.scale).ok()
    }
    fn screen(&self, world: Vec3) -> Option<egui::Pos2> {
        let p = self.camera.world_to_viewport(self.camera_transform, world).ok()? * self.scale;
        Some(egui::pos2(p.x, p.y))
    }
    fn arm(&self, pivot: Vec3) -> f32 {
        (self.camera_transform.translation().distance(pivot) * GIZMO_SIZE).max(0.1)
    }
}

pub struct Mouse {
    pub pointer: Option<egui::Pos2>,
    pub pressed: bool,
    pub down: bool,
    /// The pointer is over the 3D view, not over a panel.
    pub over: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(SystemParam)]
pub struct PropScene<'w, 's> {
    commands: Commands<'w, 's>,
    pub edit: ResMut<'w, PropEdit>,
    roots: Query<'w, 's, (Entity, &'static PropMarker, &'static mut Transform, &'static mut Visibility,
        Option<&'static Children>, Has<AtmosphericCard>, Has<PendingPropModel>), Without<crate::npc::NpcModel>>,
    parts: Query<'w, 's, (&'static Mesh3d, &'static GlobalTransform, &'static Aabb)>,
    meshes: Res<'w, Assets<Mesh>>,
}

impl PropScene<'_, '_> {
    /// Forget everything when another area (or none) is loaded.
    pub fn sync(&mut self, key: Option<(Option<Entity>, u64)>) {
        if self.edit.key != key {
            self.hide_ghost();
            let (mode, stick, follow) = (self.edit.mode, self.edit.stick_to_ground, self.edit.follow_terrain);
            let mut scatter = std::mem::take(&mut self.edit.scatter);
            scatter.stroke.clear();
            let sets = std::mem::take(&mut self.edit.sets);
            *self.edit = PropEdit { mode, stick_to_ground: stick, follow_terrain: follow, scatter, sets, key, ..default() };
        }
    }

    /// World rectangle `[min_x, min_z, max_x, max_z]` of a loaded prop.
    pub fn footprint(&self, index: usize) -> Option<[f32; 4]> {
        let corners = self.bounds(index)?;
        let low = corners.iter().fold(Vec3::MAX, |a, &c| a.min(c));
        let high = corners.iter().fold(Vec3::MIN, |a, &c| a.max(c));
        Some([low.x, low.z, high.x, high.z])
    }

    pub fn selected_pose(&self, props: &[AreaProp]) -> Option<Pose> {
        let index = self.edit.selected.filter(|i| !self.edit.removed.contains(i))?;
        props.iter().find(|p| p.index == index).map(Pose::of)
    }

    /// Move record `root` (with its group and dungeon dressing) to `to`.
    fn apply(&mut self, props: &mut [AreaProp], root: usize, to: Pose) {
        let Some(from) = props.iter().find(|p| p.index == root).map(Pose::of) else { return };
        let group = members(props, root);
        for prop in props.iter_mut().filter(|p| group.contains(&p.index)) {
            let pose = Pose::of(prop).follow(from, to);
            prop.position_xyz = pose.position.to_array();
            prop.rotation_xyzw = pose.rotation.to_array();
            prop.scale = pose.scale;
        }
        for (_, marker, mut transform, ..) in &mut self.roots {
            if !group.contains(&marker.index) {
                continue;
            }
            let pose = Pose { position: transform.translation, rotation: transform.rotation, scale: transform.scale.x }
                .follow(from, to);
            transform.translation = pose.position;
            transform.rotation = pose.rotation;
            transform.scale = Vec3::splat(pose.scale);
        }
    }

    /// Raise or lower every object by what the ground under it rose; a group
    /// moves as one, by the ground under its topmost record.
    pub fn follow(&mut self, props: &mut [AreaProp], rise: &dyn Fn(Vec2) -> Option<f32>) -> usize {
        let ids: std::collections::HashSet<u32> = props.iter().map(|p| p.id()).collect();
        let roots: Vec<(usize, f32)> = props.iter()
            .filter(|p| (p.parent_id() == 0 || !ids.contains(&p.parent_id()))
                && !self.edit.removed.contains(&p.index))
            .filter_map(|p| Some((p.index, rise(Vec2::new(p.position_xyz[0], p.position_xyz[2]))?)))
            .filter(|(_, rise)| rise.abs() > 1e-3)
            .collect();
        // A record stored in two tiles is in the list twice and must move once.
        let mut done = BTreeSet::new();
        for (root, rise) in roots {
            let Some(mut pose) = props.iter().find(|p| p.index == root).map(Pose::of) else { continue };
            if done.contains(&root) {
                continue;
            }
            done.extend(members(props, root));
            pose.position.y += rise;
            self.apply(props, root, pose);
        }
        let moved = done.len();
        self.edit.followed.extend(done);
        moved
    }

    /// Selected objects that move on their own: a group member of another
    /// selected object already goes along with that one.
    fn roots(&self, props: &[AreaProp]) -> Vec<usize> {
        let chosen = self.edit.chosen();
        let carried: BTreeSet<usize> = chosen.iter()
            .flat_map(|&root| members(props, root).into_iter().filter(move |&i| i != root))
            .collect();
        chosen.into_iter().filter(|i| Some(*i) == self.edit.selected || !carried.contains(i)).collect()
    }

    /// Move one object as part of the change in progress.
    fn stage(&mut self, props: &mut [AreaProp], root: usize, to: Pose) {
        if !self.edit.open.iter().any(|o| o.0 == root)
            && let Some(from) = props.iter().find(|p| p.index == root).map(Pose::of) {
            self.edit.open.push((root, from));
        }
        self.apply(props, root, to);
    }

    /// Give the object with the gizmo the pose `to`; the rest of the selection
    /// does the same. With `ground` they keep their height above it.
    fn change(&mut self, props: &mut [AreaProp], to: Pose, ground: Option<&dyn Fn(Vec2) -> Option<f32>>) {
        let Some(primary) = self.edit.selected else { return };
        let Some(from) = self.selected_pose(props) else { return };
        let others: Vec<usize> = self.roots(props).into_iter().filter(|&i| i != primary).collect();
        self.stage(props, primary, to);
        let carried = members(props, primary);
        for index in others {
            // Part of the primary's own group: it has moved already.
            if carried.contains(&index) { continue; }
            let Some(pose) = props.iter().find(|p| p.index == index).map(Pose::of) else { continue };
            let mut next = companion(pose, from, to, self.edit.as_group);
            if let Some(ground) = ground
                && let (Some(old), Some(new)) = (ground(Vec2::new(pose.position.x, pose.position.z)),
                    ground(Vec2::new(next.position.x, next.position.z))) {
                next.position.y = pose.position.y + new - old;
            }
            self.stage(props, index, next);
        }
    }

    pub fn commit(&mut self, props: &[AreaProp]) {
        let moves: Vec<(usize, Pose, Pose)> = std::mem::take(&mut self.edit.open).into_iter()
            .filter_map(|(root, from)| Some((root, from, props.iter().find(|p| p.index == root).map(Pose::of)?)))
            .filter(|(_, from, to)| from != to)
            .collect();
        if !moves.is_empty() {
            self.record(Change::Transform(moves));
        }
    }

    fn record(&mut self, change: Change) {
        self.edit.pushes += 1;
        self.edit.undo.push(change);
        self.edit.redo.clear();
    }

    /// Delete or bring back records, with their entities.
    fn set_removed(&mut self, indices: &[usize], removed: bool) {
        for &index in indices {
            if removed { self.edit.removed.insert(index); } else { self.edit.removed.remove(&index); }
        }
        for (entity, marker, _, mut visibility, _, _, pending) in &mut self.roots {
            if !indices.contains(&marker.index) {
                continue;
            }
            if removed {
                *visibility = Visibility::Hidden;
                self.commands.entity(entity).insert(Removed);
            } else {
                if !pending {
                    *visibility = Visibility::Inherited;
                }
                self.commands.entity(entity).remove::<Removed>();
            }
        }
        if removed {
            self.edit.others.retain(|i| !indices.contains(i));
            if self.edit.selected.is_some_and(|i| indices.contains(&i)) {
                self.edit.selected = self.edit.others.pop_first();
            }
        }
    }

    /// Append a record and its entity; the model is attached by `resolve_deferred_props`.
    fn add(&mut self, props: &mut Vec<AreaProp>, prop: AreaProp, entities: &mut Vec<Entity>) {
        let entity = self.spawn(prop.index, prop.model_path.clone(), Pose::of(&prop), prop.tint);
        entities.push(entity);
        props.push(prop);
    }

    fn spawn(&mut self, index: usize, model_path: Option<String>, pose: Pose, tint: u32) -> Entity {
        let transform = Transform {
            translation: pose.position, rotation: pose.rotation,
            scale: Vec3::splat(pose.scale.clamp(0.05, 100.0)),
        };
        self.commands.spawn((transform, Visibility::Hidden, PropMarker { index, model_path },
            PropTint(tint), PendingPropModel)).id()
    }

    /// Add copies of records at the places they already hold, keeping who
    /// belongs to whom. One undo step.
    pub fn add_copies(&mut self, props: &mut Vec<AreaProp>, copies: Vec<AreaProp>, entities: &mut Vec<Entity>) {
        let ids: Vec<(u32, u32)> = copies.iter().map(|p| {
            self.edit.created += 1;
            (p.id(), TEMPORARY_ID + self.edit.created)
        }).collect();
        let renamed = |old: u32| ids.iter().find(|i| old != 0 && i.0 == old).map_or(0, |i| i.1);
        let mut next = props.iter().map(|p| p.index).max().map_or(0, |i| i + 1);
        let mut added = Vec::new();
        for (mut prop, id) in copies.into_iter().zip(ids.iter()) {
            let parent = renamed(prop.parent_id());
            set_links(&mut prop.raw_record, id.1, parent);
            prop.raw_record[20..28].fill(0);
            prop.index = next;
            added.push(next);
            next += 1;
            self.add(props, prop, entities);
        }
        self.record(Change::Added(added));
    }

    /// Delete records as one undo step.
    pub fn remove_group(&mut self, indices: &[usize]) {
        let group: Vec<usize> = indices.iter().copied().filter(|i| !self.edit.removed.contains(i)).collect();
        if group.is_empty() { return; }
        self.set_removed(&group, true);
        self.record(Change::Removed(group));
    }

    /// Copy the selected prop and its group a little to the side.
    /// Returns the copies of the selected objects, the gizmo's first.
    fn duplicate(&mut self, props: &mut Vec<AreaProp>, entities: &mut Vec<Entity>) -> Vec<usize> {
        let roots = self.roots(props);
        let Some(&first) = roots.first() else { return Vec::new() };
        let group: BTreeSet<usize> = roots.iter().flat_map(|&root| members(props, root))
            .filter(|i| !self.edit.removed.contains(i)).collect();
        // Beside the whole selection, so its arrangement stays.
        let xs: Vec<f32> = props.iter().filter(|p| roots.contains(&p.index)).map(|p| p.position_xyz[0]).collect();
        let spread = xs.iter().fold(f32::MIN, |a, &x| a.max(x)) - xs.iter().fold(f32::MAX, |a, &x| a.min(x));
        let width = spread + self.bounds(first).map_or(2.0, |b| b[0].distance(b[1]).clamp(1.0, 30.0));
        let originals: Vec<AreaProp> = props.iter().filter(|p| group.contains(&p.index)).cloned().collect();
        let ids: Vec<(u32, u32)> = originals.iter().map(|p| {
            self.edit.created += 1;
            (p.id(), TEMPORARY_ID + self.edit.created)
        }).collect();
        let renamed = |old: u32| ids.iter().find(|i| old != 0 && i.0 == old).map_or(0, |i| i.1);
        let mut next = props.iter().map(|p| p.index).max().map_or(0, |i| i + 1);
        let (mut added, mut copies) = (Vec::new(), Vec::new());
        for (mut prop, id) in originals.into_iter().zip(ids.iter()) {
            if prop.index == first {
                copies.insert(0, next);
            } else if roots.contains(&prop.index) {
                copies.push(next);
            }
            let parent = renamed(prop.parent_id());
            set_links(&mut prop.raw_record, id.1, parent);
            prop.index = next;
            prop.position_xyz[0] += width;
            added.push(next);
            next += 1;
            self.add(props, prop, entities);
        }
        self.record(Change::Added(added));
        copies
    }

    fn place(&mut self, props: &mut Vec<AreaProp>, pose: Pose, entities: &mut Vec<Entity>) -> Option<usize> {
        let model = self.edit.placement.model.clone()?;
        let index = self.place_one(props, &model, pose, entities);
        self.record(Change::Added(vec![index]));
        self.edit.placement.reroll();
        Some(index)
    }

    /// Where the objects of the set going down at `at` end up, as (model, pose).
    fn set_poses(&self, at: Vec3, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec<(String, Pose)> {
        let Some(set) = self.edit.placement.set.as_ref() else { return Vec::new() };
        let turn = Quat::from_rotation_y(self.edit.placement.turn());
        let size = self.edit.placement.scale;
        set.items.iter().map(|item| {
            let spot = turn * Vec3::new(item.offset.x, 0.0, item.offset.y) * size;
            let (x, z) = (at.x + spot.x, at.z + spot.z);
            let base = ground(Vec2::new(x, z)).unwrap_or(at.y);
            (item.model.clone(), Pose {
                position: Vec3::new(x, base + item.lift * size, z),
                rotation: (turn * item.rotation).normalize(),
                scale: (item.scale * size).clamp(0.05, 100.0),
            })
        }).collect()
    }

    /// Put the whole set down as one undo step.
    fn place_set(&mut self, props: &mut Vec<AreaProp>, at: Vec3, ground: &dyn Fn(Vec2) -> Option<f32>,
                 entities: &mut Vec<Entity>) -> Option<usize> {
        let poses = self.set_poses(at, ground);
        if poses.is_empty() { return None; }
        let added: Vec<usize> = poses.iter()
            .map(|(model, pose)| self.place_one(props, model, *pose, entities)).collect();
        let count = added.len();
        self.record(Change::Added(added));
        self.edit.placement.reroll();
        Some(count)
    }

    /// Put down models at given places as one undo step.
    pub fn place_all(&mut self, props: &mut Vec<AreaProp>, poses: &[(String, Pose)], entities: &mut Vec<Entity>) -> Vec<usize> {
        let added: Vec<usize> = poses.iter().map(|(model, pose)| self.place_one(props, model, *pose, entities)).collect();
        self.record(Change::Added(added.clone()));
        added
    }

    /// Append one new record for `model` and its entity.
    fn place_one(&mut self, props: &mut Vec<AreaProp>, model: &str, pose: Pose, entities: &mut Vec<Entity>) -> usize {
        let model = model.to_string();
        self.edit.created += 1;
        let index = props.iter().map(|p| p.index).max().map_or(0, |i| i + 1);
        // Unknown record fields are taken from a record of the same model.
        let mut raw_record = props.iter()
            .find(|p| p.model_path.as_deref().is_some_and(|m| same_model(m, &model)))
            .map_or_else(|| default_record(&model), |p| p.raw_record);
        set_links(&mut raw_record, TEMPORARY_ID + self.edit.created, 0);
        // The data block of the template belongs to that prop.
        raw_record[20..28].fill(0);
        // Client files spell paths with backslashes.
        let model = model.replace('/', "\\");
        let prop = AreaProp {
            index, model_path: Some(model), scale: pose.scale,
            rotation_xyzw: pose.rotation.to_array(), position_xyz: pose.position.to_array(),
            tint: NEUTRAL_TINT, name_offset: 0, raw_record, extra: Vec::new(),
        };
        self.add(props, prop, entities);
        index
    }

    /// One frame of the scatter brush around `centre`.
    fn scatter(&mut self, props: &mut Vec<AreaProp>, entities: &mut Vec<Entity>, centre: Vec3,
               ground: &dyn Fn(Vec2) -> Option<f32>, blocked: &dyn Fn(Vec2) -> bool) -> Option<String> {
        let chosen = self.edit.placement.model.clone()?;
        let mix = if self.edit.scatter.mix.is_empty() { vec![chosen.clone()] } else { self.edit.scatter.mix.clone() };
        let (radius, spacing) = (self.edit.scatter.radius, self.edit.scatter.spacing.max(0.5));
        let flat = Vec2::new(centre.x, centre.z);
        let near: Vec<(usize, Vec2)> = props.iter()
            .filter(|p| !self.edit.removed.contains(&p.index)
                && p.model_path.as_deref().is_some_and(|m| mix.iter().any(|w| same_model(m, w))))
            .map(|p| (p.index, Vec2::new(p.position_xyz[0], p.position_xyz[2])))
            .filter(|p| p.1.distance(flat) <= radius + spacing)
            .collect();
        if self.edit.scatter.erase {
            let gone: Vec<usize> = near.iter().filter(|p| p.1.distance(flat) <= radius).map(|p| p.0).collect();
            if gone.is_empty() {
                return None;
            }
            self.set_removed(&gone, true);
            self.record(Change::Removed(gone.clone()));
            return Some(format!("Removed {} prop(s)", gone.len()));
        }
        let flattest = self.edit.scatter.max_slope.to_radians().cos();
        let mut taken: Vec<Vec2> = near.iter().map(|p| p.1).collect();
        let mut placed = 0;
        for _ in 0..24 {
            self.edit.placement.reroll();
            let [a, b] = self.edit.placement.roll;
            let at = flat + Vec2::from_angle(a * std::f32::consts::TAU) * radius * b.sqrt();
            if taken.iter().any(|p| p.distance(at) < spacing) || blocked(at) {
                continue;
            }
            let Some(height) = ground(at) else { continue };
            let position = Vec3::new(at.x, height, at.y);
            let normal = slope_normal(ground, position);
            if normal.y < flattest {
                continue;
            }
            self.edit.placement.reroll();
            let pick = (self.edit.placement.roll[0] * mix.len() as f32) as usize;
            self.edit.placement.model = Some(mix[pick.min(mix.len() - 1)].clone());
            self.edit.placement.reroll();
            let pose = self.edit.placement.pose(position, normal);
            if let Some(index) = self.place(props, pose, entities) {
                // Collected into one step for the whole stroke.
                self.edit.undo.pop();
                self.edit.pushes -= 1;
                self.edit.scatter.stroke.push(index);
                taken.push(at);
                placed += 1;
            }
            self.edit.placement.model = Some(chosen.clone());
            if placed >= 4 {
                break;
            }
        }
        None
    }

    pub fn hide_ghost(&mut self) {
        for entity in std::mem::take(&mut self.edit.set_ghosts) {
            if let Ok(mut entity) = self.commands.get_entity(entity) {
                entity.despawn();
            }
        }
        self.edit.set_ghost_key.clear();
        if let Some((entity, _)) = self.edit.ghost.take() {
            if let Ok(mut entity) = self.commands.get_entity(entity) {
                entity.despawn();
            }
        }
    }

    /// Keep the placement preview at `pose`, or hide it.
    fn update_ghost(&mut self, pose: Option<Pose>) {
        let model = self.edit.placement.model.clone();
        if self.edit.ghost.as_ref().is_some_and(|g| Some(&g.1) != model.as_ref()) {
            self.hide_ghost();
        }
        let Some(model) = model else { return };
        let Some((entity, _)) = self.edit.ghost else {
            if let Some(pose) = pose {
                let entity = self.spawn(GHOST, Some(model.clone()), pose, NEUTRAL_TINT);
                self.edit.ghost = Some((entity, model));
            }
            return;
        };
        let Ok((_, _, mut transform, mut visibility, _, _, pending)) = self.roots.get_mut(entity) else { return };
        if let Some(pose) = pose {
            transform.translation = pose.position;
            transform.rotation = pose.rotation;
            transform.scale = Vec3::splat(pose.scale.clamp(0.05, 100.0));
        }
        if !pending {
            *visibility = if pose.is_some() { Visibility::Inherited } else { Visibility::Hidden };
        }
    }

    /// Keep a preview of every object of the set at its place, or hide them.
    fn update_set_ghosts(&mut self, at: Option<Vec3>, ground: &dyn Fn(Vec2) -> Option<f32>) {
        let poses = at.map(|at| self.set_poses(at, ground)).unwrap_or_default();
        let key = self.edit.placement.set.as_ref()
            .map(|s| format!("{}\u{1}{}", s.name, s.items.len())).unwrap_or_default();
        if key != self.edit.set_ghost_key {
            let old = std::mem::take(&mut self.edit.set_ghosts);
            for entity in old {
                if let Ok(mut entity) = self.commands.get_entity(entity) { entity.despawn(); }
            }
            self.edit.set_ghost_key = key;
        }
        if self.edit.set_ghosts.is_empty() {
            let Some(set) = self.edit.placement.set.clone().filter(|_| at.is_some()) else { return };
            for item in &set.items {
                let spot = Pose { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: 1.0 };
                let entity = self.spawn(GHOST, Some(item.model.clone()), spot, NEUTRAL_TINT);
                self.edit.set_ghosts.push(entity);
            }
        }
        for (i, &entity) in self.edit.set_ghosts.iter().enumerate() {
            let Ok((_, _, mut transform, mut visibility, _, _, pending)) = self.roots.get_mut(entity) else { continue };
            if let Some((_, pose)) = poses.get(i) {
                transform.translation = pose.position;
                transform.rotation = pose.rotation;
                transform.scale = Vec3::splat(pose.scale.clamp(0.05, 100.0));
            }
            if !pending {
                *visibility = if poses.get(i).is_some() { Visibility::Inherited } else { Visibility::Hidden };
            }
        }
    }

    /// Keep the selected objects, with what hangs on them, as a set named `name`.
    fn save_set(&mut self, props: &[AreaProp], ground: &dyn Fn(Vec2) -> Option<f32>) -> String {
        let name = self.edit.sets.name.trim().to_string();
        if name.is_empty() { return "Give the set a name first.".into(); }
        let roots = self.roots(props);
        let members: BTreeSet<usize> = roots.iter().flat_map(|&r| members(props, r))
            .filter(|i| !self.edit.removed.contains(i)).collect();
        let Some(anchor) = roots.first().and_then(|r| props.iter().find(|p| p.index == *r)).map(Pose::of) else {
            return "Select the objects first.".into();
        };
        let items: Vec<crate::prop_sets::SetItem> = props.iter()
            .filter(|p| members.contains(&p.index))
            .filter_map(|p| {
                let pose = Pose::of(p);
                let base = ground(Vec2::new(pose.position.x, pose.position.z)).unwrap_or(anchor.position.y);
                Some(crate::prop_sets::SetItem {
                    model: p.model_path.clone()?,
                    offset: Vec2::new(pose.position.x - anchor.position.x, pose.position.z - anchor.position.z),
                    lift: pose.position.y - base,
                    rotation: pose.rotation, scale: pose.scale,
                })
            })
            .take(crate::prop_sets::MAX_ITEMS).collect();
        if items.is_empty() { return "Nothing with a model is selected.".into(); }
        let count = items.len();
        self.edit.sets.add(crate::prop_sets::PropSet { name: name.clone(), items });
        format!("Set \"{name}\" saved: {count} object(s)")
    }

    pub fn undo(&mut self, props: &mut [AreaProp]) -> bool {
        self.commit(props);
        let Some(change) = self.edit.undo.pop() else { return false };
        match &change {
            Change::Transform(moves) => {
                for (root, from, _) in moves.iter().rev() {
                    self.apply(props, *root, *from);
                }
                self.edit.select_only(moves.first().map(|m| m.0));
                self.edit.others.extend(moves.iter().skip(1).map(|m| m.0));
            }
            Change::Added(indices) => self.set_removed(indices, true),
            Change::Removed(indices) => self.set_removed(indices, false),
        }
        self.edit.redo.push(change);
        true
    }

    pub fn redo(&mut self, props: &mut [AreaProp]) -> bool {
        self.commit(props);
        let Some(change) = self.edit.redo.pop() else { return false };
        match &change {
            Change::Transform(moves) => {
                for (root, _, to) in moves {
                    self.apply(props, *root, *to);
                }
                self.edit.select_only(moves.first().map(|m| m.0));
                self.edit.others.extend(moves.iter().skip(1).map(|m| m.0));
            }
            Change::Added(indices) => self.set_removed(indices, false),
            Change::Removed(indices) => self.set_removed(indices, true),
        }
        self.edit.undo.push(change);
        true
    }

    /// Record under the mouse: nearest triangle of any visible prop.
    fn pick(&self, ray: Ray3d) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (_, marker, _, visibility, children, atmospheric, _) in &self.roots {
            if atmospheric || *visibility == Visibility::Hidden || marker.index == GHOST
                || self.edit.removed.contains(&marker.index) {
                continue;
            }
            for child in children.into_iter().flatten() {
                let Ok((mesh, transform, aabb)) = self.parts.get(*child) else { continue };
                let inverse = transform.affine().inverse();
                // Not normalised, so distances stay comparable between props.
                let origin = inverse.transform_point3(ray.origin);
                let direction = inverse.transform_vector3(*ray.direction);
                let limit = best.map_or(f32::MAX, |b| b.1);
                if ray_box(origin, direction, aabb.min().into(), aabb.max().into()).is_none_or(|t| t > limit) {
                    continue;
                }
                let Some(mesh) = self.meshes.get(&mesh.0) else { continue };
                if let Some(t) = ray_mesh(mesh, origin, direction).filter(|&t| t < limit) {
                    best = Some((marker.index, t));
                }
            }
        }
        best
    }

    /// Corners of the selected prop's bounds, turned with the prop.
    fn bounds(&self, index: usize) -> Option<[Vec3; 8]> {
        let (_, _, root, _, children, _, _) = self.roots.iter().find(|r| r.1.index == index && r.4.is_some())?;
        let to_root = root.compute_affine().inverse();
        let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
        for child in children.into_iter().flatten() {
            let Ok((_, transform, aabb)) = self.parts.get(*child) else { continue };
            for corner in corners(aabb.min().into(), aabb.max().into()) {
                let local = to_root.transform_point3(transform.affine().transform_point3(corner));
                low = low.min(local);
                high = high.max(local);
            }
        }
        if low.x > high.x {
            return None;
        }
        Some(corners(low, high).map(|c| root.translation + root.rotation * (c * root.scale)))
    }

    /// One frame in the viewport: panel requests, mouse, and the gizmo drawing.
    /// Returns a text for the status line.
    pub fn frame(
        &mut self, props: &mut Vec<AreaProp>, entities: &mut Vec<Entity>, view: &View, mouse: Mouse,
        painter: &egui::Painter,
        ground: &dyn Fn(Vec2) -> Option<f32>, terrain_hit: &dyn Fn(Ray3d) -> Option<Vec3>,
        blocked: &dyn Fn(Vec2) -> bool,
        orbit: &mut crate::OrbitCamera, keyboard_busy: bool,
    ) -> Option<String> {
        let mut status = None;
        if self.edit.placement.model.is_none() && self.edit.placement.set.is_some() {
            self.edit.placement.set = None;
        }
        if self.edit.placement.set.is_none() && !self.edit.set_ghosts.is_empty() {
            self.update_set_ghosts(None, ground);
        }
        if std::mem::take(&mut self.edit.sets.save_requested) {
            status = Some(self.save_set(props, ground));
        }
        match self.edit.request.take() {
            Some(Request::Select(index)) => {
                self.commit(props);
                self.edit.select_only(Some(index));
            }
            Some(Request::Deselect) => {
                self.commit(props);
                self.edit.select_only(None);
            }
            Some(Request::Set(pose)) => self.change(props, pose, None),
            Some(Request::Focus) => {
                if let Some(pose) = self.selected_pose(props) {
                    let back = self.bounds(self.edit.selected.unwrap_or_default())
                        .map_or(25.0, |b| (b[0].distance(b[7]) * 1.8).clamp(8.0, 400.0));
                    orbit.focus = pose.position;
                    orbit.distance = back;
                    orbit.eye = pose.position - orbit.forward_direction() * back;
                }
            }
            Some(Request::Reset) => {
                for root in self.roots(props) {
                    let first = self.edit.undo.iter().find_map(|c| match c {
                        Change::Transform(moves) => moves.iter().find(|m| m.0 == root).map(|m| m.1),
                        _ => None,
                    });
                    if let Some(first) = first {
                        self.stage(props, root, first);
                    }
                }
            }
            Some(Request::Undo) => {
                status = Some(if self.undo(props) { "Prop Undo" } else { "Nothing to undo" }.into());
            }
            Some(Request::Redo) => {
                status = Some(if self.redo(props) { "Prop Redo" } else { "Nothing to redo" }.into());
            }
            Some(Request::Ground { lean }) => {
                for root in self.roots(props) {
                    let Some(mut pose) = props.iter().find(|p| p.index == root).map(Pose::of) else { continue };
                    let Some(height) = ground(Vec2::new(pose.position.x, pose.position.z)) else { continue };
                    pose.position.y = height;
                    if lean {
                        let (yaw, _, _) = pose.rotation.to_euler(EulerRot::YXZ);
                        let up = slope_normal(ground, pose.position);
                        pose.rotation = (Quat::from_rotation_arc(Vec3::Y, up) * Quat::from_rotation_y(yaw)).normalize();
                    }
                    self.stage(props, root, pose);
                }
            }
            Some(Request::Delete) => {
                self.commit(props);
                let group: Vec<usize> = self.roots(props).into_iter().flat_map(|root| members(props, root))
                    .collect::<BTreeSet<usize>>().into_iter()
                    .filter(|i| !self.edit.removed.contains(i)).collect();
                if !group.is_empty() {
                    status = Some(format!("Deleted {} prop(s)", group.len()));
                    self.set_removed(&group, true);
                    self.record(Change::Removed(group));
                }
            }
            Some(Request::Duplicate) => {
                self.commit(props);
                let copies = self.duplicate(props, entities);
                if let Some(&first) = copies.first() {
                    self.edit.select_only(Some(first));
                    self.edit.others.extend(copies.iter().skip(1));
                    status = Some(format!("{} prop(s) duplicated", copies.len()));
                }
            }
            None => {}
        }

        let spin = std::mem::take(&mut self.edit.spin);
        if spin != 0.0 && !self.edit.locked && let Some(mut pose) = self.selected_pose(props) {
            pose.rotation = (Quat::from_rotation_y(spin) * pose.rotation).normalize();
            self.change(props, pose, None);
            self.edit.spin_hold = 20;
        } else {
            self.edit.spin_hold = self.edit.spin_hold.saturating_sub(1);
        }

        let mut mouse = mouse;
        // The finished scatter stroke becomes one undo step.
        if !mouse.down && !self.edit.scatter.stroke.is_empty() {
            let added = std::mem::take(&mut self.edit.scatter.stroke);
            status = Some(format!("Scattered {} prop(s)", added.len()));
            self.record(Change::Added(added));
        }
        if self.edit.scatter.enabled && self.edit.placement.model.is_some() {
            self.update_ghost(None);
            let spot = mouse.pointer.filter(|_| mouse.over && !mouse.alt)
                .and_then(|p| view.ray(p)).and_then(terrain_hit);
            if let Some(centre) = spot {
                draw_circle(painter, view, centre, self.edit.scatter.radius, ground);
                if mouse.down {
                    if let Some(text) = self.scatter(props, entities, centre, ground, blocked) {
                        status = Some(text);
                    }
                }
                return status;
            }
        }
        let placing = self.edit.placement.model.is_some();
        // Alt+drag on the ground sizes what is about to be placed.
        if placing && mouse.alt && mouse.pressed && mouse.over && self.edit.ghost_scale.is_none() {
            let on_object = mouse.pointer.and_then(|p| view.ray(p)).is_some_and(|ray| {
                let terrain = terrain_hit(ray).map(|h| h.distance(ray.origin));
                self.pick(ray).is_some_and(|p| terrain.is_none_or(|t| p.1 < t + 2.0))
            });
            if !on_object {
                self.edit.ghost_scale = mouse.pointer.map(|p| (p, self.edit.placement.scale));
                mouse.pressed = false;
            }
        }
        if let Some((from, start)) = self.edit.ghost_scale {
            match mouse.pointer.filter(|_| mouse.down && placing) {
                Some(pointer) => {
                    // Right or up grows, left or down shrinks.
                    let d = pointer - from;
                    self.edit.placement.scale = (start * ((d.x - d.y) * 0.008).exp()).clamp(0.1, 20.0);
                    status = Some(format!("Size x{:.2}", self.edit.placement.scale));
                    mouse.pressed = false;
                }
                None => self.edit.ghost_scale = None,
            }
        }
        let hit = mouse.pointer.filter(|_| placing && mouse.over)
            .and_then(|p| view.ray(p)).and_then(terrain_hit);
        let spot = hit.map(|hit| self.edit.placement.pose(hit, slope_normal(ground, hit)));
        if self.edit.placement.set.is_some() {
            self.update_ghost(None);
            self.update_set_ghosts(hit, ground);
            if let Some(hit) = hit {
                if mouse.pressed && !mouse.alt {
                    if let Some(count) = self.place_set(props, hit, ground, entities) {
                        status = Some(format!("Placed a set of {count} object(s) at {:.1} / {:.1}", hit.x, hit.z));
                    }
                }
            }
        } else {
            self.update_ghost(spot);
            if let Some(pose) = spot {
                if mouse.pressed && !mouse.alt {
                    if let Some(index) = self.place(props, pose, entities) {
                        status = Some(format!("Placed #{index} at {:.1} / {:.1} / {:.1}",
                            pose.position.x, pose.position.y, pose.position.z));
                    }
                }
                if let Some(b) = self.bounds(GHOST) {
                    draw_box(painter, view, b);
                }
            }
        }
        if placing {
            // Alt-click still reaches the pick below to take another model.
            mouse.pressed &= mouse.alt;
        }
        let gizmo = self.selected_pose(props).map(|pose| (pose, view.arm(pose.position)));
        let hovered = mouse.pointer.zip(gizmo).filter(|_| !self.edit.locked)
            .and_then(|(p, (pose, arm))| handle_at(view, self.edit.mode, pose.position, arm, p));

        if !mouse.down {
            // Alt-click without dragging takes the model for placing.
            if let Some(drag) = self.edit.drag.take()
                && drag.handle == Handle::Stretch
                && mouse.pointer.is_some_and(|p| p.distance(drag.pointer) <= 3.0)
                && let Some(model) = self.edit.selected.and_then(|i| props.iter().find(|r| r.index == i))
                    .and_then(|r| r.model_path.clone()) {
                self.edit.start_placing(model);
            }
        }
        if let Some(pointer) = mouse.pointer {
            if mouse.pressed {
                if !mouse.shift && !mouse.alt && let (Some(handle), Some((pose, _))) = (hovered, gizmo) {
                    self.edit.drag = Some(start_drag(view, handle, pose, pointer));
                } else if let Some(ray) = view.ray(pointer).filter(|_| mouse.over) {
                    self.commit(props);
                    let terrain = terrain_hit(ray).map(|h| h.distance(ray.origin));
                    // A prop may sit a little inside the ground and still be clickable.
                    let picked = self.pick(ray).filter(|p| terrain.is_none_or(|t| p.1 < t + 2.0));
                    match picked.map(|p| p.0) {
                        Some(index) if mouse.shift => self.edit.toggle(index),
                        // Alt on an object: drag to resize it (or the selection).
                        Some(index) if mouse.alt => {
                            if self.edit.chosen().contains(&index) {
                                if self.edit.selected != Some(index) {
                                    self.edit.toggle(index);
                                    self.edit.toggle(index);
                                }
                            } else {
                                self.edit.placement.model = None;
                                self.edit.select_only(Some(index));
                            }
                            if let Some(pose) = self.selected_pose(props).filter(|_| !self.edit.locked) {
                                self.edit.drag = Some(start_drag(view, Handle::Stretch, pose, pointer));
                            }
                        }
                        Some(index) => self.edit.select_only(Some(index)),
                        None => {
                            if !mouse.shift { self.edit.select_only(None); }
                            // A drag over empty ground draws the selection rectangle.
                            if !mouse.alt && self.edit.placement.model.is_none() {
                                self.edit.frame_from = Some(pointer);
                            }
                        }
                    }
                    status = Some(match (self.edit.chosen().len(),
                        self.edit.selected.and_then(|i| props.iter().find(|p| p.index == i))) {
                        (1, Some(prop)) => format!("Selected prop #{}: {}", prop.index, short_name(prop)),
                        (0, _) => "No prop selected".into(),
                        (n, _) => format!("{n} objects selected"),
                    });
                }
            } else if let Some(drag) = self.edit.drag.filter(|d| pointer.distance(d.pointer) > 0.5) {
                if let Some(pose) = drag_pose(view, drag, pointer, ground, self.edit.stick_to_ground) {
                    let follow = self.edit.stick_to_ground && drag.handle == Handle::Ground;
                    self.change(props, pose, follow.then_some(ground));
                    status = Some(format!("XYZ {:.2} / {:.2} / {:.2} | scale {:.3}",
                        pose.position.x, pose.position.y, pose.position.z, pose.scale));
                }
            }
        }
        if !mouse.down && !keyboard_busy && self.edit.spin_hold == 0 {
            self.commit(props);
        }

        if let Some(from) = self.edit.frame_from
            && let Some(to) = mouse.pointer {
            let rect = egui::Rect::from_two_pos(from, to);
            let dragged = rect.width().max(rect.height()) > 4.0;
            if mouse.down {
                if dragged {
                    painter.rect(rect, 0.0, egui::Color32::from_rgba_unmultiplied(80, 160, 255, 30),
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(120, 190, 255)), egui::StrokeKind::Middle);
                }
            } else {
                self.edit.frame_from = None;
                if dragged {
                    let found: Vec<usize> = self.roots.iter()
                        .filter(|r| !r.5 && *r.3 != Visibility::Hidden && r.1.index != GHOST
                            && !self.edit.removed.contains(&r.1.index)
                            && view.screen(r.2.translation).is_some_and(|p| rect.contains(p)))
                        .map(|r| r.1.index).collect();
                    for index in found {
                        if self.edit.selected.is_none() {
                            self.edit.selected = Some(index);
                        } else if self.edit.selected != Some(index) {
                            self.edit.others.insert(index);
                        }
                    }
                    status = Some(format!("{} objects selected", self.edit.chosen().len()));
                }
            }
        }

        // Boxes of the whole selection, the gizmo on its first object.
        for index in self.edit.chosen().into_iter().skip(1).take(300) {
            if let Some(b) = self.bounds(index) {
                draw_box(painter, view, b);
            }
        }
        if let Some(index) = self.edit.selected {
            if let Some(b) = self.bounds(index) {
                draw_box(painter, view, b);
            }
            if let Some(pose) = self.selected_pose(props) {
                let active = self.edit.drag.map(|d| d.handle).or(hovered);
                draw(painter, view, self.edit.mode, pose.position, view.arm(pose.position), active);
            }
        }
        status
    }
}

fn drag_pose(view: &View, drag: Drag, pointer: egui::Pos2,
             ground: &dyn Fn(Vec2) -> Option<f32>, stick: bool) -> Option<Pose> {
    let ray = view.ray(pointer)?;
    let mut pose = drag.start;
    match drag.handle {
        Handle::Axis(i) => {
            pose.position += AXES[i] * (axis_parameter(ray, drag.start.position, AXES[i]) - drag.along);
        }
        Handle::Ground => {
            pose.position += plane_hit(ray, drag.start.position, Vec3::Y)? - drag.hit;
            if stick {
                let flat = |p: Vec3| Vec2::new(p.x, p.z);
                if let (Some(old), Some(new)) = (ground(flat(drag.start.position)), ground(flat(pose.position))) {
                    pose.position.y = drag.start.position.y + new - old;
                }
            }
        }
        Handle::Ring(i) => {
            let axis = AXES[i];
            // Seen edge-on the ring plane gives no stable point: use the screen angle.
            let angle = if ray.direction.dot(axis).abs() > 0.2 {
                let from = drag.hit - drag.start.position;
                let to = plane_hit(ray, drag.start.position, axis)? - drag.start.position;
                from.cross(to).dot(axis).atan2(from.dot(to))
            } else {
                let centre = view.screen(drag.start.position)?;
                let (a, b) = (drag.pointer - centre, pointer - centre);
                let turn = (a.x * b.y - a.y * b.x).atan2(a.x * b.x + a.y * b.y);
                // Screen y grows downwards.
                let towards = view.camera_transform.translation() - drag.start.position;
                if axis.dot(towards) >= 0.0 { -turn } else { turn }
            };
            pose.rotation = (Quat::from_axis_angle(axis, angle) * drag.start.rotation).normalize();
        }
        Handle::Stretch => {
            // Right or up grows, left or down shrinks.
            let d = pointer - drag.pointer;
            pose.scale = (drag.start.scale * ((d.x - d.y) * 0.008).exp()).clamp(0.05, 100.0);
        }
        Handle::Scale => {
            let centre = view.screen(drag.start.position)?;
            let factor = pointer.distance(centre) / drag.pointer.distance(centre).max(GRAB);
            pose.scale = (drag.start.scale * factor).clamp(0.05, 100.0);
        }
    }
    pose.position.is_finite().then_some(pose)
}

fn start_drag(view: &View, handle: Handle, pose: Pose, pointer: egui::Pos2) -> Drag {
    let (along, hit) = view.ray(pointer).map_or((0.0, pose.position), |ray| match handle {
        Handle::Axis(i) => (axis_parameter(ray, pose.position, AXES[i]), pose.position),
        Handle::Ground => (0.0, plane_hit(ray, pose.position, Vec3::Y).unwrap_or(pose.position)),
        Handle::Ring(i) => (0.0, plane_hit(ray, pose.position, AXES[i]).unwrap_or(pose.position)),
        Handle::Scale | Handle::Stretch => (0.0, pose.position),
    });
    Drag { handle, start: pose, pointer, along, hit }
}

/// The same gizmo for things that are not AREA props (creatures).
#[derive(Default)]
pub struct Gizmo {
    drag: Option<Drag>,
}
impl Gizmo {
    pub fn dragging(&self) -> bool { self.drag.is_some() }

    /// Draw and drag one frame. Returns the new pose while dragging, and whether
    /// the pointer is on a handle (so that a click must not select something).
    pub fn frame(&mut self, view: &View, mouse: &Mouse, painter: &egui::Painter, pose: Pose,
                 mode: Mode, locked: bool, stick: bool, ground: &dyn Fn(Vec2) -> Option<f32>)
                 -> (Option<Pose>, bool) {
        let arm = view.arm(pose.position);
        let hovered = mouse.pointer.filter(|_| !locked)
            .and_then(|p| handle_at(view, mode, pose.position, arm, p));
        if !mouse.down {
            self.drag = None;
        }
        let mut moved = None;
        if let Some(pointer) = mouse.pointer {
            if mouse.pressed {
                self.drag = hovered.map(|handle| start_drag(view, handle, pose, pointer));
            } else if let Some(drag) = self.drag.filter(|d| pointer.distance(d.pointer) > 0.5) {
                moved = drag_pose(view, drag, pointer, ground, stick);
            }
        }
        let shown = moved.unwrap_or(pose);
        let active = self.drag.map(|d| d.handle).or(hovered);
        draw(painter, view, mode, shown.position, view.arm(shown.position), active);
        (moved, active.is_some())
    }
}

/// The bar under the view with the numbers of the selection, as the client's
/// editor has it. Returns whether a value was changed.
pub fn manipulator(ctx: &egui::Context, view_rect: egui::Rect, edit: &mut PropEdit, pose: &mut Pose,
                   can_scale: bool) -> bool {
    let mut changed = false;
    egui::Area::new(egui::Id::new("manipulator"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(view_rect.center_bottom() - egui::vec2(0.0, 8.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        for (mode, label) in Mode::ALL {
                            ui.add_enabled_ui(can_scale || mode != Mode::Scale, |ui| {
                                ui.selectable_value(&mut edit.mode, mode, label);
                            });
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.checkbox(&mut edit.locked, "Lock");
                        ui.checkbox(&mut edit.stick_to_ground, "Follow ground");
                    });
                    ui.separator();
                    ui.add_enabled_ui(!edit.locked, |ui| {
                        ui.horizontal(|ui| {
                            egui::Grid::new("manipulator-values").num_columns(4).show(ui, |ui| {
                                let (y, x, z) = pose.rotation.to_euler(EulerRot::YXZ);
                                let mut degrees = [x.to_degrees(), y.to_degrees(), z.to_degrees()];
                                let mut turned = false;
                                for (i, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                                    ui.colored_label(AXIS_COLORS[i], name);
                                    changed |= ui.add(egui::DragValue::new(&mut pose.position[i])
                                        .speed(0.1).max_decimals(2)).changed();
                                    turned |= ui.add(egui::DragValue::new(&mut degrees[i])
                                        .speed(0.5).max_decimals(2).suffix("\u{b0}")).changed();
                                    if i == 0 {
                                        ui.add_enabled_ui(can_scale, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label("Scale");
                                                changed |= ui.add(egui::DragValue::new(&mut pose.scale)
                                                    .speed(0.01).range(0.05..=100.0).max_decimals(3)).changed();
                                            });
                                        });
                                    }
                                    ui.end_row();
                                }
                                if turned {
                                    pose.rotation = Quat::from_euler(EulerRot::YXZ, degrees[1].to_radians(),
                                        degrees[0].to_radians(), degrees[2].to_radians());
                                    changed = true;
                                }
                            });
                        });
                    });
                });
            });
        });
    changed
}

pub fn short_name(prop: &AreaProp) -> &str {
    prop.model_path.as_deref()
        .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p))
        .unwrap_or("<group>")
}

/// Saved arrangements: keep the selection as a set, put a set down again.
fn sets_panel(ui: &mut egui::Ui, edit: &mut PropEdit) {
    let count = edit.chosen().len();
    egui::CollapsingHeader::new("Object sets").id_salt("paraworld-prop-sets").show(ui, |ui| {
        ui.small("Select several objects, name them, save: one click then places them all.");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut edit.sets.name).hint_text("Name").desired_width(110.0));
            if ui.add_enabled(count > 0, egui::Button::new(format!("Save {count} selected"))).clicked() {
                edit.sets.save_requested = true;
            }
        });
        let mut place = None;
        let mut remove = None;
        for set in edit.sets.all() {
            ui.horizontal(|ui| {
                ui.label(format!("{} ({})", set.name, set.items.len()));
                if ui.small_button("Place").clicked() { place = Some(set.clone()); }
                if ui.small_button("x").on_hover_text("Delete the set").clicked() { remove = Some(set.name.clone()); }
            });
        }
        if let Some(set) = place { edit.start_placing_set(set); }
        if let Some(name) = remove { edit.sets.remove(&name); }
        if !edit.sets.message.is_empty() {
            ui.colored_label(egui::Color32::DARK_RED, edit.sets.message.as_str());
        }
    });
}

/// Side panel of the selection. Changes are requested, the viewport applies them.
pub fn panel(ui: &mut egui::Ui, edit: &mut PropEdit, props: &[AreaProp], editable: bool) {
    ui.label(egui::RichText::new("Selected Prop").strong().size(10.0));
    if !editable {
        ui.small("Editing needs an open AREA or zone (not a model preview).");
        return;
    }
    sets_panel(ui, edit);
    if let Some(model) = edit.placement.model.clone() {
        ui.group(|ui| {
            ui.colored_label(egui::Color32::DARK_GREEN,
                format!("Placing: {}", model.rsplit(['/', '\\']).next().unwrap_or(&model)));
            ui.small("Click on the ground | R turns 15° | Alt+Drag sizes | Alt+Click an object takes its model");
            if let Some(set) = &edit.placement.set {
                ui.colored_label(egui::Color32::DARK_GREEN,
                    format!("Set \"{}\": {} objects go down with every click", set.name, set.items.len()));
            }
            let p = &mut edit.placement;
            ui.checkbox(&mut p.align_to_slope, "Align to slope");
            ui.checkbox(&mut p.random_yaw, "Random rotation");
            ui.add(egui::Slider::new(&mut p.yaw, 0.0..=360.0).suffix("°").text("Yaw"));
            ui.add(egui::Slider::new(&mut p.scale, 0.1..=20.0).logarithmic(true).text("Scale"));
            ui.add(egui::Slider::new(&mut p.vary, 0.0..=0.5).text("Size variation"));
            ui.separator();
            let current = p.model.clone();
            let s = &mut edit.scatter;
            ui.checkbox(&mut s.enabled, "Scatter brush")
                .on_hover_text("Drag over the ground to strew props.");
            if s.enabled {
                ui.checkbox(&mut s.erase, "Erase these models instead");
                ui.add(egui::Slider::new(&mut s.radius, 2.0..=60.0).suffix(" m").text("Radius"));
                ui.add(egui::Slider::new(&mut s.spacing, 0.5..=30.0).logarithmic(true).suffix(" m").text("Spacing"));
                ui.add(egui::Slider::new(&mut s.max_slope, 5.0..=90.0).suffix("°").text("Max slope"));
                ui.horizontal(|ui| {
                    if ui.button("Add model to mix").clicked() && let Some(model) = current.clone()
                        && !s.mix.iter().any(|m| same_model(m, &model)) {
                        s.mix.push(model);
                    }
                    if !s.mix.is_empty() && ui.button("Clear mix").clicked() {
                        s.mix.clear();
                    }
                });
                for model in &s.mix {
                    ui.small(model.rsplit(['/', '\\']).next().unwrap_or(model));
                }
            }
            if ui.button("Stop placing (Esc)").clicked() {
                edit.placement.model = None;
            }
        });
    }
    let selected = edit.selected.filter(|i| !edit.is_removed(*i))
        .and_then(|i| props.iter().find(|p| p.index == i));
    if let Some(prop) = selected {
        let count = edit.chosen().len();
        if count > 1 {
            ui.label(egui::RichText::new(format!("{count} objects selected")).strong());
            ui.checkbox(&mut edit.as_group, "Turn and scale as one group")
                .on_hover_text("Off: every object turns and grows where it stands. Moving is always together.");
            ui.small("The values below are those of the object with the gizmo.");
        }
        ui.monospace(format!("#{} {}", prop.index, short_name(prop)));
        let group = members(props, prop.index).len() - 1;
        if group > 0 {
            ui.small(format!("Group: {group} child prop(s) move with it"));
        }
        if prop.parent_id() != 0 {
            if let Some(parent) = props.iter().find(|p| p.id() == prop.parent_id()) {
                if ui.button("Select parent group").clicked() {
                    edit.request = Some(Request::Select(parent.index));
                }
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Focus (F)").clicked() { edit.request = Some(Request::Focus); }
            if ui.button("Reset").clicked() { edit.request = Some(Request::Reset); }
            if ui.button("Deselect (Esc)").clicked() { edit.request = Some(Request::Deselect); }
        });
        exact_values(ui, edit, Pose::of(prop));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Duplicate (V)").clicked() { edit.request = Some(Request::Duplicate); }
            if ui.button("Delete (Del)").clicked() { edit.request = Some(Request::Delete); }
            if let Some(model) = prop.model_path.clone() {
                if ui.button("Place more").clicked() { edit.start_placing(model); }
            }
        });
    } else {
        ui.small("Click selects | Shift+Click adds | drag over empty ground: rectangle | \
            Alt+Drag resizes | Shift+Wheel turns");
    }
    ui.horizontal(|ui| {
        if ui.add_enabled(edit.changes() > 0, egui::Button::new("Undo")).clicked() {
            edit.request = Some(Request::Undo);
        }
        if ui.add_enabled(edit.can_redo(), egui::Button::new("Redo")).clicked() {
            edit.request = Some(Request::Redo);
        }
    });
    if edit.changes() > 0 {
        ui.small(format!("{} prop change(s), written with Save (Ctrl+S).", edit.changes()));
    }
}

/// A change to apply on top of where the object is.
#[derive(Clone, Copy, Default)]
struct Adjust {
    /// Metres east, up and south.
    shift: [f32; 3],
    /// Degrees: yaw, pitch, roll.
    turn: [f32; 3],
    /// Percent more or less.
    scale: f32,
}

impl Adjust {
    fn on(&self, mut pose: Pose) -> Pose {
        pose.position += Vec3::from_array(self.shift);
        let [yaw, pitch, roll] = self.turn.map(f32::to_radians);
        let (y, p, r) = pose.rotation.to_euler(EulerRot::YXZ);
        pose.rotation = Quat::from_euler(EulerRot::YXZ, y + yaw, p + pitch, r + roll);
        pose.scale = (pose.scale * (1.0 + self.scale / 100.0)).clamp(0.05, 100.0);
        pose
    }
}

/// A number with a step down and up.
fn stepped(ui: &mut egui::Ui, name: &str, value: &mut f32, step: f32, decimals: usize) -> bool {
    let before = *value;
    ui.label(name);
    ui.add(egui::DragValue::new(value).speed(step / 10.0).max_decimals(decimals));
    ui.horizontal(|ui| {
        if ui.small_button("-").clicked() { *value -= step; }
        if ui.small_button("+").clicked() { *value += step; }
    });
    ui.end_row();
    *value != before
}

/// Exact position, turn and size of the selected object.
fn exact_values(ui: &mut egui::Ui, edit: &mut PropEdit, pose: Pose) {
    let locked = edit.locked;
    egui::CollapsingHeader::new("Move absolute").id_salt("paraworld-prop-absolute").show(ui, |ui| {
        ui.add_enabled_ui(!locked, |ui| {
            let mut next = pose;
            let (yaw, pitch, roll) = pose.rotation.to_euler(EulerRot::YXZ);
            let mut turn = [yaw.to_degrees(), pitch.to_degrees(), roll.to_degrees()];
            let mut percent = pose.scale * 100.0;
            let (mut moved, mut turned, mut sized) = (false, false, false);
            egui::Grid::new("paraworld-prop-absolute-grid").num_columns(3).show(ui, |ui| {
                moved |= stepped(ui, "X", &mut next.position.x, 0.5, 3);
                moved |= stepped(ui, "Height", &mut next.position.y, 0.25, 3);
                moved |= stepped(ui, "Z", &mut next.position.z, 0.5, 3);
                turned |= stepped(ui, "Yaw", &mut turn[0], 15.0, 2);
                turned |= stepped(ui, "Pitch", &mut turn[1], 5.0, 2);
                turned |= stepped(ui, "Roll", &mut turn[2], 5.0, 2);
                sized |= stepped(ui, "Scale %", &mut percent, 5.0, 1);
            });
            if turned {
                let [yaw, pitch, roll] = turn.map(f32::to_radians);
                next.rotation = Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll);
            }
            if sized { next.scale = (percent / 100.0).clamp(0.05, 100.0); }
            if moved || turned || sized { edit.request = Some(Request::Set(next)); }
            ui.horizontal(|ui| {
                if ui.button("Copy values").clicked() { edit.copied_pose = Some(pose); }
                if ui.add_enabled(edit.copied_pose.is_some(), egui::Button::new("Paste and set"))
                    .on_hover_text("Position, rotation and scale of the copied object.").clicked()
                    && let Some(copied) = edit.copied_pose {
                    edit.request = Some(Request::Set(copied));
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Drop to ground").clicked() { edit.request = Some(Request::Ground { lean: false }); }
                if ui.button("Lean with terrain").clicked() { edit.request = Some(Request::Ground { lean: true }); }
            });
        });
    });
    egui::CollapsingHeader::new("Adjust by").id_salt("paraworld-prop-adjust").show(ui, |ui| {
        ui.add_enabled_ui(!locked, |ui| {
            let a = &mut edit.adjust;
            egui::Grid::new("paraworld-prop-adjust-grid").num_columns(3).show(ui, |ui| {
                stepped(ui, "East (m)", &mut a.shift[0], 0.5, 3);
                stepped(ui, "Up (m)", &mut a.shift[1], 0.25, 3);
                stepped(ui, "South (m)", &mut a.shift[2], 0.5, 3);
                stepped(ui, "Yaw", &mut a.turn[0], 15.0, 2);
                stepped(ui, "Pitch", &mut a.turn[1], 5.0, 2);
                stepped(ui, "Roll", &mut a.turn[2], 5.0, 2);
                stepped(ui, "Scale (+%)", &mut a.scale, 5.0, 1);
            });
            ui.horizontal(|ui| {
                if ui.button("Apply").clicked() { edit.request = Some(Request::Set(edit.adjust.on(pose))); }
                if ui.button("Zero").clicked() { edit.adjust = Adjust::default(); }
            });
        });
    });
}

/// The pose of another selected object when the gizmo's goes from `from` to `to`.
fn companion(pose: Pose, from: Pose, to: Pose, as_group: bool) -> Pose {
    if as_group {
        return pose.follow(from, to);
    }
    Pose {
        position: pose.position + to.position - from.position,
        rotation: (to.rotation * from.rotation.inverse() * pose.rotation).normalize(),
        scale: (pose.scale * to.scale / from.scale.max(1e-3)).clamp(0.05, 100.0),
    }
}

/// Brush outline lying on the ground.
fn draw_circle(painter: &egui::Painter, view: &View, centre: Vec3, radius: f32,
               ground: &dyn Fn(Vec2) -> Option<f32>) {
    let stroke = egui::Stroke::new(1.5, HIGHLIGHT);
    let at = |i: usize| {
        let p = Vec2::new(centre.x, centre.z) + Vec2::from_angle(i as f32 / 64.0 * std::f32::consts::TAU) * radius;
        view.screen(Vec3::new(p.x, ground(p).unwrap_or(centre.y) + 0.2, p.y))
    };
    for i in 0..64 {
        if let (Some(a), Some(b)) = (at(i), at(i + 1)) {
            painter.line_segment([a, b], stroke);
        }
    }
}

fn draw_box(painter: &egui::Painter, view: &View, b: [Vec3; 8]) {
    let stroke = egui::Stroke::new(1.0, HIGHLIGHT);
    for (a, c) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7),
                   (0, 4), (1, 5), (2, 6), (3, 7)] {
        if let (Some(a), Some(c)) = (view.screen(b[a]), view.screen(b[c])) {
            painter.line_segment([a, c], stroke);
        }
    }
}

/// Terrain normal from the heights half a metre around `at`.
fn slope_normal(ground: &dyn Fn(Vec2) -> Option<f32>, at: Vec3) -> Vec3 {
    let height = |dx: f32, dz: f32| ground(Vec2::new(at.x + dx, at.z + dz)).unwrap_or(at.y);
    Vec3::new(height(-0.5, 0.0) - height(0.5, 0.0), 1.0, height(0.0, -0.5) - height(0.0, 0.5)).normalize()
}

/// The fields a client record has when no prop of the model is around to copy.
fn default_record(model: &str) -> [u8; 104] {
    let lower = model.to_ascii_lowercase();
    let kind: u32 = if lower.ends_with(".i3") { 1 } else if lower.ends_with(".dgn") { 3 } else { 0 };
    let mut record = [0; 104];
    record[16..20].copy_from_slice(&kind.to_le_bytes());
    record[84..88].copy_from_slice(&u32::MAX.to_le_bytes());
    record
}

fn set_links(record: &mut [u8; 104], id: u32, parent: u32) {
    record[0..16].fill(0);
    record[0..4].copy_from_slice(&id.to_le_bytes());
    record[4..8].copy_from_slice(&parent.to_le_bytes());
}

fn same_model(a: &str, b: &str) -> bool {
    a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"))
}

fn segment_distance(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

fn ring(centre: Vec3, axis: Vec3, radius: f32) -> impl Iterator<Item = Vec3> {
    let (u, v) = axis.any_orthonormal_pair();
    (0..=64).map(move |i| {
        let a = i as f32 / 64.0 * std::f32::consts::TAU;
        centre + (u * a.cos() + v * a.sin()) * radius
    })
}

fn handle_at(view: &View, mode: Mode, pivot: Vec3, arm: f32, pointer: egui::Pos2) -> Option<Handle> {
    let centre = view.screen(pivot)?;
    match mode {
        Mode::Select => None,
        Mode::Move => {
            if pointer.distance(centre) < GRAB + 2.0 {
                return Some(Handle::Ground);
            }
            nearest((0..3).filter_map(|i| {
                Some((Handle::Axis(i), segment_distance(pointer, centre, view.screen(pivot + AXES[i] * arm)?)))
            }))
        }
        Mode::Rotate => nearest((0..3).filter_map(|i| {
            let points: Vec<_> = ring(pivot, AXES[i], arm).filter_map(|p| view.screen(p)).collect();
            points.windows(2).map(|w| segment_distance(pointer, w[0], w[1]))
                .min_by(f32::total_cmp).map(|d| (Handle::Ring(i), d))
        })),
        Mode::Scale => {
            let reach = (0..3).filter_map(|i| view.screen(pivot + AXES[i] * arm))
                .map(|p| p.distance(centre)).fold(20.0, f32::max);
            (pointer.distance(centre) < reach + GRAB).then_some(Handle::Scale)
        }
    }
}

fn nearest(candidates: impl Iterator<Item = (Handle, f32)>) -> Option<Handle> {
    candidates.filter(|c| c.1 < GRAB).min_by(|a, b| a.1.total_cmp(&b.1)).map(|c| c.0)
}

fn draw(painter: &egui::Painter, view: &View, mode: Mode, pivot: Vec3, arm: f32, active: Option<Handle>) {
    let Some(centre) = view.screen(pivot) else { return };
    let style = |handle: Handle, color: egui::Color32| {
        if active == Some(handle) { egui::Stroke::new(4.0, HIGHLIGHT) } else { egui::Stroke::new(2.5, color) }
    };
    match mode {
        Mode::Select => {
            painter.circle_stroke(centre, 6.0, egui::Stroke::new(1.5, HIGHLIGHT));
        }
        Mode::Move => {
            for i in 0..3 {
                if let Some(tip) = view.screen(pivot + AXES[i] * arm) {
                    let stroke = style(Handle::Axis(i), AXIS_COLORS[i]);
                    painter.line_segment([centre, tip], stroke);
                    painter.circle_filled(tip, 5.0, stroke.color);
                }
            }
            painter.circle_filled(centre, 6.0, style(Handle::Ground, egui::Color32::WHITE).color);
        }
        Mode::Rotate => {
            for i in 0..3 {
                let points: Vec<_> = ring(pivot, AXES[i], arm).filter_map(|p| view.screen(p)).collect();
                painter.line(points, style(Handle::Ring(i), AXIS_COLORS[i]));
            }
        }
        Mode::Scale => {
            for i in 0..3 {
                if let Some(tip) = view.screen(pivot + AXES[i] * arm) {
                    let stroke = style(Handle::Scale, AXIS_COLORS[i]);
                    painter.line_segment([centre, tip], stroke);
                    painter.rect_filled(egui::Rect::from_center_size(tip, egui::vec2(9.0, 9.0)), 0.0, stroke.color);
                }
            }
            painter.circle_filled(centre, 5.0, egui::Color32::WHITE);
        }
    }
}

fn corners(low: Vec3, high: Vec3) -> [Vec3; 8] {
    std::array::from_fn(|i| Vec3::new(
        if i & 1 == 0 { low.x } else { high.x },
        if i & 2 == 0 { low.y } else { high.y },
        if i & 4 == 0 { low.z } else { high.z },
    ))
}

/// Parameter on the line `pivot + t * axis` closest to the ray.
fn axis_parameter(ray: Ray3d, pivot: Vec3, axis: Vec3) -> f32 {
    let w = pivot - ray.origin;
    let b = axis.dot(*ray.direction);
    let denominator = (1.0 - b * b).max(1e-4);
    (b * ray.direction.dot(w) - axis.dot(w)) / denominator
}

fn plane_hit(ray: Ray3d, point: Vec3, normal: Vec3) -> Option<Vec3> {
    let along = ray.direction.dot(normal);
    if along.abs() < 1e-4 {
        return None;
    }
    let t = (point - ray.origin).dot(normal) / along;
    (t > 0.0).then(|| ray.origin + *ray.direction * t)
}

fn ray_box(origin: Vec3, direction: Vec3, low: Vec3, high: Vec3) -> Option<f32> {
    let inverse = direction.recip();
    let (a, b) = ((low - origin) * inverse, (high - origin) * inverse);
    let near = a.min(b).max_element();
    let far = a.max(b).min_element();
    (far >= near.max(0.0)).then_some(near.max(0.0))
}

/// Moeller-Trumbore without back face culling: foliage cards are two sided.
fn ray_triangle(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e1, e2) = (b - a, c - a);
    let p = direction.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = origin - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = direction.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

fn ray_mesh(mesh: &Mesh, origin: Vec3, direction: Vec3) -> Option<f32> {
    let VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else { return None };
    let at = |i: usize| positions.get(i).map(|&p| Vec3::from_array(p));
    let test = |t: [usize; 3]| ray_triangle(origin, direction, at(t[0])?, at(t[1])?, at(t[2])?);
    match mesh.indices()? {
        Indices::U32(list) => list.chunks_exact(3)
            .filter_map(|t| test([t[0] as usize, t[1] as usize, t[2] as usize])).min_by(f32::total_cmp),
        Indices::U16(list) => list.chunks_exact(3)
            .filter_map(|t| test([t[0] as usize, t[1] as usize, t[2] as usize])).min_by(f32::total_cmp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_objects_follow_the_gizmo() {
        let pose = |x: f32, scale: f32| Pose { position: Vec3::new(x, 0.0, 0.0), rotation: Quat::IDENTITY, scale };
        let (from, to) = (pose(0.0, 1.0), pose(2.0, 2.0));
        // Each where it stands: moved as far, grown by the same factor.
        let each = companion(pose(10.0, 3.0), from, to, false);
        assert_eq!((each.position.x, each.scale), (12.0, 6.0));
        // As one group the distances grow with it.
        assert_eq!(companion(pose(10.0, 3.0), from, to, true).position.x, 22.0);

        let mut edit = PropEdit::default();
        edit.toggle(4);
        edit.toggle(7);
        assert_eq!((edit.selected, edit.chosen()), (Some(7), vec![7, 4]));
        edit.toggle(7);
        assert_eq!(edit.chosen(), [4]);
        edit.toggle(4);
        assert_eq!(edit.selected, None);
    }

    #[test]
    fn a_child_keeps_its_place_in_a_moved_group() {
        let from = Pose { position: Vec3::new(10.0, 0.0, 0.0), rotation: Quat::IDENTITY, scale: 1.0 };
        let to = Pose { position: Vec3::new(20.0, 5.0, 0.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), scale: 2.0 };
        let child = Pose { position: Vec3::new(11.0, 0.0, 0.0), rotation: Quat::IDENTITY, scale: 0.5 };
        let moved = child.follow(from, to);
        assert!(moved.position.abs_diff_eq(Vec3::new(20.0, 5.0, -2.0), 1e-4), "{}", moved.position);
        assert_eq!(moved.scale, 1.0);
        let back = moved.follow(to, from);
        assert!(back.position.abs_diff_eq(child.position, 1e-4));
        assert!(back.rotation.abs_diff_eq(child.rotation, 1e-4));
    }

    #[test]
    fn rays_hit_boxes_and_triangles_from_both_sides() {
        let (a, b, c) = (Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, -1.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        assert_eq!(ray_triangle(Vec3::Z * 5.0, -Vec3::Z, a, b, c), Some(5.0));
        assert_eq!(ray_triangle(-Vec3::Z * 5.0, Vec3::Z, a, b, c), Some(5.0));
        assert_eq!(ray_triangle(Vec3::new(3.0, 0.0, 5.0), -Vec3::Z, a, b, c), None);
        let high = Vec3::new(1.0, 1.0, 0.0);
        assert_eq!(ray_box(Vec3::Z * 5.0, -Vec3::Z, a, high), Some(5.0));
        assert_eq!(ray_box(Vec3::Z * 5.0, Vec3::Z, a, high), None);
    }

    /// Placing, duplicating, deleting and undo on real entities, without a window.
    #[test]
    fn placed_copies_and_deletions_can_be_undone() {
        use bevy::ecs::system::RunSystemOnce;
        #[derive(Resource, Default)]
        struct Records(Vec<AreaProp>, Vec<Entity>);

        fn alive(scene: &PropScene, records: &Records) -> usize {
            records.0.iter().filter(|p| !scene.edit.is_removed(p.index)).count()
        }
        let mut world = World::new();
        world.init_resource::<PropEdit>();
        world.init_resource::<Records>();
        world.init_resource::<Assets<Mesh>>();

        world.run_system_once(|mut scene: PropScene, mut records: ResMut<Records>| {
            let Records(props, entities) = &mut *records;
            scene.edit.start_placing("art/prop/a.m3".into());
            let pose = scene.edit.placement.pose(Vec3::new(1.0, 2.0, 3.0), Vec3::Y);
            assert_eq!(scene.place(props, pose, entities), Some(0));
            scene.edit.selected = Some(0);
        }).unwrap();
        world.run_system_once(|mut scene: PropScene, mut records: ResMut<Records>| {
            let Records(props, entities) = &mut *records;
            assert_eq!(scene.duplicate(props, entities), [1]);
            assert_ne!(props[0].id(), props[1].id());
            assert_eq!(props[1].model_path, props[0].model_path);
        }).unwrap();
        world.run_system_once(|mut scene: PropScene, mut records: ResMut<Records>| {
            scene.set_removed(&[1], true);
            scene.record(Change::Removed(vec![1]));
            assert_eq!(alive(&scene, &records), 1);
            assert!(scene.undo(&mut records.0));
            assert_eq!(alive(&scene, &records), 2);
            // Takes back the duplicate, then the placement.
            assert!(scene.undo(&mut records.0));
            assert!(scene.undo(&mut records.0));
            assert_eq!(alive(&scene, &records), 0);
            assert!(!scene.undo(&mut records.0));
            assert!(scene.redo(&mut records.0));
            assert_eq!(alive(&scene, &records), 1);
        }).unwrap();
        let hidden: Vec<bool> = world.run_system_once(|records: Res<Records>, roots: Query<Has<Removed>>| {
            records.1.iter().map(|&e| roots.get(e).unwrap()).collect::<Vec<_>>()
        }).unwrap();
        assert_eq!(hidden, [false, true]);
    }

    #[test]
    fn dragging_along_an_axis_follows_the_mouse_ray() {
        let ray = Ray3d::new(Vec3::new(3.0, 0.0, 10.0), Dir3::NEG_Z);
        assert!((axis_parameter(ray, Vec3::ZERO, Vec3::X) - 3.0).abs() < 1e-5);
    }
}
