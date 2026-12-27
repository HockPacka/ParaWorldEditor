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

/// Height and slope of a piece of ground on the 2 m grid.
pub struct Relief { low: (i32, i32), wide: usize, high: usize, points: Vec<Option<(f32, f32)>> }

impl Relief {
    pub fn new(ground: &Heights, range: (Vec2, Vec2)) -> Self {
        let (low, top) = (key(range.0 - 2.0), key(range.1 + 2.0));
        let (wide, high) = ((top.0 - low.0 + 1) as usize, (top.1 - low.1 + 1) as usize);
        let points = (0..high as i32).flat_map(|z| (0..wide as i32).map(move |x| (low.0 + x, low.1 + z)))
            .map(|(x, z)| {
                let here = *ground.get(&(x, z))?;
                let near = |x, z| ground.get(&(x, z)).copied().unwrap_or(here);
                let rise = Vec2::new(near(x + 1, z) - near(x - 1, z), near(x, z + 1) - near(x, z - 1)) / 4.0;
                Some((here, rise.length().atan().to_degrees()))
            }).collect();
        Self { low, wide, high, points }
    }

    /// Height and slope in degrees, even between the points of the grid.
    pub fn at(&self, at: Vec2) -> Option<(f32, f32)> {
        let local = at / 2.0 - Vec2::new(self.low.0 as f32, self.low.1 as f32);
        if local.min_element() < 0.0 { return None; }
        let (x, z) = (local.x as usize, local.y as usize);
        let part = local.fract();
        let mut sum = (0.0, 0.0, 0.0);
        for (dx, dz, share) in [(0, 0, (1.0 - part.x) * (1.0 - part.y)), (1, 0, part.x * (1.0 - part.y)),
            (0, 1, (1.0 - part.x) * part.y), (1, 1, part.x * part.y)] {
            if x + dx >= self.wide || z + dz >= self.high { continue; }
            let Some((height, slope)) = self.points[(z + dz) * self.wide + x + dx] else { continue };
            sum = (sum.0 + height * share, sum.1 + slope * share, sum.2 + share);
        }
        (sum.2 > 1e-4).then(|| (sum.0 / sum.2, sum.1 / sum.2))
    }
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
    /// Round hills pressed against each other, with creases between them.
    Domes,
    /// Square blocks on broader ones.
    Blocks,
    /// Wedges that rise slowly and break off.
    Shards,
    /// Long winding ridges with level tops.
    Tables,
    /// Leaning hills of crescent steps.
    Crescents,
}

impl Op {
    /// In the order of the numbers saved in layer files.
    pub const ALL: [Op; 18] = [Op::Smooth, Op::Noise, Op::Raise, Op::Level, Op::Scale, Op::Terrace,
        Op::Erode, Op::Mountain, Op::Range, Op::Canyon, Op::Island, Op::Coast, Op::Water,
        Op::Domes, Op::Blocks, Op::Shards, Op::Tables, Op::Crescents];

    /// Adds a shape to the ground whatever its height, so it can be a layer.
    pub fn additive(self) -> bool {
        !matches!(self, Op::Smooth | Op::Level | Op::Scale | Op::Terrace | Op::Erode | Op::Water)
    }
}

pub const FILTERS: [(Op, &str); 8] = [(Op::Smooth, "Smooth"), (Op::Noise, "Noise"), (Op::Raise, "Raise"),
    (Op::Level, "Level"), (Op::Scale, "Exaggerate"), (Op::Terrace, "Terraces"), (Op::Erode, "Landslide"),
    (Op::Water, "Water erosion")];
pub const GENERATORS: [(Op, &str); 10] = [(Op::Mountain, "Mountain"), (Op::Range, "Hill range"),
    (Op::Canyon, "Canyon"), (Op::Island, "Island"), (Op::Coast, "Coast"),
    (Op::Domes, "Domes"), (Op::Blocks, "Blocks"), (Op::Shards, "Shards"), (Op::Tables, "Table ridges"), (Op::Crescents, "Crescent hills")];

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
            Op::Domes | Op::Blocks | Op::Shards | Op::Tables | Op::Crescents => {
                // Lower towards the edge of the selection.
                let share = |p: Vec2| soft((1.15 - (turn.rotate(p - centre) / half).length()) / 0.45);
                old + settings.height * massif(settings, at + 5.0 * Vec2::new(noise(at, settings.size * 0.6, NoiseKind::Fbm),
                    noise(at + 531.0, settings.size * 0.6, NoiseKind::Fbm)), centre, &share)
            }
        };
        (k, old + (new - old) * weight)
    }).collect()
}

fn soft(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

/// Height, 0 to 1, of a mountain built of a few large pieces about `size` metres wide.
/// `share` says how high a piece may be at its place.
fn massif(settings: &OpSettings, at: Vec2, centre: Vec2, share: &dyn Fn(Vec2) -> f32) -> f32 {
    let size = settings.size.max(12.0);
    let lean = settings.angle.to_radians();
    if settings.op == Op::Tables {
        let local = Vec2::from_angle(-lean).rotate(at - centre) + settings.seed as f32 * 613.0;
        let bend = size * 0.45 * terrain_tools::noise(local, size * 3.0, NoiseKind::Fbm);
        let across = (((local.y + bend) / size).rem_euclid(1.0) - 0.5).abs() * 2.0;
        let wide = 0.55 + 0.75 * terrain_tools::noise(Vec2::new(local.x * 0.5, ((local.y + bend) / size).floor() * size * 7.0), size * 1.6, NoiseKind::Fbm);
        let inside = (wide - across) * size * 0.5;
        return (0.85 * soft(inside / (size * 0.11).max(5.0)) + 0.15 * soft(inside / (size * 0.4))) * share(at);
    }
    let cell = (at / size).floor();
    let mut out = 0.0f32;
    for (dx, dz) in (-1..=1).flat_map(|z| (-1..=1).map(move |x| (x, z))) {
        let (x, z) = (cell.x as i32 + dx, cell.y as i32 + dz);
        let mut dice = crate::strew::Dice::new((x as u32 as u64) << 32 ^ z as u32 as u64 ^ u64::from(settings.seed).wrapping_mul(0x51_7CC1_B727_2205));
        dice.roll();
        let middle = Vec2::new(x as f32 + 0.2 + 0.6 * dice.roll(), z as f32 + 0.2 + 0.6 * dice.roll()) * size;
        let (big, turn, own) = (dice.roll(), dice.roll() - 0.5, dice.roll());
        // Some places stay empty, so there is a way through.
        if own < 0.12 { continue; }
        let high = (0.5 + 0.5 * big) * share(middle);
        let off = at - middle;
        out = out.max(high * match settings.op {
            Op::Domes => {
                let d = off.length() / (size * (0.62 + 0.28 * big));
                (1.0 - d * d).max(0.0).powf(0.6)
            }
            Op::Blocks => {
                let p = Vec2::from_angle(-lean - turn * 0.5).rotate(off).abs();
                let half = size * Vec2::new(0.30 + 0.14 * own, 0.28 + 0.12 * big);
                let steep = (size * 0.06).max(4.0);
                let edge = |grow: f32| soft((half * grow - p).min_element() / steep);
                0.55 * edge(1.3) + 0.45 * edge(0.85)
            }
            Op::Shards => {
                let p = Vec2::from_angle(-lean - turn * 0.7).rotate(off) / (size * Vec2::new(0.85, 0.34 + 0.16 * own));
                let rise = ((p.x + 1.0) / 1.65).min((1.0 - p.x) / 0.35).clamp(0.0, 1.0);
                rise * ((1.0 - p.y.abs()) * 1.9).clamp(0.0, 1.0)
            }
            _ => {
                let radius = size * (0.60 + 0.28 * big);
                (0..4).map(|k| {
                    let r = radius * (1.0 - k as f32 / 4.35);
                    let d = r - off.distance(Vec2::from_angle(lean + turn * 1.6 + 0.13 * k as f32) * (radius - r) * 0.8);
                    (0.8 * soft((d + 1.0) / 8.5) + 0.2 * soft(d / r)) / 4.0
                }).sum()
            }
        });
    }
    out
}

/// A copied piece of ground, relative to its middle.
#[derive(Clone, Default)]
pub struct Clip {
    /// Height over the level of the edge, and the weight of the point.
    pub points: HashMap<Key, (f32, f32)>,
    pub centre: Vec2,
    /// Height of the edge where it was copied.
    pub level: f32,
    /// How far it blends in from its edge, and the share that gives each point.
    edge: (f32, Heights),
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
    /// Times its size, its objects included.
    pub size: f32,
    /// Metres over which its edge blends into the ground there.
    pub seam: f32,
    /// Times its size along its own two sides: longer or narrower.
    pub shape: Vec2,
    /// How much of it comes through, 0 to 1.
    pub strength: f32,
    /// Metres it rises per metre along X and Z of the map.
    pub tilt: Vec2,
    /// Raise and carve: its look and objects come only where its ground wins.
    pub visible: bool,
    /// How ragged the edge of its textures and colours is, 0 to 1.
    pub ragged: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self { angle: 0.0, mirror_x: false, mirror_z: false, lift: 0.0, join: Combine::Replace, softness: 6.0,
            absolute: false, stretch: 1.0, size: 1.0, seam: 0.0, shape: Vec2::ONE, strength: 1.0, tilt: Vec2::ZERO,
            visible: false, ragged: 0.0 }
    }
}

impl Placement {
    fn mirror(&self) -> Vec2 {
        Vec2::new(if self.mirror_x { -1.0 } else { 1.0 }, if self.mirror_z { -1.0 } else { 1.0 })
    }
    /// Where an offset from the middle of the copy lands.
    pub fn place(&self, offset: Vec2) -> Vec2 {
        Vec2::from_angle(self.angle.to_radians()).rotate(offset * self.mirror() * self.size * self.shape)
    }
    /// The offset in the copy that lands at `offset`.
    pub fn source(&self, offset: Vec2) -> Vec2 {
        Vec2::from_angle(-self.angle.to_radians()).rotate(offset) * self.mirror() / (self.size * self.shape)
    }
    /// Quarter turns lay every sample of the copy exactly on one of the map.
    pub fn is_square(&self) -> bool { self.size == 1.0 && self.shape == Vec2::ONE && (self.angle / 90.0 - (self.angle / 90.0).round()).abs() < 1e-4 }
    /// What a height of the copy is multiplied by.
    pub fn rise(&self) -> f32 { self.stretch * self.size }
    /// The share of its look at a place with this weight: a ragged edge, and only as strong as it was asked for.
    pub fn look(&self, world: Vec2, weight: f32) -> f32 {
        if self.ragged <= 0.0 { return weight * self.strength; }
        let rough = terrain_tools::noise(world, 11.0, NoiseKind::Fbm) * 1.6 * weight * (1.0 - weight);
        ((weight - 0.5 + rough * self.ragged) * (1.0 + 2.0 * self.ragged) + 0.5).clamp(0.0, 1.0) * self.strength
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
        Some(Self { points, centre, level, edge: Default::default() })
    }

    /// Blend in over this many metres of its own size, on top of the weights it has.
    pub fn set_edge(&mut self, metres: f32) {
        if self.edge.0 == metres { return; }
        let keys: HashSet<Key> = self.points.keys().copied().collect();
        self.edge = (metres, if metres > 0.0 { weights(&keys, metres) } else { Heights::new() });
    }

    /// How much a point counts against the ground there.
    pub fn weight(&self, key: &Key) -> Option<f32> {
        Some(self.points.get(key)?.1 * self.edge.1.get(key).copied().unwrap_or(1.0))
    }

    /// The target points of the copy placed around `at`.
    pub fn targets(&self, at: Vec2, placement: &Placement) -> HashSet<Key> {
        let reach = self.points.keys().map(|&k| world(k).length()).fold(0.0, f32::max) * placement.size * placement.shape.max_element() + 2.0;
        rectangle(at - Vec2::splat(reach), at + Vec2::splat(reach)).into_iter()
            .filter(|&k| self.points.contains_key(&key(placement.source(world(k) - at)))).collect()
    }

    /// Height over the edge level and weight at an offset in the copy,
    /// interpolated between its points.
    pub fn sample(&self, offset: Vec2) -> (f32, f32) {
        let cell = (offset / 2.0).floor();
        let part = offset / 2.0 - cell;
        let point = |k: Key| Some((self.points.get(&k)?.0, self.weight(&k)?));
        let near = point(key(offset)).unwrap_or((0.0, 0.0));
        let mut out = (0.0, 0.0);
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let share = (if dx == 1 { part.x } else { 1.0 - part.x })
                * (if dz == 1 { part.y } else { 1.0 - part.y });
            let p = point((cell.x as i32 + dx, cell.y as i32 + dz)).unwrap_or(near);
            out = (out.0 + p.0 * share, out.1 + p.1 * share);
        }
        out
    }

    /// The height that the edge of the copy gets around `at`.
    pub fn level_at(&self, targets: &HashSet<Key>, placement: &Placement, ground: &Heights) -> f32 {
        (if placement.absolute { self.level } else { edge_level(targets, ground) }) + placement.lift
    }

    /// New heights for the copy placed around `at`.
    pub fn paste(&self, at: Vec2, placement: &Placement, ground: &Heights) -> Heights {
        let targets = self.targets(at, placement);
        let level = self.level_at(&targets, placement, ground);
        targets.into_iter().filter_map(|k| {
            let old = *ground.get(&k)?;
            let (rise, weight) = self.sample(placement.source(world(k) - at));
            let weight = weight * placement.strength;
            let rise = rise * placement.rise() + placement.tilt.dot(world(k) - at);
            let target = match placement.join {
                Combine::Add => old + rise + placement.lift,
                join => join.join(old, level + rise, placement.softness),
            };
            let new = old + (target - old) * weight;
            // Laid where it came from, the ground stays exactly as it is.
            Some((k, if (new - old).abs() < 0.004 { old } else { new }))
        }).collect()
    }

    /// How much of the copy shows at each point when it only raises or only carves; `None` when all of it does.
    pub fn shown(&self, at: Vec2, targets: &HashSet<Key>, level: f32, placement: &Placement, ground: &Heights) -> Option<Heights> {
        let up = f32::from(placement.join.direction());
        if !placement.visible || up == 0.0 { return None; }
        Some(targets.iter().filter_map(|&k| {
            let rise = self.sample(placement.source(world(k) - at)).0 * placement.rise() + placement.tilt.dot(world(k) - at);
            Some((k, soft((level + rise - ground.get(&k)?) * up / 1.5)))
        }).collect())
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
    fn a_piece_can_be_longer_weaker_tilted_and_hidden() {
        let hill: Heights = rectangle(Vec2::splat(-40.0), Vec2::splat(40.0)).into_iter().map(|k| (k, (40.0 - world(k).length()).max(0.0))).collect();
        let points = set(hill.keys().copied().collect());
        let clip = Clip::copy(&points, &weights(&points, 0.0), &hill).unwrap();
        let flat: Heights = rectangle(Vec2::splat(-200.0), Vec2::splat(200.0)).into_iter().map(|k| (k, 5.0)).collect();
        let long = clip.paste(Vec2::ZERO, &Placement { shape: Vec2::new(2.0, 1.0), ..Default::default() }, &flat);
        assert!((long[&(20, 0)] - 25.0).abs() < 0.1 && (long[&(0, 10)] - 25.0).abs() < 0.1 && !long.contains_key(&(0, 30)));
        let weak = clip.paste(Vec2::ZERO, &Placement { strength: 0.5, ..Default::default() }, &flat);
        assert!((weak[&(0, 0)] - 25.0).abs() < 0.1);
        let lean = clip.paste(Vec2::ZERO, &Placement { tilt: Vec2::new(0.5, 0.0), ..Default::default() }, &flat);
        assert!((lean[&(10, 0)] - 35.0).abs() < 0.1 && (lean[&(-10, 0)] - 15.0).abs() < 0.1);
        // Sunk by 20 m only its top shows.
        let sunk = Placement { join: Combine::Raise, visible: true, lift: -20.0, ..Default::default() };
        let targets = clip.targets(Vec2::ZERO, &sunk);
        let shown = clip.shown(Vec2::ZERO, &targets, clip.level_at(&targets, &sunk, &flat), &sunk, &flat).unwrap();
        assert_eq!((shown[&(0, 0)], shown[&(8, 0)], shown[&(12, 0)]), (1.0, 1.0, 0.0));
        assert!(clip.shown(Vec2::ZERO, &targets, 0.0, &Placement { visible: true, ..Default::default() }, &flat).is_none());
    }

    #[test]
    fn mountains_of_pieces_have_no_seams() {
        let flat: Heights = rectangle(Vec2::splat(-300.0), Vec2::splat(300.0)).into_iter().map(|k| (k, 0.0)).collect();
        let w: Heights = flat.keys().map(|&k| (k, 1.0)).collect();
        for op in [Op::Domes, Op::Blocks, Op::Shards, Op::Tables, Op::Crescents] {
            let out = apply(&OpSettings { op, height: 40.0, size: 120.0, ..Default::default() }, &w, &flat);
            let high = out.values().copied().fold(0.0, f32::max);
            assert!((18.0..=41.0).contains(&high) && out.values().all(|h| *h >= -0.01), "{op:?} {high}");
            // Steep, but nowhere a jump: at most a wall of 60 m on 4 m, less the round start.
            let jump = out.iter().filter_map(|(&(x, z), h)| Some((out.get(&(x + 1, z))? - h).abs())).fold(0.0, f32::max);
            assert!(jump < 16.0, "{op:?} {jump}");
            let other = apply(&OpSettings { op, height: 40.0, size: 120.0, seed: 2, ..Default::default() }, &w, &flat);
            assert!(out.iter().any(|(k, h)| (other[k] - h).abs() > 5.0), "{op:?}");
        }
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
        // Twice the size: 20 m along Z and twice the height.
        let big = Placement { size: 2.0, ..turned };
        let out = clip.paste(Vec2::new(60.0, 60.0), &big, &ground);
        assert!((out[&(30, 40)] - 37.0).abs() < 0.01, "{}", out[&(30, 40)]);
        // A seam meets the ground at the edge and leaves the middle alone.
        let mut raised = Clip { points: clip.points.keys().map(|&k| (k, (10.0, 1.0))).collect(), ..clip.clone() };
        raised.set_edge(8.0);
        let out = raised.paste(Vec2::new(60.0, 60.0), &Placement::default(), &ground);
        assert!(out[&(20, 30)] < 16.0 && out[&(30, 30)] == 23.0 && out[&(22, 30)] > out[&(20, 30)]);
        let cleared = Clip::cleared(&selection, &w, &spike);
        assert!((cleared[&(0, 0)] - 13.0).abs() < 0.01);
    }
}
