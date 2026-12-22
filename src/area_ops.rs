//! Work on a selected piece of ground: what is selected, the filters and
//! generators, and placing a copy. Everything works on 2 m height points named
//! by world position, so tile borders do not exist here.
use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use crate::combine::Combine;
use crate::terrain_tools::{self, NoiseKind};

pub type Key = (i32, i32);
pub type Heights = HashMap<Key, f32>;

pub fn key(at: Vec2) -> Key {
    ((at.x / 2.0).round() as i32, (at.y / 2.0).round() as i32)
}

pub fn world((x, z): Key) -> Vec2 {
    Vec2::new(x as f32, z as f32) * 2.0
}

fn around((x, z): Key) -> [Key; 4] {
    [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)]
}

/// Lowest and highest key of a set of points.
pub fn bounds<'a>(points: impl IntoIterator<Item = &'a Key>) -> Option<(Key, Key)> {
    points.into_iter().fold(None, |found, &(x, z)| {
        let (a, b) = found.unwrap_or(((x, z), (x, z)));
        Some(((a.0.min(x), a.1.min(z)), (b.0.max(x), b.1.max(z))))
    })
}

pub fn rectangle(a: Vec2, b: Vec2) -> Vec<Key> {
    let (low, high) = (key(a.min(b)), key(a.max(b)));
    (low.1..=high.1).flat_map(|z| (low.0..=high.0).map(move |x| (x, z))).collect()
}

/// The points inside a closed line.
pub fn lasso(line: &[Vec2]) -> Vec<Key> {
    let keys: Vec<Key> = line.iter().map(|&p| key(p)).collect();
    let Some((low, high)) = bounds(&keys) else { return Vec::new() };
    if line.len() < 3 { return Vec::new(); }
    let inside = |p: Vec2| {
        let mut odd = false;
        for i in 0..line.len() {
            let (a, b) = (line[i], line[(i + 1) % line.len()]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                odd = !odd;
            }
        }
        odd
    };
    (low.1..=high.1).flat_map(|z| (low.0..=high.0).map(move |x| (x, z)))
        .filter(|&k| inside(world(k))).collect()
}

pub fn disc(centre: Vec2, radius: f32) -> Vec<Key> {
    rectangle(centre - Vec2::splat(radius), centre + Vec2::splat(radius)).into_iter()
        .filter(|&k| world(k).distance(centre) <= radius).collect()
}

/// How much each selected point takes part: 1 inside, fading to the edge over
/// `feather` metres.
pub fn weights(selection: &HashSet<Key>, feather: f32) -> Heights {
    let steps = (feather / 2.0).round() as usize;
    let mut out: Heights = selection.iter().map(|&k| (k, 1.0)).collect();
    if steps == 0 { return out; }
    // Walk inwards from the edge, one ring at a time.
    let mut ring: Vec<Key> = selection.iter().copied()
        .filter(|&k| around(k).iter().any(|n| !selection.contains(n))).collect();
    let mut done: HashSet<Key> = ring.iter().copied().collect();
    for step in 0..steps {
        let share = (step as f32 + 1.0) / (steps as f32 + 1.0);
        let mut next = Vec::new();
        for &k in &ring {
            out.insert(k, share * share * (3.0 - 2.0 * share));
            for n in around(k) {
                if selection.contains(&n) && done.insert(n) { next.push(n); }
            }
        }
        ring = next;
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Op {
    #[default]
    Smooth,
    Noise,
    Raise,
    Level,
    Scale,
    Terrace,
    Erode,
    Mountain,
    Range,
    Canyon,
    Island,
    Coast,
    /// Water erosion; see `erosion`, which runs it in the background.
    Water,
}

impl Op {
    /// In the order of the numbers saved in layer files.
    pub const ALL: [Op; 13] = [Op::Smooth, Op::Noise, Op::Raise, Op::Level, Op::Scale, Op::Terrace,
        Op::Erode, Op::Mountain, Op::Range, Op::Canyon, Op::Island, Op::Coast, Op::Water];

    /// Adds a shape to the ground whatever its height, so it can be a layer.
    pub fn additive(self) -> bool {
        !matches!(self, Op::Smooth | Op::Level | Op::Scale | Op::Terrace | Op::Erode | Op::Water)
    }
}

pub const FILTERS: [(Op, &str); 8] = [(Op::Smooth, "Smooth"), (Op::Noise, "Noise"), (Op::Raise, "Raise"),
    (Op::Level, "Level"), (Op::Scale, "Exaggerate"), (Op::Terrace, "Terraces"), (Op::Erode, "Landslide"),
    (Op::Water, "Water erosion")];
pub const GENERATORS: [(Op, &str); 5] = [(Op::Mountain, "Mountain"), (Op::Range, "Hill range"),
    (Op::Canyon, "Canyon"), (Op::Island, "Island"), (Op::Coast, "Coast")];

#[derive(Clone, Copy, PartialEq)]
pub struct OpSettings {
    pub op: Op,
    /// Metres for noise, raise and generators.
    pub height: f32,
    /// Metres between noise features and terrace steps.
    pub size: f32,
    /// Factor for exaggerate, share for level.
    pub amount: f32,
    pub passes: u32,
    pub talus: f32,
    /// Turn of the generators in degrees.
    pub angle: f32,
    pub seed: u32,
}

impl Default for OpSettings {
    fn default() -> Self {
        Self { op: Op::Smooth, height: 30.0, size: 40.0, amount: 1.5, passes: 4, talus: 35.0,
            angle: 0.0, seed: 1 }
    }
}

/// New heights for the selected points. `ground` holds the present heights of
/// the selection and of the ring around it.
pub fn apply(settings: &OpSettings, weights: &Heights, ground: &Heights) -> Heights {
    let mut keys: Vec<Key> = weights.keys().copied().filter(|k| ground.contains_key(k)).collect();
    keys.sort_unstable_by_key(|k| (k.1, k.0));
    let Some((low, high)) = bounds(&keys) else { return Heights::new() };
    let mean = keys.iter().map(|k| ground[k]).sum::<f32>() / keys.len() as f32;
    let lowest = keys.iter().map(|k| ground[k]).fold(f32::MAX, f32::min);
    let centre = (world(low) + world(high)) * 0.5;
    let half = ((world(high) - world(low)) * 0.5).max(Vec2::splat(2.0));
    let turn = Vec2::from_angle(-settings.angle.to_radians());
    let shift = Vec2::new(settings.seed as f32 * 37.13, settings.seed as f32 * 91.77);
    let noise = |p: Vec2, size: f32, kind| terrain_tools::noise(p + shift * size, size.max(2.0), kind);

    if settings.op == Op::Water {
        let water = crate::erosion::Water { seed: settings.seed, ..Default::default() };
        return crate::erosion::run(&water, weights, ground, &Default::default(), &Default::default())
            .map(|out| out.heights).unwrap_or_default();
    }

    let mut work = ground.clone();
    if settings.op == Op::Smooth {
        for _ in 0..settings.passes.clamp(1, 32) {
            let previous = work.clone();
            for &k in &keys {
                let mut sum = previous[&k];
                let mut count = 1.0;
                for n in around(k) {
                    if let Some(h) = previous.get(&n) { sum += h; count += 1.0; }
                }
                work.insert(k, previous[&k] + (sum / count - previous[&k]) * weights[&k]);
            }
        }
    } else if settings.op == Op::Erode {
        let steepest = settings.talus.clamp(1.0, 80.0).to_radians().tan() * 2.0;
        for _ in 0..settings.passes.clamp(1, 32) * 4 {
            for &k in &keys {
                // Material slides to the lowest neighbour when the slope is too steep.
                let here = work[&k];
                let Some((to, there)) = around(k).iter().filter(|n| weights.contains_key(n))
                    .filter_map(|n| work.get(n).map(|&h| (*n, h)))
                    .min_by(|a, b| a.1.total_cmp(&b.1)) else { continue };
                let excess = here - there - steepest;
                if excess > 0.0 {
                    let moved = excess * 0.25 * weights[&k].min(weights[&to]);
                    work.insert(k, here - moved);
                    work.insert(to, there + moved);
                }
            }
        }
    }

    keys.iter().map(|&k| {
        let (at, old, weight) = (world(k), ground[&k], weights[&k]);
        let local = turn.rotate((at - centre) / half);
        let radial = local.length();
        let new = match settings.op {
            Op::Smooth | Op::Erode | Op::Water => return (k, work[&k]),
            Op::Noise => old + settings.height * 0.25 * noise(at, settings.size, NoiseKind::Fbm),
            Op::Raise => old + settings.height,
            Op::Level => old + (mean - old) * (settings.amount / 2.0).clamp(0.0, 1.0),
            Op::Scale => lowest + (old - lowest) * settings.amount,
            Op::Terrace => {
                let step = (settings.size * 0.25).max(1.0);
                let (floor, part) = ((old / step).floor(), (old / step).fract().rem_euclid(1.0));
                (floor + ((part - 0.5) * 4.0 + 0.5).clamp(0.0, 1.0)) * step
            }
            Op::Mountain => {
                let ridges = 1.0 + 0.45 * noise(at, settings.size, NoiseKind::Ridged);
                old + settings.height * (1.0 - radial).max(0.0).powf(1.4) * ridges
            }
            Op::Range => {
                let bend = 0.25 * noise(Vec2::new(at.x, at.y), settings.size * 3.0, NoiseKind::Fbm);
                let across = (1.0 - (local.y + bend).abs() * 1.7).max(0.0).powf(1.2);
                let along = (1.0 - local.x.abs().powi(4)).max(0.0);
                old + settings.height * across * along
                    * (0.7 + 0.45 * noise(at, settings.size, NoiseKind::Ridged))
            }
            Op::Canyon => {
                let bend = 0.4 * noise(at, settings.size * 3.0, NoiseKind::Fbm);
                let across = ((0.45 - (local.y + bend).abs()) / 0.25).clamp(0.0, 1.0);
                let rough = 1.0 + 0.15 * noise(at, settings.size * 0.5, NoiseKind::Fbm);
                old - settings.height * across * rough
            }
            Op::Island => {
                let coast = radial + 0.3 * noise(at, settings.size * 2.0, NoiseKind::Fbm);
                let land = ((0.9 - coast) / 0.35).clamp(0.0, 1.0);
                let hills = 0.75 + 0.25 * noise(at, settings.size, NoiseKind::Ridged);
                old + settings.height * land * land * (3.0 - 2.0 * land) * hills
            }
            Op::Coast => {
                let line = local.x + 0.25 * noise(at, settings.size * 2.0, NoiseKind::Fbm);
                let sea = (line * 2.5 + 0.5).clamp(0.0, 1.0);
                old - settings.height * sea * sea * (3.0 - 2.0 * sea)
            }
        };
        (k, old + (new - old) * weight)
    }).collect()
}

/// A copied piece of ground, relative to its middle.
#[derive(Clone, Default)]
pub struct Clip {
    /// Height over the level of the edge, and the weight of the point.
    pub points: HashMap<Key, (f32, f32)>,
    pub centre: Vec2,
    /// Height of the edge where it was copied.
    pub level: f32,
}

/// Mean height along the edge of a selection.
fn edge_level(keys: &HashSet<Key>, ground: &Heights) -> f32 {
    let (sum, count) = keys.iter().filter(|&&k| around(k).iter().any(|n| !keys.contains(n)))
        .filter_map(|k| ground.get(k))
        .fold((0.0, 0), |(s, c), h| (s + h, c + 1));
    sum / count.max(1) as f32
}

#[derive(Clone, Copy, PartialEq)]
pub struct Placement {
    pub angle: f32,
    pub mirror_x: bool,
    pub mirror_z: bool,
    /// Added to the level of the target ground.
    pub lift: f32,
    /// How the copy joins the ground it lands on.
    pub join: Combine,
    pub softness: f32,
    /// Keep the height it was copied from instead of the target's.
    pub absolute: bool,
    /// Times its own heights.
    pub stretch: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self { angle: 0.0, mirror_x: false, mirror_z: false, lift: 0.0, join: Combine::Replace, softness: 6.0,
            absolute: false, stretch: 1.0 }
    }
}

impl Placement {
    fn mirror(&self) -> Vec2 {
        Vec2::new(if self.mirror_x { -1.0 } else { 1.0 }, if self.mirror_z { -1.0 } else { 1.0 })
    }
    /// Where an offset from the middle of the copy lands.
    pub fn place(&self, offset: Vec2) -> Vec2 {
        Vec2::from_angle(self.angle.to_radians()).rotate(offset * self.mirror())
    }
    /// The offset in the copy that lands at `offset`.
    pub fn source(&self, offset: Vec2) -> Vec2 {
        Vec2::from_angle(-self.angle.to_radians()).rotate(offset) * self.mirror()
    }
    /// The turn of an object that travels with the copy.
    pub fn turn(&self, rotation: Quat) -> Quat {
        let mut r = rotation;
        if self.mirror_x { r = Quat::from_xyzw(r.x, -r.y, -r.z, r.w); }
        if self.mirror_z { r = Quat::from_xyzw(-r.x, -r.y, r.z, r.w); }
        Quat::from_rotation_y(-self.angle.to_radians()) * r
    }
}

impl Clip {
    pub fn copy(selection: &HashSet<Key>, weights: &Heights, ground: &Heights) -> Option<Self> {
        let (low, high) = bounds(selection)?;
        let centre = world(key((world(low) + world(high)) * 0.5));
        let level = edge_level(selection, ground);
        let (cx, cz) = key(centre);
        let points = selection.iter().filter_map(|&k| {
            Some(((k.0 - cx, k.1 - cz), (ground.get(&k)? - level, *weights.get(&k)?)))
        }).collect();
        Some(Self { points, centre, level })
    }

    /// The target points of the copy placed around `at`.
    pub fn targets(&self, at: Vec2, placement: &Placement) -> HashSet<Key> {
        let reach = self.points.keys().map(|&k| world(k).length()).fold(0.0, f32::max) + 2.0;
        rectangle(at - Vec2::splat(reach), at + Vec2::splat(reach)).into_iter()
            .filter(|&k| self.points.contains_key(&key(placement.source(world(k) - at)))).collect()
    }

    /// Height over the edge level and weight at an offset in the copy,
    /// interpolated between its points.
    fn sample(&self, offset: Vec2) -> (f32, f32) {
        let cell = (offset / 2.0).floor();
        let part = offset / 2.0 - cell;
        let near = self.points.get(&key(offset)).copied().unwrap_or((0.0, 0.0));
        let mut out = (0.0, 0.0);
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let share = (if dx == 1 { part.x } else { 1.0 - part.x })
                * (if dz == 1 { part.y } else { 1.0 - part.y });
            let p = self.points.get(&(cell.x as i32 + dx, cell.y as i32 + dz)).copied().unwrap_or(near);
            out = (out.0 + p.0 * share, out.1 + p.1 * share);
        }
        out
    }

    /// New heights for the copy placed around `at`.
    pub fn paste(&self, at: Vec2, placement: &Placement, ground: &Heights) -> Heights {
        let targets = self.targets(at, placement);
        let level = if placement.absolute { self.level } else { edge_level(&targets, ground) } + placement.lift;
        targets.into_iter().filter_map(|k| {
            let old = *ground.get(&k)?;
            let (rise, weight) = self.sample(placement.source(world(k) - at));
            let rise = rise * placement.stretch;
            let target = match placement.join {
                Combine::Add => old + rise + placement.lift,
                join => join.join(old, level + rise, placement.softness),
            };
            Some((k, old + (target - old) * weight))
        }).collect()
    }

    /// Ground left behind when the selection is moved away: level with its edge.
    pub fn cleared(selection: &HashSet<Key>, weights: &Heights, ground: &Heights) -> Heights {
        let level = edge_level(selection, ground);
        selection.iter().filter_map(|k| {
            let old = *ground.get(k)?;
            Some((*k, old + (level - old) * weights.get(k)?))
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(keys: Vec<Key>) -> HashSet<Key> { keys.into_iter().collect() }

    /// Flat ground at 10 m with a 20 m spike in the middle of the square.
    fn ground() -> Heights {
        let mut g: Heights = rectangle(Vec2::splat(-100.0), Vec2::splat(100.0)).into_iter()
            .map(|k| (k, 13.0)).collect();
        g.insert((0, 0), 30.0);
        g
    }

    #[test]
    fn shapes_select_the_points_inside() {
        assert_eq!(rectangle(Vec2::ZERO, Vec2::new(4.0, 2.0)).len(), 6);
        let triangle = [Vec2::ZERO, Vec2::new(20.0, 0.0), Vec2::new(0.0, 20.0)];
        let inside = set(lasso(&triangle));
        assert!(inside.contains(&(2, 2)) && !inside.contains(&(9, 9)));
        let square = set(rectangle(Vec2::splat(-20.0), Vec2::splat(20.0)));
        let w = weights(&square, 8.0);
        assert!(w[&(0, 0)] == 1.0 && w[&(10, 0)] < w[&(8, 0)] && w[&(8, 0)] < 1.0);
    }

    #[test]
    fn filters_and_generators_stay_inside_the_selection() {
        let ground = ground();
        let selection = set(rectangle(Vec2::splat(-40.0), Vec2::splat(40.0)));
        let w = weights(&selection, 4.0);
        for (op, name) in FILTERS.into_iter().chain(GENERATORS) {
            let out = apply(&OpSettings { op, ..Default::default() }, &w, &ground);
            assert_eq!(out.len(), selection.len(), "{name}");
            assert!(out.iter().all(|(k, h)| h.is_finite() && selection.contains(k)), "{name}");
            assert!(out.iter().any(|(k, h)| (h - ground[k]).abs() > 0.5), "{name} did nothing");
        }
        let smooth = apply(&OpSettings::default(), &w, &ground);
        assert!(smooth[&(0, 0)] < 20.0);
    }

    #[test]
    fn a_copy_keeps_its_shape_when_turned() {
        let ground = ground();
        let mut spike = ground.clone();
        spike.insert((5, 0), 25.0);
        let selection = set(rectangle(Vec2::splat(-20.0), Vec2::splat(20.0)));
        let w = weights(&selection, 0.0);
        let clip = Clip::copy(&selection, &w, &spike).unwrap();
        let turned = Placement { angle: 90.0, ..Default::default() };
        let out = clip.paste(Vec2::new(60.0, 60.0), &turned, &ground);
        assert!((out[&(30, 30)] - 30.0).abs() < 0.01);
        // 10 m along X now lies 10 m along Z.
        assert!((out[&(30, 35)] - 25.0).abs() < 0.01, "{}", out[&(30, 35)]);
        let cleared = Clip::cleared(&selection, &w, &spike);
        assert!((cleared[&(0, 0)] - 13.0).abs() < 0.01);
    }
}
