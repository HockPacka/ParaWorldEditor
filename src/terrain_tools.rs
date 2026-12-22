//! Settings and pure algorithms of the sculpting tools: noise, thermal erosion,
//! the path/ramp spline and the rules of the automatic texturing.
use bevy::prelude::*;

/// What the path panel asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PathApply { Bake, NewLayer, UpdateLayer }

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum NoiseKind { #[default] Fbm, Ridged }

#[derive(Clone, Copy, PartialEq)]
pub struct Strata {
    pub thickness: f32,
    pub dip: f32,
    pub towards: f32,
    pub relief: f32,
    /// Slopes flatter than this stay as they are, in degrees.
    pub slope: f32,
}

impl Default for Strata {
    fn default() -> Self { Self { thickness: 8.0, dip: 4.0, towards: 30.0, relief: 0.7, slope: 25.0 } }
}

impl Strata {
    /// Height with the rock layers worked out: hard ones stand as small walls,
    /// soft ones lie back as ledges. The slope as a whole stays where it is.
    pub fn carve(&self, height: f32, at: Vec2) -> f32 {
        let thickness = self.thickness.max(1.0);
        let dip = Vec2::from_angle(self.towards.to_radians()) * self.dip.to_radians().tan();
        let bend = noise(at, thickness * 12.0, NoiseKind::Fbm) * thickness * 0.35;
        let deep = (height + at.dot(dip) + bend) / thickness;
        let layer = deep.floor();
        // Every layer has a hardness of its own.
        let ledge = 0.35 + 0.3 * (hash(layer as i32, 811) * 0.5 + 0.5);
        let t = deep - layer;
        // Flat over the ledge, steep over the wall.
        let shaped = if t < ledge { t / ledge * 0.12 } else { 0.12 + (t - ledge) / (1.0 - ledge) * 0.88 };
        height + (shaped - t) * thickness * self.relief
    }
}

/// Tool settings. They outlive tile switches and reloads.
#[derive(Clone)]
pub struct ToolOptions {
    /// The running dab smooths because Shift is held; Combine leaves it alone.
    pub shift_smooth: bool,
    /// Height picked with the eyedropper; `None` flattens to where the stroke starts.
    pub flatten_height: Option<f32>,
    /// Neighbours on each side that Smooth averages: 1 = 3x3, 2 = 5x5.
    pub smooth_reach: usize,
    /// Height difference at which a neighbour stops contributing (metres).
    pub smooth_limit: Option<f32>,
    pub terrace_origin: f32,
    pub terrace_step: f32,
    pub terrace_mix: f32,
    /// Rock layers of the Strata brush: thickness in metres, dip in degrees, the
    /// direction of the dip, and how far hard layers stand out (0..1).
    pub strata: Strata,
    pub noise_kind: NoiseKind,
    /// Size of the largest noise feature in metres.
    pub noise_size: f32,
    /// Steepest slope erosion leaves standing, in degrees.
    pub talus: f32,
    /// Control points of the path, with their heights.
    pub path: Vec<Vec3>,
    pub path_width: f32,
    pub path_falloff: f32,
    /// Added to the point heights: below zero digs a river bed.
    pub path_offset: f32,
    pub path_reshape: bool,
    pub path_paint: bool,
    /// Set by the panel, carried out where heights and paint are both at hand.
    pub path_request: Option<PathApply>,
    /// Width per path point, 0 for the common width.
    pub path_widths: Vec<f32>,
    /// Texture rules that are laid again wherever the ground is reshaped.
    pub follow_rules: Option<SplatRules>,
    /// How height brushes and stamps join the ground.
    pub shaping: crate::combine::Shaping,
    pub masks: crate::shaping::Masks,
    pub symmetry: crate::shaping::Symmetry,
    /// Movement of the smudge brush since its last dab, in metres.
    pub smudge: Vec2,
    /// The sloped plane brush: two points it passes through.
    pub plane: [Option<Vec3>; 2],
    /// Height a stamp has on a plain click.
    pub stamp_height: f32,
    /// Turn of the brush tip and of stamps, in degrees.
    pub angle: f32,
}
impl Default for ToolOptions {
    fn default() -> Self {
        Self {
            shift_smooth: false,
            flatten_height: None, smooth_reach: 1, smooth_limit: None, terrace_origin: 0.0, terrace_step: 4.0, terrace_mix: 0.9,
            strata: Strata::default(),
            noise_kind: NoiseKind::Fbm, noise_size: 24.0, talus: 35.0,
            path: Vec::new(), path_width: 6.0, path_falloff: 8.0, path_offset: 0.0,
            path_reshape: true, path_paint: false, path_request: None,
            path_widths: Vec::new(), follow_rules: None, shaping: Default::default(),
            masks: Default::default(), symmetry: Default::default(), smudge: Vec2::ZERO,
            plane: [None; 2], stamp_height: 10.0, angle: 0.0,
        }
    }
}

fn hash(x: i32, z: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x27d4_eb2d) ^ (z as u32).wrapping_mul(0x1656_67b1);
    h = (h ^ (h >> 15)).wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2_ae35);
    ((h ^ (h >> 16)) >> 8) as f32 / (1u32 << 23) as f32 - 1.0
}

/// Smooth value noise in -1..1.
fn value(p: Vec2) -> f32 {
    let cell = p.floor();
    let f = p - cell;
    let t = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let (x, z) = (cell.x as i32, cell.y as i32);
    let low = hash(x, z).lerp(hash(x + 1, z), t.x);
    let high = hash(x, z + 1).lerp(hash(x + 1, z + 1), t.x);
    low.lerp(high, t.y)
}

/// Four octaves at a world position, so neighbouring tiles continue each other.
/// Fbm is in -1..1, ridged in 0..1 with sharp crests.
pub fn noise(world: Vec2, size: f32, kind: NoiseKind) -> f32 {
    let mut p = world / size.max(1.0);
    let (mut sum, mut amplitude, mut total) = (0.0, 1.0, 0.0);
    for _ in 0..4 {
        let v = value(p);
        sum += amplitude * match kind {
            NoiseKind::Fbm => v,
            NoiseKind::Ridged => (1.0 - v.abs()).powi(2),
        };
        total += amplitude;
        amplitude *= 0.5;
        p *= 2.0;
    }
    sum / total
}

/// One thermal erosion pass: where a slope is steeper than the talus angle,
/// material slides to the lower neighbour. `weight` is the brush mask (0..1).
/// Material is only moved, never created.
pub fn erode(heights: &mut [f32], present: &[bool], side: usize, spacing: f32,
    talus: f32, weight: &[(usize, f32)]) {
    let steepest = talus.clamp(1.0, 80.0).to_radians().tan() * spacing;
    let mut moved = vec![0.0f32; heights.len()];
    for &(i, w) in weight {
        let (x, z) = ((i % side) as isize, (i / side) as isize);
        let mut lower = [(0usize, 0.0f32); 8];
        let (mut count, mut sum, mut most) = (0, 0.0, 0.0f32);
        for (dx, dz) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0 || nz < 0 || nx >= side as isize || nz >= side as isize { continue; }
            let n = nz as usize * side + nx as usize;
            if !present[n] { continue; }
            let reach = if dx != 0 && dz != 0 { std::f32::consts::SQRT_2 } else { 1.0 };
            let excess = heights[i] - heights[n] - steepest * reach;
            if excess > 0.0 {
                lower[count] = (n, excess);
                count += 1;
                sum += excess;
                most = most.max(excess);
            }
        }
        if count == 0 { continue; }
        let amount = most * 0.25 * w.clamp(0.0, 1.0);
        moved[i] -= amount;
        for &(n, excess) in &lower[..count] {
            moved[n] += amount * excess / sum;
        }
    }
    for (height, change) in heights.iter_mut().zip(moved) {
        *height += change;
    }
}

/// Catmull-Rom through the control points, about one sample per metre.
/// Droplet erosion: `drops` rain drops start in the brush, run downhill, pick
/// up soil where they are fast and leave it where they slow down. `mask` holds
/// how much each vertex may change; material stays on the terrain.
pub fn rain(heights: &mut [f32], side: usize, mask: &[f32], centre: Vec2, radius: f32,
    drops: usize, seed: u64) {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32
    };
    let last = (side - 1) as f32;
    // Height and gradient at a point between the vertices.
    let sample = |h: &[f32], p: Vec2| {
        let (x, z) = (p.x as usize, p.y as usize);
        let (u, v) = (p.x - x as f32, p.y - z as f32);
        let i = z * side + x;
        let (a, b, c, d) = (h[i], h[i + 1], h[i + side], h[i + side + 1]);
        let height = a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v;
        let slope = Vec2::new((b - a) * (1.0 - v) + (d - c) * v, (c - a) * (1.0 - u) + (d - b) * u);
        (height, slope)
    };
    let add = |h: &mut [f32], p: Vec2, amount: f32| {
        let (x, z) = (p.x as usize, p.y as usize);
        let (u, v) = (p.x - x as f32, p.y - z as f32);
        let i = z * side + x;
        for (j, w) in [(i, (1.0 - u) * (1.0 - v)), (i + 1, u * (1.0 - v)),
            (i + side, (1.0 - u) * v), (i + side + 1, u * v)] {
            h[j] += amount * w * mask[j];
        }
    };
    let inside = |p: Vec2| p.x >= 0.0 && p.y >= 0.0 && p.x < last && p.y < last;
    for _ in 0..drops {
        let mut at = centre + Vec2::from_angle(random() * std::f32::consts::TAU) * radius * random().sqrt();
        if !inside(at) { continue; }
        let (mut heading, mut speed, mut water, mut load) = (Vec2::ZERO, 1.0_f32, 1.0_f32, 0.0_f32);
        for _ in 0..40 {
            let (height, slope) = sample(heights, at);
            heading = (heading * 0.1 - slope * 0.9).normalize_or_zero();
            let next = at + heading;
            if heading == Vec2::ZERO || !inside(next) { break; }
            let fall = sample(heights, next).0 - height;
            let room = (-fall).max(0.01) * speed * water * 0.6;
            if load > room || fall > 0.0 {
                // Fill the dip when running uphill, else drop part of the surplus.
                let drop = if fall > 0.0 { fall.min(load) } else { (load - room) * 0.3 };
                load -= drop;
                add(heights, at, drop);
            } else {
                let take = ((room - load) * 0.3).min(-fall).min(0.4);
                load += take;
                add(heights, at, -take);
            }
            speed = (speed * speed - fall * 2.0).max(0.0).sqrt().min(8.0);
            water *= 0.97;
            at = next;
        }
        add(heights, at.clamp(Vec2::ZERO, Vec2::splat(last - 0.01)), load);
    }
}

pub fn spline(points: &[Vec3]) -> Vec<Vec3> {
    if points.len() < 2 { return points.to_vec(); }
    let mut samples = Vec::new();
    for i in 0..points.len() - 1 {
        let p1 = points[i];
        let p2 = points[i + 1];
        let p0 = if i == 0 { p1 * 2.0 - p2 } else { points[i - 1] };
        let p3 = if i + 2 < points.len() { points[i + 2] } else { p2 * 2.0 - p1 };
        let steps = segment_steps(p1, p2);
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let (t2, t3) = (t * t, t * t * t);
            let mut at = 0.5 * (2.0 * p1 + (p2 - p0) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t3);
            // Heights run evenly between the points: a ramp between two points is straight.
            at.y = p1.y + (p2.y - p1.y) * t;
            samples.push(at);
        }
    }
    samples.push(points[points.len() - 1]);
    samples
}

fn segment_steps(a: Vec3, b: Vec3) -> usize {
    (a.distance(b).ceil() as usize).clamp(1, 2048)
}

/// The width at every sample of `spline(points)`. A point with width 0 takes
/// `default`; samples that are not from these points get it everywhere.
pub fn sample_widths(points: &[Vec3], widths: &[f32], default: f32, count: usize) -> Vec<f32> {
    let at = |i: usize| widths.get(i).copied().filter(|&w| w > 0.0).unwrap_or(default);
    let mut out = Vec::with_capacity(count);
    for i in 0..points.len().saturating_sub(1) {
        let steps = segment_steps(points[i], points[i + 1]);
        out.extend((0..steps).map(|s| at(i) + (at(i + 1) - at(i)) * s as f32 / steps as f32));
    }
    if !out.is_empty() { out.push(at(points.len() - 1)); }
    if out.len() != count { return vec![default; count]; }
    out
}

/// Horizontal distance from `at` to the sampled path and the path height there.
#[cfg(test)]
pub fn nearest(samples: &[Vec3], at: Vec2) -> Option<(f32, f32)> {
    nearest_along(samples, at).map(|(distance, height, ..)| (distance, height))
}

/// Like `nearest`, with the path width at that place.
pub fn nearest_width(samples: &[Vec3], widths: &[f32], at: Vec2) -> Option<(f32, f32, f32)> {
    nearest_along(samples, at).map(|(distance, height, i, t)|
        (distance, height, widths[i] + (widths[i + 1] - widths[i]) * t))
}

/// The control point the sample at `index` of `spline(points)` comes after.
pub fn segment_of(points: &[Vec3], mut index: usize) -> usize {
    for i in 0..points.len().saturating_sub(1) {
        let steps = segment_steps(points[i], points[i + 1]);
        if index < steps { return i; }
        index -= steps;
    }
    points.len().saturating_sub(2)
}

/// (distance, height, sample before, share towards the next sample)
pub fn nearest_along(samples: &[Vec3], at: Vec2) -> Option<(f32, f32, usize, f32)> {
    if samples.len() < 2 { return None; }
    let mut best = (f32::MAX, 0.0, 0, 0.0);
    for (i, pair) in samples.windows(2).enumerate() {
        let (a, b) = (pair[0].xz(), pair[1].xz());
        let ab = b - a;
        let t = ((at - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
        let distance = (a + ab * t).distance_squared(at);
        if distance < best.0 {
            best = (distance, pair[0].y + (pair[1].y - pair[0].y) * t, i, t);
        }
    }
    Some((best.0.sqrt(), best.1, best.2, best.3))
}

/// 1 on the path, fading to 0 over `falloff` metres beside it.
pub fn path_weight(distance: f32, width: f32, falloff: f32) -> f32 {
    let t = ((distance - width * 0.5) / falloff.max(0.01)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

impl ToolOptions {
    /// The point a press at `at` takes hold of: a near one, a new one on the
    /// line between two, or a new one at the end.
    pub fn grab_point(&mut self, at: Vec3) -> usize {
        self.path_widths.resize(self.path.len(), 0.0);
        let near = self.path.iter().enumerate()
            .map(|(i, p)| (i, p.xz().distance(at.xz())))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, distance)) = near && distance < 6.0 { return i; }
        let samples = spline(&self.path);
        if let Some((distance, _, sample, _)) = nearest_along(&samples, at.xz())
            && distance < (self.path_width * 0.5).max(4.0) {
            let index = segment_of(&self.path, sample) + 1;
            self.path.insert(index, at);
            self.path_widths.insert(index, 0.0);
            return index;
        }
        self.path.push(at);
        self.path_widths.push(0.0);
        self.path.len() - 1
    }
}

/// Height and slope bands of the automatic texturing.
#[derive(Clone, Copy)]
pub struct SplatRules {
    /// WorldLayer IDs for low ground, middle, high ground and cliffs; 0 = unused.
    pub layers: [u32; 4],
    /// Below this height the low texture shows.
    pub low_top: f32,
    /// Above this height the high texture shows.
    pub high_bottom: f32,
    /// Metres over which the height bands fade.
    pub blend: f32,
    /// Degrees from which the cliff texture takes over.
    pub cliff_slope: f32,
}

impl SplatRules {
    /// Weight per layer slot at a height and slope; they add up to 255.
    /// An unused band hands its share to the middle.
    pub fn weights(&self, height: f32, slope: f32) -> [u8; 4] {
        let ramp = |from: f32, to: f32, v: f32| {
            let t = ((v - from) / (to - from).max(0.01)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let half = self.blend.max(0.02) * 0.5;
        let cliff = if self.layers[3] == 0 { 0.0 } else { ramp(self.cliff_slope - 5.0, self.cliff_slope + 5.0, slope) };
        let low = if self.layers[0] == 0 { 0.0 } else { 1.0 - ramp(self.low_top - half, self.low_top + half, height) };
        let high = if self.layers[2] == 0 { 0.0 } else { ramp(self.high_bottom - half, self.high_bottom + half, height) };
        let ground = 1.0 - cliff;
        let (low, high) = (low * ground, high.min(1.0 - low) * ground);
        let mut weights = [low, 0.0, high, cliff].map(|w| (w * 255.0).round() as u8);
        let others: u16 = weights.iter().map(|&w| w as u16).sum();
        if others > 255 {
            let largest = (0..4).max_by_key(|&i| weights[i]).unwrap_or(1);
            weights[largest] -= (others - 255) as u8;
        }
        weights[1] = 255u16.saturating_sub(weights.iter().map(|&w| w as u16).sum()) as u8;
        weights
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_bounded_and_continuous() {
        for i in 0..2000 {
            let at = Vec2::new(i as f32 * 0.37 - 300.0, i as f32 * 0.11);
            let soft = noise(at, 16.0, NoiseKind::Fbm);
            assert!((-1.0..=1.0).contains(&soft));
            assert!((0.0..=1.0).contains(&noise(at, 16.0, NoiseKind::Ridged)));
            assert!((noise(at + Vec2::splat(0.05), 16.0, NoiseKind::Fbm) - soft).abs() < 0.05);
        }
    }

    #[test]
    fn erosion_lowers_a_spike_and_keeps_the_material() {
        let side = 9;
        let mut heights = vec![0.0; side * side];
        heights[40] = 40.0;
        let present = vec![true; side * side];
        let mask: Vec<(usize, f32)> = (0..side * side).map(|i| (i, 1.0)).collect();
        for _ in 0..50 {
            erode(&mut heights, &present, side, 2.0, 35.0, &mask);
        }
        assert!(heights[40] < 20.0, "{}", heights[40]);
        assert!((heights.iter().sum::<f32>() - 40.0).abs() < 0.01);
    }

    #[test]
    fn a_two_point_path_is_a_straight_ramp() {
        let samples = spline(&[Vec3::new(0.0, 0.0, 0.0), Vec3::new(20.0, 10.0, 0.0)]);
        let (distance, height) = nearest(&samples, Vec2::new(5.0, 3.0)).unwrap();
        assert!((distance - 3.0).abs() < 0.01 && (height - 2.5).abs() < 0.01, "{distance} {height}");
        assert_eq!(path_weight(2.0, 6.0, 4.0), 1.0);
        assert_eq!(path_weight(7.0, 6.0, 4.0), 0.0);
    }

    #[test]
    fn splat_weights_always_add_up() {
        let rules = SplatRules { layers: [1, 2, 3, 4], low_top: 0.0, high_bottom: 20.0, blend: 4.0, cliff_slope: 30.0 };
        for height in -10..40 {
            for slope in 0..90 {
                let w = rules.weights(height as f32 + 0.3, slope as f32);
                assert_eq!(w.iter().map(|&v| v as u16).sum::<u16>(), 255, "{w:?}");
            }
        }
        assert_eq!(rules.weights(-9.0, 0.0), [255, 0, 0, 0]);
        assert_eq!(rules.weights(10.0, 0.0), [0, 255, 0, 0]);
        assert_eq!(rules.weights(35.0, 0.0), [0, 0, 255, 0]);
        assert_eq!(rules.weights(35.0, 60.0), [0, 0, 0, 255]);
    }
}

#[cfg(test)]
mod path_point_tests {
    use super::*;

    #[test]
    fn points_are_grabbed_inserted_and_widen_the_path() {
        let mut o = ToolOptions::default();
        assert_eq!(o.grab_point(Vec3::ZERO), 0);
        assert_eq!(o.grab_point(Vec3::new(100.0, 0.0, 0.0)), 1);
        assert_eq!(o.grab_point(Vec3::new(2.0, 0.0, 1.0)), 0);
        assert_eq!(o.grab_point(Vec3::new(50.0, 0.0, 1.0)), 1);
        assert_eq!(o.path.len(), 3);
        o.path_widths = vec![10.0, 30.0, 0.0];
        let samples = spline(&o.path);
        let widths = sample_widths(&o.path, &o.path_widths, 8.0, samples.len());
        let (.., wide) = nearest_width(&samples, &widths, Vec2::new(50.0, 0.0)).unwrap();
        let (.., end) = nearest_width(&samples, &widths, Vec2::new(100.0, 0.0)).unwrap();
        assert!(wide > 27.0 && (end - 8.0).abs() < 1.0, "{wide} {end}");
    }
}
