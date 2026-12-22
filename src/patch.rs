//! A square of height points under the brush, whatever tiles they belong to.
//! Brushes that look at neighbouring points work here, so tile borders do not
//! exist for them. It is read from the tiles before a dab and written back after.
use bevy::prelude::*;

use crate::area_ops::{Key, key};
use crate::shaping::Pace;
use crate::terrain_edit::BrushMode;
use crate::terrain_layers::quantize;
use crate::terrain_tools::{self, ToolOptions};

/// How strongly Sharpen lifts detail out of the ground, at most, in one stroke.
const SHARPEN: f32 = 3.0;

/// One dab of a height brush.
#[derive(Clone, Copy)]
pub struct Touch {
    pub at: Vec2,
    pub radius: f32,
    pub strength: f32,
    pub hardness: f32,
    pub falloff: f32,
    pub dt: f32,
    pub mode: BrushMode,
    pub shape: usize,
    pub tip: bool,
}

/// Brushes whose result depends on the points around.
pub fn looks_around(mode: BrushMode) -> bool {
    matches!(mode, BrushMode::Smooth | BrushMode::Sharpen | BrushMode::Erode | BrushMode::Rain
        | BrushMode::Pinch | BrushMode::Smudge | BrushMode::Strata)
}

/// Part of the way to a goal covered in this dab. Two short dabs reach exactly
/// as far as one long one, so the frame rate does not matter.
pub fn share(amount: f32) -> f32 {
    1.0 - (-amount.max(0.0)).exp()
}

/// How closely the dabs of a brush have to follow each other.
pub fn pace(mode: BrushMode, radius: f32) -> Pace {
    match mode {
        // It drags ground along, so only movement counts.
        BrushMode::Smudge => Pace { every: (radius * 0.1).max(0.5), tick: 0.0 },
        // Long steps miss the way the ground takes towards the middle.
        BrushMode::Pinch => Pace { every: 0.0, tick: 1.0 / 120.0 },
        _ => Pace::default(),
    }
}

/// Points on each side that Smooth and Sharpen compare with: the chosen filter
/// for small brushes, growing with the brush beyond 16 m radius.
fn filter_reach(chosen: usize, radius: f32) -> usize {
    (chosen as f32 * (radius / 16.0).max(1.0)).round() as usize
}

pub struct Patch {
    pub low: Key,
    pub side: usize,
    /// Heights; NaN where no ground is loaded.
    pub now: Vec<f32>,
    /// Heights as read, to find what changed.
    pub was: Vec<f32>,
    /// Heights before the stroke.
    pub base: Vec<f32>,
    /// What rounding to height units left over in this stroke.
    pub rest: Vec<f32>,
    /// How much of a change each point accepts.
    pub mask: Vec<f32>,
}

impl Patch {
    pub fn new(low: Key, side: usize) -> Self {
        let empty = vec![f32::NAN; side * side];
        Self { low, side, now: empty.clone(), was: empty.clone(), base: empty,
            rest: vec![0.0; side * side], mask: vec![1.0; side * side] }
    }

    /// All points within `reach` metres of `at`.
    pub fn around(at: Vec2, reach: f32) -> Self {
        Self::new(key(at - Vec2::splat(reach)), reach.ceil() as usize + 2)
    }

    /// Room a dab needs around its radius to see its neighbours, in metres.
    pub fn margin(touch: &Touch, options: &ToolOptions) -> f32 {
        match touch.mode {
            BrushMode::Smooth => filter_reach(options.smooth_reach.clamp(1, 3), touch.radius) as f32 * 2.0 + 4.0,
            BrushMode::Sharpen => filter_reach(2, touch.radius) as f32 * 2.0 + 4.0,
            BrushMode::Smudge => options.smudge.length() + 4.0,
            _ => 8.0,
        }
    }

    pub fn high(&self) -> Key {
        (self.low.0 + self.side as i32 - 1, self.low.1 + self.side as i32 - 1)
    }

    /// Call `visit` with the index here and the index in the tile of `side`
    /// points whose first one is `corner`, for every point both have.
    pub fn overlap(&self, corner: Key, side: usize, mut visit: impl FnMut(usize, usize)) {
        let range = |low: i32, corner: i32| {
            let start = (low - corner).max(0);
            start..(low - corner + self.side as i32).min(side as i32).max(start)
        };
        for z in range(self.low.1, corner.1) {
            for x in range(self.low.0, corner.0) {
                let here = (z + corner.1 - self.low.1) as usize * self.side + (x + corner.0 - self.low.0) as usize;
                visit(here, z as usize * side + x as usize);
            }
        }
    }

    /// Take over a point unless another tile already gave it.
    pub fn put(&mut self, i: usize, height: f32, base: f32, rest: f32, mask: f32) {
        if !self.was[i].is_nan() { return; }
        (self.now[i], self.was[i], self.base[i], self.rest[i], self.mask[i]) = (height, height, base, rest, mask);
    }

    pub fn changed(&self) -> bool {
        self.now.iter().zip(&self.was).any(|(a, b)| a != b && !b.is_nan())
    }

    /// Height between the points, at a position counted from the first one.
    fn sample(&self, heights: &[f32], p: Vec2) -> Option<f32> {
        let last = (self.side - 1) as f32;
        if !(0.0..=last).contains(&p.x) || !(0.0..=last).contains(&p.y) { return None; }
        let (x, z) = ((p.x as usize).min(self.side - 2), (p.y as usize).min(self.side - 2));
        let (u, v) = (p.x - x as f32, p.y - z as f32);
        let i = z * self.side + x;
        // A curve through four points: reading between points again and again
        // along straight lines would wear the ground smooth.
        if x > 0 && z > 0 && x + 2 < self.side && z + 2 < self.side {
            let curve = |p: [f32; 4], t: f32| p[1] + 0.5 * t * (p[2] - p[0]
                + t * (2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3] + t * (3.0 * (p[1] - p[2]) + p[3] - p[0])));
            let row = |k: usize| {
                let first = i + k * self.side - self.side - 1;
                curve([heights[first], heights[first + 1], heights[first + 2], heights[first + 3]], u)
            };
            let height = curve([row(0), row(1), row(2), row(3)], v);
            if height.is_finite() { return Some(height); }
        }
        let row = |i: usize| heights[i] + (heights[i + 1] - heights[i]) * u;
        let height = row(i) + (row(i + self.side) - row(i)) * v;
        height.is_finite().then_some(height)
    }

    /// Do one dab. `seed` lets rain fall differently every time.
    pub fn apply(&mut self, touch: &Touch, options: &ToolOptions, seed: u64) {
        let side = self.side;
        // Everything below counts in points, not metres.
        let centre = touch.at * 0.5 - Vec2::new(self.low.0 as f32, self.low.1 as f32);
        let radius = (touch.radius * 0.5).max(0.5);
        let from = |c: f32| (c - radius).floor().max(0.0) as usize;
        let to = |c: f32| ((c + radius).ceil().max(0.0) as usize).min(side - 1);
        let mut points = Vec::new();
        for z in from(centre.y)..=to(centre.y) {
            for x in from(centre.x)..=to(centre.x) {
                let i = z * side + x;
                if self.now[i].is_nan() || self.mask[i] <= 0.0 { continue; }
                let d = Vec2::new(x as f32, z as f32) - centre;
                let distance = if touch.shape == 1 { d.abs().max_element() } else { d.length() };
                if distance >= radius { continue; }
                let mut influence = if touch.shape == 2 { 1.0 } else {
                    crate::brush_profile::influence(distance, radius, touch.hardness, touch.falloff)
                };
                if touch.tip {
                    let uv = d / radius * 0.5 + Vec2::splat(0.5);
                    influence *= crate::brush_profile::sample_tip_uv(uv.x, uv.y);
                }
                if influence > 0.0 { points.push((i, d, influence)); }
            }
        }
        let dt = touch.dt.clamp(0.0, 0.1);
        let power = touch.strength.abs().clamp(0.0, 30.0) * dt;
        // With what rounding took away: many short dabs must add up to a long one.
        let exact: Vec<f32> = self.now.iter().zip(&self.rest).map(|(h, rest)| h + rest).collect();
        let mut after = exact.clone();
        match touch.mode {
            BrushMode::Smooth => {
                let reach = filter_reach(options.smooth_reach.clamp(1, 3), touch.radius);
                let sums = options.smooth_limit.is_none().then(|| Sums::of(&exact, side));
                for &(i, _, influence) in &points {
                    let goal = match &sums {
                        Some(sums) => sums.mean(i % side, i / side, reach),
                        None => self.mean_within(&exact, i, reach, options.smooth_limit.unwrap_or(1.0)),
                    };
                    after[i] += (goal - after[i]) * share(power * influence);
                }
            }
            BrushMode::Sharpen => {
                // Measured from the ground before the stroke, so holding the
                // button reaches a goal instead of growing needles.
                let reach = filter_reach(2, touch.radius);
                let sums = Sums::of(&self.base, side);
                for &(i, _, influence) in &points {
                    let goal = self.base[i] + (self.base[i] - sums.mean(i % side, i / side, reach)) * SHARPEN;
                    after[i] += (goal - after[i]) * share(power * influence * 4.0);
                }
            }
            BrushMode::Pinch | BrushMode::Smudge => {
                for &(i, d, influence) in &points {
                    // Pinch: heights from further out move inwards; Ctrl pushes them apart.
                    let shift = if touch.mode == BrushMode::Pinch {
                        d * ((power * influence * 1.5).min(0.4) * touch.strength.signum()).exp_m1()
                    } else {
                        -options.smudge * 0.5 * influence * touch.strength.abs().min(1.0)
                    };
                    if let Some(height) = self.sample(&exact, centre + d + shift) { after[i] = height; }
                }
            }
            BrushMode::Erode => {
                // 240 passes a second, however many frames they are spread over.
                let due = 240.0 * dt;
                let passes = due.ceil().max(1.0);
                let weight = touch.strength.abs().min(1.0) * due / passes;
                let present: Vec<bool> = self.now.iter().map(|h| !h.is_nan()).collect();
                let weights: Vec<(usize, f32)> = points.iter().map(|&(i, _, w)| (i, w * weight)).collect();
                for _ in 0..passes as usize {
                    terrain_tools::erode(&mut after, &present, side, 2.0, options.talus, &weights);
                }
            }
            BrushMode::Strata => {
                for &(i, _, influence) in &points {
                    // Slope and height from before the stroke: the layers stay
                    // where they are however long the button is held.
                    let (x, z) = (i % side, i / side);
                    let rise = |a: usize, b: usize| {
                        let d = (self.base[b] - self.base[a]) / 4.0;
                        if d.is_nan() { 0.0 } else { d }
                    };
                    let (dx, dz) = (rise(i - usize::from(x > 0), i + usize::from(x + 1 < side)),
                        rise(i - if z > 0 { side } else { 0 }, i + if z + 1 < side { side } else { 0 }));
                    let slope = dx.hypot(dz).atan().to_degrees();
                    let steep = ((slope - options.strata.slope + 8.0) / 8.0).clamp(0.0, 1.0);
                    let at = Vec2::new((self.low.0 + x as i32) as f32, (self.low.1 + z as i32) as f32) * 2.0;
                    let goal = self.base[i] + (options.strata.carve(self.base[i], at) - self.base[i]) * steep;
                    after[i] += (goal - after[i]) * share(power * influence * 4.0);
                }
            }
            BrushMode::Rain => {
                let mut weights = vec![0.0; side * side];
                for &(i, _, influence) in &points { weights[i] = influence; }
                let due = (radius * radius * power * 2.0).min(18_000.0 * dt);
                // A part of a drop falls now and then.
                let chance = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as f32 / (1u32 << 24) as f32;
                let drops = (due + chance) as usize;
                terrain_tools::rain(&mut after, side, &weights, centre, radius, drops, seed);
            }
            _ => return,
        }
        for i in 0..after.len() {
            if after[i] == exact[i] || !after[i].is_finite() || exact[i].is_nan() { continue; }
            // Native heights are in steps of 1/8 m; what rounding drops is kept for the next dab.
            let value = exact[i] + (after[i] - exact[i]) * self.mask[i];
            self.now[i] = quantize(value);
            self.rest[i] = (value - self.now[i]).clamp(-0.0625, 0.0625);
        }
    }

    /// Mean of the points around that differ by less than `limit` metres.
    fn mean_within(&self, heights: &[f32], i: usize, reach: usize, limit: f32) -> f32 {
        // Wide filters look at a part of the points only.
        let step = reach.div_ceil(3) as isize;
        let (x, z, side) = ((i % self.side) as isize, (i / self.side) as isize, self.side as isize);
        let (mut sum, mut count) = (0.0, 0.0);
        for dz in -3..=3 {
            for dx in -3..=3 {
                let (dx, dz) = (dx * step, dz * step);
                if dx.abs().max(dz.abs()) > reach as isize { continue; }
                let (nx, nz) = (x + dx, z + dz);
                if nx < 0 || nz < 0 || nx >= side || nz >= side { continue; }
                let height = heights[(nz * side + nx) as usize];
                if height.is_nan() { continue; }
                let delta = (height - heights[i]) / limit.max(0.125);
                let weight = (1.0 - delta * delta).max(0.0).powi(2);
                sum += height * weight;
                count += weight;
            }
        }
        if count > 0.0 { sum / count } else { heights[i] }
    }

    /// Hold the rules every stroke obeys: only up or only down, the height
    /// limits, and the steepest slope.
    pub fn settle(&mut self, shaping: &crate::combine::Shaping, direction: i8, steepest: Option<f32>) {
        for (height, &before) in self.now.iter_mut().zip(&self.base) {
            if height.is_nan() { continue; }
            if direction > 0 { *height = height.max(before); }
            if direction < 0 { *height = height.min(before); }
            *height = shaping.clamp(before, *height);
        }
        if let Some(degrees) = steepest {
            let last = self.side - 1;
            crate::combine::limit_slope(&mut self.now, &self.base, self.side, 2.0, degrees, (0, 0, last, last));
        }
    }
}

/// Running sums that give the mean of any square at once, however large.
struct Sums {
    side: usize,
    sums: Vec<(f64, u32)>,
}

impl Sums {
    fn of(heights: &[f32], side: usize) -> Self {
        let wide = side + 1;
        let mut sums = vec![(0.0, 0); wide * wide];
        for z in 0..side {
            let mut row = (0.0, 0);
            for x in 0..side {
                let height = heights[z * side + x];
                if !height.is_nan() { row = (row.0 + height as f64, row.1 + 1); }
                let above = sums[z * wide + x + 1];
                sums[(z + 1) * wide + x + 1] = (above.0 + row.0, above.1 + row.1);
            }
        }
        Self { side, sums }
    }

    /// Mean of the square reaching `reach` points to each side. At the edge of
    /// the ground the square shrinks, or slopes there would bend.
    fn mean(&self, x: usize, z: usize, mut reach: usize) -> f32 {
        let wide = self.side + 1;
        loop {
            let (x0, z0) = (x.saturating_sub(reach), z.saturating_sub(reach));
            let (x1, z1) = ((x + reach + 1).min(self.side), (z + reach + 1).min(self.side));
            let (a, b, c, d) = (self.sums[z1 * wide + x1], self.sums[z0 * wide + x1],
                self.sums[z1 * wide + x0], self.sums[z0 * wide + x0]);
            let count = a.1 + d.1 - b.1 - c.1;
            if reach > 1 && (count as usize) < (2 * reach + 1).pow(2) {
                reach -= 1;
                continue;
            }
            return ((a.0 + d.0 - b.0 - c.0) / count.max(1) as f64) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cross_tile::{Dab, origin_of};
    use crate::streaming::WorldStreaming;
    use crate::terrain_edit::TerrainEdit;
    use crate::terrain_paint::TerrainPaint;
    use wildstar_formats::area::HeightGrid;
    use wildstar_formats::zone::ZoneTileCoords;

    const SIDE: usize = 257;
    const MODES: [BrushMode; 11] = [BrushMode::Raise, BrushMode::Smooth, BrushMode::Sharpen, BrushMode::Erode,
        BrushMode::Rain, BrushMode::Pinch, BrushMode::Smudge, BrushMode::Flatten,
        BrushMode::Noise, BrushMode::Terrace, BrushMode::Strata];

    fn grid(origin: Vec2, height: &dyn Fn(Vec2) -> f32) -> HeightGrid {
        let heights = (0..SIDE * SIDE).map(|i| quantize(height(origin - Vec2::splat(256.0)
            + Vec2::new((i % SIDE) as f32, (i / SIDE) as f32) * 2.0))).collect();
        HeightGrid { heights, present: vec![true; SIDE * SIDE], cells: 256, min: 0.0, max: 100.0 }
    }

    fn tile(height: &dyn Fn(Vec2) -> f32) -> TerrainEdit {
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(std::path::Path::new("patch-test.area"), &grid(Vec2::ZERO, height), Vec2::ZERO);
        edit
    }

    /// Hills 64 m long and 10 m high.
    fn hills(at: Vec2) -> f32 {
        let k = std::f32::consts::TAU / 64.0;
        50.0 + 5.0 * (at.x * k).sin() * (at.y * k).cos()
    }

    /// A stroke along X as the viewport makes it.
    fn stroke(edit: &mut TerrainEdit, mode: BrushMode, radius: f32, power: f32, fps: f32, speed: f32) {
        let mut streaming = WorldStreaming::default();
        let mut paint = TerrainPaint::default();
        let mut stroke = crate::shaping::Stroke::default();
        let start = Vec2::new(-100.0, 6.0);
        edit.begin_stroke(start);
        for frame in 0..=(200.0 / speed * fps).round() as usize {
            let cursor = start + Vec2::X * speed / fps * frame as f32;
            for step in stroke.advance(cursor, radius, 1.0 / fps, pace(mode, radius)) {
                edit.options.smudge = step.moved;
                let dab = Dab::Height { at: step.at, radius, power, hardness: 0.5, falloff: 0.5, dt: step.dt, mode,
                    shape: 0, tip: false };
                if streaming.brush_across(dab, edit, &mut paint) { continue; }
                edit.brush_ext(step.at, radius, power, 0.5, 0.5, step.dt, mode, 0, None, false);
                streaming.settle(dab, edit, &mut paint);
            }
        }
        edit.end_stroke();
    }

    #[test]
    fn a_stroke_is_the_same_at_every_frame_rate() {
        for mode in MODES {
            let result = |fps: f32| {
                let mut edit = tile(&hills);
                // The hills are up to 26 degrees steep.
                edit.options.talus = 12.0;
                stroke(&mut edit, mode, 20.0, 3.0, fps, 50.0);
                edit.grid().unwrap().heights
            };
            let start = grid(Vec2::ZERO, &hills).heights;
            let gap = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>();
            let (slow, fast) = (result(30.0), result(144.0));
            let (moved, more) = (gap(&slow, &start), gap(&fast, &start));
            println!("{mode:?}: moved {moved:.0} and {more:.0}, apart {:.1} %", 100.0 * gap(&slow, &fast) / moved);
            assert!(moved > 50.0, "{mode:?} did nothing");
            assert!((moved - more).abs() < moved * 0.05, "{mode:?}: {moved} and {more}");
            // Drops fall at random; everything else also has the same shape.
            if mode != BrushMode::Rain {
                assert!(gap(&slow, &fast) < moved * 0.08, "{mode:?}: {} of {moved}", gap(&slow, &fast));
            }
        }
    }

    #[test]
    fn a_fast_stroke_has_no_gaps() {
        let mut edit = tile(&|_| 50.0);
        stroke(&mut edit, BrushMode::Raise, 7.5, 5.0, 15.0, 300.0);
        let line: Vec<f32> = (-40..=40).map(|x| edit.surface_height(Vec2::new(x as f32 * 2.0, 6.0)).unwrap() - 50.0).collect();
        let (low, high) = line.iter().fold((f32::MAX, f32::MIN), |a, &h| (a.0.min(h), a.1.max(h)));
        assert!(low > 0.3 && high - low <= 0.25, "{low}..{high}");
    }

    #[test]
    fn a_wide_smooth_levels_wide_hills_and_keeps_slopes() {
        let mut edit = tile(&hills);
        let mut slope = tile(&|at| at.x * 0.5 + 200.0);
        for edit in [&mut edit, &mut slope] {
            edit.begin_stroke(Vec2::ZERO);
            for _ in 0..300 {
                edit.brush_ext(Vec2::ZERO, 100.0, 1.0, 1.0, 0.0, 1.0 / 60.0, BrushMode::Smooth, 0, None, false);
            }
        }
        let line: Vec<f32> = (-16..=16).map(|x| edit.surface_height(Vec2::new(x as f32 * 2.0, 0.0)).unwrap()).collect();
        let span = line.iter().fold(f32::MIN, |a, &h| a.max(h)) - line.iter().fold(f32::MAX, |a, &h| a.min(h));
        assert!(span < 2.0, "{span} of 10 m left");
        // Even at the edge of the ground.
        let mut edge = tile(&|at| at.x * 0.5 + 200.0);
        edge.begin_stroke(Vec2::new(250.0, 0.0));
        for _ in 0..60 {
            edge.brush_ext(Vec2::new(250.0, 0.0), 100.0, 5.0, 1.0, 0.0, 1.0 / 60.0, BrushMode::Smooth, 0, None, false);
        }
        assert!((edge.surface_height(Vec2::new(236.0, 0.0)).unwrap() - 318.0).abs() < 0.3);
        assert_eq!(slope.surface_height(Vec2::new(40.0, 0.0)), Some(220.0));
    }

    #[test]
    fn the_largest_brush_leaves_no_seam() {
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let border = origin_of(west).x + 256.0;
        let ground = |at: Vec2| hills(Vec2::new(at.x - border, at.y));
        // The same hills lie under both places, one on the border and one beside it.
        let profile = |off: f32, mode: BrushMode| -> Vec<f32> {
            let mut streaming = WorldStreaming::default();
            for coords in [west, east] {
                let mut loaded = crate::cross_tile::tests::flat_tile(coords);
                loaded.cached_heights = Some(grid(origin_of(coords), &ground));
                streaming.loaded_tiles.insert(coords, loaded);
            }
            streaming.bound_tile = Some(west);
            streaming.active_map = Some(wildstar_formats::zone::MapDiscovery {
                name: String::new(), dir_path: Default::default(), tiles: Default::default(),
                min_z: 64, max_z: 64, min_x: 64, max_x: 65 });
            let mut edit = TerrainEdit::default();
            edit.options.talus = 12.0;
            edit.load_from_grid(std::path::Path::new("patch-test-64.area"),
                &grid(origin_of(west), &ground), origin_of(west));
            let mut paint = TerrainPaint::default();
            let at = Vec2::new(border + off, origin_of(west).y);
            edit.begin_stroke(at);
            for _ in 0..5 {
                assert!(streaming.brush_across(Dab::Height { at, radius: 300.0, power: 5.0, hardness: 0.5,
                    falloff: 0.5, dt: 0.05, mode, shape: 0, tip: false }, &mut edit, &mut paint));
            }
            let mut patch = Patch::around(at, 60.0);
            streaming.read_patch(&mut patch, &edit);
            patch.now
        };
        for mode in [BrushMode::Smooth, BrushMode::Sharpen, BrushMode::Erode, BrushMode::Pinch] {
            let (across, inside) = (profile(0.0, mode), profile(-128.0, mode));
            let worst = across.iter().zip(&inside).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(worst <= 0.25, "{mode:?}: {worst} m");
        }
    }

    /// Cost of one frame: `-- --ignored --nocapture large_brush_timing`
    #[test]
    #[ignore]
    fn large_brush_timing() {
        for radius in [20.0, 100.0, 200.0, 300.0] {
            for mode in MODES {
                let mut edit = tile(&hills);
                edit.options.smudge = Vec2::X * radius * 0.1;
                let (mut streaming, mut paint) = (WorldStreaming::default(), TerrainPaint::default());
                edit.begin_stroke(Vec2::ZERO);
                let start = std::time::Instant::now();
                for _ in 0..10 {
                    let dab = Dab::Height { at: Vec2::ZERO, radius, power: 5.0, hardness: 0.5, falloff: 0.5,
                        dt: 1.0 / 60.0, mode, shape: 0, tip: false };
                    if !streaming.brush_across(dab, &mut edit, &mut paint) {
                        edit.brush_ext(Vec2::ZERO, radius, 5.0, 0.5, 0.5, 1.0 / 60.0, mode, 0, None, false);
                        streaming.settle(dab, &mut edit, &mut paint);
                    }
                }
                println!("frame {mode:?} r={radius}: {:.1} ms", start.elapsed().as_secs_f64() * 100.0);
            }
        }
    }
}
