//! The slice tool: choosing ground, copying, moving and placing it with all that
//! stands on it, and running filters and generators on it.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::egui;

use crate::area_ops::{self, Clip, Heights, Key, Op, OpSettings, Placement};
use crate::chunk_file;
use crate::data_tool::DataTool;
use crate::erosion::{self, Trace, Water};
use crate::prop_edit::{Gizmo, Mode, Mouse, Pose, View};
use crate::shaping::Traces;
use crate::slice_view::{Built, Look, OBJECTS};
use crate::style::{Laying, Style};
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::streaming::WorldStreaming;
use wildstar_formats::area::AreaProp;
use wildstar_formats::area::water_write::{CellWater, Surface, tile_origin};
use wildstar_formats::area::zone_write::{CellAssign, Corner, blended, same_sky};

/// Size of a copied texel in metres.
const TEXEL: f32 = 0.5;
type Layers = [(u32, f32); 4];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    #[default]
    Rectangle,
    Lasso,
    Paint,
    /// Whole map cells of 32 m.
    Cells,
}

#[derive(Clone, Copy)]
pub enum Request {
    Apply,
    Copy,
    /// Copy, and take the ground away once the piece is placed.
    Cut,
    /// Place the copy around this point.
    Paste(Vec2),
    SelectTile,
    /// The chosen texture where the water left this trace.
    PaintTrace(Traces),
    /// The generator of the panel as a new layer.
    AddLayer,
    /// New settings for the layers of one generator.
    SetGenerator(u64, OpSettings),
    RemoveGenerator(u64),
    /// Write the copy into the chunk library.
    SaveChunk,
    /// Take a chunk of the library in hand.
    LoadChunk(usize),
    DeleteChunk(usize),
    /// Put a chunk into the folder named in the panel.
    MoveChunk(usize),
    /// Paint the selection like the chosen style.
    LayStyle,
    DeleteStyle,
    /// Draw the figures of the panel into the selection.
    Figures,
    /// Dress the selection in the rock of the panel.
    Dress,
    /// Take the texture chosen in Paint: 0 to 2 for the figures, 3 to 5 for the mountain.
    TakeTexture(usize),
}

/// An object of a copy: its place relative to the middle of the copy (the
/// height stays absolute) and how far it stood above the ground.
pub struct Object {
    pub prop: AreaProp,
    pub above: f32,
}

#[derive(Default)]
pub struct Copied {
    pub clip: Clip,
    pub textures: HashMap<(i32, i32), Layers>,
    pub colors: HashMap<(i32, i32), [u8; 4]>,
    /// Vertex offsets that are holes.
    pub holes: HashSet<Key>,
    /// Texel offsets with road or clutter marks.
    pub marks: HashMap<(i32, i32), u8>,
    pub objects: Vec<Object>,
    /// Water relative to the middle and to the level of the edge.
    pub water: Vec<Surface>,
    /// WorldZone ids of the sixteen texels around each point, 0 for none.
    pub zones: HashMap<Key, [u32; 16]>,
    /// Skies of the 32 m corners in and around the piece. Cells that disagree
    /// about a corner give it several.
    pub sky: HashMap<Key, Vec<Corner>>,
    /// Second records of its objects: one over a tile border is stored in both tiles.
    pub twins: Vec<usize>,
    /// The source, for moving; empty for a chunk from a file.
    pub selection: HashSet<Key>,
}

/// What a paste brings along.
#[derive(Clone, Copy, PartialEq)]
pub struct PasteParts {
    pub height: bool,
    pub textures: bool,
    pub colors: bool,
    pub holes: bool,
    pub marks: bool,
    pub objects: bool,
    pub water: bool,
    pub zones: bool,
    pub sky: bool,
    /// Remove the objects standing on the target first.
    pub delete_existing: bool,
    /// Objects follow the new ground instead of keeping their height.
    pub snap: bool,
    /// Place on the 32 m grid of the map.
    pub grid: bool,
}

impl Default for PasteParts {
    fn default() -> Self {
        Self { height: true, textures: true, colors: true, holes: true, marks: true, objects: true,
            water: true, zones: true, sky: true,
            delete_existing: false, snap: true, grid: false }
    }
}

/// What to bring along, in one click. The other settings stay.
const PRESETS: [(&str, &str, [bool; 9]); 4] = [
    ("Everything", "Ground, looks, water, zones, sky and objects", [true; 9]),
    ("Shape", "Only the heights", [true, false, false, false, false, false, false, false, false]),
    ("Looks", "Only textures, ground colour, roads and clutter marks", [false, true, true, false, true, false, false, false, false]),
    ("Objects", "Only what stands on it", [false, false, false, false, false, true, false, false, false]),
];

impl PasteParts {
    fn flags(&mut self) -> [&mut bool; 9] {
        [&mut self.height, &mut self.textures, &mut self.colors, &mut self.holes, &mut self.marks, &mut self.objects,
            &mut self.water, &mut self.zones, &mut self.sky]
    }
}

/// What the piece in hand was worked out from: its number, the ground, place and settings.
type PieceOf = (u64, (u64, u64), Vec2, Placement, PasteParts, bool);

#[derive(Default)]
struct Preview {
    /// What it was computed from.
    of: Option<(u64, u64, OpSettings, f32)>,
    lines: Vec<(Vec3, Vec3)>,
}

/// What a water erosion was computed from: selection, ground, settings, soft edge.
type WaterOf = (u64, (u64, u64), Water, f32);

struct Eroded {
    of: WaterOf,
    heights: Arc<Heights>,
    traces: Arc<HashMap<Key, Trace>>,
}

/// Water erosion running in the background.
struct Job {
    of: WaterOf,
    worker: std::thread::JoinHandle<Option<erosion::Result>>,
    progress: Arc<std::sync::atomic::AtomicU32>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct WaterTool {
    settings: Water,
    /// Show the result on the ground.
    preview: bool,
    /// Apply as soon as it is ready.
    apply: bool,
    job: Option<Job>,
    done: Option<Eroded>,
}

impl WaterTool {
    /// Keep the result up with the settings.
    fn update(&mut self, of: WaterOf, start: impl FnOnce() -> Option<(Heights, Heights)>) {
        use std::sync::atomic::Ordering;
        if self.job.as_ref().is_some_and(|job| job.worker.is_finished()) {
            let job = self.job.take().unwrap();
            if let Ok(Some(result)) = job.worker.join() {
                self.done = Some(Eroded { of: job.of, heights: Arc::new(result.heights), traces: Arc::new(result.traces) });
            }
        }
        let wanted = (self.preview || self.apply) && self.done.as_ref().is_none_or(|d| d.of != of);
        match &self.job {
            Some(job) if !wanted || job.of != of => job.stop.store(true, Ordering::Relaxed),
            None if wanted => {
                let Some((weights, ground)) = start() else {
                    (self.preview, self.apply) = (false, false);
                    return;
                };
                let (progress, stop) = (Arc::default(), Arc::default());
                let (told, asked) = (Arc::clone(&progress), Arc::clone(&stop));
                let water = of.2;
                let worker = std::thread::spawn(move || erosion::run(&water, &weights, &ground, &told, &asked));
                self.job = Some(Job { of, worker, progress, stop });
            }
            _ => {}
        }
    }
}

#[derive(Clone, PartialEq, Default)]
enum Shelf {
    #[default]
    All,
    Favourites,
    Folder(String),
}

#[derive(Default)]
pub struct AreaTool {
    pub shape: Shape,
    pub settings: OpSettings,
    /// Soft edge of the selection in metres.
    pub feather: f32,
    pub show_preview: bool,
    pub parts: PasteParts,
    /// Where the piece placed last shows, if it does not everywhere.
    shown: Option<Heights>,
    /// Name for the next saved chunk.
    name: String,
    library: Option<Vec<chunk_file::Entry>>,
    /// Folder of the library for the next saved chunk.
    folder: String,
    search: String,
    /// What the library shows: everything, favourites or one folder.
    shelf: Shelf,
    placement: Placement,
    /// Take the source away when placing.
    pub move_source: bool,
    /// The piece is in hand: it follows the pointer or waits where it was put down.
    pub placing: bool,
    /// Where it was put down, until it is placed.
    put: Option<Vec2>,
    /// Keep it in hand after placing.
    again: bool,
    /// Which handles it shows, and the pointer is on one.
    handle: Mode,
    on_handle: bool,
    gizmo: Gizmo,
    /// Settings and height when a handle was taken.
    grip: Option<(Placement, f32)>,
    /// Counts the pieces taken in hand.
    piece: u64,
    /// The piece in hand where it would go.
    pub built: Option<Arc<Built>>,
    built_of: Option<PieceOf>,
    built_level: f32,
    /// When it was last worked out and how long that took.
    built_at: Option<(Instant, Duration)>,
    /// Heights of the map with it.
    built_heights: Arc<Heights>,
    footprint: Vec<(Vec3, Vec3)>,
    look: Option<(u64, Option<Look>)>,
    filters_open: bool,
    /// Esc was pressed: let go of what is in hand, or of the selection.
    pub release: bool,
    pub cursor: Option<Vec2>,
    pub request: Option<Request>,
    /// Generator settings while one of its sliders is held.
    pub generator_edit: Option<(u64, OpSettings)>,
    copied: Option<Copied>,
    /// Running drag: its points, and whether it adds or takes away.
    drag: Vec<Vec2>,
    adding: bool,
    removing: bool,
    preview: Preview,
    water: WaterTool,
    outline: (u64, u64, Vec<(Vec3, Vec3)>),
    /// The button for the window with the original maps was pressed.
    pub show_originals: bool,
    styles: Option<Vec<Style>>,
    /// Name of the chosen style.
    pub style: Option<String>,
    laying: Laying,
    figures: crate::figures::Settings,
    dress: crate::figures::Dress,
    /// Compare the selection with the ground of this style.
    pub compare: Option<Style>,
}

fn change(edit: &mut TerrainEdit, change: impl FnOnce(&mut HashSet<Key>)) {
    change(Arc::make_mut(&mut edit.options.masks.selection));
    edit.options.masks.serial += 1;
}

impl AreaTool {
    pub fn new() -> Self {
        Self { show_preview: true, feather: 8.0, placement: Placement { seam: 8.0, ..Default::default() }, ..Default::default() }
    }

    /// The last copy, in hand or not.
    pub fn held(&self) -> Option<&Copied> { self.copied.as_ref() }
    pub fn in_hand(&self) -> bool { self.placing && self.copied.is_some() }

    /// Take the last copy in hand again.
    pub fn take_in_hand(&mut self) -> &'static str {
        if self.copied.is_none() { return "Copy some ground first (Ctrl+C) or take a chunk from the library."; }
        (self.placing, self.put) = (true, None);
        "Piece in hand: click puts it down, double-click places it."
    }

    pub fn forget_styles(&mut self) { self.styles = None; }

    pub fn hold(&mut self, copied: Copied) {
        self.copied = Some(copied);
        self.piece += 1;
        // A new piece starts as it was copied.
        let p = &mut self.placement;
        (p.angle, p.lift, p.stretch, p.size, p.mirror_x, p.mirror_z) = (0.0, 0.0, 1.0, 1.0, false, false);
        (p.shape, p.strength, p.tilt) = (Vec2::ONE, 1.0, Vec2::ZERO);
        (self.placing, self.put) = (true, None);
    }

    /// Put the piece down at `at`, to be adjusted before it is placed.
    pub fn put_down(&mut self, at: Vec2) {
        if self.on_handle { return; }
        self.put = Some(at);
    }

    pub fn place_at(&mut self, at: Vec2, again: bool) {
        self.again = again;
        self.request = Some(Request::Paste(self.put.unwrap_or(at)));
    }

    /// Place the piece where it was put down.
    pub fn confirm(&mut self) {
        if let Some(at) = self.put.filter(|_| self.in_hand()) { self.place_at(at, false); }
    }

    pub fn turn(&mut self, degrees: f32) {
        if self.in_hand() { self.placement.angle = (self.placement.angle + degrees).rem_euclid(360.0); }
    }

    /// The wheel over the map with a piece in hand. Returns the status text.
    pub fn wheel(&mut self, notches: f32, shift: bool, alt: bool) -> String {
        let p = &mut self.placement;
        if alt {
            // Whole steps meet the original size again.
            let step = (p.size.ln() / 0.05).round() + notches;
            p.size = (step * 0.05).exp().clamp(0.25, 4.0);
            format!("Size {:.0} %", p.size * 100.0)
        } else if shift {
            p.lift = (p.lift + notches).clamp(-500.0, 500.0);
            format!("Height {:+.1} m", p.lift)
        } else {
            self.turn(notches * 5.0);
            format!("Turn {:.0}\u{b0}", self.placement.angle)
        }
    }

    /// Draw and drag the handles of a piece that was put down.
    pub fn handles(&mut self, view: &View, mouse: &Mouse, painter: &egui::Painter) {
        self.on_handle = false;
        let Some(at) = self.put.filter(|_| self.in_hand() && self.built.is_some()) else { return };
        let at = self.snapped(at);
        let pose = Pose { position: Vec3::new(at.x, self.built_level, at.y),
            rotation: Quat::from_rotation_y(-self.placement.angle.to_radians()), scale: self.placement.size };
        let (moved, on) = self.gizmo.frame(view, mouse, painter, pose, self.handle, false, false, &|_| None);
        self.on_handle = on;
        if !self.gizmo.dragging() { self.grip = None; return; }
        let (start, height) = *self.grip.get_or_insert((self.placement, self.built_level));
        let Some(moved) = moved else { return };
        let turn = moved.rotation * Quat::from_rotation_y(-start.angle.to_radians()).inverse();
        match self.handle {
            Mode::Turn => self.placement.angle = (start.angle - 2.0 * turn.y.atan2(turn.w).to_degrees()).rem_euclid(360.0),
            Mode::Scale => self.placement.size = moved.scale.clamp(0.25, 4.0),
            _ => {
                self.put = Some(Vec2::new(moved.position.x, moved.position.z));
                self.placement.lift = start.lift + moved.position.y - height;
            }
        }
    }

    /// The picture of the piece in hand, with its number.
    pub fn look(&self) -> Option<(u64, &Look)> { self.look.as_ref().and_then(|(n, look)| Some((*n, look.as_ref()?))) }

    pub fn make_look(&mut self, library: &[wildstar_formats::tbl::WorldLayer], index: Option<&wildstar_formats::assets::AssetIndex>) {
        if self.look.as_ref().is_some_and(|l| l.0 == self.piece) { return; }
        self.look = Some((self.piece, self.copied.as_ref().and_then(|c| Look::new(c, library, index))));
    }

    /// Work out how the map looks with the piece at `at`.
    fn build(&mut self, at: Vec2, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
        self.fit_edge();
        let Some(copied) = self.copied.as_ref() else { return };
        let (placement, parts) = (self.placement, self.parts);
        let targets = copied.clip.targets(at, &placement);
        let moving = self.move_source && !copied.selection.is_empty();
        let Some(range) = padded(targets.iter().chain(moving.then_some(&copied.selection).into_iter().flatten())) else { return };
        let mut ground = gather(range, edit, paint, streaming);
        let mut patch = Heights::new();
        if moving {
            patch = Clip::cleared(&copied.selection, &area_ops::weights(&copied.selection, self.edge()), &ground);
            ground.extend(patch.iter().map(|(&k, &h)| (k, h)));
        }
        let level = copied.clip.level_at(&targets, &placement, &ground);
        if parts.height { patch.extend(copied.clip.paste(at, &placement, &ground)); }
        let height = |k: &Key| patch.get(k).or_else(|| ground.get(k)).copied();
        let shown = targets.iter().filter_map(|k| {
            let world = area_ops::world(*k);
            let offset = placement.source(world - at);
            Some((*k, (Vec3::new(world.x, height(k)?, world.y), offset, copied.clip.weight(&area_ops::key(offset))?)))
        }).collect();
        let edge: Heights = targets.iter().filter(|&&(x, z)|
            [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].iter().any(|n| !targets.contains(n)))
            .filter_map(|k| Some((*k, height(k)?))).collect();
        let water = if parts.water { copied.water.iter().flat_map(|s| s.triangles()).map(|(_, t)| t.map(|p| {
            let p = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) / 100.0;
            let to = at + placement.place(Vec2::new(p.x, p.z));
            Vec3::new(to.x, level + p.y * placement.rise(), to.y)
        })).collect() } else { Vec::new() };
        let objects = if parts.objects {
            self.objects_at(at, level, &|to| height(&area_ops::key(to))).into_iter()
                .filter_map(|p| Some((p.model_path.clone()?, Pose::of(&p))))
                // Light rays would only dazzle here.
                .filter(|(path, _)| !crate::props::is_atmospheric_card(path)).take(OBJECTS).collect()
        } else { Vec::new() };
        self.footprint.clear();
        let at = |k: Key| edge.get(&k).map(|&h| { let p = area_ops::world(k); Vec3::new(p.x, h + 0.4, p.y) });
        for &(x, z) in edge.keys() {
            for (dx, dz) in [(1, 0), (0, 1), (1, 1), (1, -1)] {
                if let Some((a, b)) = at((x, z)).zip(at((x + dx, z + dz))) { self.footprint.push((a, b)); }
            }
        }
        self.built_level = level;
        self.built_heights = Arc::new(patch);
        let serial = self.built.as_ref().map_or(0, |b| b.serial) + 1;
        self.built = Some(Arc::new(Built { serial: serial.max(self.piece << 20), ground: shown, water, objects }));
    }

    /// For pictures: set up water erosion, as a preview or applied.
    pub fn try_water(&mut self, strength: f32, apply: bool) {
        self.settings.op = Op::Water;
        self.water.settings.strength = strength;
        self.water.preview = !apply;
        self.water.apply = apply;
    }

    /// The mouse button is held on the ground at `at`.
    pub fn drag_to(&mut self, at: Vec2, radius: f32, shift: bool, ctrl: bool, edit: &mut TerrainEdit) {
        if self.drag.is_empty() {
            self.adding = shift;
            self.removing = ctrl;
        }
        if self.shape == Shape::Paint {
            let removing = self.removing;
            change(edit, |points| for k in area_ops::disc(at, radius) {
                if removing { points.remove(&k); } else { points.insert(k); }
            });
            self.drag = vec![at];
        } else if self.shape == Shape::Cells {
            let (adding, removing, first) = (self.adding, self.removing, self.drag.is_empty());
            let corner = (at / 32.0).floor() * 32.0;
            let cell = area_ops::rectangle(corner, corner + 32.0);
            change(edit, |points| {
                if first && !adding && !removing { points.clear(); }
                for k in cell {
                    if removing { points.remove(&k); } else { points.insert(k); }
                }
            });
            self.drag = vec![at];
        } else if self.drag.last().is_none_or(|p| p.distance(at) > 2.0) {
            self.drag.push(at);
        }
    }

    /// The button was released: a rectangle or lasso takes effect.
    pub fn release(&mut self, edit: &mut TerrainEdit) {
        let drag = std::mem::take(&mut self.drag);
        let found = match (self.shape, drag.as_slice()) {
            (Shape::Rectangle, [first, .., last]) => area_ops::rectangle(*first, *last),
            (Shape::Lasso, line) if line.len() > 2 => area_ops::lasso(line),
            _ => return,
        };
        let (adding, removing) = (self.adding, self.removing);
        change(edit, |points| {
            if removing {
                for k in &found { points.remove(k); }
            } else {
                if !adding { points.clear(); }
                points.extend(found);
            }
        });
    }
}

/// Heights of every loaded point in a range.
pub(crate) fn gather(range: (Key, Key), edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> Heights {
    let mut ground = Heights::new();
    streaming.for_tiles((area_ops::world(range.0), area_ops::world(range.1)), edit, paint, &mut |e, _| {
        e.read_points(range, &mut ground);
        (false, false)
    });
    ground
}

/// The range of the points, with the ring around them.
fn padded<'a>(points: impl IntoIterator<Item = &'a Key>) -> Option<(Key, Key)> {
    area_ops::bounds(points).map(|(a, b)| ((a.0 - 1, a.1 - 1), (b.0 + 1, b.1 + 1)))
}

/// Paint texture `id` where the last water erosion left the trace `kind`.
fn paint_trace(kind: Traces, id: u32, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> bool {
    let Some(traces) = edit.options.masks.traces.clone() else { return false };
    let Some((low, high)) = area_ops::bounds(traces.keys()) else { return false };
    let range = (area_ops::world(low), area_ops::world(high) + 2.0);
    // Texels lie between the points, so blend the four around them.
    let share = |at: Vec2| {
        let cell = (at / 2.0).floor();
        let part = at / 2.0 - cell;
        let value = |dx: i32, dz: i32| traces.get(&(cell.x as i32 + dx, cell.y as i32 + dz))
            .map_or(0.0, |t| kind.of(t));
        value(0, 0).lerp(value(1, 0), part.x).lerp(value(0, 1).lerp(value(1, 1), part.x), part.y)
    };
    let layers = [(id, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)];
    let mut changed = false;
    streaming.for_tiles(range, edit, paint, &mut |_, p| {
        let done = p.write_texels(range, &|at| Some((layers, share(at))).filter(|v| v.1 > 0.02));
        changed |= done;
        (false, done)
    });
    changed
}

pub(crate) fn write_heights(patch: &Heights, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> bool {
    let Some((low, high)) = area_ops::bounds(patch.keys()) else { return false };
    let mut changed = false;
    streaming.for_tiles((area_ops::world(low), area_ops::world(high)), edit, paint, &mut |e, _| {
        let done = e.write_points(patch);
        changed |= done;
        (done, false)
    });
    changed
}

impl AreaTool {
    /// The new heights that the settings would give.
    fn patch(&self, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> Heights {
        let selection = edit.options.masks.selection.clone();
        let Some(range) = padded(selection.iter()) else { return Heights::new() };
        let ground = gather(range, edit, paint, streaming);
        area_ops::apply(&self.settings, &area_ops::weights(&selection, self.feather), &ground)
    }

    /// Where a click at `at` puts the copy.
    pub fn snapped(&self, at: Vec2) -> Vec2 {
        match self.copied.as_ref() {
            Some(c) if self.parts.grid => {
                let shift = c.clip.centre.rem_euclid(Vec2::splat(32.0));
                ((at - shift) / 32.0).round() * 32.0 + shift
            }
            _ => (at / 2.0).round() * 2.0,
        }
    }

    fn copy(&mut self, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
        props: &[AreaProp], removed: impl Fn(usize) -> bool) -> String {
        let selection = edit.options.masks.selection.as_ref().clone();
        let Some(range) = padded(&selection) else { return "Select some ground first.".into() };
        let ground = gather(range, edit, paint, streaming);
        // The seam is made when it is placed; without one the soft edge is part of the copy.
        let weights = area_ops::weights(&selection, if self.placement.seam > 0.0 { 0.0 } else { self.feather });
        let Some(clip) = Clip::copy(&selection, &weights, &ground) else { return "Nothing to copy.".into() };
        let (mut textures, mut colors) = (HashMap::new(), HashMap::new());
        let (low, high) = (area_ops::world(range.0), area_ops::world(range.1));
        let centre = clip.centre;
        streaming.for_tiles((low, high), edit, paint, &mut |_, p| {
            for &k in &selection {
                for dz in 0..4 {
                    for dx in 0..4 {
                        // Sixteen texels around each height point.
                        let at = area_ops::world(k) + Vec2::new(dx as f32, dz as f32) * TEXEL - 0.75;
                        let offset = ((at - centre) / TEXEL).floor();
                        let offset = (offset.x as i32, offset.y as i32);
                        if let Some(layers) = p.texel_at(at) { textures.insert(offset, layers); }
                        if let Some(rgba) = p.color_texel(at) { colors.insert(offset, rgba); }
                    }
                }
            }
            (false, false)
        });
        let inside = |p: &AreaProp| {
            !removed(p.index) && p.parent_id() == 0
                && selection.contains(&area_ops::key(Vec2::new(p.position_xyz[0], p.position_xyz[2])))
        };
        let mut found = HashSet::new();
        for root in props.iter().filter(|p| inside(p)) {
            found.extend(crate::prop_edit::members(props, root.index));
        }
        let mut known = HashSet::new();
        let (single, twins): (Vec<&AreaProp>, Vec<&AreaProp>) = props.iter().filter(|p| found.contains(&p.index) && !removed(p.index))
            .partition(|p| p.id() == 0 || known.insert((p.id(), p.position_xyz.map(f32::to_bits), &p.model_path)));
        let twins = twins.into_iter().map(|p| p.index).collect();
        let objects: Vec<Object> = single.into_iter().map(|p| {
            let mut prop = p.clone();
            let from = Vec2::new(p.position_xyz[0], p.position_xyz[2]);
            let below = ground.get(&area_ops::key(from)).copied().or_else(|| edit.surface_height(from));
            let above = below.map_or(0.0, |h| p.position_xyz[1] - h);
            prop.position_xyz = [from.x - centre.x, p.position_xyz[1], from.y - centre.y];
            Object { prop, above }
        }).collect();
        let text = format!("Copied {} m\u{b2} and {} object(s).", selection.len() * 4, objects.len());
        self.hold(Copied { clip, textures, colors, objects, twins, selection, ..Default::default() });
        text
    }

    /// Holes and marks of the selection, added to the copy just taken.
    fn copy_data(&mut self, data: &DataTool, streaming: &WorldStreaming, loaded: &crate::LoadedArea,
        edit: &TerrainEdit) {
        let Some(copied) = self.copied.as_mut() else { return };
        let centre = copied.clip.centre;
        let reader = data.reader(streaming, loaded, edit);
        for &k in &copied.selection {
            let at = area_ops::world(k);
            if reader.hole(at) == Some(true) {
                copied.holes.insert(area_ops::key(at - centre));
            }
            let mut zones = [0; 16];
            for dz in 0..4 {
                for dx in 0..4 {
                    let texel = at + Vec2::new(dx as f32, dz as f32) * TEXEL - 0.75;
                    let Some((bits, zone)) = reader.marks_and_zone(texel) else { continue };
                    zones[dz * 4 + dx] = zone;
                    if bits != 0 {
                        let offset = ((texel - centre) / TEXEL).floor();
                        copied.marks.insert((offset.x as i32, offset.y as i32), bits);
                    }
                }
            }
            if zones != [0; 16] { copied.zones.insert(area_ops::key(at - centre), zones); }
        }
        let Some((low, high)) = area_ops::bounds(&copied.selection) else { return };
        let (low, high) = (area_ops::world(low), area_ops::world(high));
        let level = copied.clip.level;
        for (_, area, _, corner) in crate::zone_sky::tiles(edit, streaming, loaded) {
            for (i, cell) in area.cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let start = corner + Vec2::new((i % 16) as f32, (i / 16) as f32) * 32.0;
                // The corners around the piece are needed to read between them.
                if start.cmpgt(high + 32.0).any() || (start + 32.0).cmplt(low - 32.0).any() { continue; }
                if let Some((ids, weights)) = cell.sky_ids().zip(cell.sky_weights()) {
                    for n in 0..4 {
                        let sky = (ids[n], weights[n]);
                        let at = start + Vec2::new((n % 2) as f32, (n / 2) as f32) * 32.0;
                        let known = copied.sky.entry(area_ops::key(at - centre)).or_default();
                        if !known.iter().any(|k| same_sky(k, &sky)) { known.push(sky); }
                    }
                }
                for surface in cell.water_surfaces() {
                    let Some(part) = surface.over(&|k| copied.selection.contains(&k)) else { continue };
                    copied.water.push(part.moved(&|p| [p[0] - centre.x, p[1] - level, p[2] - centre.y], &|n| n, false));
                }
            }
        }
    }

    /// The points around `at` where the copy counts more than what is there.
    fn covered(&self, at: Vec2) -> HashSet<Key> {
        let Some(copied) = self.copied.as_ref() else { return HashSet::new() };
        copied.clip.targets(at, &self.placement).into_iter().filter(|&k| copied.clip
            .weight(&area_ops::key(self.placement.source(area_ops::world(k) - at))).is_some_and(|w| w >= 0.5)
                && self.shown.as_ref().is_none_or(|s| s.get(&k).is_some_and(|w| *w >= 0.5))).collect()
    }

    /// Lay the zones of the copy around `at`.
    fn paste_zones(&self, at: Vec2, data: &mut DataTool, streaming: &WorldStreaming, loaded: &crate::LoadedArea, edit: &TerrainEdit) -> bool {
        let Some(copied) = self.copied.as_ref() else { return false };
        if !self.parts.zones || copied.zones.is_empty() { return false; }
        let Some((low, high)) = area_ops::bounds(&copied.clip.targets(at, &self.placement)) else { return false };
        data.lay_zones(streaming, loaded, edit, (area_ops::world(low) - 1.0, area_ops::world(high) + 1.0), &|world| {
            let offset = self.placement.source(world - at);
            let key = area_ops::key(offset);
            if copied.clip.weight(&key)? < 0.5 { return None; }
            let texel = ((offset - area_ops::world(key)) / TEXEL + 2.0).floor().clamp(Vec2::ZERO, Vec2::splat(3.0));
            copied.zones.get(&key).map(|z| z[texel.y as usize * 4 + texel.x as usize])
        }).0
    }

    /// Lay the skies of the copy around `at`; they fade in with its soft edge.
    fn paste_sky(&self, at: Vec2, sky: &mut crate::zone_sky::ZoneSky, streaming: &mut WorldStreaming, loaded: &mut crate::LoadedArea,
        edit: &TerrainEdit) -> Result<bool, String> {
        let Some(copied) = self.copied.as_ref().filter(|c| self.parts.sky && !c.sky.is_empty()) else { return Ok(false) };
        // All corners of the source lie on one 32 m grid.
        let phase = copied.sky.keys().next().map_or(Vec2::ZERO, |&k| area_ops::world(k).rem_euclid(Vec2::splat(32.0)));
        let between = |offset: Vec2| {
            let place = (offset - phase) / 32.0;
            let (low, part) = (place.floor(), place - place.floor());
            let mut parts = Vec::new();
            for (dx, dz) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let share = (if dx > 0.0 { part.x } else { 1.0 - part.x }) * (if dz > 0.0 { part.y } else { 1.0 - part.y });
                let key = area_ops::key((low + Vec2::new(dx, dz)) * 32.0 + phase);
                if let Some(first) = copied.sky.get(&key).and_then(|k| k.first()) { parts.push((*first, share)); }
            }
            blended(&parts)
        };
        let mut changed = false;
        for (path, area, open, corner) in crate::zone_sky::tiles(edit, streaming, loaded) {
            let mut cells = std::collections::BTreeMap::new();
            for (i, cell) in area.cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let now = cell.sky_ids().zip(cell.sky_weights());
                let mut corners: [Option<Corner>; 4] = [None; 4];
                for (n, out) in corners.iter_mut().enumerate() {
                    let place = corner + Vec2::new((i % 16 + n % 2) as f32, (i / 16 + n / 2) as f32) * 32.0;
                    let offset = self.placement.source(place - at);
                    let key = area_ops::key(offset);
                    let Some(weight) = copied.clip.weight(&key).filter(|w| *w > 0.0) else { continue };
                    let now = now.map(|(ids, weights)| (ids[n], weights[n]));
                    let here = copied.sky.get(&key);
                    if now.is_some_and(|now| here.is_some_and(|h| h.iter().any(|h| same_sky(h, &now)))) { continue; }
                    let Some(new) = here.and_then(|h| h.first().copied()).or_else(|| between(offset)) else { continue };
                    let new = match now { Some(now) => blended(&[(now, 1.0 - weight), (new, weight)]), None => Some(new) };
                    *out = new.filter(|new| now.is_none_or(|now| !same_sky(new, &now)));
                }
                if corners.iter().any(Option::is_some) { cells.insert(i, CellAssign { corners, ..Default::default() }); }
            }
            if cells.is_empty() { continue; }
            let after = sky.set_cells(&path, &area, cells)?;
            crate::zone_sky::put(&path, after, open, streaming, loaded);
            changed = true;
        }
        Ok(changed)
    }

    /// Lay the water of the copy around `at`, with the edge of the copy at `level`.
    /// A dry copy leaves the water that is there. Moving takes the old water along.
    fn paste_water(&self, at: Vec2, level: f32, moving: bool, tool: &mut crate::water_tool::WaterTool, streaming: &mut WorldStreaming,
        loaded: &mut crate::LoadedArea, edit: &TerrainEdit) -> Result<bool, String> {
        let Some(copied) = self.copied.as_ref().filter(|c| self.parts.water && !c.water.is_empty()) else { return Ok(false) };
        let placement = self.placement;
        let inside = Arc::new(self.covered(at));
        let new: Vec<Surface> = copied.water.iter().filter_map(|surface| surface.moved(&|p| {
            let to = at + placement.place(Vec2::new(p[0], p[2]));
            [to.x, level + p[1] * placement.rise(), to.y]
        }, &|n| {
            let to = placement.place(Vec2::new(n[0], n[2]));
            [to.x, n[1], to.y]
        }, placement.mirror_x != placement.mirror_z).over(&|k| inside.contains(&k))).collect();
        let source: Arc<HashSet<Key>> = Arc::new(if moving {
            area_ops::weights(&copied.selection, self.edge()).into_iter().filter(|w| w.1 >= 0.5).map(|w| w.0).collect()
        } else { HashSet::new() });
        let tiles = crate::water_tool::tiles(edit, streaming, loaded);
        if !moving {
            let old: Vec<Surface> = tiles.iter().flat_map(|t| t.1.cells.iter().flatten()).flat_map(|c| c.water_surfaces())
                .filter_map(|s| s.over(&|k| inside.contains(&k))).collect();
            if same_water(&old, &new) { return Ok(false); }
        }
        let cut = (!new.is_empty() && placement.join == crate::combine::Combine::Replace).then(|| inside.clone());
        let bounds: Vec<_> = new.iter().map(Surface::bounds).collect();
        // A point on a border belongs to both cells.
        let cells_of = |points: &HashSet<Key>| -> HashSet<Key> { points.iter().flat_map(|&(x, z)| [(x, z), (x - 1, z), (x, z - 1), (x - 1, z - 1)])
            .map(|(x, z)| (x.div_euclid(16), z.div_euclid(16))).collect() };
        let (under, left) = (cells_of(&inside), cells_of(&source));
        let mut changed = false;
        let mut failed = None;
        for (path, area, heights, open) in tiles {
            let Some(origin) = tile_origin(&path) else { continue };
            let mut cells = std::collections::BTreeMap::new();
            for (i, cell) in area.cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let start = [origin[0] + (i % 16) as f32 * 32.0, origin[1] + (i / 16) as f32 * 32.0];
                let key = ((start[0] / 32.0).round() as i32, (start[1] / 32.0).round() as i32);
                let here: Vec<Surface> = new.iter().zip(&bounds).filter(|(_, (low, high))|
                    (0..2).all(|k| low[k] < start[k] + 32.0 && high[k] > start[k])).map(|(s, _)| s.clone()).collect();
                let wet = !cell.water_chunks().is_empty();
                let mut steps = Vec::new();
                if wet && left.contains(&key) { steps.push(CellWater::Cut(source.clone())); }
                if !here.is_empty() || (wet && cut.is_some() && under.contains(&key)) {
                    steps.push(CellWater::Lay { surfaces: Arc::new(here), cut: cut.clone() });
                }
                if !steps.is_empty() { cells.insert(i, if steps.len() == 1 { steps.remove(0) } else { CellWater::Steps(steps) }); }
            }
            if cells.is_empty() { continue; }
            match tool.join(&path, &area, &heights, cells) {
                Ok(after) => crate::water_tool::put(tool, &path, after, open, streaming, loaded),
                Err(error) => { failed = Some(error); break; }
            }
            changed = true;
        }
        tool.end_step();
        failed.map_or(Ok(changed), Err)
    }

    /// Holes and marks of the copy placed around `at`.
    fn paste_data(&self, at: Vec2, data: &mut DataTool, streaming: &WorldStreaming, loaded: &crate::LoadedArea,
        edit: &TerrainEdit) {
        let Some(copied) = self.copied.as_ref() else { return };
        if !self.parts.holes && !self.parts.marks { return; }
        let placement = self.placement;
        let inside = |offset: Vec2| copied.clip.weight(&area_ops::key(offset)).is_some_and(|w| w >= 0.5);
        let (mut holes, mut marks) = (Vec::new(), Vec::new());
        for k in copied.clip.targets(at, &placement) {
            let world = area_ops::world(k);
            let offset = placement.source(world - at);
            if !inside(offset) || self.shown.as_ref().is_some_and(|s| s.get(&k).is_none_or(|w| *w < 0.5)) { continue; }
            if self.parts.holes { holes.push((world, copied.holes.contains(&area_ops::key(offset)))); }
            if !self.parts.marks { continue; }
            for dz in 0..4 {
                for dx in 0..4 {
                    let texel = world + Vec2::new(dx as f32, dz as f32) * TEXEL - 0.75;
                    let from = (placement.source(texel - at) / TEXEL).floor();
                    let bits = copied.marks.get(&(from.x as i32, from.y as i32)).copied().unwrap_or(0);
                    marks.push((texel, bits));
                }
            }
        }
        data.lay(streaming, loaded, edit, &holes, &marks);
    }

    /// Write the copy around `at`; returns the objects to add there and the
    /// height its edge got, and whether ground or paint changed.
    fn paste(&mut self, at: Vec2, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
        streaming: &mut WorldStreaming) -> Option<(Vec<AreaProp>, f32, bool)> {
        let at = self.snapped(at);
        self.fit_edge();
        let copied = self.copied.as_ref()?;
        let (placement, parts) = (self.placement, self.parts);
        let moving = self.move_source && !copied.selection.is_empty();
        let targets = copied.clip.targets(at, &placement);
        let both = targets.iter().chain(moving.then_some(&copied.selection).into_iter().flatten());
        let range = padded(both)?;
        let mut ground = gather(range, edit, paint, streaming);
        let mut patch = Heights::new();
        if moving {
            let weights = area_ops::weights(&copied.selection, self.edge());
            patch = Clip::cleared(&copied.selection, &weights, &ground);
            ground.extend(patch.iter().map(|(&k, &h)| (k, h)));
        }
        let level = copied.clip.level_at(&targets, &placement, &ground);
        let shown = copied.clip.shown(at, &targets, level, &placement, &ground);
        if parts.height {
            patch.extend(copied.clip.paste(at, &placement, &ground));
        }
        let mut changed = write_heights(&patch, edit, paint, streaming);

        // The texels of the copy at a place with their shares: one after a quarter
        // turn, else the four around it.
        let square = placement.is_square();
        let found = |world: Vec2| {
            let offset = placement.source(world - at);
            copied.clip.points.get(&area_ops::key(offset))?;
            let mut weight = copied.clip.sample(offset).1;
            if let Some(shown) = &shown {
                let (cell, part) = ((world / 2.0).floor(), (world / 2.0).fract_gl());
                weight *= [(0, 0), (1, 0), (0, 1), (1, 1)].iter().map(|&(dx, dz)| {
                    shown.get(&(cell.x as i32 + dx, cell.y as i32 + dz)).copied().unwrap_or(0.0)
                        * (if dx == 1 { part.x } else { 1.0 - part.x }) * (if dz == 1 { part.y } else { 1.0 - part.y })
                }).sum::<f32>();
            }
            let weight = placement.look(world, weight);
            let place = if square { (offset / TEXEL).floor() } else { offset / TEXEL - 0.5 };
            let (low, part) = (place.floor(), place - place.floor());
            let near = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| ((low.x as i32 + dx, low.y as i32 + dz),
                (if dx == 1 { part.x } else { 1.0 - part.x }) * (if dz == 1 { part.y } else { 1.0 - part.y })));
            Some((near, weight))
        };
        let range = (area_ops::world(range.0), area_ops::world(range.1));
        if parts.textures && !copied.textures.is_empty() {
            let source = |world: Vec2| found(world).and_then(|(near, weight)| {
                if square { return copied.textures.get(&near[0].0).map(|l| (*l, weight)); }
                let mut all: Vec<(u32, f32)> = Vec::with_capacity(8);
                for (texel, part) in near {
                    for &(id, share) in copied.textures.get(&texel).into_iter().flatten().filter(|l| l.1 > 0.0) {
                        match all.iter_mut().find(|a| a.0 == id) { Some(a) => a.1 += share * part, None => all.push((id, share * part)) }
                    }
                }
                all.sort_by(|a, b| b.1.total_cmp(&a.1));
                all.resize(4, (0, 0.0));
                let total: f32 = all.iter().map(|a| a.1).sum();
                (total > 0.0).then(|| (std::array::from_fn(|i| (all[i].0, all[i].1 / total)), weight))
            });
            streaming.for_tiles(range, edit, paint, &mut |_, p| {
                let done = p.write_copy(range, &source);
                changed |= done;
                (false, done)
            });
        }
        if parts.textures && crate::texture_size::allowed() && !copied.colors.is_empty() {
            let source = |world: Vec2| {
                let (near, weight) = found(world)?;
                let nearest = near.iter().max_by(|a, b| a.1.total_cmp(&b.1))?.0;
                (weight >= 0.5).then_some(())?;
                Some(crate::texture_size::of(copied.colors.get(&nearest)?[3]))
            };
            streaming.for_tiles(range, edit, paint, &mut |_, p| {
                let done = p.size_where(range, &source);
                changed |= done;
                (false, done)
            });
        }
        if parts.colors && !copied.colors.is_empty() {
            let source = |world: Vec2| found(world).and_then(|(near, weight)| {
                if square { return copied.colors.get(&near[0].0).map(|c| (*c, weight)); }
                let (mut sum, mut total) = (Vec4::ZERO, 0.0);
                for (texel, part) in near {
                    let Some(c) = copied.colors.get(&texel) else { continue };
                    sum += Vec4::from_array(c.map(f32::from)) * part;
                    total += part;
                }
                (total > 0.0).then(|| ((sum / total).to_array().map(|v| v.round() as u8), weight))
            });
            streaming.for_tiles(range, edit, paint, &mut |_, p| {
                let done = p.write_colors(range, &source);
                changed |= done;
                (false, done)
            });
        }
        if !parts.objects { self.shown = shown; return Some((Vec::new(), level, changed)); }
        let height = |to: Vec2| patch.get(&area_ops::key(to)).or_else(|| ground.get(&area_ops::key(to))).copied()
            .or_else(|| edit.surface_height(to));
        let mut objects = self.objects_at(at, level, &height);
        if let Some(shown) = &shown {
            // What stands on something stays or goes with it.
            let id = |p: &AreaProp| u32::from_le_bytes(std::array::from_fn(|i| p.raw_record[i]));
            let hidden: HashSet<u32> = objects.iter().filter(|p| p.parent_id() == 0 && shown.get(&area_ops::key(Vec2::new(p.position_xyz[0], p.position_xyz[2])))
                .is_none_or(|w| *w < 0.5)).map(|p| id(p)).collect();
            objects.retain(|p| !hidden.contains(&if p.parent_id() == 0 { id(p) } else { p.parent_id() }));
        }
        self.shown = shown;
        Some((objects, level, changed))
    }

    /// The objects of the copy as they stand when it is placed around `at`.
    fn objects_at(&self, at: Vec2, level: f32, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec<AreaProp> {
        let Some(copied) = self.copied.as_ref() else { return Vec::new() };
        let (placement, parts) = (self.placement, self.parts);
        let bounds: Vec<_> = copied.water.iter().map(Surface::bounds).collect();
        copied.objects.iter().map(|object| {
            let mut prop = object.prop.clone();
            let [x, y, z] = prop.position_xyz;
            // What swims stays on the water, wherever the ground under it went.
            let swims = parts.water && object.above > 0.6 && copied.water.iter().zip(&bounds)
                .filter(|(_, (low, high))| x >= low[0] && x <= high[0] && z >= low[1] && z <= high[1])
                .filter_map(|(s, _)| s.height_at(x, z)).any(|h| (h + copied.clip.level - y).abs() < 0.6);
            let wet = swims && copied.clip.weight(&area_ops::key(Vec2::new(x, z))).is_some_and(|w| w >= 0.5);
            let to = at + placement.place(Vec2::new(prop.position_xyz[0], prop.position_xyz[2]));
            let height = match ground(to) {
                Some(_) if parts.snap && wet => level + (y - copied.clip.level) * placement.rise(),
                // Its water did not come along here.
                Some(ground) if parts.snap && swims => ground,
                Some(ground) if parts.snap => ground + object.above * placement.size,
                _ => prop.position_xyz[1] + placement.lift,
            };
            prop.position_xyz = [to.x, height, to.y];
            prop.scale *= placement.size;
            prop.rotation_xyzw = placement.turn(Quat::from_array(prop.rotation_xyzw)).to_array();
            prop
        }).collect()
    }

    /// Metres over which the source of a move and the seam fade.
    fn edge(&self) -> f32 { if self.placement.seam > 0.0 { self.placement.seam } else { self.feather } }

    /// Give the copy in hand the seam that is asked for.
    fn fit_edge(&mut self) {
        let metres = self.placement.seam / (self.placement.size * self.placement.shape.min_element());
        if let Some(copied) = self.copied.as_mut() { copied.clip.set_edge(metres); }
    }
}

/// Whether two sets of surfaces have the same triangles, to a few centimetres.
fn same_water(old: &[Surface], new: &[Surface]) -> bool {
    type Triangle = (u32, [[i32; 3]; 3]);
    let list = |all: &[Surface]| -> Vec<Triangle> { all.iter().flat_map(|s| s.triangles()).collect() };
    let (old, new) = (list(old), list(new));
    if old.len() != new.len() { return false; }
    let middle = |t: &Triangle| [0, 2].map(|i| (t.1[0][i] + t.1[1][i] + t.1[2][i]).div_euclid(300));
    let mut near: HashMap<[i32; 2], Vec<&Triangle>> = HashMap::new();
    for t in &old { near.entry(middle(t)).or_default().push(t); }
    let close = |a: &[i32; 3], b: &[i32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 3);
    new.iter().all(|t| {
        let [x, z] = middle(t);
        (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| [x + dx, z + dz])).filter_map(|k| near.get(&k)).flatten()
            .any(|o| o.0 == t.0 && t.1.iter().all(|a| o.1.iter().any(|b| close(a, b))))
    })
}

/// Whether an object stands exactly where another one is to be put.
fn same_object(a: &AreaProp, b: &AreaProp) -> bool {
    a.model_path == b.model_path && (a.scale - b.scale).abs() < 1e-3
        && Vec3::from_array(a.position_xyz).distance(Vec3::from_array(b.position_xyz)) < 0.02
        && Quat::from_array(a.rotation_xyzw).normalize().dot(Quat::from_array(b.rotation_xyzw).normalize()).abs() > 0.9999
}

/// Lay the texture rules again where the ground was reshaped.
pub fn retexture(edit: &mut TerrainEdit, paint: &mut TerrainPaint) -> bool {
    let points = edit.take_changed();
    let Some(rules) = edit.options.follow_rules else { return false };
    let Some((low, high)) = area_ops::bounds(&points) else { return false };
    if !paint.ready() || rules.layers[1] == 0 { return false; }
    let height = |at: Vec2| edit.surface_height_clamped(at);
    let changed = paint.write_texels((area_ops::world(low), area_ops::world(high) + 2.0), &|at| {
        if !points.contains(&area_ops::key(at)) { return None; }
        let h = height(at)?;
        let rise = |d: Vec2| (height(at + d).unwrap_or(h) - height(at - d).unwrap_or(h)) * 0.5;
        let slope = Vec2::new(rise(Vec2::X), rise(Vec2::Y)).length().atan().to_degrees();
        let mut layers = [(0, 0.0); 4];
        for (band, weight) in rules.weights(h, slope).into_iter().enumerate() {
            layers[band] = (rules.layers[band], weight as f32 / 255.0);
        }
        Some((layers, 1.0))
    });
    paint.end();
    changed
}

/// Run a layer change on every loaded tile the range touches that wants it.
fn layers_on_tiles(range: (Vec2, Vec2), edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming, wanted: impl Fn(&TerrainEdit) -> bool,
    change: impl Fn(&mut crate::terrain_layers::LayerStack, &[f32], Vec2)) -> usize {
    let mut tiles = 0;
    streaming.for_tiles(range, edit, paint, &mut |e, _| {
        if !wanted(e) { return (false, false); }
        e.change_layers(true, &change);
        tiles += 1;
        (true, false)
    });
    tiles
}

/// Carry out what the panel or a click asked for.
pub fn run(state: &mut crate::ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming, loaded: &mut crate::LoadedArea, props: &mut crate::prop_edit::PropScene)
    -> Option<&'static str> {
    let request = state.area.request.take()?;
    // The library works without an open map.
    match request {
        Request::SaveChunk => {
            let tool = &state.area;
            let copied = tool.copied.as_ref()?;
            let look = tool.look.as_ref().filter(|l| l.0 == tool.piece).and_then(|l| l.1.as_ref());
            state.status = match chunk_file::keep(&tool.folder, &tool.name, copied, look) {
                Ok(name) => format!("Chunk saved as {name}"),
                Err(error) => format!("Chunk not saved: {error}"),
            };
            state.area.library = None;
            return None;
        }
        Request::LoadChunk(i) => {
            let path = state.area.entry(i)?;
            match chunk_file::load(&path) {
                Ok(copied) => {
                    state.area.name = path.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    state.area.folder = chunk_file::folder_of(&path);
                    state.area.hold(copied);
                    state.area.move_source = false;
                    state.status = state.area.take_in_hand().into();
                }
                Err(error) => state.status = error,
            }
            return None;
        }
        Request::DeleteChunk(i) => {
            let path = state.area.entry(i)?;
            chunk_file::set_favourite(&path, false);
            state.status = match std::fs::remove_file(&path) {
                Ok(()) => "Chunk removed from the library.".into(),
                Err(error) => format!("Chunk not removed: {error}"),
            };
            state.area.library = None;
            return None;
        }
        Request::DeleteStyle => {
            let style = state.area.chosen_style()?;
            state.status = match style.forget() {
                Ok(()) => format!("Style {} removed.", style.name),
                Err(error) => format!("Style not removed: {error}"),
            };
            state.area.styles = None;
            return None;
        }
        Request::MoveChunk(i) => {
            let path = state.area.entry(i)?;
            state.status = match chunk_file::move_to(&path, &state.area.folder) {
                Ok(name) => format!("Moved: {name}"),
                Err(error) => format!("Chunk not moved: {error}"),
            };
            state.area.library = None;
            return None;
        }
        _ => {}
    }
    if !edit.is_ready() { return None; }
    edit.end_stroke();
    paint.end();
    streaming.finish_stroke(edit, paint);
    let zone = streaming.active_map.is_some();
    if matches!(request, Request::Apply) && state.area.settings.op == Op::Water {
        let tool = &mut state.area;
        let of = tool.water_of(edit, streaming);
        let Some(done) = tool.water.done.as_ref().filter(|d| d.of == of) else {
            // `show` asks again once it is computed.
            tool.water.apply = true;
            state.status = "Water erosion is being computed...".into();
            return None;
        };
        let (heights, traces) = (done.heights.clone(), done.traces.clone());
        tool.water.apply = false;
        // Or the next preview would already erode the eroded ground.
        tool.water.preview = false;
        tool.water.done = None;
        let changed = write_heights(&heights, edit, paint, streaming);
        edit.options.masks.traces = Some(traces);
        edit.options.masks.serial += 1;
        state.status = if changed {
            "Water erosion done; one undo step. Its traces are now under Brush masks.".into()
        } else {
            edit.blocked().unwrap_or("Nothing changed. Select ground first.").into()
        };
        edit.end_stroke();
        streaming.finish_stroke(edit, paint);
        return changed.then_some("Water erosion");
    }
    match request {
        Request::PaintTrace(kind) => {
            let Some(id) = paint.selected_id else {
                state.status = "Choose a texture in Paint first.".into();
                return None;
            };
            let changed = paint_trace(kind, id, edit, paint, streaming);
            state.status = if changed { format!("Texture #{id} painted; one undo step.") }
                else { "Nothing changed.".into() };
        }
        Request::TakeTexture(slot) => {
            let Some(id) = paint.selected_id else {
                state.status = "Choose a texture in Paint first.".into();
                return None;
            };
            let (figures, dress) = (&mut state.area.figures, &mut state.area.dress);
            *match slot { 0..=2 => &mut figures.textures[slot], 3 => &mut dress.rock, 4 => &mut dress.fold, _ => &mut dress.foot } = Some(id);
            return None;
        }
        Request::Figures => {
            if let Some(reason) = edit.blocked() { state.status = reason.into(); return None; }
            let points = edit.options.masks.selection.clone();
            let settings = state.area.figures.clone();
            let ground = gather(padded(points.iter())?, edit, paint, streaming);
            let plan = {
                let reader = state.data.reader(streaming, loaded, edit);
                let bodies: Vec<_> = if zone { streaming.loaded_tiles.values().flat_map(|t| t.raw_area.all_water_bodies()).collect() }
                    else { loaded.tile.as_ref().map(|t| t.all_water_bodies()).unwrap_or_default() };
                let wet = crate::mcp_tools::look::wet_points(&bodies, &points, &ground);
                crate::figures::Plan::new(settings, &points, &ground, &|at| !wet.contains(&area_ops::key(at))
                    && reader.marks_and_zone(at).is_none_or(|m| m.0 & wildstar_formats::area::data_write::ROAD == 0))
            };
            state.status = match plan {
                Some(plan) if plan.carry_out(&ground, edit, paint, streaming) => format!("{} figure(s) drawn; one undo step.", plan.spots.len()),
                _ => "Nothing changed. Select ground first.".into(),
            };
        }
        Request::Dress => {
            let points = edit.options.masks.selection.clone();
            let dress = state.area.dress;
            let (low, high) = area_ops::bounds(points.iter())?;
            let more = dress.margin();
            let ground = gather((area_ops::key(area_ops::world(low) - more), area_ops::key(area_ops::world(high) + more)), edit, paint, streaming);
            state.status = if dress.carry_out(&points, &ground, edit, paint, streaming) { "Mountain dressed; one undo step.".into() }
                else { "Nothing changed. Select a mountain and take a rock first.".into() };
        }
        Request::LayStyle => {
            let style = state.area.chosen_style()?;
            let points = edit.options.masks.selection.clone();
            let how = state.area.laying;
            state.status = if style.lay(&points, how, edit, paint, streaming) { format!("Style {} laid; one undo step.", style.name) }
                else { edit.blocked().unwrap_or("Nothing changed. Select ground first.").into() };
        }
        Request::SelectTile => {
            let half = Vec2::splat(256.0);
            let all = area_ops::rectangle(edit.origin - half, edit.origin + half);
            change(edit, |points| points.extend(all));
        }
        Request::AddLayer => {
            let selection = edit.options.masks.selection.clone();
            let (low, high) = area_ops::bounds(selection.iter())?;
            let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64);
            let shape = crate::terrain_layers::GeneratorShape { id, settings: state.area.settings,
                feather: state.area.feather, area: Arc::new(selection.iter().copied().collect()) };
            edit.zone_target = None;
            let tiles = layers_on_tiles((area_ops::world(low), area_ops::world(high)), edit, paint, streaming,
                |e| e.is_ready(), |stack, heights, origin| stack.add_generator(heights, shape.clone(), origin));
            state.status = format!("Generator layer on {tiles} tile(s). Adjust it under Layers.");
        }
        Request::SetGenerator(id, settings) => {
            let all = (Vec2::splat(f32::MIN), Vec2::splat(f32::MAX));
            layers_on_tiles(all, edit, paint, streaming, |e| e.layers.has_generator(id),
                |stack, _, origin| stack.set_generator(id, settings, origin));
        }
        Request::RemoveGenerator(id) => {
            let all = (Vec2::splat(f32::MIN), Vec2::splat(f32::MAX));
            layers_on_tiles(all, edit, paint, streaming, |e| e.layers.has_generator(id),
                |stack, _, _| stack.remove_generator(id));
        }
        Request::Apply => {
            let patch = state.area.patch(edit, paint, streaming);
            state.status = if write_heights(&patch, edit, paint, streaming) {
                "Done; one undo step.".into()
            } else {
                edit.blocked().unwrap_or("Nothing changed. Select ground first.").into()
            };
        }
        Request::Copy | Request::Cut => {
            let list = if zone { &streaming.zone_props } else { &loaded.props }.clone();
            state.status = state.area.copy(edit, paint, streaming, &list, |i| props.edit.is_removed(i));
            state.area.copy_data(&state.data, streaming, loaded, edit);
            state.area.move_source = matches!(request, Request::Cut);
            if state.area.move_source { state.status += " It is taken away here once you place it."; }
        }
        Request::Paste(at) => {
            let moving = state.area.move_source && state.area.copied.as_ref().is_some_and(|c| !c.selection.is_empty());
            let at = state.area.snapped(at);
            // Objects standing where the copy lands, before it brings its own.
            let mut old: Vec<usize> = Vec::new();
            if state.area.parts.delete_existing && let Some(copied) = state.area.copied.as_ref() {
                let targets = copied.clip.targets(at, &state.area.placement);
                let list = if zone { &streaming.zone_props } else { &loaded.props };
                for root in list.iter().filter(|p| p.parent_id() == 0 && !props.edit.is_removed(p.index)
                    && targets.contains(&area_ops::key(Vec2::new(p.position_xyz[0], p.position_xyz[2])))) {
                    old.extend(crate::prop_edit::members(list, root.index));
                }
            }
            let steps = state.data.pushes;
            let (mut objects, level, changed) = state.area.paste(at, edit, paint, streaming)?;
            state.area.paste_data(at, &mut state.data, streaming, loaded, edit);
            let mut brought = Vec::new();
            if state.area.paste_zones(at, &mut state.data, streaming, loaded, edit) { brought.push("zones"); }
            let sky = state.area.paste_sky(at, &mut state.zone_sky, streaming, loaded, edit);
            state.zone_sky.end_step();
            let water = state.area.paste_water(at, level, moving, &mut state.water_tool, streaming, loaded, edit);
            let mut failed = String::new();
            for (name, done) in [("sky", sky), ("water", water)] {
                match done {
                    Ok(true) => brought.push(name),
                    Ok(false) => {}
                    Err(error) => failed.push_str(&format!(" The {name} was not placed: {error}.")),
                }
            }
            if !moving {
                // An object that already stands there is not put there twice.
                let list = if zone { &streaming.zone_props } else { &loaded.props };
                let (low, high) = objects.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), p| {
                    let at = Vec2::new(p.position_xyz[0], p.position_xyz[2]);
                    (a.min(at - 0.1), b.max(at + 0.1))
                });
                let there: Vec<&AreaProp> = list.iter().filter(|p| p.position_xyz[0] >= low.x && p.position_xyz[0] <= high.x
                    && p.position_xyz[2] >= low.y && p.position_xyz[2] <= high.y && !props.edit.is_removed(p.index)).collect();
                objects.retain(|new| {
                    let Some(same) = there.iter().find(|p| same_object(p, new)) else { return true };
                    old.retain(|&i| i != same.index);
                    false
                });
            }
            if moving && let Some(copied) = state.area.copied.as_ref() {
                old.extend(copied.objects.iter().map(|o| o.prop.index).chain(copied.twins.iter().copied()));
            }
            let count = objects.len();
            if !old.is_empty() || count > 0 {
                if zone {
                    let mut list = std::mem::take(&mut streaming.zone_props);
                    let mut entities = std::mem::take(&mut streaming.zone_entities);
                    props.remove_group(&old);
                    if count > 0 { props.add_copies(&mut list, objects, &mut entities); }
                    streaming.zone_props = list;
                    streaming.zone_entities = entities;
                    streaming.pin_props(&props.edit.touched());
                } else {
                    props.remove_group(&old);
                    let loaded = &mut *loaded;
                    if count > 0 { props.add_copies(&mut loaded.props, objects, &mut loaded.prop_entities); }
                }
            }
            let with = if brought.is_empty() { String::new() } else { format!(", {}", brought.join(", ")) };
            state.status = if !changed && count == 0 && old.is_empty() && brought.is_empty() && state.data.pushes == steps {
                format!("It already looks like this there; nothing changed.{failed}")
            } else {
                format!("{} with {count} object(s){with}. Undo takes it all back.{failed}", if moving { "Moved" } else { "Placed" })
            };
            let tool = &mut state.area;
            tool.placing = std::mem::take(&mut tool.again);
            tool.put = None;
            if moving {
                // From now on it is a copy like any other.
                tool.move_source = false;
                if let Some(copied) = tool.copied.as_mut() { copied.selection.clear(); }
                change(edit, |points| points.clear());
            }
        }
        Request::SaveChunk | Request::LoadChunk(_) | Request::DeleteChunk(_) | Request::MoveChunk(_) | Request::DeleteStyle => {}
    }
    // Painting with several textures and ground end up in the shared history.
    edit.end_stroke();
    paint.end();
    streaming.finish_stroke(edit, paint);
    // Whatever this changed is one step in the history.
    match request {
        Request::Paste(_) => Some("Slice placed"),
        Request::Apply => Some("Area filter"),
        Request::LayStyle => Some("Style"),
        Request::Figures => Some("Ground figures"),
        Request::Dress => Some("Mountain dressed"),
        Request::PaintTrace(_) => Some("Paint traces"),
        _ => None,
    }
}

/// The selected ground as it looks now, to compare it.
pub fn style_ground(state: &mut crate::ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
    loaded: &mut crate::LoadedArea, props: &mut crate::prop_edit::PropScene) -> Option<Copied> {
    let points = edit.options.masks.selection.as_ref().clone();
    if points.is_empty() { return None; }
    take(points, 0.0, state, edit, paint, streaming, loaded, props)
}

/// Copy the given points for an AI client. Selection and panel of the user stay as they are.
#[allow(clippy::too_many_arguments)]
pub fn take(points: HashSet<Key>, feather: f32, state: &mut crate::ParaWorldState, edit: &mut TerrainEdit,
    paint: &mut TerrainPaint, streaming: &mut WorldStreaming, loaded: &mut crate::LoadedArea,
    props: &mut crate::prop_edit::PropScene) -> Option<Copied> {
    let tool = AreaTool { feather, placement: Placement::default(), request: Some(Request::Copy), ..AreaTool::new() };
    let mine = std::mem::replace(&mut state.area, tool);
    let selection = std::mem::replace(&mut edit.options.masks.selection, Arc::new(points));
    run(state, edit, paint, streaming, loaded, props);
    edit.options.masks.selection = selection;
    let mut copied = std::mem::replace(&mut state.area, mine).copied?;
    copied.selection.clear();
    (!copied.clip.points.is_empty()).then_some(copied)
}

/// Copy the given points of tiles that are not on screen.
pub fn take_closed(points: HashSet<Key>, feather: f32, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> Option<Copied> {
    let mut tool = AreaTool { feather, placement: Placement::default(), ..AreaTool::new() };
    edit.options.masks.selection = Arc::new(points);
    let props = std::mem::take(&mut streaming.zone_props);
    tool.copy(edit, paint, streaming, &props, |_| false);
    tool.copy_data(&DataTool::default(), streaming, &crate::LoadedArea::default(), edit);
    let mut copied = tool.copied?;
    copied.selection.clear();
    (!copied.clip.points.is_empty()).then_some(copied)
}

/// Place a copy for an AI client; gives it back with what happened.
#[allow(clippy::too_many_arguments)]
pub fn lay(copied: Copied, at: Vec2, placement: Placement, parts: PasteParts, state: &mut crate::ParaWorldState,
    edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming, loaded: &mut crate::LoadedArea,
    props: &mut crate::prop_edit::PropScene) -> (Option<Copied>, Result<String, String>) {
    let tool = AreaTool { placement, parts, copied: Some(copied), request: Some(Request::Paste(at)), ..AreaTool::new() };
    let mine = std::mem::replace(&mut state.area, tool);
    let done = run(state, edit, paint, streaming, loaded, props);
    let told = if done.is_some() { Ok(state.status.clone()) } else { Err("It could not be placed there".to_string()) };
    (std::mem::replace(&mut state.area, mine).copied, told)
}

/// The slice tool: choose ground, take it in hand, put it down, keep it.
pub fn panel(ui: &mut egui::Ui, tool: &mut AreaTool, edit: &mut TerrainEdit) {
    let count = selection_controls(ui, tool, edit);
    ui.horizontal(|ui| {
        for (name, key, enabled, request) in [("Copy", "Ctrl+C", count > 0, Some(Request::Copy)),
            ("Cut", "Ctrl+X: the ground is taken away once the piece is placed", count > 0, Some(Request::Cut)),
            ("Paste", "Ctrl+V", tool.copied.is_some(), None)] {
            if ui.add_enabled(enabled, egui::Button::new(name)).on_hover_text(key).clicked() {
                if request.is_some() { tool.request = request; } else { tool.take_in_hand(); }
            }
        }
        if ui.button("Original maps").on_hover_text("Take a piece of any map of the game while yours stays open").clicked() { tool.show_originals = true; }
    });
    if tool.in_hand() {
        ui.separator();
        piece_panel(ui, tool);
    }
    ui.separator();
    library_panel(ui, tool);
    ui.separator();
    style_panel(ui, tool, count);
    ui.separator();
    drawn_panel(ui, tool, count);
    ui.separator();
    let open = egui::CollapsingHeader::new("Filters and generators").id_salt("paraworld-area-ops").show(ui, |ui| {
        ui.checkbox(&mut edit.options.masks.selection_limits, "Brushes stay inside the selection");
        ui.add(egui::Slider::new(&mut tool.feather, 0.0..=60.0).suffix(" m").text("Soft edge"));
        let s = &mut tool.settings;
        for list in [&area_ops::FILTERS[..], &area_ops::GENERATORS[..]] {
            ui.horizontal_wrapped(|ui| {
                for &(op, name) in list { ui.radio_value(&mut s.op, op, name); }
            });
            ui.add_space(3.0);
        }
        if s.op == Op::Water {
            tool.water_panel(ui, count, edit);
            return;
        }
        let generator = area_ops::GENERATORS.iter().any(|g| g.0 == s.op);
        if generator || matches!(s.op, Op::Noise | Op::Raise) {
            ui.add(egui::Slider::new(&mut s.height, -100.0..=150.0).suffix(" m").text("Height"));
        }
        if generator || matches!(s.op, Op::Noise | Op::Terrace) {
            ui.add(egui::Slider::new(&mut s.size, 8.0..=300.0).suffix(" m").text("Feature size"));
        }
        if matches!(s.op, Op::Scale | Op::Level) {
            ui.add(egui::Slider::new(&mut s.amount, 0.0..=3.0).text("Amount"));
        }
        if matches!(s.op, Op::Smooth | Op::Erode) {
            ui.add(egui::Slider::new(&mut s.passes, 1..=32).text("Passes"));
        }
        if s.op == Op::Erode {
            ui.add(egui::Slider::new(&mut s.talus, 10.0..=70.0).suffix("\u{b0}").text("Stable slope"));
        }
        if generator {
            ui.add(egui::Slider::new(&mut s.angle, 0.0..=360.0).suffix("\u{b0}").text("Turn"));
        }
        if generator || s.op == Op::Noise {
            if ui.button("Another variation").clicked() { s.seed = s.seed.wrapping_add(1); }
        }
        let additive = s.op.additive();
        ui.checkbox(&mut tool.show_preview, "Preview");
        ui.horizontal(|ui| {
            if ui.add_enabled(count > 0, egui::Button::new("Apply")).clicked() {
                tool.request = Some(Request::Apply);
            }
            if ui.add_enabled(count > 0 && additive, egui::Button::new("Add as layer"))
                .on_hover_text("Stays adjustable under Layers.").clicked() {
                tool.request = Some(Request::AddLayer);
            }
        });
    }).body_returned.is_some();
    tool.filters_open = open;
}

/// The piece in hand: what it brings and how it goes down.
fn piece_panel(ui: &mut egui::Ui, tool: &mut AreaTool) {
    let Some(copied) = tool.copied.as_ref() else { return };
    ui.label(egui::RichText::new("In hand").strong());
    ui.small(chunk_file::about(copied));
    if copied.objects.len() > OBJECTS { ui.small(format!("The preview shows {OBJECTS} of its objects.")); }
    if tool.put.is_some() {
        ui.horizontal(|ui| {
            if ui.button(egui::RichText::new("Place").strong()).on_hover_text("Enter").clicked() { tool.confirm(); }
            if ui.button("Take up again").on_hover_text("Esc").clicked() { tool.put = None; }
        });
        ui.horizontal(|ui| {
            ui.label("Handles");
            for (mode, name) in [(Mode::Move, "Move"), (Mode::Turn, "Turn"), (Mode::Scale, "Resize")] {
                ui.selectable_value(&mut tool.handle, mode, name);
            }
        });
    } else {
        ui.small("Click puts it down to adjust it. Double-click places it at once, Shift + click also keeps it in hand.");
    }
    ui.small("Wheel turns, Shift + wheel lifts, Alt + wheel resizes, R turns by 90\u{b0}.");
    let parts = &mut tool.parts;
    ui.horizontal_wrapped(|ui| {
        for (name, help, wanted) in PRESETS {
            let chosen = parts.flags().iter().zip(wanted).all(|(a, b)| **a == b);
            if ui.selectable_label(chosen, name).on_hover_text(help).clicked() {
                for (flag, value) in parts.flags().into_iter().zip(wanted) { *flag = value; }
            }
        }
    });
    let placement = &mut tool.placement;
    ui.add(egui::Slider::new(&mut placement.seam, 0.0..=60.0).suffix(" m").text("Soft seam"))
        .on_hover_text("How far its edge blends into the ground and the textures there.");
    ui.add(egui::Slider::new(&mut placement.angle, 0.0..=360.0).suffix("\u{b0}").fixed_decimals(0).text("Turn"));
    ui.add(egui::Slider::new(&mut placement.lift, -100.0..=100.0).suffix(" m").text("Height +/-"));
    let mut percent = placement.size * 100.0;
    if ui.add(egui::Slider::new(&mut percent, 25.0..=400.0).logarithmic(true).suffix(" %").fixed_decimals(0).text("Size")).changed() {
        placement.size = percent / 100.0;
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut placement.mirror_x, "Mirror X");
        ui.checkbox(&mut placement.mirror_z, "Mirror Z");
        if ui.small_button("Reset").on_hover_text("As it was copied").clicked() {
            *placement = Placement { seam: placement.seam, ..Default::default() };
        }
    });
    egui::CollapsingHeader::new("What it brings").id_salt("paraworld-slice-parts").show(ui, |ui| {
        egui::Grid::new("paraworld-paste-parts").num_columns(2).show(ui, |ui| {
            ui.checkbox(&mut parts.height, "Height");
            ui.checkbox(&mut parts.textures, "Textures");
            ui.end_row();
            ui.checkbox(&mut parts.colors, "Vertex colours");
            ui.checkbox(&mut parts.holes, "Holes");
            ui.end_row();
            ui.checkbox(&mut parts.marks, "Roads, clutter");
            ui.checkbox(&mut parts.objects, "Objects");
            ui.end_row();
            ui.checkbox(&mut parts.water, "Water").on_hover_text("A copy without water leaves the water that is there.");
            ui.checkbox(&mut parts.zones, "Zones").on_hover_text("The region names and their music.");
            ui.end_row();
            ui.checkbox(&mut parts.sky, "Sky").on_hover_text("Light, fog and weather. Kept every 32 m.");
            ui.end_row();
        });
        ui.checkbox(&mut parts.delete_existing, "Delete objects already there");
        ui.horizontal(|ui| {
            ui.label("Objects");
            ui.selectable_value(&mut parts.snap, true, "Snap to terrain");
            ui.selectable_value(&mut parts.snap, false, "Keep height");
        });
    });
    egui::CollapsingHeader::new("How it joins").id_salt("paraworld-chunk-join").show(ui, |ui| {
        ui.checkbox(&mut parts.grid, "32 m grid").on_hover_text("Its texture cells meet those of the map; nothing is lost.");
        ui.horizontal(|ui| {
            ui.label("Height");
            ui.selectable_value(&mut placement.absolute, false, "Relative").on_hover_text("Fits onto the ground there.");
            ui.selectable_value(&mut placement.absolute, true, "Absolute").on_hover_text("The height it was copied from.");
        });
        ui.add(egui::Slider::new(&mut placement.stretch, 0.0..=3.0).text("Multiply")).on_hover_text("Times its own heights.");
        ui.horizontal_wrapped(|ui| {
            for (join, name, help) in crate::combine::Combine::ALL {
                ui.selectable_value(&mut placement.join, join, name).on_hover_text(help);
            }
        });
        if placement.join.direction() != 0 {
            ui.checkbox(&mut placement.visible, "Look only where it shows").on_hover_text("Textures, colours and objects stay away where the old ground wins.");
        }
        ui.add(egui::Slider::new(&mut placement.strength, 0.05..=1.0).text("Strength")).on_hover_text("Below 1 the old ground shines through: two pieces mix.");
        ui.add(egui::Slider::new(&mut placement.ragged, 0.0..=1.0).text("Ragged edge")).on_hover_text("Breaks up the edge of its textures and colours.");
        ui.add(egui::Slider::new(&mut placement.shape.x, 0.25..=4.0).logarithmic(true).text("Length X"));
        ui.add(egui::Slider::new(&mut placement.shape.y, 0.25..=4.0).logarithmic(true).text("Length Z"));
        if matches!(placement.join, crate::combine::Combine::MergeUp | crate::combine::Combine::MergeDown) {
            ui.add(egui::Slider::new(&mut placement.softness, 1.0..=30.0).suffix(" m").text("Softness"));
        }
    });
    if tool.move_source { ui.small("Cut: the ground it came from is levelled when you place it."); }
}

/// Saved pieces, with folders, search and favourites.
impl AreaTool {
    fn chosen_style(&self) -> Option<Style> {
        self.styles.iter().flatten().find(|s| Some(&s.name) == self.style.as_ref()).cloned()
    }
}

/// A texture taken over from Paint.
fn take_texture(ui: &mut egui::Ui, name: &str, slot: usize, now: Option<u32>, request: &mut Option<Request>) -> bool {
    ui.horizontal(|ui| {
        ui.add_sized([60.0, 18.0], egui::Label::new(name));
        if ui.button(now.map_or("take from Paint".to_owned(), |id| format!("#{id}"))).on_hover_text("Takes the texture chosen in Paint").clicked() {
            *request = Some(Request::TakeTexture(slot));
        }
        now.is_some() && ui.small_button("x").on_hover_text("Leave it out").clicked()
    }).inner
}

/// Figures in the ground, and mountains in one rock.
fn drawn_panel(ui: &mut egui::Ui, tool: &mut AreaTool, count: usize) {
    use crate::figures::{Kind, ROLES};
    let AreaTool { figures, dress, request, .. } = tool;
    egui::CollapsingHeader::new("Ground figures").id_salt("paraworld-figures").show(ui, |ui| {
        ui.small("Steps in the ground with a texture edge on them. What lies there stays as the first ground.");
        ui.horizontal_wrapped(|ui| for (kind, name, help) in Kind::ALL {
            let mut on = figures.kinds.contains(&kind);
            if ui.toggle_value(&mut on, name).on_hover_text(help).changed() {
                if on { figures.kinds.push(kind); } else { figures.kinds.retain(|k| *k != kind); }
            }
        });
        for (n, title) in ["Second", "Soil", "Accent"].into_iter().enumerate() {
            debug_assert!(title.eq_ignore_ascii_case(ROLES[n]));
            if take_texture(ui, title, n, figures.textures[n], request) { figures.textures[n] = None; }
        }
        ui.add(egui::Slider::new(&mut figures.cover, 0.0..=0.5).text("Share of the ground"));
        ui.add(egui::Slider::new(&mut figures.size.0, 8.0..=80.0).suffix(" m").fixed_decimals(0).text("Smallest"));
        ui.add(egui::Slider::new(&mut figures.size.1, 8.0..=120.0).suffix(" m").fixed_decimals(0).text("Largest"));
        figures.size.1 = figures.size.1.max(figures.size.0);
        ui.add(egui::Slider::new(&mut figures.border, 0.0..=1.0).text("Wandering border")).on_hover_text("The second ground in long bends; 0 for none, 1 clearly drawn everywhere");
        ui.add(egui::Slider::new(&mut figures.step, 0.0..=2.5).text("Steps in the ground"));
        ui.add(egui::Slider::new(&mut figures.lines, 0.0..=1.0).text("Painted lines"));
        ui.add(egui::Slider::new(&mut figures.steepest, 5.0..=60.0).suffix("\u{b0}").fixed_decimals(0).text("Steepest ground"));
        ui.add(egui::Slider::new(&mut figures.feather, 0.0..=60.0).suffix(" m").text("Soft edge"));
        ui.horizontal(|ui| {
            if ui.add_enabled(count > 0, egui::Button::new("Draw")).on_hover_text("Keeps off roads, water and slopes").clicked() { *request = Some(Request::Figures); }
            if ui.button("Another variation").clicked() { figures.seed = figures.seed.wrapping_add(1); }
        });
    });
    egui::CollapsingHeader::new("Mountain in one rock").id_salt("paraworld-dress").show(ui, |ui| {
        ui.small("Rock on slopes, soil in folds and at the foot; ledges and tops keep what grows there.");
        for (n, title, slot) in [(3, "Rock", &mut dress.rock), (4, "Folds", &mut dress.fold), (5, "Foot", &mut dress.foot)] {
            if take_texture(ui, title, n, *slot, request) { *slot = None; }
        }
        ui.add(egui::Slider::new(&mut dress.from, 10.0..=70.0).suffix("\u{b0}").fixed_decimals(0).text("Rock from"));
        ui.add(egui::Slider::new(&mut dress.ragged, 0.0..=1.0).text("Ragged edge"));
        ui.add(egui::Slider::new(&mut dress.shade, 0.0..=1.0).text("Light and dark"));
        ui.add(egui::Slider::new(&mut dress.size, 6.0..=60.0).suffix(" m").fixed_decimals(0).text("Width of folds"));
        if ui.add_enabled(count > 0 && dress.rock.is_some(), egui::Button::new("Dress")).clicked() { *request = Some(Request::Dress); }
    });
}

/// Painting the selection like a zone of the game.
fn style_panel(ui: &mut egui::Ui, tool: &mut AreaTool, count: usize) {
    ui.label(egui::RichText::new("Style").strong());
    let styles = tool.styles.get_or_insert_with(crate::style::library);
    if styles.is_empty() {
        ui.small("Measure one in Original maps: it learns textures and colours by slope and height.");
        return;
    }
    if !styles.iter().any(|s| Some(&s.name) == tool.style.as_ref()) { tool.style = Some(styles[0].name.clone()); }
    let shown = tool.style.clone().unwrap_or_default();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("paraworld-style").selected_text(shown).width(190.0).show_ui(ui, |ui| {
            for style in styles.iter() { ui.selectable_value(&mut tool.style, Some(style.name.clone()), &style.name); }
        });
        if ui.small_button("x").on_hover_text("Remove this style").clicked() { tool.request = Some(Request::DeleteStyle); }
    });
    let how = &mut tool.laying;
    ui.add(egui::Slider::new(&mut how.textures, 0.0..=1.0).text("Textures"));
    ui.add(egui::Slider::new(&mut how.colors, 0.0..=1.0).text("Ground colour"));
    ui.add(egui::Slider::new(&mut how.feather, 0.0..=60.0).suffix(" m").text("Soft edge"));
    ui.horizontal(|ui| {
        if ui.add_enabled(count > 0, egui::Button::new("Apply")).on_hover_text("Paint the selected ground like the original").clicked() {
            tool.request = Some(Request::LayStyle);
        }
        if ui.button("Another variation").on_hover_text("Other places for the patches, from the next Apply on").clicked() { tool.laying.seed = tool.laying.seed.wrapping_add(1); }
        if ui.add_enabled(count > 0, egui::Button::new("Compare")).on_hover_text("Original beside the selected ground, with numbers").clicked() {
            tool.compare = tool.chosen_style();
        }
    });
}

/// Pieces the library shows at once.
const SHOWN: usize = 120;

fn library_panel(ui: &mut egui::Ui, tool: &mut AreaTool) {
    ui.label(egui::RichText::new("Library").strong());
    let library = tool.library.get_or_insert_with(chunk_file::library);
    let mut folders: Vec<String> = library.iter().map(|e| e.folder.clone()).filter(|f| !f.is_empty()).collect();
    folders.sort_unstable();
    folders.dedup();
    let mut request = None;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut tool.name).hint_text("Name").desired_width(100.0));
        ui.add(egui::TextEdit::singleline(&mut tool.folder).hint_text("Folder").desired_width(70.0))
            .on_hover_text("Empty: no folder. A new name makes a new folder.");
        if ui.add_enabled(tool.copied.is_some(), egui::Button::new("Save"))
            .on_hover_text("Save the last copy with everything in it as one file. A chunk of the same name and folder is replaced.")
            .clicked() {
            request = Some(Request::SaveChunk);
        }
    });
    if library.is_empty() { ui.small("Nothing saved yet."); }
    if !library.is_empty() {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut tool.search).hint_text("Search").desired_width(100.0));
            let shown = match &tool.shelf { Shelf::All => "All", Shelf::Favourites => "\u{2605} Favourites", Shelf::Folder(name) => name }.to_owned();
            egui::ComboBox::from_id_salt("paraworld-chunk-shelf").selected_text(shown).width(110.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut tool.shelf, Shelf::All, "All");
                ui.selectable_value(&mut tool.shelf, Shelf::Favourites, "\u{2605} Favourites");
                for name in &folders { ui.selectable_value(&mut tool.shelf, Shelf::Folder(name.clone()), name); }
            });
        });
    }
    let (search, shelf) = (tool.search.trim().to_lowercase(), tool.shelf.clone());
    let mut target = None;
    let mut any = library.is_empty();
    let mut shown = 0;
    let columns = ((ui.available_width() - 12.0) / 78.0).floor().clamp(2.0, 8.0) as usize;
    egui::ScrollArea::vertical().id_salt("paraworld-chunk-list").max_height(360.0).auto_shrink([false, true]).show(ui, |ui| egui::Grid::new("paraworld-chunk-grid").spacing([6.0, 4.0]).show(ui, |ui| {
        for (i, entry) in library.iter_mut().enumerate() {
            let here = match &shelf { Shelf::All => true, Shelf::Favourites => entry.favourite, Shelf::Folder(name) => entry.folder == *name };
            if !here || !entry.matches(&search) { continue; }
            any = true;
            shown += 1;
            if shown > SHOWN { continue; }
            let texture = entry.texture.get_or_insert_with(|| ui.ctx().load_texture(format!("chunk-{}", entry.path.display()),
                egui::ColorImage::from_rgba_unmultiplied([entry.side, entry.side], &entry.picture), Default::default()));
            ui.vertical(|ui| {
                ui.set_width(72.0);
                let image = egui::Image::new((texture.id(), egui::vec2(64.0, 64.0)));
                let folder = if entry.folder.is_empty() { String::new() } else { format!("Folder: {}\n", entry.folder) };
                let response = ui.add(egui::Button::image(image))
                    .on_hover_text(format!("{}\n{folder}{}\nRight-click for more", entry.name, entry.info));
                if response.clicked() { request = Some(Request::LoadChunk(i)); }
                response.context_menu(|ui| {
                    if ui.button(if entry.favourite { "No longer a favourite" } else { "\u{2605} Favourite" }).clicked() {
                        entry.favourite = !entry.favourite;
                        chunk_file::set_favourite(&entry.path, entry.favourite);
                        ui.close();
                    }
                    ui.menu_button("Move to folder", |ui| {
                        for name in std::iter::once(&String::new()).chain(&folders).filter(|f| **f != entry.folder) {
                            if ui.button(if name.is_empty() { "No folder" } else { name }).clicked() {
                                (target, request) = (Some(name.clone()), Some(Request::MoveChunk(i)));
                                ui.close();
                            }
                        }
                        ui.small("For a new folder type its name beside Save first:");
                        let new = tool.folder.trim();
                        if ui.add_enabled(!new.is_empty() && !folders.iter().any(|f| f == new), egui::Button::new(format!("New: {new}"))).clicked() {
                            (target, request) = (Some(new.to_owned()), Some(Request::MoveChunk(i)));
                            ui.close();
                        }
                    });
                    ui.menu_button("Delete", |ui| if ui.button("Yes, delete the file for good").clicked() {
                        request = Some(Request::DeleteChunk(i));
                        ui.close();
                    });
                });
                let star = if entry.favourite { "\u{2605} " } else { "" };
                ui.small(format!("{star}{}", entry.name.chars().take(16).collect::<String>()));
            });
            if shown % columns == 0 { ui.end_row(); }
        }
    }));
    if !any { ui.small("Nothing found."); }
    if shown > SHOWN { ui.small(format!("{} more: choose a folder or search.", shown - SHOWN)); }
    ui.horizontal(|ui| {
        if ui.small_button("Refresh").clicked() { tool.library = None; }
        if ui.small_button("Open folder").clicked() && let Some(folder) = chunk_file::folder() {
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::process::Command::new("explorer").arg(folder).spawn();
        }
    });
    if let Some(folder) = target { tool.folder = folder; }
    if request.is_some() { tool.request = request; }
}

fn selection_controls(ui: &mut egui::Ui, tool: &mut AreaTool, edit: &mut TerrainEdit) -> usize {
    ui.horizontal_wrapped(|ui| {
        for (shape, name) in [(Shape::Cells, "Cells 32 m"), (Shape::Rectangle, "Rectangle"), (Shape::Lasso, "Lasso"),
            (Shape::Paint, "Paint")] {
            ui.selectable_value(&mut tool.shape, shape, name);
        }
    });
    ui.small("Drag on the ground. Shift adds, Ctrl takes away.");
    let count = edit.options.masks.selection.len();
    ui.horizontal(|ui| {
        ui.label(format!("{} m\u{b2} selected", count * 4));
        if ui.small_button("Whole tile").clicked() { tool.request = Some(Request::SelectTile); }
        if count > 0 && ui.small_button("Clear").clicked() { change(edit, |points| points.clear()); }
    });
    count
}

impl AreaTool {
    fn water_of(&self, edit: &TerrainEdit, streaming: &WorldStreaming) -> WaterOf {
        (edit.options.masks.serial, (edit.revision, streaming.cross.serial), self.water.settings, self.feather)
    }

    /// Settings, preview and progress of the water erosion.
    fn water_panel(&mut self, ui: &mut egui::Ui, count: usize, edit: &mut TerrainEdit) {
        let w = &mut self.water.settings;
        ui.add(egui::Slider::new(&mut w.strength, 0.1..=4.0).logarithmic(true).text("Strength"))
            .on_hover_text("How deep the streams cut.");
        ui.add(egui::Slider::new(&mut w.spacing, 16.0..=120.0).logarithmic(true).suffix(" m").fixed_decimals(0).text("Valley spacing"));
        ui.add(egui::Slider::new(&mut w.settle, 0.0..=1.0).text("Settling"))
            .on_hover_text("How much of the ground carried away stays at the foot of the slopes.");
        ui.add(egui::Slider::new(&mut w.soften, 0.0..=1.0).text("Roundness"));
        ui.add(egui::Slider::new(&mut w.talus, 20.0..=75.0).suffix("\u{b0}").fixed_decimals(0).text("Steepest slope"));
        if ui.button("Another variation").clicked() { w.seed = w.seed.wrapping_add(1); }
        ui.horizontal(|ui| {
            ui.add_enabled(count > 0, egui::Checkbox::new(&mut self.water.preview, "Preview"))
                .on_hover_text("Shows the result on the ground. Nothing is changed until Apply.");
            if ui.add_enabled(count > 0, egui::Button::new("Apply")).clicked() {
                self.request = Some(Request::Apply);
            }
        });
        if let Some(job) = &self.water.job {
            let share = job.progress.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0;
            ui.add(egui::ProgressBar::new(share).text("Computing"));
            ui.ctx().request_repaint();
        } else if self.water.preview {
            ui.small("Preview: not applied yet.");
        }
        if count == 0 { ui.small("Select ground first, for example with Whole tile."); }
        if edit.options.masks.traces.is_some() {
            ui.separator();
            ui.label("Paint the texture chosen in Paint where the ground is");
            ui.horizontal(|ui| {
                for (trace, name, help) in Traces::ALL {
                    if ui.button(name).on_hover_text(help).clicked() { self.request = Some(Request::PaintTrace(trace)); }
                }
            });
            ui.small("The same traces can limit brushes: see Brush masks of any brush.");
        }
    }

    /// Read the library again when it is shown next.
    pub fn forget_library(&mut self) { self.library = None; }

    /// The file of a library entry.
    fn entry(&self, index: usize) -> Option<PathBuf> {
        self.library.as_ref()?.get(index).map(|e| e.path.clone())
    }
}

/// Segments between neighbouring points of a height map, every `step`-th row
/// and column.
fn net(patch: &Heights, step: i32, lines: &mut Vec<(Vec3, Vec3)>) {
    let at = |k: Key| patch.get(&k).map(|&h| {
        let p = area_ops::world(k);
        Vec3::new(p.x, h + 0.4, p.y)
    });
    for &(x, z) in patch.keys() {
        let Some(from) = at((x, z)) else { continue };
        if z.rem_euclid(step) == 0 && let Some(to) = at((x + 1, z)) { lines.push((from, to)); }
        if x.rem_euclid(step) == 0 && let Some(to) = at((x, z + 1)) { lines.push((from, to)); }
    }
}

/// Outline of the selection and the preview of what would happen.
pub fn show(mut state: ResMut<crate::ParaWorldState>, mut edit: ResMut<TerrainEdit>,
    mut paint: ResMut<TerrainPaint>, mut streaming: ResMut<WorldStreaming>, mut gizmos: Gizmos) {
    if state.dock_tab != 0 || state.mode != 17 || !edit.is_ready() {
        // Its preview goes, the piece stays in hand.
        if state.area.built.is_some() { (state.area.built, state.area.built_of) = (None, None); }
        return;
    }
    if std::mem::take(&mut state.area.release) {
        let tool = &mut state.area;
        // One step at a time: the drag, then the copy in hand, then the selection.
        let text = if !tool.drag.is_empty() {
            tool.drag.clear();
            "Selection drag cancelled"
        } else if tool.put.take().is_some() {
            "Piece on the pointer again"
        } else if tool.placing {
            (tool.placing, tool.move_source) = (false, false);
            "Piece put away; Ctrl+V takes it again"
        } else if !edit.options.masks.selection.is_empty() {
            change(edit.as_mut(), |points| points.clear());
            "Selection cleared"
        } else {
            ""
        };
        if !text.is_empty() { state.status = text.into(); }
    }
    let state = &mut *state;
    let tool = &mut state.area;
    let serial = edit.options.masks.serial;
    let revision = edit.revision;
    let edit = edit.as_mut();
    // Running drag.
    let lift = |p: Vec2| edit.surface_height_clamped(p).map(|h| Vec3::new(p.x, h + 0.6, p.y));
    let white = Color::srgb(1.0, 1.0, 1.0);
    match (tool.shape, tool.drag.as_slice()) {
        (Shape::Rectangle, [a, .., b]) => {
            let corners = [*a, Vec2::new(b.x, a.y), *b, Vec2::new(a.x, b.y), *a];
            let points = corners.windows(2)
                .flat_map(|side| (0..=24).map(|i| side[0].lerp(side[1], i as f32 / 24.0)));
            gizmos.linestrip(points.filter_map(lift), white);
        }
        (Shape::Lasso, line) if line.len() > 1 => gizmos.linestrip(line.iter().copied().filter_map(lift), white),
        _ => {}
    }

    if (tool.outline.0, tool.outline.1) != (serial, revision) {
        let selection = edit.options.masks.selection.clone();
        let mut lines = Vec::new();
        if let Some(range) = padded(selection.iter()) {
            let edge: HashSet<Key> = selection.iter().copied().filter(|&(x, z)|
                [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].iter().any(|n| !selection.contains(n))).collect();
            let ground = gather(range, edit, &mut paint, &mut streaming);
            let heights: Heights = edge.iter().filter_map(|k| ground.get(k).map(|&h| (*k, h))).collect();
            net(&heights, 1, &mut lines);
        }
        tool.outline = (serial, revision, lines);
    }
    for &(a, b) in &tool.outline.2 {
        gizmos.line(a, b, Color::srgb(0.3, 0.75, 1.0));
    }

    if tool.in_hand() {
        let Some(at) = tool.put.or(tool.cursor).map(|p| tool.snapped(p)) else {
            if tool.built.is_some() { (tool.built, tool.built_of) = (None, None); }
            return;
        };
        let of = (tool.piece, (revision, streaming.cross.serial), at, tool.placement, tool.parts, tool.move_source);
        // A large piece follows the pointer in steps, so the view stays smooth.
        let rested = tool.built_at.is_none_or(|(when, took)| when.elapsed() >= took * 2);
        if tool.built_of != Some(of) && rested {
            let start = Instant::now();
            tool.build(at, edit, &mut paint, &mut streaming);
            tool.built_of = Some(of);
            tool.built_at = Some((Instant::now(), start.elapsed()));
        }
        if tool.built.is_some() && !tool.built_heights.is_empty() { state.ground_preview.show(&tool.built_heights); }
        for &(a, b) in &tool.footprint { gizmos.line(a, b, Color::srgb(1.0, 0.82, 0.3)); }
        return;
    }
    if tool.built.is_some() { (tool.built, tool.built_of) = (None, None); }

    let water = &tool.water;
    if tool.settings.op == Op::Water && (tool.filters_open || water.preview || water.apply || water.job.is_some()) {
        let of = tool.water_of(edit, &streaming);
        let feather = tool.feather;
        tool.water.update(of, || {
            let selection = edit.options.masks.selection.clone();
            let ground = gather(padded(selection.iter())?, edit, &mut paint, &mut streaming);
            Some((area_ops::weights(&selection, feather), ground))
        });
        if let Some(done) = tool.water.done.as_ref().filter(|d| d.of == of) {
            if tool.water.apply { tool.request = Some(Request::Apply); }
            else if tool.water.preview { state.ground_preview.show(&done.heights); }
        }
        return;
    }

    if !tool.show_preview || !tool.filters_open || tool.settings.op == Op::Water { return; }
    let of = Some((serial, revision, tool.settings, tool.feather));
    if tool.preview.of != of {
        let patch = tool.patch(edit, &mut paint, &mut streaming);
        let step = area_ops::bounds(patch.keys())
            .map_or(1, |(a, b)| ((b.0 - a.0).max(b.1 - a.1) / 24).max(1));
        let mut lines = Vec::new();
        net(&patch, step, &mut lines);
        tool.preview = Preview { of, lines };
    }
    for &(a, b) in &tool.preview.lines {
        gizmos.line(a, b, Color::srgb(1.0, 0.82, 0.3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::RawArea;
    use wildstar_formats::area::builder::AreaBuilder;

    #[test]
    fn an_object_stored_in_two_tiles_is_copied_once() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("area-tool-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let prop = |index, id: u32, x| {
            let mut raw_record = [0; 104];
            raw_record[..4].copy_from_slice(&id.to_le_bytes());
            AreaProp { index, model_path: Some("a.m3".into()), scale: 1.0, rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
                position_xyz: [x, 10.0, 200.0], tint: 0, name_offset: 0, raw_record, extra: Vec::new() }
        };
        let props = [prop(0, 7, 200.0), prop(5, 7, 200.0), prop(6, 8, 200.0), prop(7, 0, 204.0), prop(8, 0, 204.0)];
        let mut tool = AreaTool::new();
        change(&mut edit, |points| points.extend(area_ops::rectangle(Vec2::splat(160.0), Vec2::splat(240.0))));
        tool.copy(&mut edit, &mut paint, &mut streaming, &props, |_| false);
        let copied = tool.copied.unwrap();
        assert_eq!(copied.objects.iter().map(|o| o.prop.index).collect::<Vec<_>>(), [0, 6, 7, 8]);
        assert_eq!(copied.twins, [5]);
    }

    #[test]
    fn handles_turn_and_resize_a_piece() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("area-tool-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let at = Vec2::new(200.0, 200.0);
        let mut tool = AreaTool::new();
        change(&mut edit, |points| points.extend(area_ops::rectangle(at - 40.0, at + 40.0)));
        tool.copy(&mut edit, &mut paint, &mut streaming, &[], |_| false);
        tool.take_in_hand();
        tool.put_down(at);
        tool.built_level = 10.0;
        tool.built = Some(Arc::new(Built { serial: 1, ground: HashMap::default(), water: Vec::new(), objects: Vec::new() }));

        let mut camera = Camera::default();
        camera.computed.target_info = Some(RenderTargetInfo { physical_size: UVec2::new(1000, 800), scale_factor: 1.0 });
        camera.computed.clip_from_view = PerspectiveProjection { aspect_ratio: 1.25, ..default() }.get_clip_from_view();
        let pivot = Vec3::new(200.0, 10.0, 200.0);
        let place = GlobalTransform::from(Transform::from_xyz(200.0, 210.0, 260.0).looking_at(pivot, Vec3::Y));
        let view = View { camera: &camera, camera_transform: &place, scale: 1.0 };
        let arm = place.translation().distance(pivot) * crate::prop_edit::GIZMO_SIZE;
        let screen = |world: Vec3| {
            let p = camera.world_to_viewport(&place, world).unwrap();
            egui::pos2(p.x, p.y)
        };
        let painter = egui::Context::default().debug_painter();
        let drag = |tool: &mut AreaTool, from: egui::Pos2, to: egui::Pos2| {
            for (pointer, pressed, down) in [(from, true, true), (to, false, true), (to, false, false)] {
                let mouse = Mouse { pointer: Some(pointer), pressed, down, over: true, alt: false, shift: false, ctrl: false };
                tool.handles(&view, &mouse, &painter);
            }
        };
        let on_ring = |degrees: f32| {
            let a = degrees.to_radians();
            screen(pivot + Vec3::new(a.cos(), 0.0, a.sin()) * arm)
        };
        // The piece turns as far as the pointer went round it.
        tool.handle = Mode::Turn;
        drag(&mut tool, on_ring(20.0), on_ring(60.0));
        assert!((tool.placement.angle - 40.0).abs() < 1.0, "{}", tool.placement.angle);
        assert_eq!((tool.placement.size, tool.put), (1.0, Some(at)));
        // The upright ring of an object is not there for ground.
        let upright = screen(pivot + Vec3::new(0.6, 0.0, 0.0) * arm);
        drag(&mut tool, upright, upright + egui::vec2(0.0, 60.0));
        assert!((tool.placement.angle - 40.0).abs() < 1.0, "{}", tool.placement.angle);

        tool.handle = Mode::Scale;
        let (centre, tip) = (screen(pivot), screen(pivot + Vec3::X * arm));
        drag(&mut tool, tip, centre + (tip - centre) * 1.5);
        assert!((tool.placement.size - 1.5).abs() < 0.02, "{}", tool.placement.size);
        assert!((tool.placement.angle - 40.0).abs() < 1.0);
    }

    #[test]
    fn generate_copy_and_move_on_a_tile() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("area-tool-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let (from, to) = (Vec2::new(100.0, 100.0), Vec2::new(300.0, 300.0));
        let mut tool = AreaTool::new();
        change(&mut edit, |points| points.extend(area_ops::rectangle(from - 40.0, from + 40.0)));

        tool.settings.op = Op::Mountain;
        let patch = tool.patch(&mut edit, &mut paint, &mut streaming);
        assert!(write_heights(&patch, &mut edit, &mut paint, &mut streaming));
        edit.end_stroke();
        let top = edit.surface_height(from).unwrap();
        assert!(top > 25.0, "{top}");

        tool.move_source = true;
        tool.copy(&mut edit, &mut paint, &mut streaming, &[], |_| false);
        tool.paste(to, &mut edit, &mut paint, &mut streaming).unwrap();
        edit.end_stroke();
        assert!((edit.surface_height(to).unwrap() - top).abs() < 0.3);
        assert!((edit.surface_height(from).unwrap() - 10.0).abs() < 0.3);
        assert!(edit.undo());
        assert!((edit.surface_height(from).unwrap() - top).abs() < 0.01);

        // A copy taken into a file and back pastes the same shape elsewhere.
        tool.move_source = false;
        change(&mut edit, |points| {
            points.clear();
            points.extend(area_ops::rectangle(from - 40.0, from + 40.0));
        });
        tool.copy(&mut edit, &mut paint, &mut streaming, &[], |_| false);
        let bytes = chunk_file::encode(tool.copied.as_ref().unwrap());
        tool.copied = chunk_file::decode(&bytes);
        let elsewhere = Vec2::new(100.0, 300.0);
        tool.paste(elsewhere, &mut edit, &mut paint, &mut streaming).unwrap();
        edit.end_stroke();
        assert!((edit.surface_height(elsewhere).unwrap() - top).abs() < 0.3);
        assert!(edit.undo());

        // Texture rules follow the ground that is reshaped.
        edit.options.follow_rules = Some(crate::terrain_tools::SplatRules { layers: [0, 5, 0, 0],
            low_top: 0.0, high_bottom: 100.0, blend: 4.0, cliff_slope: 35.0 });
        edit.take_changed();
        edit.begin_stroke(from);
        edit.brush_ext(from, 10.0, 1.0, 1.0, 0.0, 0.1, crate::terrain_edit::BrushMode::Raise, 0, None, false);
        edit.end_stroke();
        assert!(edit.take_changed().contains(&area_ops::key(from)));

        // A selection left behind does not lock the brushes elsewhere.
        let outside = Vec2::new(420.0, 420.0);
        edit.begin_stroke(outside);
        edit.brush_ext(outside, 10.0, 30.0, 1.0, 0.0, 0.1, crate::terrain_edit::BrushMode::Raise, 0, None, false);
        edit.end_stroke();
        assert!(edit.surface_height(outside).unwrap() > 10.5);

        // Brushes stay inside the selection when asked to.
        edit.options.masks.selection_limits = true;
        edit.begin_stroke(to);
        edit.brush_ext(to, 10.0, 1.0, 1.0, 0.0, 0.1, crate::terrain_edit::BrushMode::Raise, 0, None, false);
        assert!((edit.surface_height(to).unwrap() - 10.0).abs() < 0.01);
    }

    #[test]
    fn a_trace_is_painted_with_the_chosen_texture() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("trace-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let pixels: Vec<u8> = [255, 0, 0, 0].repeat(1024 * 1024);
        paint.load(&area, &pixels, Vec2::splat(256.0)).unwrap();
        // A stream along x = 60 m; everything else only worn.
        edit.options.masks.traces = Some(Arc::new(area_ops::rectangle(Vec2::splat(40.0), Vec2::splat(80.0)).into_iter()
            .map(|k| (k, Trace { worn: 1.0, settled: 0.0, stream: if (29..=31).contains(&k.0) { 1.0 } else { 0.0 } }))
            .collect()));
        assert!(!paint_trace(Traces::Settled, 99, &mut edit, &mut paint, &mut streaming));
        assert!(paint_trace(Traces::Streams, 99, &mut edit, &mut paint, &mut streaming));
        let share = |paint: &TerrainPaint, x: f32| paint.texel_at(Vec2::new(x, 60.25)).unwrap().iter()
            .find(|l| l.0 == 99).map_or(0.0, |l| l.1);
        assert!(share(&paint, 60.25) > 0.95, "{}", share(&paint, 60.25));
        assert_eq!((share(&paint, 50.25), share(&paint, 70.25)), (0.0, 0.0));
        assert!(paint_trace(Traces::Worn, 99, &mut edit, &mut paint, &mut streaming));
        assert!(share(&paint, 50.25) > 0.95);
    }

    /// One tile with textures, colour, a lake, two zones and changing skies.
    fn world() -> (TerrainEdit, TerrainPaint, WorldStreaming, crate::LoadedArea, crate::water_tool::WaterTool, crate::zone_sky::ZoneSky) {
        use std::collections::BTreeMap;
        use wildstar_formats::area::water_write::WaterStyle;
        let path = std::path::Path::new("T.4040.area");
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let cells = (0..256).map(|i| (i, CellAssign { zone: Some(if i % 16 < 4 { 10 } else { 20 }),
            sky: Some(5 + (i % 3) as u32), ..Default::default() })).collect();
        let area = RawArea::from_bytes(area.with_zone_sky(&cells).unwrap()).unwrap();
        // Every corner is shared: take the sky of the cell to its lower right.
        let corners = (0..256).map(|i| (i, CellAssign { corners: std::array::from_fn(|n|
            Some(([0, 0, 0, 5 + ((i % 16 + n % 2) % 3) as u32], [0, 0, 0, 255]))), ..Default::default() })).collect();
        let area = RawArea::from_bytes(area.with_zone_sky(&corners).unwrap()).unwrap();
        let lake: HashSet<Key> = area_ops::rectangle(Vec2::new(84.0, 90.0), Vec2::new(110.0, 104.0)).into_iter().collect();
        let water = CellWater::Area { inside: Arc::new(lake), height: 11.5, style: WaterStyle::presets()[1].1 };
        let water: BTreeMap<_, _> = [34, 35, 50, 51].map(|i| (i, water.clone())).into();
        let area = RawArea::from_bytes(area.with_water([0.0, 0.0], &water).unwrap().0).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(path, &area, Vec2::splat(256.0));
        let mut paint = TerrainPaint::default();
        let pixels: Vec<u8> = (0..1024 * 1024).flat_map(|i| { let v = (i % 1024 / 3 % 200) as u8; [255 - v, v, 0, 0] }).collect();
        paint.load(&area, &pixels, Vec2::splat(256.0)).unwrap();
        for cell in 0..256 { paint.slots[cell] = [1, 2, 0, 0]; }
        (edit, paint, WorldStreaming::default(), crate::LoadedArea { tile: Some(area), ..Default::default() }, Default::default(), Default::default())
    }

    #[test]
    fn a_copy_brings_everything_and_changes_nothing_where_it_came_from() {
        let (mut edit, mut paint, mut streaming, mut loaded, mut water, mut sky) = world();
        let mut data = DataTool::default();
        let start = (edit.grid().unwrap().heights, loaded.tile.as_ref().unwrap().original.clone());
        let mut tool = AreaTool::new();
        // Its middle is at (96, 96), a corner of the cells.
        let take = |tool: &mut AreaTool, middle: Vec2, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
            loaded: &crate::LoadedArea, data: &DataTool| {
            change(edit, |points| { points.clear(); points.extend(area_ops::rectangle(middle - 32.0, middle + 32.0)); });
            tool.copy(edit, paint, streaming, &[], |_| false);
            tool.copy_data(data, streaming, loaded, edit);
        };
        let put = |tool: &mut AreaTool, at: Vec2, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
            loaded: &mut crate::LoadedArea, data: &mut DataTool, water: &mut crate::water_tool::WaterTool, sky: &mut crate::zone_sky::ZoneSky| {
            let level = tool.paste(at, edit, paint, streaming).unwrap().1;
            edit.end_stroke();
            paint.end();
            tool.paste_data(at, data, streaming, loaded, edit);
            let zones = tool.paste_zones(at, data, streaming, loaded, edit);
            let sky_done = tool.paste_sky(at, sky, streaming, loaded, edit).unwrap();
            sky.end_step();
            let water_done = tool.paste_water(at, level, false, water, streaming, loaded, edit).unwrap();
            data.refresh(streaming, loaded, edit);
            (zones, sky_done, water_done)
        };
        let from = Vec2::splat(96.0);
        for feather in [0.0, 20.0] {
            tool.feather = feather;
            take(&mut tool, from, &mut edit, &mut paint, &mut streaming, &loaded, &data);
            let copied = tool.copied.as_ref().unwrap();
            assert!(!copied.water.is_empty() && !copied.sky.is_empty() && copied.zones.len() == 33 * 33);
            let done = put(&mut tool, from, &mut edit, &mut paint, &mut streaming, &mut loaded, &mut data, &mut water, &mut sky);
            assert_eq!(done, (false, false, false), "feather {feather}");
            assert_eq!((edit.pushes, paint.pushes, data.pushes, water.pushes, sky.pushes), (0, 0, 0, 0, 0));
        }
        assert_eq!(start.0, edit.grid().unwrap().heights);
        assert_eq!(start.1, loaded.tile.as_ref().unwrap().original);

        // Turned elsewhere, then from there back to where it came from.
        tool.feather = 0.0;
        tool.placement.seam = 0.0;
        take(&mut tool, from, &mut edit, &mut paint, &mut streaming, &loaded, &data);
        let look = |paint: &TerrainPaint| -> Vec<_> { (0..128).flat_map(|z| (0..128).map(move |x| (x, z)))
            .map(|(x, z)| paint.texel_at(from - 32.0 + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 0.5).unwrap()).collect() };
        let before = look(&paint);
        let to = Vec2::new(320.0, 352.0);
        tool.placement.angle = 90.0;
        assert_eq!(put(&mut tool, to, &mut edit, &mut paint, &mut streaming, &mut loaded, &mut data, &mut water, &mut sky), (true, true, true));
        assert_eq!((data.pushes, water.pushes, sky.pushes), (1, 1, 1), "one step each");
        let area = loaded.tile.as_ref().unwrap();
        let wet = |area: &RawArea| area.cells.iter().flatten().flat_map(|c| c.water_surfaces()).collect::<Vec<_>>();
        // 10 m along X are now 10 m along Z.
        let zone = |at: Vec2, area: &RawArea| { let l = at * 2.0; let (x, z) = (l.x as usize, l.y as usize);
            area.cells[z / 64 * 16 + x / 64].as_ref().unwrap().zone_id_at(x % 64, z % 64) };
        assert_eq!((zone(from + Vec2::new(-10.0, 3.0), area), zone(from + Vec2::new(31.0, 3.0), area)), (Some(10), Some(10)));
        assert_eq!(zone(to + Vec2::new(-3.0, -10.0), area), Some(10));
        assert_eq!(zone(to + Vec2::new(40.0, 0.0), area), Some(20));
        assert!(wet(area).iter().any(|s| s.over(&|k| area_ops::world(k).distance(to) < 12.0).is_some()));

        take(&mut tool, to, &mut edit, &mut paint, &mut streaming, &loaded, &data);
        tool.placement.angle = 270.0;
        let done = put(&mut tool, from, &mut edit, &mut paint, &mut streaming, &mut loaded, &mut data, &mut water, &mut sky);
        assert_eq!(done, (false, false, false), "there and back is the same");
        assert_eq!(before, look(&paint));
        assert_eq!(start.0, edit.grid().unwrap().heights);
    }

    #[test]
    fn a_free_turn_reads_softly_and_cuts_water_at_the_cells() {
        let (mut edit, mut paint, mut streaming, mut loaded, mut water, _) = world();
        let data = DataTool::default();
        let mut tool = AreaTool::new();
        let (from, to) = (Vec2::splat(96.0), Vec2::new(330.0, 341.0));
        tool.feather = 0.0;
        change(&mut edit, |points| points.extend(area_ops::rectangle(from - 32.0, from + 32.0)));
        tool.copy(&mut edit, &mut paint, &mut streaming, &[], |_| false);
        tool.copy_data(&data, &streaming, &loaded, &edit);
        tool.placement.angle = 33.0;
        let level = tool.paste(to, &mut edit, &mut paint, &mut streaming).unwrap().1;
        assert!(tool.paste_water(to, level, false, &mut water, &mut streaming, &mut loaded, &edit).unwrap());
        // The stripes of the source run on without jumps: neighbours differ little.
        let share = |at: Vec2| paint.texel_at(at).unwrap().iter().filter(|l| l.0 == 2).map(|l| l.1).sum::<f32>();
        let along = Vec2::from_angle(33.0_f32.to_radians());
        for i in -30..30 {
            // Over the source this walks half a metre along X at a time.
            let at = to + along * i as f32 * 0.5;
            let source = paint.texel_at(from + Vec2::new(i as f32 * 0.5 + 0.01, 0.01)).unwrap()[1].1;
            assert!((share(at) - source).abs() < 0.03, "{i}: {} {source}", share(at));
        }
        let area = loaded.tile.as_ref().unwrap();
        let mut size = 0.0;
        for (i, cell) in area.cells.iter().enumerate().filter(|(i, _)| i / 16 > 6) {
            let low = Vec2::new((i % 16) as f32, (i / 16) as f32) * 32.0;
            for s in cell.as_ref().unwrap().water_surfaces() {
                let (a, b) = s.bounds();
                assert!(a[0] >= low.x - 0.01 && a[1] >= low.y - 0.01 && b[0] <= low.x + 32.01 && b[1] <= low.y + 32.01);
                size += s.triangles().iter().map(|(_, t)| { let d = |a: usize, i: usize| (t[a][i] - t[0][i]) as f32 / 100.0;
                    (d(1, 0) * d(2, 2) - d(1, 2) * d(2, 0)).abs() / 2.0 }).sum::<f32>();
            }
        }
        let source: f32 = tool.copied.as_ref().unwrap().water.iter().flat_map(|s| s.triangles()).map(|(_, t)| {
            let d = |a: usize, i: usize| (t[a][i] - t[0][i]) as f32 / 100.0;
            (d(1, 0) * d(2, 2) - d(1, 2) * d(2, 0)).abs() / 2.0 }).sum();
        assert!((size - source).abs() < source * 0.02, "{size} {source}");
    }

    /// Computed in the background, applied as one step.
    #[test]
    fn water_erosion_runs_beside_the_editor_and_leaves_traces() {
        use crate::terrain_edit::BrushMode;
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("water-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let middle = Vec2::splat(256.0);
        change(&mut edit, |points| points.extend(area_ops::rectangle(middle - 90.0, middle + 90.0)));
        let mut tool = AreaTool::new();
        tool.settings.op = Op::Mountain;
        let hill = tool.patch(&mut edit, &mut paint, &mut streaming);
        assert!(write_heights(&hill, &mut edit, &mut paint, &mut streaming));
        edit.end_stroke();

        tool.water.preview = true;
        let of = tool.water_of(&edit, &streaming);
        let start = std::time::Instant::now();
        while tool.water.done.is_none() && start.elapsed().as_secs() < 60 {
            let selection = edit.options.masks.selection.clone();
            tool.water.update(of, || Some((area_ops::weights(&selection, 8.0),
                gather(padded(selection.iter())?, &mut edit, &mut paint, &mut streaming))));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let done = tool.water.done.take().expect("finished");
        assert!(done.of == of && tool.water.job.is_none());
        let before = edit.grid().unwrap().heights;
        assert!(write_heights(&done.heights, &mut edit, &mut paint, &mut streaming));
        edit.end_stroke();
        assert!(tool.water_of(&edit, &streaming) != of, "the old result no longer counts");
        assert_ne!(before, edit.grid().unwrap().heights);

        // A brush that keeps to the streams leaves the ground between them.
        edit.options.masks.traces = Some(done.traces.clone());
        edit.options.masks.trace = Traces::Streams;
        let eroded = edit.grid().unwrap().heights;
        edit.begin_stroke(middle);
        edit.brush_ext(middle, 80.0, 20.0, 1.0, 0.0, 0.2, BrushMode::Raise, 0, None, false);
        edit.end_stroke();
        let after = edit.grid().unwrap().heights;
        let (mut wet, mut dry) = (0, 0);
        for (i, (a, b)) in after.iter().zip(&eroded).enumerate() {
            if a == b { continue; }
            let key = ((i % 257) as i32, (i / 257) as i32);
            if done.traces.get(&key).is_some_and(|t| t.stream > 0.15) { wet += 1; } else { dry += 1; }
        }
        assert!(wet > 20 && dry == 0, "{wet} {dry}");
        assert!(edit.undo() && edit.undo());
        assert_eq!(before, edit.grid().unwrap().heights);
    }

    /// A copy laid over the border of two tiles leaves one shared border.
    #[test]
    fn a_paste_over_a_tile_border_agrees_in_both_tiles() {
        use crate::cross_tile::{origin_of, tests::flat_tile};
        use wildstar_formats::zone::ZoneTileCoords;
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let mut streaming = WorldStreaming::default();
        for coords in [west, east] { streaming.loaded_tiles.insert(coords, flat_tile(coords)); }
        streaming.bound_tile = Some(west);
        let mut edit = TerrainEdit::default();
        let grid = flat_tile(west).cached_heights.unwrap();
        edit.load_from_grid(std::path::Path::new("cross-test-64.area"), &grid, origin_of(west));
        let mut paint = TerrainPaint::default();
        let from = origin_of(west) - Vec2::new(150.0, 0.0);
        let mut tool = AreaTool::new();
        change(&mut edit, |points| points.extend(area_ops::rectangle(from - 40.0, from + 40.0)));
        tool.settings.op = Op::Mountain;
        let patch = tool.patch(&mut edit, &mut paint, &mut streaming);
        assert!(write_heights(&patch, &mut edit, &mut paint, &mut streaming));
        edit.end_stroke();
        tool.copy(&mut edit, &mut paint, &mut streaming, &[], |_| false);
        let border = origin_of(west) + Vec2::new(256.0, 0.0);
        tool.paste(border, &mut edit, &mut paint, &mut streaming).unwrap();
        edit.end_stroke();
        // Painting with the copy: more clicks over and beside the first.
        for shift in [Vec2::new(-30.0, 26.0), Vec2::new(24.0, -40.0), Vec2::new(60.0, 80.0)] {
            tool.paste(border + shift, &mut edit, &mut paint, &mut streaming).unwrap();
            edit.end_stroke();
        }
        let own = edit.grid().unwrap();
        let other = streaming.loaded_tiles[&east].cached_heights.as_ref().unwrap();
        let mut raised = 0;
        for z in 0..257 {
            let (a, b) = (own.heights[z * 257 + 256], other.heights[z * 257]);
            assert!((a - b).abs() < 0.01, "row {z}: west {a} east {b}");
            if a > 1.0 { raised += 1; }
        }
        assert!(raised > 10, "the paste reached the border: {raised}");
    }
}
