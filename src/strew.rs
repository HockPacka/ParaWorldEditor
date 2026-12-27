//! Where objects go when many are strewn over ground, and how each one stands on it.
use std::collections::HashMap;

use bevy::prelude::*;

use crate::area_ops::{self, Heights, Key};

/// Lowest and highest corner of a model.
pub type Bounds = Option<(Vec3, Vec3)>;
/// Side of the squares objects are sorted into.
const SQUARE: f32 = 16.0;

/// Even random numbers, the same for the same seed.
pub struct Dice(u64);
impl Dice {
    pub fn new(seed: u64) -> Self { Self(seed) }

    pub fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut v = self.0;
        v = (v ^ v >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        v = (v ^ v >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((v ^ v >> 31) >> 40) as f32 / (1u64 << 24) as f32
    }
}

pub fn square(at: Vec2) -> (i32, i32) { let at = (at / SQUARE).floor(); (at.x as i32, at.y as i32) }

/// One kind to strew.
pub struct Kind { pub model: String, pub share: f32, pub scale: (f32, f32), pub spacing: f32, pub sink: f32, pub lean: f32, pub size: Bounds }

/// Where things may go and how they are spread.
pub struct Spread<'a> {
    /// How likely each point is taken, 0 to 1.
    pub weights: &'a Heights,
    pub kinds: &'a [Kind],
    pub count: usize,
    pub seed: u64,
    pub free: &'a dyn Fn(Vec2) -> bool,
}

/// Choose the places: index of the kind, place, two rolls for its turn and size.
pub fn spread(plan: &Spread, taken: &[(Vec2, f32)]) -> Vec<(usize, Vec2, f32, f32)> {
    let mut dice = Dice(plan.seed);
    // The order of a map changes from run to run.
    let mut keys: Vec<Key> = plan.weights.keys().copied().collect();
    keys.sort_unstable();
    for i in (1..keys.len()).rev() { keys.swap(i, ((dice.roll() * (i + 1) as f32) as usize).min(i)); }
    let shares: f32 = plan.kinds.iter().map(|k| k.share).sum();
    let widest = plan.kinds.iter().map(|k| k.spacing).chain(taken.iter().map(|t| t.1)).fold(0.0, f32::max);
    let mut near: HashMap<(i32, i32), Vec<(Vec2, f32)>> = HashMap::new();
    for &(at, spacing) in taken { near.entry(square(at)).or_default().push((at, spacing)); }
    let reach = (widest / SQUARE).ceil() as i32;
    let mut out = Vec::new();
    for key in keys {
        if out.len() >= plan.count { break; }
        let at = area_ops::world(key) + Vec2::new(dice.roll() * 2.0 - 1.0, dice.roll() * 2.0 - 1.0);
        let (luck, pick, turn, size) = (dice.roll(), dice.roll() * shares, dice.roll(), dice.roll());
        if luck >= plan.weights[&key] { continue; }
        let mut sum = 0.0;
        let kind = plan.kinds.iter().position(|k| { sum += k.share; pick < sum }).unwrap_or(plan.kinds.len() - 1);
        let own = plan.kinds[kind].spacing;
        let (x, z) = square(at);
        let crowded = (-reach..=reach).any(|dz| (-reach..=reach).any(|dx| near.get(&(x + dx, z + dz)).into_iter().flatten()
            .any(|(other, spacing)| other.distance(at) < (own + spacing) / 2.0)));
        if crowded || !(plan.free)(at) { continue; }
        near.entry((x, z)).or_default().push((at, own));
        out.push((kind, at, turn, size));
    }
    out
}

/// The upright direction of the ground, measured over 2 m.
fn normal(ground: &dyn Fn(Vec2) -> Option<f32>, at: Vec2) -> Vec3 {
    let here = ground(at).unwrap_or(0.0);
    let height = |x: f32, z: f32| ground(at + Vec2::new(x, z)).unwrap_or(here);
    Vec3::new(height(-1.0, 0.0) - height(1.0, 0.0), 2.0, height(0.0, -1.0) - height(0.0, 1.0)).normalize()
}

pub fn leaning(ground: &dyn Fn(Vec2) -> Option<f32>, at: Vec2, lean: f32) -> Quat {
    if lean <= 0.0 { return Quat::IDENTITY; }
    Quat::IDENTITY.slerp(Quat::from_rotation_arc(Vec3::Y, normal(ground, at)), lean)
}

/// Height at which an object stands on the ground without a gap below its foot.
pub fn standing(ground: &dyn Fn(Vec2) -> Option<f32>, at: Vec2, turn: Quat, scale: f32, size: Bounds, lean: f32) -> Option<f32> {
    let here = ground(at)?;
    let Some((low, high)) = size else { return Some(here) };
    // The foot is much narrower than crowns and roofs. A leaning object follows the slope.
    let foot = |x: f32, z: f32| turn * (Vec3::new(if x < 0.0 { low.x } else { high.x }, 0.0, if z < 0.0 { low.z } else { high.z }) * scale * 0.2);
    let lowest = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].iter().filter_map(|&(x, z)| ground(at + foot(x, z).xz())).fold(here, f32::min);
    let deeper = (here - lowest).min(1.5 * scale) * (1.0 - lean);
    // Models that begin above their own middle point would float.
    Some(here - deeper - (low.y * scale).max(0.0))
}
