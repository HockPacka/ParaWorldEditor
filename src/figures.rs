//! Drawn ground: figures laid into the land, borders that wander between two grounds,
//! and mountains dressed in one rock. A figure is a small step in the heights with a
//! texture edge on it, a dark line at its foot and a light lip above, so it reads as
//! part of the land and not as a pattern on it.
use std::collections::{HashMap, HashSet};
use std::f32::consts::TAU;

use bevy::prelude::*;

use crate::area_ops::{self, Heights, Key, Relief};
use crate::streaming::WorldStreaming;
use crate::strew::Dice;
use crate::room::Room;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::terrain_tools::{NoiseKind, noise};

const TEXEL: f32 = 0.5;
const MOST: usize = 4000;
/// Side of the squares figures are looked up in.
const SQUARE: f32 = 64.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind { Moons, Leaf, Mounds, Terraces, Ribbons, Slabs, Runners }

impl Kind {
    pub const ALL: [(Kind, &'static str, &'static str); 7] = [
        (Kind::Moons, "moons", "Nested crescents that touch on one side"), (Kind::Leaf, "leaf", "A leaf with veins of soil"),
        (Kind::Mounds, "mounds", "An arc of small mounds"), (Kind::Terraces, "terraces", "Nested steps with soil at their feet"),
        (Kind::Ribbons, "ribbons", "Long bands beside each other"), (Kind::Slabs, "slabs", "Slanting slabs of turf with seams"),
        (Kind::Runners, "runners", "A fan of runners, all one way")];

    pub fn named(name: &str) -> Option<Kind> { Self::ALL.iter().find(|k| k.1 == name).map(|k| k.0) }
}

/// What lies on a figure; everything else stays the ground that is there.
pub const ROLES: [&str; 3] = ["second", "soil", "accent"];
const SECOND: usize = 0;
const SOIL: usize = 1;
const ACCENT: usize = 2;

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub kinds: Vec<Kind>,
    /// Smallest and largest radius in metres.
    pub size: (f32, f32),
    /// Share of the ground under figures.
    pub cover: f32,
    /// How clearly the wandering border to the second ground is drawn, 0 for none.
    pub border: f32,
    /// Times the height of the steps.
    pub step: f32,
    /// Strength of the painted lines at the steps.
    pub lines: f32,
    /// Steeper ground stays as it is, in degrees.
    pub steepest: f32,
    pub feather: f32,
    pub textures: [Option<u32>; 3],
    pub seed: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { kinds: vec![Kind::Moons, Kind::Leaf], size: (14.0, 40.0), cover: 0.12, border: 0.6, step: 1.0, lines: 0.6, steepest: 24.0,
            feather: 16.0, textures: [None; 3], seed: 1 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Spot { pub kind: Kind, pub at: Vec2, pub radius: f32, turn: f32, seed: u32 }

/// What a place looks like: metres of lift, share of each role, and the painted lines.
#[derive(Clone, Copy, Default, Debug)]
pub struct Look { pub lift: f32, pub shares: [f32; 3], pub dark: f32, pub light: f32 }

impl Look {
    fn lay(&mut self, role: Option<usize>, amount: f32) {
        for share in &mut self.shares { *share *= 1.0 - amount; }
        if let Some(role) = role { self.shares[role] += amount; }
    }

    /// The lines of a step, by metres above its edge.
    fn line(&mut self, d: f32, strength: f32) {
        self.dark = self.dark.max(strength * (-((d + 1.0) / 0.9).powi(2)).exp());
        self.light = self.light.max(strength * (-((d - 1.1) / 0.8).powi(2)).exp());
    }
}

fn soft(a: f32, b: f32, v: f32) -> f32 { let t = ((v - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

/// Colour of one figure at `p`, metres from its middle. `fray` tears the edges of its textures.
fn figure(spot: &Spot, p: Vec2, fray: f32, out: &mut Look) {
    let r = spot.radius;
    let mut dice = Dice::new(u64::from(spot.seed));
    let e: [f32; 12] = std::array::from_fn(|_| dice.roll());
    let ink = |d: f32| soft(-0.55, 0.55, d + fray);
    let (u, mut v) = (p.x, p.y);
    let a = v.atan2(u);
    match spot.kind {
        Kind::Moons => {
            let q = TAU * e[0];
            for (k, part) in [1.0, 0.74, 0.50, 0.27].into_iter().take(if r > 26.0 { 4 } else { 3 }).enumerate() {
                let off = Vec2::from_angle(q + 0.16 * k as f32) * r * (1.0 - part) * 0.86;
                let d = r * part * (1.0 + 0.05 * (2.0 * a + TAU * e[1 + k]).sin()) - p.distance(off);
                let up = k % 2 == 0;
                out.lift += if up { 1.05 } else { -0.75 } * soft(-1.3, 1.3, d);
                out.lay([Some(SECOND), Some(SOIL), Some(ACCENT), None][k], ink(d));
                out.line(if up { d } else { -d }, 1.0);
            }
        }
        Kind::Leaf => {
            let t = (u / r).clamp(-1.0, 1.0);
            v -= r * 0.16 * (2.2 * t + TAU * e[0]).sin();
            let half = r * 0.46 * (1.0 - t * t).max(0.0).sqrt() * (1.0 - 0.42 * t);
            let d = if u.abs() < r { half - v.abs() } else { -v.abs() - 2.0 * (u.abs() - r) };
            let rib = r * 0.030 * (1.35 - t) + 0.35 - v.abs();
            let count = (4.0 + (3.0 * e[1]).floor()) * 1.6;
            let along = ((u - 0.75 * v.abs()) / (2.0 * r) * count + e[2]).rem_euclid(1.0) - 0.5;
            let vein = (0.025 * r + 0.25 - along.abs() * 2.0 * r / count).min(d - r * 0.07);
            let cut = rib.min(d + 3.0).max(vein);
            out.lift += 1.25 * soft(-1.2, 1.6, d) - 0.6 * soft(-1.0, 0.9, cut);
            out.lay(Some(SECOND), ink(d));
            out.lay(Some(SOIL), ink(cut));
            out.line(d, 1.0);
            if d > 0.0 { out.line(-cut, 0.7); }
        }
        Kind::Mounds => {
            let count = 13 + (9.0 * e[0]) as usize;
            let arc = 0.45 + 0.4 * e[1];
            let (mut d, mut up) = (-99.0f32, 0.0f32);
            for k in 0..count {
                let q = TAU * arc * (k as f32 + dice.roll() - 0.5) / count as f32;
                let (far, big) = (r * (0.74 + (dice.roll() + dice.roll() - 1.0) * 0.28), r * 0.24 * dice.roll().powf(1.3) + 1.2);
                let one = big - p.distance(Vec2::from_angle(q) * far);
                d = d.max(one);
                up = up.max(big * 0.16 * soft(-1.0, big * 0.8, one));
            }
            out.lift += up;
            out.lay(Some(SECOND), ink(r * 0.56 - Vec2::new(u * 0.8 + r * 0.1, v).length() + 0.10 * r * (3.0 * a + TAU * e[2]).sin()));
            out.lay(Some(ACCENT), ink(d));
            out.line(d, 1.0);
        }
        Kind::Terraces => {
            let wide = r * (1.0 + 0.20 * (2.0 * a + TAU * e[0]).sin() + 0.13 * (3.0 * a + TAU * e[1]).sin() + 0.07 * (5.0 * a + TAU * e[2]).sin()) / 1.2;
            for (k, part) in [1.0, 0.70, 0.42].into_iter().enumerate() {
                let d = wide * part - p.distance(Vec2::from_angle(TAU * e[3]) * r * 0.13 * k as f32);
                out.lift += [1.15, 0.95, 0.8][k] * soft(-1.4, 1.2, d);
                out.lay(Some(SOIL), ink(d + 1.9 + 1.3 * (2.0 * a + TAU * e[4 + k]).sin()));
                out.lay([Some(SECOND), None, Some(ACCENT)][k], ink(d));
                out.line(d, 1.0);
            }
        }
        Kind::Ribbons => {
            let bend = r * (0.20 * (u / r * 2.3 + TAU * e[0]).sin() + 0.10 * (u / r * 4.9 + TAU * e[1]).sin());
            let (mut d, mut cut) = (-99.0f32, -99.0f32);
            for k in 0..4 {
                let n = k as f32;
                let (off, long) = (r * (-0.55 + 0.36 * n + 0.10 * (e[2 + k] - 0.5)), r * (0.65 + 0.3 * e[6 + k % 3]));
                let t = (1.0 - (u / long).powi(2)).max(0.0);
                let one = r * (0.075 + 0.055 * e[8 + k % 3]) * t.powf(0.7) * (1.0 + 0.4 * (u / r * 5.0 + 9.0 * e[k]).sin())
                    - (v - off - bend * (1.0 + 0.12 * n)).abs() - if t <= 0.0 { 3.0 } else { 0.0 };
                if k % 2 == 1 { cut = cut.max(one); } else { d = d.max(one); }
            }
            out.lift += 0.9 * soft(-1.2, 1.6, d) - 0.55 * soft(-1.0, 1.4, cut);
            out.lay(Some(SECOND), ink(d));
            out.lay(Some(SOIL), ink(cut));
            out.line(d, 1.0);
            out.line(-cut, 0.8);
        }
        Kind::Slabs => {
            let (mut lift, mut d) = (0.0f32, -99.0f32);
            for k in 0..5 {
                let middle = Vec2::new(r * (dice.roll() - 0.5) * 0.7, r * (-0.62 + 0.31 * k as f32));
                let (long, wide) = (r * (0.38 + 0.22 * dice.roll()), r * (0.13 + 0.06 * dice.roll()));
                let q = Vec2::from_angle(-(dice.roll() - 0.5) * 0.5).rotate(p - middle);
                let one = (long - q.x - 0.5 * q.y).min(long + q.x * 0.9 + 0.7 * q.y).min(wide * (1.15 - 0.4 * (q.x / long).clamp(-1.0, 1.0)) - q.y.abs())
                    .min(r * 1.05 - p.length());
                lift = lift.max(soft(-0.5, 1.4, one) * 1.7 * (0.25 + 0.75 * (q.y / wide * 0.5 + 0.5)).clamp(0.0, 1.0));
                d = d.max(one);
            }
            out.lift += lift;
            out.lay(Some(SOIL), ink(d + 1.7));
            out.lay(Some(SECOND), ink(d));
            out.line(d, 1.0);
        }
        Kind::Runners => {
            let start = Vec2::new(u + r * 0.75, v);
            let mut d = r * 0.075 - start.length();
            for k in 0..7 {
                let q = Vec2::from_angle(-(0.62 * (k as f32 - 3.0) / 3.0 + (dice.roll() - 0.5) * 0.25)).rotate(start);
                let long = 1.65 * r * (0.5 + 0.5 * dice.roll());
                let (one, two) = (TAU * dice.roll(), TAU * dice.roll());
                let s = q.y - r * 0.10 * ((q.x / r * 4.2 + one).sin() + 0.5 * (q.x / r * 9.0 + two).sin()) * soft(0.0, r * 0.4, q.x);
                if q.x > 0.0 && q.x < long { d = d.max(r * 0.045 * (1.0 - q.x / long).powf(0.7) + 0.35 - s.abs()); }
                // One fork.
                let (from, lean) = ((0.35 + 0.25 * dice.roll()) * long, (0.5 + 0.4 * dice.roll()) * if dice.roll() < 0.5 { -1.0 } else { 1.0 });
                let t = (q.x - from) / (long * 0.5);
                if (0.0..1.0).contains(&t) { d = d.max(r * 0.035 * (1.0 - t) + 0.3 - (s - lean * (q.x - from)).abs() * 0.8); }
            }
            d = d.min(r * 1.15 - p.length());
            out.lift -= 0.5 * soft(-1.5, 0.8, d);
            out.lay(Some(SECOND), ink(d + 1.6));
            out.lay(Some(SOIL), ink(d));
            out.line(-d, 0.8);
        }
    }
}

/// Figures chosen for a piece of ground.
pub struct Plan {
    settings: Settings,
    pub spots: Vec<Spot>,
    squares: HashMap<(i32, i32), Vec<usize>>,
    weights: Heights,
    even: Relief,
    level: Relief,
    range: (Vec2, Vec2),
}

impl Plan {
    /// `points` may change; where `free` says no, everything fades out before it.
    pub fn new(settings: Settings, points: &HashSet<Key>, ground: &Heights, free: &dyn Fn(Vec2) -> bool) -> Option<Self> {
        let points: HashSet<Key> = points.iter().copied().filter(|k| ground.contains_key(k) && free(area_ops::world(*k))).collect();
        let (low, high) = area_ops::bounds(&points)?;
        let range = (area_ops::world(low), area_ops::world(high));
        let level = Relief::new(ground, range);
        let weights = area_ops::weights(&points, settings.feather);
        let even = Relief::new(&weights, range);
        let mut plan = Self { settings, spots: Vec::new(), squares: HashMap::new(), weights, even, level, range };
        plan.choose(points.len() as f32 * 4.0);
        for (n, spot) in plan.spots.iter().enumerate() {
            let reach = Vec2::splat(spot.radius * 1.25 + 4.0);
            let (a, b) = (((spot.at - reach) / SQUARE).floor(), ((spot.at + reach) / SQUARE).floor());
            for z in a.y as i32..=b.y as i32 { for x in a.x as i32..=b.x as i32 { plan.squares.entry((x, z)).or_default().push(n); } }
        }
        Some(plan)
    }

    fn fits(&self, at: Vec2, radius: f32) -> bool {
        std::iter::once(at).chain((0..8).flat_map(|n| [0.6, 1.05].map(|far| at + Vec2::from_angle(TAU * n as f32 / 8.0) * radius * far)))
            .all(|p| self.even.at(p).is_some_and(|w| w.0 > 0.6) && self.level.at(p).is_some_and(|l| l.1 < self.settings.steepest))
    }

    fn choose(&mut self, square_metres: f32) {
        let s = &self.settings;
        if s.kinds.is_empty() || s.cover <= 0.0 { return; }
        let mut dice = Dice::new(u64::from(s.seed).wrapping_mul(7919) + 17);
        let shift = Vec2::new(s.seed as f32 * 211.0, s.seed as f32 * -97.0);
        let (mut covered, wide) = (0.0, self.range.1 - self.range.0);
        let tries = (square_metres / 40.0).clamp(200.0, 60_000.0) as usize;
        let mut spots: Vec<Spot> = Vec::new();
        for _ in 0..tries {
            if covered >= s.cover * square_metres || spots.len() >= MOST { break; }
            let at = self.range.0 + wide * Vec2::new(dice.roll(), dice.roll());
            // More small ones than large ones.
            let radius = s.size.0 + (s.size.1 - s.size.0) * dice.roll().powi(2);
            let (kind, turn, seed) = ((dice.roll() * s.kinds.len() as f32) as usize, TAU * dice.roll(), (dice.roll() * 1e6) as u32);
            // In groups, with open ground between them.
            if s.cover < 0.3 && noise(at + shift, (s.size.1 * 4.0).max(60.0), NoiseKind::Fbm) < -0.05 { continue; }
            if spots.iter().any(|o| o.at.distance(at) < (o.radius + radius) * 1.02 + 6.0) || !self.fits(at, radius) { continue; }
            covered += std::f32::consts::PI * radius * radius;
            spots.push(Spot { kind: s.kinds[kind.min(s.kinds.len() - 1)], at, radius, turn, seed });
        }
        self.spots = spots;
    }

    /// What a place looks like, or None where nothing changes.
    pub fn at(&self, at: Vec2) -> Option<Look> {
        let share = self.even.at(at)?.0;
        if share <= 0.001 { return None; }
        let s = &self.settings;
        let mut out = Look::default();
        let fray = 0.45 * noise(at, 4.0, NoiseKind::Fbm);
        if s.border > 0.0 {
            // Two grounds that meet in long bends: here they run into each other, there on a step with soil at its foot.
            let from = at + Vec2::new(s.seed as f32 * 173.0, s.seed as f32 * 59.0);
            let bent = from + 30.0 * Vec2::new(noise(from, 72.0, NoiseKind::Fbm), noise(from + 977.0, 72.0, NoiseKind::Fbm));
            let field = noise(bent + 4111.0, 190.0, NoiseKind::Fbm);
            let flat = 1.0 - soft(s.steepest * 0.6, s.steepest, self.level.at(at)?.1);
            let drawn = (s.border * 1.4 + noise(from + 6044.0, 130.0, NoiseKind::Fbm) * 0.9 * (1.0 - s.border)).clamp(0.0, 1.0) * flat;
            for (role, edge) in [(SECOND, (field - 0.05) * 110.0), (ACCENT, (field - 0.30) * 110.0)] {
                if role == SECOND {
                    let foot = soft(-3.4, -2.2, edge + 4.0 * fray) * drawn * soft(-0.2, 0.2, noise(from + 1500.0, 60.0, NoiseKind::Fbm));
                    out.lay(Some(SOIL), foot);
                }
                out.lay(Some(role), soft(-1.0, 1.0, (edge + fray) / (10.0 - 9.4 * drawn)));
                out.lift += [1.1, 0.0, 0.9][role] * soft(-1.4, 1.4, edge) * drawn;
                out.line(edge, 0.8 * drawn);
            }
        }
        let square = (at / SQUARE).floor();
        for &n in self.squares.get(&(square.x as i32, square.y as i32)).into_iter().flatten() {
            let spot = &self.spots[n];
            let off = at - spot.at;
            if off.length() > spot.radius * 1.25 + 4.0 { continue; }
            // No hand is steady.
            let shaken = off + 2.2 * Vec2::new(noise(at, 17.0, NoiseKind::Fbm), noise(at + 311.0, 17.0, NoiseKind::Fbm));
            figure(spot, Vec2::from_angle(-spot.turn).rotate(shaken), fray, &mut out);
        }
        let press = s.lines * (0.75 + 0.5 * noise(at + 91.0, 9.0, NoiseKind::Fbm)).clamp(0.0, 1.0) * share;
        out.lift *= s.step * share;
        for share_of in &mut out.shares { *share_of *= share; }
        (out.dark, out.light) = (out.dark * press, out.light * press);
        Some(out)
    }

    /// Change the ground: heights, textures and the painted lines. The caller ends the stroke.
    pub fn carry_out(&self, ground: &Heights, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> bool {
        let mut any = false;
        if self.settings.step > 0.0 {
            let new: Heights = self.weights.keys().filter_map(|&k| {
                let lift = self.at(area_ops::world(k))?.lift;
                (lift.abs() > 0.005).then(|| Some((k, ground.get(&k)? + lift)))?
            }).collect();
            any |= crate::area_tool::write_heights(&new, edit, paint, streaming);
        }
        let textures = self.settings.textures;
        any | paint_look(self.range, &|at| self.at(at).map(|l| Skin {
            textures: std::array::from_fn(|i| (textures[i].unwrap_or(0), if textures[i].is_some() { l.shares[i] } else { 0.0 })), dark: l.dark * 0.6, light: l.light * 0.35,
        }), edit, paint, streaming)
    }
}

/// What is laid on a place: textures with their share, and how much darker or lighter it gets.
#[derive(Clone, Copy)]
struct Skin { textures: [(u32, f32); 3], dark: f32, light: f32 }

fn paint_look(range: (Vec2, Vec2), look: &(dyn Fn(Vec2) -> Option<Skin> + Sync), edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming) -> bool {
    let mut any = false;
    let mix = |skin: Skin| {
        let sum: f32 = skin.textures.iter().map(|t| t.1).sum();
        if sum < 0.01 { return None; }
        let [a, b, c] = skin.textures.map(|t| (t.0, t.1 / sum));
        Some(([a, b, c, (0, 0.0)], sum.min(1.0)))
    };
    // What finds no room in a full cell fades out before it instead of ending in a straight line.
    let room = Room::plan(range, edit, paint, streaming, &|at| mix(look(at)?), &|_, old, new| old + new * 4.0);
    streaming.for_tiles(range, edit, paint, &mut |edit, paint| {
        let corner = edit.origin - 256.0;
        let (from, to) = (((range.0 - corner) / TEXEL).floor().max(Vec2::ZERO), ((range.1 - corner) / TEXEL).ceil().min(Vec2::splat(1024.0)));
        if from.cmpge(to).any() { return (false, false); }
        let (left, top, wide, tall) = (from.x as usize, from.y as usize, (to.x - from.x) as usize, (to.y - from.y) as usize);
        let mut found: Vec<Option<Skin>> = vec![None; wide * tall];
        let rows = tall.div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()));
        std::thread::scope(|scope| for (part, chunk) in found.chunks_mut(rows * wide).enumerate() {
            scope.spawn(move || for (i, out) in chunk.iter_mut().enumerate() {
                *out = look(corner + (Vec2::new((left + i % wide) as f32, (top + part * rows + i / wide) as f32) + 0.5) * TEXEL);
            });
        });
        let get = |at: Vec2| {
            let p = (at - corner) / TEXEL;
            let (x, z) = ((p.x as usize).checked_sub(left)?, (p.y as usize).checked_sub(top)?);
            if x >= wide || z >= tall { return None; }
            found[z * wide + x]
        };
        let mut changed = paint.write_texels(range, &|at| Some(room.fit(at, mix(get(at)?)?)));
        if paint.colors_ready() {
            changed |= paint.color_where(range, &|at, now| {
                let Some(skin) = get(at).filter(|s| s.dark.max(s.light) > 0.01) else { return (now, 0.0) };
                (now.map(|c| { let c = f32::from(c) * (1.0 - skin.dark); (c + (255.0 - c) * skin.light).round() as u8 }), 1.0)
            });
        }
        paint.end();
        any |= changed;
        (false, changed)
    });
    any
}

/// One rock for a mountain: rock where it is steep, soil in its folds and at its foot, and
/// what grew there stays on ledges and tops.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Dress {
    pub rock: Option<u32>,
    pub fold: Option<u32>,
    pub foot: Option<u32>,
    /// Degrees from which the rock shows.
    pub from: f32,
    /// How ragged its edge is.
    pub ragged: f32,
    /// Light crests and dark folds.
    pub shade: f32,
    /// Metres of the folds.
    pub size: f32,
    pub feather: f32,
}

impl Default for Dress {
    fn default() -> Self { Self { rock: None, fold: None, foot: None, from: 34.0, ragged: 0.5, shade: 0.5, size: 14.0, feather: 8.0 } }
}

impl Dress {
    /// Metres of ground read around what is painted.
    pub fn margin(&self) -> f32 { self.size * 3.0 + 6.0 }

    /// The caller ends the stroke. `ground` reaches `margin` beyond the points.
    pub fn carry_out(&self, points: &HashSet<Key>, ground: &Heights, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> bool {
        let Some((low, high)) = area_ops::bounds(points) else { return false };
        let range = (area_ops::world(low), area_ops::world(high));
        let even = Relief::new(&area_ops::weights(points, self.feather), range);
        // Small bumps do not break the rock into patches.
        let calm = calmed(ground, 2);
        let relief = Relief::new(&calm, range);
        let steps = (self.size / 4.0).round().max(1.0) as i32;
        let all: HashSet<Key> = area_ops::rectangle(range.0 - 2.0, range.1 + 2.0).into_iter().collect();
        let bend: Heights = all.iter().filter_map(|&(x, z)| {
            let here = calm.get(&(x, z))?;
            let of = |n: i32| {
                let near = [(n, 0), (-n, 0), (0, n), (0, -n)].map(|(dx, dz)| calm.get(&(x + dx, z + dz)).copied());
                near.iter().all(Option::is_some).then(|| (here - near.iter().flatten().sum::<f32>() / 4.0) / (n as f32 * 2.0)).unwrap_or(0.0)
            };
            Some(((x, z), (of(steps) + of(steps * 3)) * 5.0))
        }).collect();
        // A level place just below something steep.
        let steep = |k: &Key| relief.at(area_ops::world(*k)).map_or(0.0, |r| soft(self.from - 4.0, self.from + 6.0, r.1));
        let near: Heights = all.iter().filter_map(|&(x, z)| {
            let here = calm.get(&(x, z))?;
            let most = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)].iter().flat_map(|&(dx, dz)| [1, 3].map(|n| (x + dx * n, z + dz * n)))
                .filter(|k| calm.get(k).is_some_and(|h| h > here)).map(|k| steep(&k)).fold(0.0, f32::max);
            Some(((x, z), most))
        }).collect();
        let (bend, near) = (Relief::new(&bend, range), Relief::new(&near, range));
        paint_look(range, &|at| {
            let share = even.at(at)?.0;
            if share <= 0.001 { return None; }
            let slope = relief.at(at)?.1;
            let bend = bend.at(at).map_or(0.0, |b| b.0);
            let rag = noise(at, 14.0, NoiseKind::Fbm) * 18.0 * self.ragged;
            let rock = soft(self.from - 4.0, self.from + 4.0, slope + rag + bend.clamp(-0.5, 0.5) * 10.0);
            let fold = rock * soft(0.35, 0.75, -bend + rag * 0.01);
            let foot = (1.0 - rock) * soft(0.2, 0.8, near.at(at).map_or(0.0, |n| n.0) + rag * 0.03);
            let of = |id: Option<u32>, amount: f32| (id.unwrap_or(0), if id.is_some() { amount * share } else { 0.0 });
            // Without a soil for its folds the rock fills them, too.
            let fold = if self.fold.is_some() { fold } else { 0.0 };
            Some(Skin { textures: [of(self.rock, rock - fold), of(self.fold, fold), of(self.foot, foot)],
                dark: (soft(0.1, 0.9, -bend) * 0.5 * rock.max(0.3) + foot * 0.3) * self.shade * share, light: soft(0.15, 0.9, bend) * 0.5 * rock * self.shade * share })
        }, edit, paint, streaming)
    }
}

fn calmed(ground: &Heights, passes: usize) -> Heights {
    let mut out = ground.clone();
    for _ in 0..passes {
        out = out.iter().map(|(&(x, z), &here)| {
            let near = [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].map(|k| out.get(&k).copied().unwrap_or(here));
            ((x, z), (here * 2.0 + near.iter().sum::<f32>()) / 6.0)
        }).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn land(height: impl Fn(Vec2) -> f32) -> (HashSet<Key>, Heights) {
        let keys = area_ops::rectangle(Vec2::splat(-200.0), Vec2::splat(200.0));
        (keys.iter().copied().collect(), keys.into_iter().map(|k| (k, height(area_ops::world(k)))).collect())
    }

    fn only(kind: Kind) -> Settings { Settings { kinds: vec![kind], border: 0.0, cover: 0.3, ..Default::default() } }

    #[test]
    fn every_figure_lifts_the_land_and_stays_in_its_circle() {
        let (points, ground) = land(|_| 5.0);
        for (kind, name, _) in Kind::ALL {
            let plan = Plan::new(only(kind), &points, &ground, &|_| true).unwrap();
            assert!(plan.spots.len() > 2, "{name}");
            let looks: Vec<Look> = points.iter().filter_map(|&k| plan.at(area_ops::world(k))).collect();
            let (low, high) = looks.iter().fold((0.0f32, 0.0f32), |(a, b), l| (a.min(l.lift), b.max(l.lift)));
            assert!(high - low > 0.35 && high < 6.0 && low > -2.0, "{name} {low} {high}");
            assert!(looks.iter().all(|l| l.shares.iter().all(|s| (-1e-4..=1.0001).contains(s)) && l.shares.iter().sum::<f32>() < 1.001), "{name}");
            assert!(looks.iter().any(|l| l.shares[SECOND] > 0.8) && looks.iter().any(|l| l.dark > 0.2), "{name}");
            // Nothing is cut off at the end of its reach.
            for spot in &plan.spots {
                for n in 0..64 {
                    let way = Vec2::from_angle(TAU * n as f32 / 64.0);
                    let mut look = Look::default();
                    figure(spot, way * (spot.radius * 1.25 + 4.0), 0.0, &mut look);
                    assert!(look.lift.abs() < 0.05 && look.shares.iter().sum::<f32>() < 0.05, "{name} {look:?}");
                }
            }
        }
    }

    #[test]
    fn figures_keep_apart_and_off_slopes_roads_and_the_outside() {
        let (points, ground) = land(|at| (at.x - 60.0).max(0.0));
        let plan = Plan::new(only(Kind::Moons), &points, &ground, &|at| at.y.abs() > 6.0).unwrap();
        assert!(!plan.spots.is_empty());
        for (i, a) in plan.spots.iter().enumerate() {
            assert!(a.at.x + a.radius < 64.0 && a.at.y.abs() > a.radius, "{a:?}");
            assert!(plan.spots[..i].iter().all(|b| a.at.distance(b.at) > a.radius + b.radius));
        }
        assert!(plan.at(Vec2::new(0.0, 0.0)).is_none_or(|l| l.lift == 0.0) && plan.at(Vec2::splat(900.0)).is_none());
        let again = Plan::new(only(Kind::Moons), &points, &ground, &|at| at.y.abs() > 6.0).unwrap();
        assert_eq!(plan.spots.iter().map(|s| s.at).collect::<Vec<_>>(), again.spots.iter().map(|s| s.at).collect::<Vec<_>>());
    }

    #[test]
    fn a_border_parts_two_grounds_without_jumps() {
        let (points, ground) = land(|_| 5.0);
        let plan = Plan::new(Settings { kinds: vec![], border: 1.0, feather: 0.0, ..Default::default() }, &points, &ground, &|_| true).unwrap();
        let shares: Vec<f32> = points.iter().filter_map(|&k| plan.at(area_ops::world(k))).map(|l| l.shares[SECOND] + l.shares[ACCENT]).collect();
        let on = shares.iter().filter(|s| **s > 0.5).count() as f32 / shares.len() as f32;
        assert!((0.1..0.9).contains(&on), "{on}");
        for n in -190..190 {
            let lift = |x: f32| plan.at(Vec2::new(x, 20.0)).unwrap().lift;
            assert!((lift(n as f32) - lift(n as f32 + 1.0)).abs() < 1.6);
        }
    }
}
