//! Single ground points: pick some and pull them up or down, and the ground
//! around them comes along as far as the soft radius reaches. While pulling,
//! the result is only shown; letting go writes it as one undo step.
use std::collections::BTreeSet;
use std::sync::Arc;

use bevy::prelude::*;
use bevy_egui::egui;

use crate::area_ops::{self, Heights, Key};
use crate::area_tool::{gather, write_heights};
use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;

/// The mode of the tool among the sculpt modes.
pub const MODE: usize = 19;
/// More points than this are not taken from a selection.
const MOST: usize = 20_000;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Falloff {
    #[default]
    Smooth,
    Linear,
    /// Round like a dome.
    Round,
    /// A spike.
    Sharp,
}

impl Falloff {
    const ALL: [(Falloff, &'static str); 4] = [(Falloff::Smooth, "smooth"), (Falloff::Linear, "linear"),
        (Falloff::Round, "round"), (Falloff::Sharp, "sharp")];

    /// Share of the movement at `t`, 0 at a point and 1 at the soft radius.
    fn share(self, t: f32) -> f32 {
        let near = (1.0 - t).clamp(0.0, 1.0);
        match self {
            Falloff::Smooth => near * near * (3.0 - 2.0 * near),
            Falloff::Linear => near,
            Falloff::Round => (1.0 - (1.0 - near) * (1.0 - near)).sqrt(),
            Falloff::Sharp => near * near,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    /// Metres up.
    Move(f32),
    /// Pull towards this height.
    Set(f32),
    /// Pull towards the mean height of the points.
    Level,
}

/// The ground the points act on, as it was before.
struct Reach {
    ground: Heights,
    weights: Heights,
}

struct Drag {
    /// Pointer height at the start, in screen points.
    from: f32,
    /// Screen points per metre at the grabbed point.
    scale: f32,
    metres: f32,
    reach: Reach,
    shown: Arc<Heights>,
}

pub struct PointTool {
    chosen: BTreeSet<Key>,
    pub radius: f32,
    pub falloff: Falloff,
    drag: Option<Drag>,
    /// Shift is held and collects points under the pointer.
    collecting: bool,
    request: Option<Change>,
    take_selection: bool,
    /// Esc was pressed: let go of the drag, or of the points.
    pub escape: bool,
    by: f32,
    height: f32,
    /// For pictures: stay held although no button is down.
    pinned: bool,
}

impl Default for PointTool {
    fn default() -> Self {
        Self { chosen: BTreeSet::new(), radius: 24.0, falloff: Falloff::default(), drag: None, collecting: false,
            request: None, take_selection: false, escape: false, by: 2.0, height: 0.0, pinned: false }
    }
}

/// Distance in metres to the nearest point, for every key within `radius`.
fn distances(points: &BTreeSet<Key>, radius: f32) -> Vec<(Key, f32)> {
    let Some((low, high)) = area_ops::bounds(points) else { return Vec::new() };
    let pad = (radius / 2.0).ceil() as i32;
    let low = (low.0 - pad, low.1 - pad);
    let (wide, tall) = ((high.0 + pad - low.0 + 1) as usize, (high.1 + pad - low.1 + 1) as usize);
    // Squared distances in grid steps: along each row, then across the rows.
    let far = 1e9f32;
    let mut field = vec![far; wide * tall];
    for &(x, z) in points { field[(z - low.1) as usize * wide + (x - low.0) as usize] = 0.0; }
    let mut line = Vec::new();
    for z in 0..tall {
        line.clear();
        line.extend_from_slice(&field[z * wide..(z + 1) * wide]);
        nearest(&line, |x, d| field[z * wide + x] = d);
    }
    for x in 0..wide {
        line.clear();
        line.extend((0..tall).map(|z| field[z * wide + x]));
        nearest(&line, |z, d| field[z * wide + x] = d);
    }
    field.iter().enumerate().filter_map(|(i, &d)| {
        let metres = d.sqrt() * 2.0;
        (metres <= radius).then_some(((low.0 + (i % wide) as i32, low.1 + (i / wide) as i32), metres))
    }).collect()
}

/// Lower envelope of the parabolas standing on `line` (Felzenszwalb).
fn nearest(line: &[f32], mut set: impl FnMut(usize, f32)) {
    let mut feet: Vec<(usize, f32)> = Vec::with_capacity(line.len());
    for (q, &height) in line.iter().enumerate() {
        if height >= 1e9 { continue; }
        let mut start = f32::MIN;
        while let Some(&(v, from)) = feet.last() {
            let (qf, vf) = (q as f32, v as f32);
            start = ((height + qf * qf) - (line[v] + vf * vf)) / (2.0 * (qf - vf));
            if start > from { break; }
            feet.pop();
            start = f32::MIN;
        }
        feet.push((q, start));
    }
    if feet.is_empty() { return; }
    let mut k = 0;
    for q in 0..line.len() {
        while k + 1 < feet.len() && feet[k + 1].1 < q as f32 { k += 1; }
        let v = feet[k].0;
        set(q, (q as f32 - v as f32).powi(2) + line[v]);
    }
}

impl Reach {
    fn apply(&self, change: Change, points: &BTreeSet<Key>) -> Heights {
        let level = || {
            let (sum, count) = points.iter().filter_map(|k| self.ground.get(k)).fold((0.0, 0.0), |(s, c), h| (s + h, c + 1.0));
            sum / f32::max(count, 1.0)
        };
        let goal = match change {
            Change::Move(_) => 0.0,
            Change::Set(height) => height,
            Change::Level => level(),
        };
        self.weights.iter().filter_map(|(key, weight)| {
            let from = *self.ground.get(key)?;
            let to = match change {
                Change::Move(metres) => from + metres * weight,
                _ => from + (goal - from) * weight,
            };
            Some((*key, crate::terrain_layers::quantize(to)))
        }).collect()
    }
}

impl PointTool {
    pub fn dragging(&self) -> bool { self.drag.is_some() }
    pub fn count(&self) -> usize { self.chosen.len() }

    fn reach(&self, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> Option<Reach> {
        let near = distances(&self.chosen, self.radius);
        let range = area_ops::bounds(near.iter().map(|(k, _)| k))?;
        let ground = gather(range, edit, paint, streaming);
        let weights = near.into_iter()
            .filter(|(k, _)| ground.contains_key(k) && !edit.options.masks.is_protected(area_ops::world(*k)))
            .map(|(k, d)| (k, if d == 0.0 { 1.0 } else { self.falloff.share(d / self.radius) }))
            .filter(|(_, w)| *w > 0.0).collect();
        Some(Reach { ground, weights })
    }

    /// The button went down on the ground at `at`. `scale` is how many screen
    /// points a metre upwards takes there, `pointer` the height on screen.
    #[allow(clippy::too_many_arguments)]
    pub fn press(&mut self, at: Vec2, pointer: f32, scale: f32, shift: bool, ctrl: bool,
        edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> Option<&'static str> {
        // About the size of the dots on screen, but at least the next grid point.
        let tolerance = (9.0 / scale.max(0.01)).clamp(1.5, 12.0);
        let near = self.chosen.iter().copied().map(|k| (k, area_ops::world(k).distance(at)))
            .filter(|(_, d)| *d <= tolerance).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(k, _)| k);
        if ctrl {
            if let Some(key) = near { self.chosen.remove(&key); }
            return None;
        }
        if shift {
            self.chosen.insert(area_ops::key(at));
            self.collecting = true;
            return None;
        }
        if near.is_none() {
            self.chosen.clear();
            self.chosen.insert(area_ops::key(at));
        }
        if let Some(reason) = edit.blocked() { return Some(reason); }
        let reach = self.reach(edit, paint, streaming)?;
        self.drag = Some(Drag { from: pointer, scale: scale.max(0.01), metres: 0.0, reach, shown: Arc::default() });
        None
    }

    /// Shift-drag over the ground picks up points.
    pub fn collect(&mut self, at: Vec2) {
        if self.collecting { self.chosen.insert(area_ops::key(at)); }
    }

    /// The pointer moved to `pointer` while points are held.
    pub fn drag_to(&mut self, pointer: f32) -> Option<String> {
        let drag = self.drag.as_mut()?;
        let metres = ((drag.from - pointer) / drag.scale).clamp(-500.0, 500.0);
        // Ground heights come in steps of 1/8 m.
        let metres = (metres * 8.0).round() / 8.0;
        if metres != drag.metres {
            drag.metres = metres;
            drag.shown = Arc::new(drag.reach.apply(Change::Move(metres), &self.chosen));
        }
        Some(format!("{} point(s) {metres:+.1} m", self.chosen.len()))
    }

    /// The button was let go.
    pub fn release(&mut self) {
        if self.pinned { return; }
        self.collecting = false;
        if let Some(drag) = self.drag.take() && drag.metres != 0.0 {
            self.request = Some(Change::Move(drag.metres));
        }
    }

    /// What to draw instead of the real ground.
    pub fn preview(&self) -> Option<&Arc<Heights>> {
        self.drag.as_ref().filter(|d| d.metres != 0.0).map(|d| &d.shown)
    }

    /// Where the dots are drawn.
    pub fn dots(&self, edit: &TerrainEdit, streaming: &WorldStreaming) -> Vec<Vec3> {
        let step = self.chosen.len().div_ceil(1500).max(1);
        self.chosen.iter().step_by(step).filter_map(|key| {
            let at = area_ops::world(*key);
            let height = self.preview().and_then(|h| h.get(key).copied())
                .or_else(|| edit.surface_height(at))
                .or_else(|| streaming.loaded_tiles.iter().find_map(|(&coords, tile)| {
                    let grid = tile.cached_heights.as_ref()?;
                    crate::terrain_edit::surface_height_from(&grid.heights, &grid.present,
                        crate::cross_tile::origin_of(coords), at)
                }))?;
            Some(Vec3::new(at.x, height + 0.2, at.y))
        }).collect()
    }

    /// For pictures: pick points and hold them `metres` up.
    pub fn try_hold(&mut self, points: &[Vec2], metres: f32, apply: bool, edit: &mut TerrainEdit,
        paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
        self.radius = 60.0;
        self.chosen = points.iter().map(|&p| area_ops::key(p)).collect();
        if let Some(&first) = points.first() { self.press(first, 0.0, 1.0, false, false, edit, paint, streaming); }
        self.drag_to(-metres);
        if apply { self.release(); } else { self.pinned = true; }
    }
}

pub fn panel(ui: &mut egui::Ui, tool: &mut PointTool, selected: usize) {
    ui.small("Click a point of the ground and drag it up or down. Shift adds points, also while dragging over the \
        ground; Ctrl takes one away; Esc lets go.");
    ui.horizontal(|ui| {
        ui.label(format!("{} point(s)", tool.count()));
        if ui.add_enabled(tool.count() > 0, egui::Button::new("Clear").small()).clicked() { tool.chosen.clear(); }
        if ui.add_enabled(selected > 0, egui::Button::new("Take selection").small())
            .on_hover_text("Every point of the selection made with Area > Select.").clicked() {
            tool.take_selection = true;
        }
    });
    ui.add(egui::Slider::new(&mut tool.radius, 0.0..=300.0).logarithmic(true).smallest_positive(2.0)
        .suffix(" m").fixed_decimals(0).text("Soft radius"))
        .on_hover_text("How far the ground around the points comes along; 0 moves only the points.");
    ui.horizontal(|ui| {
        for (falloff, name) in Falloff::ALL { ui.selectable_value(&mut tool.falloff, falloff, name); }
    });
    let any = tool.count() > 0;
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut tool.by).speed(0.125).range(-500.0..=500.0).suffix(" m"));
        if ui.add_enabled(any, egui::Button::new("Move")).clicked() { tool.request = Some(Change::Move(tool.by)); }
    });
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut tool.height).speed(0.25).suffix(" m"));
        if ui.add_enabled(any, egui::Button::new("Set height")).clicked() { tool.request = Some(Change::Set(tool.height)); }
        if ui.add_enabled(tool.count() > 1, egui::Button::new("Same height"))
            .on_hover_text("Brings all points to their mean height.").clicked() {
            tool.request = Some(Change::Level);
        }
    });
}

/// Carry out what the panel or the mouse asked for. Returns a name for the undo step.
pub fn run(state: &mut crate::ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> Option<&'static str> {
    let tool = &mut state.points;
    let here = state.dock_tab == 0 && state.mode == MODE;
    if !here { (tool.drag, tool.collecting) = (None, false); }
    if std::mem::take(&mut tool.escape) && here {
        if tool.drag.take().is_none() { tool.chosen.clear(); }
    }
    if std::mem::take(&mut tool.take_selection) {
        let selection = &edit.options.masks.selection;
        if selection.len() > MOST {
            state.status = format!("The selection has {} points; at most {MOST} can be taken.", selection.len());
        } else {
            tool.chosen = selection.iter().copied().collect();
        }
    }
    let change = tool.request.take()?;
    if !edit.is_ready() { return None; }
    if let Some(reason) = edit.blocked() {
        state.status = reason.into();
        return None;
    }
    edit.end_stroke();
    paint.end();
    streaming.finish_stroke(edit, paint);
    let changed = apply(tool, change, edit, paint, streaming);
    state.status = if changed { format!("{} point(s) moved; one undo step.", tool.count()) }
        else { "Nothing changed.".into() };
    changed.then_some("Points")
}

fn apply(tool: &PointTool, change: Change, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> bool {
    let Some(reach) = tool.reach(edit, paint, streaming) else { return false };
    let changed = write_heights(&reach.apply(change, &tool.chosen), edit, paint, streaming);
    edit.end_stroke();
    streaming.finish_stroke(edit, paint);
    changed
}

/// The dots, and the ground as it would become.
pub fn show(mut state: ResMut<crate::ParaWorldState>, edit: Res<TerrainEdit>, streaming: Res<WorldStreaming>,
    mut gizmos: Gizmos) {
    if state.dock_tab != 0 || state.mode != MODE || !edit.is_ready() { return; }
    if let Some(heights) = state.points.preview().cloned() { state.ground_preview.show(&heights); }
    let colour = if state.points.dragging() { Color::srgb(1.0, 0.85, 0.2) } else { Color::srgb(1.0, 0.5, 0.1) };
    for dot in state.points.dots(&edit, &streaming) {
        gizmos.sphere(dot, 0.7, colour);
        gizmos.line(dot, dot + Vec3::Y * 3.0, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distances_match_the_direct_way() {
        let points: BTreeSet<Key> = [(0, 0), (7, 3), (-4, 9), (8, 3)].into();
        let found = distances(&points, 13.0);
        for &(key, distance) in &found {
            let direct = points.iter().map(|&p| area_ops::world(p).distance(area_ops::world(key))).fold(f32::MAX, f32::min);
            assert!((distance - direct).abs() < 0.01, "{key:?}: {distance} {direct}");
        }
        let every = area_ops::rectangle(Vec2::splat(-40.0), Vec2::splat(50.0)).into_iter()
            .filter(|&k| points.iter().any(|&p| area_ops::world(p).distance(area_ops::world(k)) <= 13.0)).count();
        assert_eq!(found.len(), every);
    }

    #[test]
    fn a_point_on_a_tile_border_moves_both_tiles_and_comes_back() {
        use crate::cross_tile::origin_of;
        let (mut streaming, mut edit, west, east) = crate::adjust::tests::zone();
        let mut paint = TerrainPaint::default();
        let border = origin_of(west) + Vec2::new(256.0, 0.0);
        let mut tool = PointTool { radius: 20.0, ..Default::default() };
        assert!(tool.press(border, 300.0, 10.0, false, false, &mut edit, &mut paint, &mut streaming).is_none());
        tool.drag_to(200.0);
        assert_eq!(tool.preview().unwrap()[&area_ops::key(border)], 10.0);
        // Only shown so far.
        assert_eq!(edit.surface_height(border), Some(0.0));
        tool.release();
        assert!(!tool.dragging());
        let change = tool.request.take().unwrap();
        assert!(apply(&tool, change, &mut edit, &mut paint, &mut streaming));
        let east_height = |s: &WorldStreaming, x: usize| s.loaded_tiles[&east].cached_heights.as_ref().unwrap().heights[128 * 257 + x];
        assert_eq!((edit.surface_height(border), east_height(&streaming, 0)), (Some(10.0), 10.0));
        assert!((4.5..5.5).contains(&east_height(&streaming, 5)), "half way out: {}", east_height(&streaming, 5));
        assert_eq!(east_height(&streaming, 10), 0.0);
        // Both points level at their mean; without a radius nothing else moves.
        tool.radius = 0.0;
        tool.press(border + Vec2::new(-40.0, 0.0), 0.0, 10.0, true, false, &mut edit, &mut paint, &mut streaming);
        assert_eq!(tool.count(), 2);
        assert!(apply(&tool, Change::Level, &mut edit, &mut paint, &mut streaming));
        assert_eq!(edit.surface_height(border + Vec2::new(-40.0, 0.0)), Some(5.0));
        assert!(streaming.step_back(false, false, &mut edit, &mut paint));
        assert!(streaming.step_back(false, false, &mut edit, &mut paint));
        assert_eq!((edit.surface_height(border), east_height(&streaming, 0)), (Some(0.0), 0.0));
        // And the neighbour is drawn that way, although its copy is already written back.
        let space = &streaming.cross.tiles[&east];
        assert!(space.show_heights && space.done);
        assert_eq!(space.drawn(&streaming.loaded_tiles[&east]).unwrap().heights[128 * 257], 0.0);
    }
}
