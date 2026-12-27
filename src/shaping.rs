//! What steers a brush besides its own shape: masks that limit where it acts,
//! the way a stroke follows the mouse, symmetry, and the stamp shapes.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;

use crate::erosion::Trace;
use crate::patch::Patch;
use crate::terrain_edit::StampShape;
use crate::terrain_tools::{self, NoiseKind};

const SIDE: usize = 257;
/// Degrees and metres over which a mask fades out beyond its range.
const SOFT_SLOPE: f32 = 3.0;
const SOFT_HEIGHT: f32 = 2.0;

/// Which trace of water erosion a brush keeps to.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
pub enum Traces {
    #[default]
    Any,
    Worn,
    Settled,
    Streams,
}

impl Traces {
    pub const ALL: [(Traces, &str, &str); 3] = [(Traces::Worn, "worn", "Ground the water took away"),
        (Traces::Settled, "settled", "Ground the water left behind"),
        (Traces::Streams, "streams", "Where water runs")];

    pub fn of(self, trace: &Trace) -> f32 {
        let value = match self {
            Traces::Any => return 1.0,
            Traces::Worn => trace.worn,
            Traces::Settled => trace.settled,
            Traces::Streams => trace.stream,
        };
        // Faint traces drop out, clear ones count fully.
        let t = ((value - 0.15) / 0.45).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Which bends of the ground a brush may touch.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Curve {
    #[default]
    Any,
    Edges,
    Hollows,
}

#[derive(Clone)]
pub struct Masks {
    pub slope_on: bool,
    pub slope: [f32; 2],
    pub height_on: bool,
    pub height: [f32; 2],
    pub texture_on: bool,
    pub texture: u32,
    pub curve: Curve,
    /// How far the ground is compared around a point, in metres.
    pub curve_size: f32,
    /// How sharp an edge or hollow must be to count fully, as rise per metre.
    pub curve_least: f32,
    /// What the last water erosion did, per 2 m point. Editor only.
    pub traces: Option<Arc<HashMap<(i32, i32), Trace>>>,
    pub trace: Traces,
    /// Ground no brush may change, as 2 m points in world space. Editor only,
    /// gone when the editor closes.
    pub protected: Arc<HashSet<(i32, i32)>>,
    /// Ground chosen with the Select mode, as the same 2 m points.
    pub selection: Arc<HashSet<(i32, i32)>>,
    pub selection_limits: bool,
    /// Counts changes of `protected` and `selection`, for overlays.
    pub serial: u64,
}

impl Default for Masks {
    fn default() -> Self {
        Self { slope_on: false, slope: [0.0, 30.0], height_on: false, height: [-1000.0, -900.0],
            texture_on: false, texture: 0,
            curve: Curve::Any, curve_size: 8.0, curve_least: 0.1, traces: None, trace: Traces::Any, protected: Default::default(),
            selection: Default::default(), selection_limits: false, serial: 0 }
    }
}

fn key(at: Vec2) -> (i32, i32) {
    ((at.x / 2.0).round() as i32, (at.y / 2.0).round() as i32)
}

/// 1 inside the range, fading to 0 over `soft` outside it.
pub(crate) fn band(value: f32, [low, high]: [f32; 2], soft: f32) -> f32 {
    let outside = (low - value).max(value - high).max(0.0);
    (1.0 - outside / soft).clamp(0.0, 1.0)
}

fn slope_at(heights: &[f32], x: usize, z: usize) -> f32 {
    let h = |x: usize, z: usize| heights[z * SIDE + x];
    let (x0, x1) = (x.saturating_sub(1), (x + 1).min(SIDE - 1));
    let (z0, z1) = (z.saturating_sub(1), (z + 1).min(SIDE - 1));
    let dx = (h(x1, z) - h(x0, z)) / ((x1 - x0) as f32 * 2.0);
    let dz = (h(x, z1) - h(x, z0)) / ((z1 - z0) as f32 * 2.0);
    dx.hypot(dz).atan().to_degrees()
}

impl Masks {
    pub fn protect(&mut self, centre: Vec2, radius: f32, erase: bool) {
        let points = Arc::make_mut(&mut self.protected);
        let reach = (radius / 2.0).ceil() as i32;
        let (cx, cz) = key(centre);
        for z in cz - reach..=cz + reach {
            for x in cx - reach..=cx + reach {
                if Vec2::new(x as f32 * 2.0, z as f32 * 2.0).distance(centre) > radius { continue; }
                if erase { points.remove(&(x, z)); } else { points.insert((x, z)); }
            }
        }
        self.serial += 1;
    }

    pub fn is_protected(&self, at: Vec2) -> bool {
        !self.protected.is_empty() && self.protected.contains(&key(at))
    }

    /// How strongly a brush may act on each height point of a tile, from the
    /// heights as they were when the stroke began. `None` when nothing limits it.
    /// `with_texture` and `with_curve` apply their masks on top.
    pub fn grid(&self, heights: &[f32], origin: Vec2) -> Option<Vec<f32>> {
        let inside = self.selection_limits && !self.selection.is_empty();
        let traces = self.traces.as_ref().filter(|_| self.trace != Traces::Any);
        if !(self.slope_on || self.height_on || self.texture_on || self.curve != Curve::Any || traces.is_some() || inside || !self.protected.is_empty()) {
            return None;
        }
        if heights.len() != SIDE * SIDE { return None; }
        Some((0..SIDE * SIDE).map(|i| {
            let (x, z) = (i % SIDE, i / SIDE);
            let mut weight = 1.0;
            if self.slope_on { weight *= band(slope_at(heights, x, z), self.slope, SOFT_SLOPE); }
            if self.height_on { weight *= band(heights[i], self.height, SOFT_HEIGHT); }
            let at = point(origin, x, z);
            if let Some(traces) = traces {
                weight *= traces.get(&key(at)).map_or(0.0, |t| self.trace.of(t));
            }
            if self.is_protected(at) || inside && !self.selection.contains(&key(at)) { weight = 0.0; }
            weight
        }).collect())
    }

    /// Points of ground needed around a tile for `with_curve`.
    pub fn curve_margin(&self) -> i32 { (self.curve_size / 2.0).round().max(1.0) as i32 + 1 }

    /// Keep the weight only on edges or in hollows. `ground` holds the tile and
    /// `curve_margin` points around it, so tile borders leave no trace.
    pub fn with_curve(&self, mask: &mut [f32], origin: Vec2, ground: &Patch) {
        if self.curve == Curve::Any { return; }
        let reach = self.curve_margin() - 1;
        let corner = key(point(origin, 0, 0));
        // Opposite points come in pairs, so an even slope counts as flat.
        let mut ring: Vec<(i32, i32)> = (0..8).map(|n| {
            let d = Vec2::from_angle(std::f32::consts::PI * n as f32 / 8.0) * reach as f32;
            (d.x.round() as i32, d.y.round() as i32)
        }).collect();
        ring.sort_unstable();
        ring.dedup();
        let read = |x: i32, z: i32| {
            let (x, z) = (x - ground.low.0, z - ground.low.1);
            let side = ground.side as i32;
            if !(0..side).contains(&x) || !(0..side).contains(&z) { return None; }
            let height = ground.base[(z * side + x) as usize];
            (!height.is_nan()).then_some(height)
        };
        for (i, weight) in mask.iter_mut().enumerate() {
            if *weight <= 0.0 { continue; }
            let (x, z) = (corner.0 + (i % SIDE) as i32, corner.1 + (i / SIDE) as i32);
            let Some(here) = read(x, z) else { continue };
            let (sum, count) = ring.iter()
                .filter_map(|&(dx, dz)| Some((read(x + dx, z + dz)? + read(x - dx, z - dz)?) * 0.5))
                .fold((0.0, 0), |(sum, count), pair| (sum + pair, count + 1));
            if count == 0 { *weight = 0.0; continue; }
            let above = (here - sum / count as f32) / (reach as f32 * 2.0);
            let bend = if self.curve == Curve::Edges { above } else { -above };
            // Starts at half the sharpness that counts fully.
            let t = (bend / self.curve_least.max(0.001) * 2.0 - 1.0).clamp(0.0, 1.0);
            *weight *= t * t * (3.0 - 2.0 * t);
        }
    }

    /// Changes whenever a mask that depends on the ground does, for overlays.
    pub fn signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        (self.slope_on, self.height_on, self.curve as u8, self.selection_limits, self.serial, self.trace).hash(&mut hash);
        for value in [self.slope[0], self.slope[1], self.height[0], self.height[1], self.curve_size, self.curve_least] {
            value.to_bits().hash(&mut hash);
        }
        hash.finish()
    }

    /// Keep the weight only where `coverage` finds the chosen texture.
    pub fn with_texture(&self, mask: &mut [f32], origin: Vec2, coverage: &dyn Fn(u32, Vec2) -> f32) {
        if !self.texture_on { return; }
        for (i, weight) in mask.iter_mut().enumerate() {
            // Points on the far edge read the texel just inside it.
            let at = point(origin, i % SIDE, i / SIDE).min(origin + Vec2::splat(255.75));
            *weight *= coverage(self.texture, at);
        }
    }
}

/// World position of height point `(x, z)` of the tile around `origin`.
fn point(origin: Vec2, x: usize, z: usize) -> Vec2 {
    origin - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 2.0
}

/// Value of a 257x257 mask at a splat texel (0.5 m, four per height step).
pub fn at_texel(mask: &[f32], x: usize, z: usize) -> f32 {
    let (u, v) = ((x as f32 + 0.5) / 4.0, (z as f32 + 0.5) / 4.0);
    let (x0, z0) = ((u as usize).min(SIDE - 2), (v as usize).min(SIDE - 2));
    let (u, v) = (u - x0 as f32, v - z0 as f32);
    let top = mask[z0 * SIDE + x0] * (1.0 - u) + mask[z0 * SIDE + x0 + 1] * u;
    let bottom = mask[(z0 + 1) * SIDE + x0] * (1.0 - u) + mask[(z0 + 1) * SIDE + x0 + 1] * u;
    top * (1.0 - v) + bottom * v
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Mirror {
    #[default]
    Off,
    X,
    Z,
    Both,
    Radial,
}

#[derive(Clone, Copy)]
pub struct Symmetry {
    pub mirror: Mirror,
    /// Copies of a radial stroke.
    pub count: u32,
    /// `None` is the middle of the tile being edited.
    pub centre: Option<Vec2>,
}

impl Default for Symmetry {
    fn default() -> Self { Self { mirror: Mirror::Off, count: 6, centre: None } }
}

impl Symmetry {
    /// The dab itself and its images.
    pub fn points(&self, at: Vec2, fallback: Vec2) -> Vec<Vec2> {
        let centre = self.centre.unwrap_or(fallback);
        let d = at - centre;
        let images: Vec<Vec2> = match self.mirror {
            Mirror::Off => vec![d],
            Mirror::X => vec![d, Vec2::new(-d.x, d.y)],
            Mirror::Z => vec![d, Vec2::new(d.x, -d.y)],
            Mirror::Both => vec![d, Vec2::new(-d.x, d.y), Vec2::new(d.x, -d.y), -d],
            Mirror::Radial => (0..self.count.clamp(2, 16)).map(|i| {
                let turn = std::f32::consts::TAU * i as f32 / self.count.clamp(2, 16) as f32;
                Vec2::from_angle(turn).rotate(d)
            }).collect(),
        };
        images.into_iter().map(|d| centre + d).collect()
    }
}

/// How the brush follows the mouse.
#[derive(Clone, Copy, Default)]
pub struct Stroke {
    /// Metres between two dabs, 0 for one every frame.
    pub spacing: f32,
    /// Random offset of each dab, as a part of the radius.
    pub jitter: f32,
    /// Turn the brush tip at random for every dab.
    pub spin: bool,
    /// The brush trails the mouse by this many metres, which smooths the line.
    pub steady: f32,
    /// Where the brush is while the button is held.
    at: Option<Vec2>,
    last: Option<Vec2>,
    count: u32,
}

/// How closely the dabs of a brush follow each other.
#[derive(Clone, Copy, Default)]
pub struct Pace {
    /// Least metres between two dabs, 0 for brushes that also work while
    /// standing still.
    pub every: f32,
    /// Most seconds one dab stands for, 0 for no limit.
    pub tick: f32,
}

/// One dab of a stroke.
pub struct Step {
    pub at: Vec2,
    pub dt: f32,
    /// How far the brush moved since the last dab.
    pub moved: Vec2,
    /// Extra turn of the brush tip in radians.
    pub turn: f32,
}

fn random(seed: u32) -> f32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1) ^ 0x5bd1_e995;
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) >> 8) as f32 / (1u32 << 24) as f32
}

impl Stroke {
    pub fn release(&mut self) {
        self.at = None;
        self.last = None;
    }

    /// The dabs for this frame. A fast movement is filled with dabs along the
    /// way, which share its time.
    pub fn advance(&mut self, cursor: Vec2, radius: f32, dt: f32, pace: Pace) -> Vec<Step> {
        const MOST: f32 = 64.0;
        let at = match self.at {
            Some(at) if self.steady > 0.0 => {
                let rest = cursor - at;
                at + rest.normalize_or_zero() * (rest.length() - self.steady).max(0.0)
            }
            _ => cursor,
        };
        self.at = Some(at);
        let every = pace.every.max(self.spacing);
        let ticks = if pace.tick > 0.0 { (dt / pace.tick - 0.01).ceil() } else { 1.0 };
        let (moved, count) = match self.last {
            None => (Vec2::ZERO, if every > 0.0 { 1.0 } else { ticks.clamp(1.0, MOST) }),
            Some(last) => {
                let way = at - last;
                if every > 0.0 {
                    let count = (way.length() / every).floor().min(MOST);
                    if count < 1.0 { return Vec::new(); }
                    // What is left of the way stays for the next frame.
                    let step = if count < MOST { way.normalize_or_zero() * every } else { way / count };
                    (step, count)
                } else {
                    let count = (way.length() / (radius * 0.2).max(0.5)).ceil().max(ticks).clamp(1.0, MOST);
                    (way / count, count)
                }
            }
        };
        let start = self.last.unwrap_or(at);
        self.last = Some(start + moved * count);
        // A dab stands for the middle of its piece of the way, so few long pieces
        // lie where many short ones do.
        let middle = if every > 0.0 { 0.0 } else { 0.5 };
        (1..=count as u32).map(|k| {
            self.count = self.count.wrapping_add(1);
            let offset = if self.jitter > 0.0 {
                let angle = random(self.count * 3) * std::f32::consts::TAU;
                Vec2::from_angle(angle) * random(self.count * 3 + 1).sqrt() * self.jitter * radius
            } else { Vec2::ZERO };
            Step {
                at: start + moved * (k as f32 - middle) + offset,
                // A spaced dab stands for a tenth of a second of holding the button.
                dt: if self.spacing > 0.0 { 0.1 } else { dt / count },
                moved,
                turn: if self.spin { random(self.count * 3 + 2) * std::f32::consts::TAU } else { 0.0 },
            }
        }).collect()
    }
}

/// Height of a stamp at `local` (-1..1 across the brush, already turned), 0..1
/// except for the bowl of a crater. `tip` samples the loaded image.
pub fn stamp_profile(shape: StampShape, local: Vec2, tip: &dyn Fn(f32, f32) -> f32) -> f32 {
    let d = local.length().min(1.0);
    let noise = |scale: f32, kind| terrain_tools::noise(local * scale + Vec2::splat(17.3), 1.0, kind);
    match shape {
        StampShape::Dome => (1.0 - d * d).max(0.0).sqrt(),
        StampShape::Plateau => ((1.0 - d) * 3.0).clamp(0.0, 1.0),
        StampShape::Ridge => (1.0 - local.x.abs().min(1.0)) * (1.0 - local.y.abs().min(1.0)),
        StampShape::Crater => {
            let rim = (1.0 - ((d - 0.7).abs() / 0.3).clamp(0.0, 1.0)).powi(2);
            let bowl = if d < 0.7 { -0.6 * (1.0 - (d / 0.7).powi(2)) } else { 0.0 };
            rim + bowl
        }
        StampShape::Mountain => (1.0 - d).powf(1.4) * (1.0 + 0.35 * noise(3.0, NoiseKind::Ridged)),
        StampShape::Cliff => {
            let step = ((local.x + 0.06 * noise(4.0, NoiseKind::Fbm)) * 5.0 + 0.5).clamp(0.0, 1.0);
            step * ((1.0 - d) * 2.5).clamp(0.0, 1.0)
        }
        StampShape::Range => {
            let across = (1.0 - local.y.abs() * 1.8).max(0.0).powf(1.2);
            across * (1.0 - local.x.abs().powi(4)).max(0.0) * (0.75 + 0.35 * noise(4.0, NoiseKind::Ridged))
        }
        StampShape::Image => tip(local.x * 0.5 + 0.5, local.y * 0.5 + 0.5),
    }
}

/// Where the images of the stamp library lie.
pub fn stamp_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| std::path::PathBuf::from(base).join("ParaWorldEditor").join("stamps"))
}

pub fn stamp_images() -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = stamp_folder().and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten()
        .flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_limit_by_slope_height_and_protection() {
        // Flat on the left, a 45 degree ramp on the right.
        let heights: Vec<f32> = (0..SIDE * SIDE)
            .map(|i| ((i % SIDE) as f32 - 128.0).max(0.0) * 2.0).collect();
        let mut masks = Masks::default();
        assert!(masks.grid(&heights, Vec2::ZERO).is_none());
        masks.slope_on = true;
        let grid = masks.grid(&heights, Vec2::ZERO).unwrap();
        assert_eq!((grid[50 * SIDE + 40], grid[50 * SIDE + 200]), (1.0, 0.0));
        masks.protect(point(Vec2::ZERO, 40, 50), 4.0, false);
        assert_eq!(masks.grid(&heights, Vec2::ZERO).unwrap()[50 * SIDE + 40], 0.0);
        masks.protect(point(Vec2::ZERO, 40, 50), 4.0, true);
        assert!(masks.protected.is_empty());
    }

    #[test]
    fn symmetry_and_spacing_place_the_dabs() {
        let both = Symmetry { mirror: Mirror::Both, ..Default::default() };
        let points = both.points(Vec2::new(3.0, 5.0), Vec2::ZERO);
        assert_eq!(points.len(), 4);
        assert!(points.contains(&Vec2::new(-3.0, -5.0)));
        let radial = Symmetry { mirror: Mirror::Radial, count: 4, ..Default::default() };
        assert!(radial.points(Vec2::X * 10.0, Vec2::ZERO)[1].distance(Vec2::Y * 10.0) < 0.001);
        let mut stroke = Stroke { spacing: 5.0, ..Default::default() };
        assert_eq!(stroke.advance(Vec2::ZERO, 10.0, 0.016, Pace::default()).len(), 1);
        assert!(stroke.advance(Vec2::X * 2.0, 10.0, 0.016, Pace::default()).is_empty());
        let places: Vec<Vec2> = stroke.advance(Vec2::X * 12.0, 10.0, 0.016, Pace::default()).iter().map(|s| s.at).collect();
        assert_eq!(places, [Vec2::X * 5.0, Vec2::X * 10.0]);
        let mut steady = Stroke { steady: 4.0, ..Default::default() };
        steady.advance(Vec2::ZERO, 10.0, 0.016, Pace::default());
        assert_eq!(steady.advance(Vec2::X * 3.0, 10.0, 0.016, Pace::default()).last().unwrap().at, Vec2::ZERO);
        steady.advance(Vec2::X * 10.0, 10.0, 0.016, Pace::default());
        assert_eq!(steady.last, Some(Vec2::X * 6.0));
        // A leap in one frame is filled, and its dabs share the time of the frame.
        let mut fast = Stroke::default();
        fast.advance(Vec2::ZERO, 10.0, 0.05, Pace::default());
        let steps = fast.advance(Vec2::X * 40.0, 10.0, 0.05, Pace::default());
        assert!(steps.windows(2).all(|p| p[0].at.distance(p[1].at) <= 2.01));
        assert!((steps.iter().map(|s| s.dt).sum::<f32>() - 0.05).abs() < 1e-5);
    }

    #[test]
    fn stamp_shapes_stay_in_range() {
        for shape in [StampShape::Dome, StampShape::Plateau, StampShape::Ridge, StampShape::Crater,
            StampShape::Mountain, StampShape::Cliff, StampShape::Range] {
            for i in 0..400 {
                let local = Vec2::new((i % 20) as f32, (i / 20) as f32) / 10.0 - Vec2::ONE;
                let h = stamp_profile(shape, local, &|_, _| 0.5);
                assert!((-1.0..=1.5).contains(&h), "{shape:?} {local} {h}");
            }
        }
    }
}

#[cfg(test)]
mod brush_tests {
    use super::*;
    use crate::terrain_edit::{BrushMode, TerrainEdit};
    use wildstar_formats::area::RawArea;
    use wildstar_formats::area::builder::AreaBuilder;

    fn flat() -> TerrainEdit {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("shaping-test.area"), &area, Vec2::splat(256.0));
        edit
    }

    fn dab(edit: &mut TerrainEdit, at: Vec2, mode: BrushMode) -> bool {
        edit.brush_ext(at, 20.0, 1.0, 1.0, 0.0, 0.1, mode, 0, None, false)
    }

    #[test]
    fn a_protected_place_survives_every_brush_and_stamps_mirror() {
        let mut edit = flat();
        let at = Vec2::new(100.0, 100.0);
        edit.options.masks.protect(at, 6.0, false);
        edit.begin_stroke(at);
        assert!(dab(&mut edit, at, BrushMode::Raise));
        assert_eq!(edit.surface_height(at).unwrap(), 10.0);
        assert!(edit.surface_height(at + Vec2::X * 12.0).unwrap() > 10.0);
        edit.end_stroke();

        let mut edit = flat();
        edit.options.symmetry.mirror = Mirror::X;
        edit.stamp_shape = StampShape::Mountain;
        edit.begin_stroke(at);
        assert!(edit.stamp_drag(20.0, 15.0, 1.0, 0.0, 0, None, false));
        let mirrored = Vec2::new(512.0 - at.x, at.y);
        assert!(edit.surface_height(mirrored).unwrap() > 15.0);
        assert!(edit.surface_height(at).unwrap() > 15.0);
    }

    #[test]
    fn the_new_brushes_move_the_ground_as_named() {
        let at = Vec2::new(200.0, 200.0);
        let mut edit = flat();
        edit.begin_stroke(at);
        for _ in 0..10 { dab(&mut edit, at, BrushMode::Raise); }
        edit.end_stroke();
        let top = edit.surface_height(at).unwrap();
        let outside = at + Vec2::X * 24.0;

        // Smudge drags the hill along the movement of the mouse.
        edit.options.smudge = Vec2::X * 8.0;
        edit.begin_stroke(outside);
        for _ in 0..4 { dab(&mut edit, outside, BrushMode::Smudge); }
        edit.end_stroke();
        assert!(edit.surface_height(outside).unwrap() > 10.0);
        assert!(edit.undo());

        // Sharpen raises the crest of a rounded shape.
        edit.begin_stroke(at);
        let rim = at + Vec2::X * 18.0;
        let before = edit.surface_height(rim).unwrap();
        for _ in 0..3 { dab(&mut edit, at, BrushMode::Sharpen); }
        assert_ne!(edit.surface_height(rim).unwrap(), before);
        edit.end_stroke();

        // The plane brush moves towards the slope through two points.
        edit.options.plane = [Some(Vec3::new(at.x - 40.0, top, at.y)), Some(Vec3::new(at.x + 40.0, top + 20.0, at.y))];
        edit.begin_stroke(at);
        for _ in 0..80 { dab(&mut edit, at, BrushMode::Plane); }
        assert!((edit.surface_height(at).unwrap() - (top + 10.0)).abs() < 0.5);
    }

    /// Ground of two tiles side by side: a roof with a crest at `crest` metres
    /// and a trough 60 m east of it, on a slope towards +Z.
    fn curve_mask(curve: Curve, crest: f32, east: bool) -> Vec<f32> {
        let masks = Masks { curve, ..Default::default() };
        let origin = if east { Vec2::new(512.0, 0.0) } else { Vec2::ZERO };
        let margin = masks.curve_margin();
        let low = key(point(origin, 0, 0));
        let mut ground = Patch::new((low.0 - margin, low.1 - margin), SIDE + 2 * margin as usize);
        for i in 0..ground.now.len() {
            let x = (ground.low.0 + (i % ground.side) as i32) as f32 * 2.0 - crest;
            let z = (ground.low.1 + (i / ground.side) as i32) as f32 * 2.0;
            let roof = if x < 60.0 { -x.abs() } else { x - 120.0 };
            let height = roof * 0.7 + z * 0.4;
            ground.put(i, height, height, 0.0, 1.0);
        }
        let mut mask = masks.grid(&vec![0.0; SIDE * SIDE], origin).unwrap();
        masks.with_curve(&mut mask, origin, &ground);
        mask
    }

    #[test]
    fn the_curve_mask_finds_edges_and_hollows_across_a_tile_border() {
        let at = |mask: &[f32], x: f32| mask[128 * SIDE + (x / 2.0) as usize];
        let edges = curve_mask(Curve::Edges, 0.0, false);
        let hollows = curve_mask(Curve::Hollows, 0.0, false);
        // An even slope is neither.
        assert_eq!((at(&edges, 256.0), at(&edges, 286.0), at(&edges, 316.0)), (1.0, 0.0, 0.0));
        assert_eq!((at(&hollows, 256.0), at(&hollows, 286.0), at(&hollows, 316.0)), (0.0, 0.0, 1.0));
        // The crest on the border looks the same from both tiles.
        let (west, east) = (curve_mask(Curve::Edges, 256.0, false), curve_mask(Curve::Edges, 256.0, true));
        for z in 0..SIDE {
            assert_eq!(west[z * SIDE + SIDE - 1], 1.0);
            assert_eq!(east[z * SIDE], 1.0);
            assert_eq!(west[z * SIDE + SIDE - 2], east[z * SIDE + 1]);
        }
    }
}
