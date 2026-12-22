//! A mountain ridge or a valley along a line, with side branches that split off
//! like real spurs and side valleys do.
use bevy::prelude::*;

use crate::area_ops::{self, Heights, Key};
use crate::terrain_tools::{self, NoiseKind};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ridge {
    /// Dig instead of raise.
    pub valley: bool,
    /// Metres from the ground to the crest, or down to the valley floor.
    pub height: f32,
    /// Metres from the crest to the foot.
    pub width: f32,
    /// Metres between two branches on the same side, 0 for none.
    pub spacing: f32,
    /// Length of the branches as a share of the width.
    pub branches: f32,
    /// How uneven the crest and the flanks are, 0..1.
    pub rough: f32,
    pub seed: u32,
}

impl Default for Ridge {
    fn default() -> Self {
        Self { valley: false, height: 40.0, width: 90.0, spacing: 60.0, branches: 1.0, rough: 0.5, seed: 1 }
    }
}

/// A piece of a crest with its heights at both ends.
struct Piece {
    a: Vec2,
    b: Vec2,
    from: f32,
    to: f32,
}

struct Random(u32);
impl Random {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(0x2C92_77B5).wrapping_add(0xAC56_4B05);
        let h = (self.0 ^ (self.0 >> 15)).wrapping_mul(0x2c1b_3c6d);
        ((h ^ (h >> 13)) >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Crests of a line and, `depth` levels deep, of its branches.
fn branch(line: &[(Vec2, f32)], ridge: &Ridge, spacing: f32, length: f32, depth: u32, random: &mut Random,
    out: &mut Vec<Vec<Piece>>) {
    out.push(line.windows(2).map(|w| Piece { a: w[0].0, b: w[1].0, from: w[0].1, to: w[1].1 }).collect());
    if depth == 0 || spacing < 8.0 || length < 8.0 { return; }
    let mut next = spacing * (0.3 + 0.4 * random.next());
    let mut gone = 0.0;
    let mut side = if random.next() < 0.5 { 1.0 } else { -1.0 };
    for w in line.windows(2) {
        let way = w[1].0 - w[0].0;
        gone += way.length();
        if gone < next { continue; }
        // Both sides take turns, so half the distance lies between them.
        next += spacing * 0.5 * (0.7 + 0.6 * random.next());
        side = -side;
        let start = w[1].1;
        if start < ridge.height * 0.12 { continue; }
        // Spurs lean forward along a ridge; side valleys come in from upstream.
        let lean = (50.0 + 25.0 * random.next()).to_radians() * side;
        let ahead = if ridge.valley { -way } else { way }.normalize_or_zero();
        let mut heading = Vec2::from_angle(lean).rotate(ahead);
        let length = length * (start / ridge.height).min(1.0) * (0.65 + 0.6 * random.next());
        let steps = (length / 6.0).ceil().max(2.0) as usize;
        let mut spur = vec![(w[1].0, start * 0.97)];
        for k in 1..=steps {
            heading = Vec2::from_angle((random.next() - 0.5) * 0.7 * ridge.rough).rotate(heading);
            let t = k as f32 / steps as f32;
            spur.push((spur[k - 1].0 + heading * length / steps as f32, start * 0.97 * (1.0 - t)));
        }
        branch(&spur, ridge, spacing * 0.6, length * 0.45, depth - 1, random, out);
    }
}

/// Fall of the flanks. With branches the crests are narrow and the branches
/// reach the foot, so valleys open between them.
fn steepness(ridge: &Ridge) -> f32 {
    let branches = if ridge.spacing < 8.0 { 0.0 } else { ridge.branches.min(1.0) };
    ridge.height / (ridge.width.max(4.0) * (1.0 - 0.5 * branches))
}

fn crests(points: &[Vec3], ridge: &Ridge) -> Vec<Vec<Piece>> {
    let samples = terrain_tools::spline(points);
    let line: Vec<Vec2> = samples.iter().step_by(4).map(|p| p.xz())
        .chain(samples.last().map(|p| p.xz())).collect();
    let total: f32 = line.windows(2).map(|w| w[0].distance(w[1])).sum();
    if total < 4.0 { return Vec::new(); }
    // Both ends run out into the ground.
    let taper = ridge.width.min(total * 0.4);
    let mut gone = 0.0;
    let crest: Vec<(Vec2, f32)> = line.iter().enumerate().map(|(i, &at)| {
        if i > 0 { gone += line[i - 1].distance(at); }
        let t = (gone.min(total - gone) / taper).clamp(0.0, 1.0);
        let wave = terrain_tools::noise(Vec2::new(gone, ridge.seed as f32 * 71.3), ridge.spacing.max(40.0), NoiseKind::Fbm);
        (at, ridge.height * t * (2.0 - t) * (1.0 + 0.35 * ridge.rough * wave))
    }).collect();
    let mut out = Vec::new();
    branch(&crest, ridge, ridge.spacing, ridge.width * ridge.branches, 2, &mut Random(ridge.seed.wrapping_mul(7919)), &mut out);
    out
}

/// The range of points the ridge can reach, to read the ground there.
pub fn reach(points: &[Vec3], ridge: &Ridge) -> Option<(Key, Key)> {
    let keys: Vec<Key> = crests(points, ridge).iter().flatten().flat_map(|p| [area_ops::key(p.a), area_ops::key(p.b)]).collect();
    let more = (ridge.width * 0.75) as i32 + 8;
    area_ops::bounds(&keys).map(|(a, b)| ((a.0 - more, a.1 - more), (b.0 + more, b.1 + more)))
}

/// New heights along the line over the present `ground`.
pub fn apply(points: &[Vec3], ridge: &Ridge, ground: &Heights) -> Heights {
    let Some((low, high)) = reach(points, ridge) else { return Heights::new() };
    let (wide, tall) = ((high.0 - low.0 + 1) as usize, (high.1 - low.1 + 1) as usize);
    let sway = ridge.rough * ridge.spacing.clamp(20.0, 80.0) * 0.12;
    let shift = Vec2::splat(ridge.seed as f32 * 39.1);
    // Where each point looks, a little beside itself, so the flanks are not straight.
    let at: Vec<Vec2> = (0..wide * tall).map(|i| {
        let p = area_ops::world((low.0 + (i % wide) as i32, low.1 + (i / wide) as i32));
        let noise = |q: Vec2| terrain_tools::noise(q + shift, 45.0, NoiseKind::Fbm);
        p + Vec2::new(noise(p), noise(p + 900.0)) * sway
    }).collect();
    let steep = steepness(ridge);
    let mut rise = vec![0.0f32; wide * tall];
    let mut own = vec![0.0f32; wide * tall];
    for crest in crests(points, ridge) {
        let mut touched = Vec::new();
        for piece in crest {
            let radius = piece.from.max(piece.to) / steep + sway * 1.5 + 2.0;
            let first = area_ops::key(piece.a.min(piece.b) - radius);
            let last = area_ops::key(piece.a.max(piece.b) + radius);
            let along = piece.b - piece.a;
            for z in (first.1 - low.1).max(0)..=(last.1 - low.1).min(tall as i32 - 1) {
                for x in (first.0 - low.0).max(0)..=(last.0 - low.0).min(wide as i32 - 1) {
                    let i = z as usize * wide + x as usize;
                    let t = ((at[i] - piece.a).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0);
                    let distance = at[i].distance(piece.a + along * t);
                    let value = piece.from + (piece.to - piece.from) * t - distance * steep;
                    if value <= own[i] { continue; }
                    if own[i] == 0.0 { touched.push(i); }
                    own[i] = value;
                }
            }
        }
        // Where two crests meet, the ground between them runs together softly.
        for i in touched {
            let (a, b) = (rise[i], std::mem::take(&mut own[i]));
            let blend = (ridge.height * 0.25).min(a.min(b));
            let near = if blend > 0.0 { (1.0 - (a - b).abs() / blend).max(0.0) } else { 0.0 };
            rise[i] = a.max(b) + near * near * blend * 0.25;
        }
    }
    let soft = ridge.height * 0.15;
    let sign = if ridge.valley { -1.0 } else { 1.0 };
    rise.iter().enumerate().filter(|(_, r)| **r > 0.0).filter_map(|(i, &r)| {
        let key = (low.0 + (i % wide) as i32, low.1 + (i / wide) as i32);
        // The foot runs out softly; the crest keeps its height.
        let r = r * r * 1.15 / (r + soft);
        Some((key, ground.get(&key)? + sign * r))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> Heights {
        area_ops::rectangle(Vec2::splat(-500.0), Vec2::splat(500.0)).into_iter().map(|k| (k, 10.0)).collect()
    }

    /// `PARAWORLD_EROSION_PNG=<folder>` writes a shaded picture of ridges and valleys.
    #[test]
    #[ignore]
    fn ridge_pictures() {
        let ground = flat();
        let line = [Vec3::new(-200.0, 0.0, -60.0), Vec3::new(0.0, 0.0, 40.0), Vec3::new(200.0, 0.0, -20.0)];
        let d = Ridge::default();
        let sets = [d, Ridge { valley: true, ..d }, Ridge { rough: 0.0, ..d }, Ridge { branches: 2.0, height: 80.0, seed: 4, ..d }];
        let side = 250usize;
        let mut pixels = vec![0u8; side * side * 4];
        for (n, ridge) in sets.iter().enumerate() {
            let start = std::time::Instant::now();
            let out = apply(&line, ridge, &ground);
            println!("ridge {n}: {:.0} ms", start.elapsed().as_secs_f32() * 1000.0);
            let at = |x: i32, z: i32| { let k = (x - 125, z - 125); out.get(&k).copied().unwrap_or(10.0) };
            for i in 0..side * side {
                let (x, z) = ((i % side) as i32, (i / side) as i32);
                let normal = Vec3::new(at(x - 1, z) - at(x + 1, z), 4.0, at(x, z - 1) - at(x, z + 1)).normalize();
                pixels[(z as usize * side * 4) + n * side + x as usize] =
                    (normal.dot(Vec3::new(-0.6, 0.6, -0.5).normalize()).max(0.0) * 220.0 + 20.0) as u8;
            }
        }
        if let Some(folder) = std::env::var_os("PARAWORLD_EROSION_PNG") {
            image::save_buffer(std::path::Path::new(&folder).join("ridge.png"), &pixels, side as u32 * 4, side as u32,
                image::ColorType::L8).unwrap();
        }
    }

    #[test]
    fn a_ridge_stands_on_its_line_and_a_valley_digs() {
        let ground = flat();
        let line = [Vec3::new(-250.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 30.0), Vec3::new(250.0, 0.0, 0.0)];
        let plain = Ridge { rough: 0.0, spacing: 0.0, ..Default::default() };
        let out = apply(&line, &plain, &ground);
        assert!((out[&(0, 15)] - 50.0).abs() < 1.5, "{}", out[&(0, 15)]);
        // Nothing beyond the foot, nothing at the ends.
        assert!(!out.contains_key(&(0, 65)) && !out.contains_key(&(-145, 0)));
        // The end is a rounded nose, not a cliff.
        assert!(out.get(&(-125, 0)).is_none_or(|h| *h < 20.0));
        let branched = Ridge { rough: 0.0, ..Default::default() };
        let more = apply(&line, &branched, &ground);
        let volume = |h: &Heights| h.values().map(|h| h - 10.0).sum::<f32>();
        // The crest is as high; beside it spurs and valleys take turns.
        let uneven = |h: &Heights| {
            let along: Vec<f32> = (-50..50).map(|x| h.get(&(x, 38)).copied().unwrap_or(10.0)).collect();
            along.windows(9).filter(|w| w[4] > w[0] + 1.0 && w[4] > w[8] + 1.0).count()
        };
        assert!(uneven(&more) > 3 && uneven(&out) == 0, "{} {}", uneven(&more), uneven(&out));
        assert!(volume(&more) < volume(&out) && (more[&(0, 15)] - 50.0).abs() < 3.0);
        assert!(more.values().all(|&h| h >= 10.0 && h < 54.0));
        let valley = apply(&line, &Ridge { valley: true, ..branched }, &ground);
        assert!(valley[&(0, 15)] < -28.0 && valley.values().all(|&h| h <= 10.0));
        // The same settings give the same ridge.
        assert_eq!(more, apply(&line, &branched, &ground));
    }
}
