//! The Select mode: choosing ground, running filters and generators on it, and
//! copying or moving it.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::egui;

use crate::area_ops::{self, Clip, Heights, Key, Op, OpSettings, Placement};
use crate::chunk_file;
use crate::data_tool::DataTool;
use crate::erosion::{self, Trace, Water};
use crate::shaping::Traces;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::streaming::WorldStreaming;
use wildstar_formats::area::AreaProp;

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
    /// The source, for moving; empty for a chunk from a file.
    pub selection: HashSet<Key>,
}

/// What a paste brings along.
#[derive(Clone, Copy)]
pub struct PasteParts {
    pub height: bool,
    pub textures: bool,
    pub colors: bool,
    pub holes: bool,
    pub marks: bool,
    pub objects: bool,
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
            delete_existing: false, snap: true, grid: false }
    }
}

#[derive(Default)]
struct Preview {
    /// What it was computed from.
    of: Option<(u64, u64, OpSettings, f32, Option<Vec2>, Placement)>,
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

#[derive(Default)]
pub struct AreaTool {
    pub shape: Shape,
    pub settings: OpSettings,
    /// Soft edge of the selection in metres.
    pub feather: f32,
    pub show_preview: bool,
    pub parts: PasteParts,
    /// Name for the next saved chunk.
    name: String,
    library: Option<Vec<chunk_file::Entry>>,
    placement: Placement,
    /// Take the source away when placing.
    pub move_source: bool,
    /// The next click places the copy.
    pub placing: bool,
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
}

fn change(edit: &mut TerrainEdit, change: impl FnOnce(&mut HashSet<Key>)) {
    change(Arc::make_mut(&mut edit.options.masks.selection));
    edit.options.masks.serial += 1;
}

impl AreaTool {
    pub fn new() -> Self {
        Self { show_preview: true, feather: 8.0, ..Default::default() }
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
    /// The new heights that the settings, or the copy at `at`, would give.
    fn patch(&self, at: Option<Vec2>, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
        streaming: &mut WorldStreaming) -> Heights {
        match (at, self.copied.as_ref()) {
            (Some(at), Some(copied)) => {
                let targets = copied.clip.targets(at, &self.placement);
                let Some(range) = padded(&targets) else { return Heights::new() };
                let ground = gather(range, edit, paint, streaming);
                copied.clip.paste(at, &self.placement, &ground)
            }
            _ => {
                let selection = edit.options.masks.selection.clone();
                let Some(range) = padded(selection.iter()) else { return Heights::new() };
                let ground = gather(range, edit, paint, streaming);
                area_ops::apply(&self.settings, &area_ops::weights(&selection, self.feather), &ground)
            }
        }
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
        let weights = area_ops::weights(&selection, self.feather);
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
        let objects: Vec<Object> = props.iter().filter(|p| found.contains(&p.index) && !removed(p.index)).map(|p| {
            let mut prop = p.clone();
            let from = Vec2::new(p.position_xyz[0], p.position_xyz[2]);
            let below = ground.get(&area_ops::key(from)).copied().or_else(|| edit.surface_height(from));
            let above = below.map_or(0.0, |h| p.position_xyz[1] - h);
            prop.position_xyz = [from.x - centre.x, p.position_xyz[1], from.y - centre.y];
            Object { prop, above }
        }).collect();
        let text = format!("Copied {} m\u{b2} and {} object(s).", selection.len() * 4, objects.len());
        self.copied = Some(Copied { clip, textures, colors, objects, selection, ..Default::default() });
        self.placing = true;
        text
    }

    /// Holes and marks of the selection, added to the copy just taken.
    fn copy_data(&mut self, data: &DataTool, streaming: &WorldStreaming, loaded: &crate::LoadedArea,
        edit: &TerrainEdit) {
        let Some(copied) = self.copied.as_mut() else { return };
        let centre = copied.clip.centre;
        for &k in &copied.selection {
            let at = area_ops::world(k);
            if data.sample(streaming, loaded, edit, at).is_some_and(|s| s.0) {
                copied.holes.insert(area_ops::key(at - centre));
            }
            for dz in 0..4 {
                for dx in 0..4 {
                    let texel = at + Vec2::new(dx as f32, dz as f32) * TEXEL - 0.75;
                    let Some((_, bits)) = data.sample(streaming, loaded, edit, texel) else { continue };
                    if bits != 0 {
                        let offset = ((texel - centre) / TEXEL).floor();
                        copied.marks.insert((offset.x as i32, offset.y as i32), bits);
                    }
                }
            }
        }
    }

    /// Holes and marks of the copy placed around `at`.
    fn paste_data(&self, at: Vec2, data: &mut DataTool, streaming: &WorldStreaming, loaded: &crate::LoadedArea,
        edit: &TerrainEdit) {
        let Some(copied) = self.copied.as_ref() else { return };
        if !self.parts.holes && !self.parts.marks { return; }
        let placement = self.placement;
        let inside = |offset: Vec2| copied.clip.points.get(&area_ops::key(offset)).is_some_and(|p| p.1 >= 0.5);
        let (mut holes, mut marks) = (Vec::new(), Vec::new());
        for k in copied.clip.targets(at, &placement) {
            let world = area_ops::world(k);
            let offset = placement.source(world - at);
            if !inside(offset) { continue; }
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

    /// Write the copy around `at`; returns the objects to add there.
    fn paste(&mut self, at: Vec2, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
        streaming: &mut WorldStreaming) -> Option<Vec<AreaProp>> {
        let at = self.snapped(at);
        let copied = self.copied.as_ref()?;
        let (placement, parts) = (self.placement, self.parts);
        let moving = self.move_source && !copied.selection.is_empty();
        let targets = copied.clip.targets(at, &placement);
        let both = targets.iter().chain(moving.then_some(&copied.selection).into_iter().flatten());
        let range = padded(both)?;
        let mut ground = gather(range, edit, paint, streaming);
        let mut patch = Heights::new();
        if moving {
            let weights = area_ops::weights(&copied.selection, self.feather);
            patch = Clip::cleared(&copied.selection, &weights, &ground);
            ground.extend(patch.iter().map(|(&k, &h)| (k, h)));
        }
        if parts.height {
            patch.extend(copied.clip.paste(at, &placement, &ground));
        }
        write_heights(&patch, edit, paint, streaming);

        let weights: Heights = copied.clip.points.iter().map(|(&k, p)| (k, p.1)).collect();
        let found = |world: Vec2| {
            let offset = placement.source(world - at);
            let weight = *weights.get(&area_ops::key(offset))?;
            let texel = (offset / TEXEL).floor();
            Some(((texel.x as i32, texel.y as i32), weight))
        };
        let range = (area_ops::world(range.0), area_ops::world(range.1));
        if parts.textures && !copied.textures.is_empty() {
            let source = |world: Vec2| found(world).and_then(|(t, w)| copied.textures.get(&t).map(|l| (*l, w)));
            streaming.for_tiles(range, edit, paint, &mut |_, p| (false, p.write_texels(range, &source)));
        }
        if parts.colors && !copied.colors.is_empty() {
            let source = |world: Vec2| found(world).and_then(|(t, w)| copied.colors.get(&t).map(|c| (*c, w)));
            streaming.for_tiles(range, edit, paint, &mut |_, p| (false, p.write_colors(range, &source)));
        }
        if !parts.objects { return Some(Vec::new()); }
        let objects = copied.objects.iter().map(|object| {
            let mut prop = object.prop.clone();
            let to = at + placement.place(Vec2::new(prop.position_xyz[0], prop.position_xyz[2]));
            let level = patch.get(&area_ops::key(to)).or_else(|| ground.get(&area_ops::key(to))).copied()
                .or_else(|| edit.surface_height(to));
            let height = match level {
                Some(level) if parts.snap => level + object.above,
                _ => prop.position_xyz[1] + placement.lift,
            };
            prop.position_xyz = [to.x, height, to.y];
            prop.rotation_xyzw = placement.turn(Quat::from_array(prop.rotation_xyzw)).to_array();
            prop
        }).collect();
        Some(objects)
    }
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
            let copied = state.area.copied.as_ref()?;
            let file = chunk_file::file_name(&state.area.name);
            state.status = match chunk_file::folder().ok_or_else(|| "No settings folder".to_string())
                .and_then(|folder| chunk_file::save(&folder.join(&file), copied)) {
                Ok(()) => format!("Chunk saved as {file}"),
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
                    state.area.copied = Some(copied);
                    state.area.placing = true;
                    state.area.move_source = false;
                    state.status = "Chunk in hand: click on the ground to place it.".into();
                }
                Err(error) => state.status = error,
            }
            return None;
        }
        Request::DeleteChunk(i) => {
            let path = state.area.entry(i)?;
            state.status = match std::fs::remove_file(&path) {
                Ok(()) => "Chunk removed from the library.".into(),
                Err(error) => format!("Chunk not removed: {error}"),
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
            let patch = state.area.patch(None, edit, paint, streaming);
            state.status = if write_heights(&patch, edit, paint, streaming) {
                "Done; one undo step.".into()
            } else {
                edit.blocked().unwrap_or("Nothing changed. Select ground first.").into()
            };
        }
        Request::Copy => {
            let list = if zone { &streaming.zone_props } else { &loaded.props }.clone();
            state.status = state.area.copy(edit, paint, streaming, &list, |i| props.edit.is_removed(i));
            state.area.copy_data(&state.data, streaming, loaded, edit);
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
            let objects = state.area.paste(at, edit, paint, streaming)?;
            state.area.paste_data(at, &mut state.data, streaming, loaded, edit);
            if moving && let Some(copied) = state.area.copied.as_ref() {
                old.extend(copied.objects.iter().map(|o| o.prop.index));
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
            state.status = format!("{} with {count} object(s). Undo takes it all back.",
                if moving { "Moved" } else { "Placed" });
            if moving {
                state.area.placing = false;
                state.area.copied = None;
                change(edit, |points| points.clear());
            }
        }
        Request::SaveChunk | Request::LoadChunk(_) | Request::DeleteChunk(_) => {}
    }
    // Painting with several textures and ground end up in the shared history.
    edit.end_stroke();
    paint.end();
    streaming.finish_stroke(edit, paint);
    // Whatever this changed is one step in the history.
    match request {
        Request::Paste(_) => Some("Chunk paste"),
        Request::Apply => Some("Area filter"),
        Request::PaintTrace(_) => Some("Paint traces"),
        _ => None,
    }
}

/// Copy the given points for an AI client. Selection and panel of the user stay as they are.
#[allow(clippy::too_many_arguments)]
pub fn take(points: HashSet<Key>, feather: f32, state: &mut crate::ParaWorldState, edit: &mut TerrainEdit,
    paint: &mut TerrainPaint, streaming: &mut WorldStreaming, loaded: &mut crate::LoadedArea,
    props: &mut crate::prop_edit::PropScene) -> Option<Copied> {
    let tool = AreaTool { feather, request: Some(Request::Copy), ..AreaTool::new() };
    let mine = std::mem::replace(&mut state.area, tool);
    let selection = std::mem::replace(&mut edit.options.masks.selection, Arc::new(points));
    run(state, edit, paint, streaming, loaded, props);
    edit.options.masks.selection = selection;
    let mut copied = std::mem::replace(&mut state.area, mine).copied?;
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

pub fn panel(ui: &mut egui::Ui, tool: &mut AreaTool, edit: &mut TerrainEdit) {
    let count = selection_controls(ui, tool, edit);
    ui.checkbox(&mut edit.options.masks.selection_limits, "Brushes stay inside the selection");

    ui.separator();
    egui::CollapsingHeader::new("Filters and generators").id_salt("paraworld-area-ops").default_open(true).show(ui, |ui| {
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
    });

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
    ui.add(egui::Slider::new(&mut tool.feather, 0.0..=60.0).suffix(" m").text("Soft edge"));
    count
}

/// The chunk tool: take a piece of the map, keep it, put it down elsewhere.
pub fn chunk_panel(ui: &mut egui::Ui, tool: &mut AreaTool, edit: &mut TerrainEdit) {
    let count = selection_controls(ui, tool, edit);
    if ui.add_enabled(count > 0, egui::Button::new("Copy selection")).clicked() {
        tool.request = Some(Request::Copy);
    }

    ui.separator();
    ui.label(egui::RichText::new("Chunk library").strong());
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut tool.name).hint_text("Name").desired_width(140.0));
        if ui.add_enabled(tool.copied.is_some(), egui::Button::new("Save copy"))
            .on_hover_text("Ground, textures, colours, holes, road and clutter marks and objects, as one file. \
                A chunk of the same name is replaced.")
            .clicked() {
            tool.request = Some(Request::SaveChunk);
        }
    });
    let mut request = None;
    let library = tool.library.get_or_insert_with(chunk_file::library);
    if library.is_empty() { ui.small("Nothing saved yet."); }
    ui.horizontal_wrapped(|ui| {
        for (i, entry) in library.iter_mut().enumerate() {
            let size = chunk_file::PICTURE;
            let texture = entry.texture.get_or_insert_with(|| ui.ctx().load_texture(format!("chunk-{}", entry.name),
                egui::ColorImage::from_rgba_unmultiplied([size, size], &entry.picture), Default::default()));
            ui.vertical(|ui| {
                ui.set_width(72.0);
                let image = egui::Image::new((texture.id(), egui::vec2(64.0, 64.0)));
                let response = ui.add(egui::Button::image(image))
                    .on_hover_text(format!("{}\n{}\nRight-click to remove", entry.name, entry.info));
                if response.clicked() { request = Some(Request::LoadChunk(i)); }
                response.context_menu(|ui| {
                    if ui.button("Delete this chunk file").clicked() {
                        request = Some(Request::DeleteChunk(i));
                        ui.close();
                    }
                });
                ui.small(entry.name.chars().take(12).collect::<String>());
            });
        }
    });
    ui.horizontal(|ui| {
        if ui.small_button("Refresh").clicked() { tool.library = None; }
        if ui.small_button("Open folder").clicked() && let Some(folder) = chunk_file::folder() {
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::process::Command::new("explorer").arg(folder).spawn();
        }
    });
    if request.is_some() { tool.request = request; }
    if tool.copied.is_none() { return; }

    ui.separator();
    ui.label(egui::RichText::new("Paste").strong());
    ui.checkbox(&mut tool.placing, "Click on the ground to place");
    let parts = &mut tool.parts;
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
    });
    ui.checkbox(&mut parts.delete_existing, "Delete objects already there");
    ui.horizontal(|ui| {
        ui.label("Objects");
        ui.selectable_value(&mut parts.snap, true, "Snap to terrain");
        ui.selectable_value(&mut parts.snap, false, "Keep height");
    });
    let placement = &mut tool.placement;
    ui.horizontal(|ui| {
        ui.label("Height");
        ui.selectable_value(&mut placement.absolute, false, "Relative").on_hover_text("Fits onto the ground there.");
        ui.selectable_value(&mut placement.absolute, true, "Absolute").on_hover_text("The height it was copied from.");
    });
    ui.horizontal(|ui| {
        ui.label("Rotate");
        for angle in [0.0, 90.0, 180.0, 270.0] {
            ui.selectable_value(&mut placement.angle, angle, format!("{angle:.0}\u{b0}"));
        }
    });
    ui.add(egui::Slider::new(&mut placement.angle, 0.0..=360.0).suffix("\u{b0}").text("Turn"));
    ui.horizontal(|ui| {
        ui.checkbox(&mut placement.mirror_x, "Mirror X");
        ui.checkbox(&mut placement.mirror_z, "Mirror Z");
        ui.checkbox(&mut parts.grid, "32 m grid");
    });
    ui.add(egui::Slider::new(&mut placement.lift, -100.0..=100.0).suffix(" m").text("Height +/-"));
    ui.add(egui::Slider::new(&mut placement.stretch, 0.0..=3.0).text("Multiply"));
    egui::CollapsingHeader::new("Join with the ground").id_salt("paraworld-chunk-join").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (join, name, help) in crate::combine::Combine::ALL {
                ui.selectable_value(&mut placement.join, join, name).on_hover_text(help);
            }
        });
        if matches!(placement.join, crate::combine::Combine::MergeUp | crate::combine::Combine::MergeDown) {
            ui.add(egui::Slider::new(&mut placement.softness, 1.0..=30.0).suffix(" m").text("Softness"));
        }
    });
    if tool.copied.as_ref().is_some_and(|c| !c.selection.is_empty()) {
        ui.checkbox(&mut tool.move_source, "Move (flattens the source)");
    }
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
    if state.dock_tab != 0 || !matches!(state.mode, 16 | 17) || !edit.is_ready() { return; }
    if std::mem::take(&mut state.area.release) {
        let tool = &mut state.area;
        // One step at a time: the drag, then the copy in hand, then the selection.
        let text = if !tool.drag.is_empty() {
            tool.drag.clear();
            "Selection drag cancelled"
        } else if tool.placing {
            tool.placing = false;
            "Placing stopped"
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

    if state.mode == 16 && tool.settings.op == Op::Water {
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

    let at = (tool.placing && tool.copied.is_some()).then_some(tool.cursor).flatten()
        .map(|p| area_ops::world(area_ops::key(p)));
    if at.is_none() && (!tool.show_preview || tool.placing) { return; }
    let of = Some((serial, revision, tool.settings, tool.feather, at, tool.placement));
    if tool.preview.of != of {
        let patch = tool.patch(at, edit, &mut paint, &mut streaming);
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
    fn generate_copy_and_move_on_a_tile() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("area-tool-test.area"), &area, Vec2::splat(256.0));
        let (mut paint, mut streaming) = (TerrainPaint::default(), WorldStreaming::default());
        let (from, to) = (Vec2::new(100.0, 100.0), Vec2::new(300.0, 300.0));
        let mut tool = AreaTool::new();
        change(&mut edit, |points| points.extend(area_ops::rectangle(from - 40.0, from + 40.0)));

        tool.settings.op = Op::Mountain;
        let patch = tool.patch(None, &mut edit, &mut paint, &mut streaming);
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
        let hill = tool.patch(None, &mut edit, &mut paint, &mut streaming);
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
        let patch = tool.patch(None, &mut edit, &mut paint, &mut streaming);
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
