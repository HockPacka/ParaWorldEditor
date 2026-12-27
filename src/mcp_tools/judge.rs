//! Looks at painted ground for what the eye takes for a mistake: straight edges where 32 m
//! cells meet, large bare areas, and hills of even steps. `soften` takes the straight edges away.
use std::collections::HashMap;

use bevy::prelude::*;
use serde_json::{Value, json};

use super::World;

type Texel = [(u32, f32); 4];

/// How much two mixes of textures differ, 0 to 1.
fn apart(a: &Texel, b: &Texel) -> f32 {
    let share = |t: &Texel, id: u32| t.iter().filter(|s| s.0 == id).map(|s| s.1).sum::<f32>();
    let mut sum: f32 = 0.0;
    for (n, (id, _)) in a.iter().enumerate() { if a[..n].iter().all(|o| o.0 != *id) { sum += (share(a, *id) - share(b, *id)).abs(); } }
    for (n, (id, s)) in b.iter().enumerate() { if b[..n].iter().all(|o| o.0 != *id) && a.iter().all(|o| o.0 != *id) { sum += s.max(share(b, *id)); } }
    (sum / 2.0).min(1.0)
}

/// Straight edges on the lines of the cells: `at(x, z)` in texels of half a metre, a line every 64.
/// Middle of the piece in texels, whether it runs along z, and how strong it is.
fn edges(side: (i32, i32), first: (i32, i32), at: &dyn Fn(i32, i32) -> Texel) -> Vec<(i32, i32, bool, f32)> {
    let mut found = Vec::new();
    for along_z in [true, false] {
        let get = |across: i32, along: i32| if along_z { at(across, along) } else { at(along, across) };
        let (wide, long, start, begin) = if along_z { (side.0, side.1, first.0, first.1) } else { (side.1, side.0, first.1, first.0) };
        let mut line = start;
        while line + 2 < wide {
            if line >= 3 {
                let mut piece = begin - 64;
                while piece < long {
                    let (from, to) = (piece.max(0), (piece + 64).min(long));
                    if to - from >= 24 {
                        let (mut over, mut beside, mut places) = (0.0, 0.0, 0.0);
                        for along in (from..to).step_by(2) {
                            over += apart(&get(line - 1, along), &get(line, along));
                            beside += (apart(&get(line - 3, along), &get(line - 2, along)) + apart(&get(line + 1, along), &get(line + 2, along))) / 2.0;
                            places += 1.0;
                        }
                        let (over, beside) = (over / places, beside / places);
                        if over > 0.13 && over > beside * 3.0 + 0.05 {
                            let along = (from + to) / 2;
                            found.push(if along_z { (line, along, true, over) } else { (along, line, false, over) });
                        }
                    }
                    piece += 64;
                }
            }
            line += 64;
        }
    }
    found
}

/// Cell of a texel, inside of a piece of land whose first line is at `first`.
fn cell_of(at: (i32, i32), first: (i32, i32)) -> (i32, i32) { ((at.0 - first.0).div_euclid(64), (at.1 - first.1).div_euclid(64)) }

/// New mixes for the texels beside the straight edges `found`: both sides run into the same mix of
/// what both cells can hold, over a width that changes along the edge. The number says how far.
fn softened(side: (i32, i32), first: (i32, i32), found: &[(i32, i32, bool, f32)], at: &dyn Fn(i32, i32) -> Texel, wave: &dyn Fn(i32, i32) -> f32)
    -> HashMap<(i32, i32), (Texel, f32)> {
    const REACH: i32 = 22;
    let mut shows: HashMap<(i32, i32), Vec<(u32, f32)>> = HashMap::new();
    for z in 0..side.1 { for x in 0..side.0 {
        let list = shows.entry(cell_of((x, z), first)).or_default();
        for (id, share) in at(x, z) { if id != 0 && share > 0.0 {
            match list.iter_mut().find(|l| l.0 == id) { Some(l) => l.1 += share, None => list.push((id, share)) }
        } }
    } }
    let mut new: HashMap<(i32, i32), (Texel, f32)> = HashMap::new();
    for &(x, z, along_z, _) in found {
        let (line, middle) = if along_z { (x, z) } else { (z, x) };
        let turn = |across: i32, along: i32| if along_z { (across, along) } else { (along, across) };
        let (before, behind) = (&shows[&cell_of(turn(line - 1, middle), first)], &shows[&cell_of(turn(line, middle), first)]);
        let both: Vec<(u32, f32)> = before.iter().filter_map(|a| behind.iter().find(|b| b.0 == a.0).map(|b| (a.0, a.1 + b.1))).collect();
        let Some(main) = both.iter().copied().max_by(|a, b| a.1.total_cmp(&b.1)).map(|m| m.0) else { continue };
        // Only within the two cells: others may not hold these textures.
        let start = (middle - first_of(along_z, first)).div_euclid(64) * 64 + first_of(along_z, first);
        for along in start.max(0)..(start + 64).min(if along_z { side.1 } else { side.0 }) {
            let place = turn(line, along);
            let wide = REACH as f32 * (0.65 + 0.35 * wave(place.0, place.1));
            for off in 0..REACH {
                let (a, b) = (turn(line - 1 - off, along), turn(line + off, along));
                if a.0 < 0 || a.1 < 0 || b.0 >= side.0 || b.1 >= side.1 { break; }
                let t = 1.0 - off as f32 / wide;
                if t <= 0.0 { break; }
                let t = t * t * (3.0 - 2.0 * t);
                let (one, two) = (at(a.0, a.1), at(b.0, b.1));
                let mut goal: Vec<(u32, f32)> = both.iter().map(|&(id, _)| (id, one.iter().chain(&two).filter(|s| s.0 == id).map(|s| s.1).sum::<f32>())).collect();
                goal.sort_by(|a, b| b.1.total_cmp(&a.1));
                let sum: f32 = goal.iter().map(|g| g.1).sum();
                if sum < 0.1 { goal = vec![(main, 1.0)]; } else { goal.iter_mut().for_each(|g| g.1 /= sum); }
                let goal: Texel = std::array::from_fn(|i| goal.get(i).copied().unwrap_or((0, 0.0)));
                for p in [a, b] { if new.get(&p).is_none_or(|n| n.1 < t) { new.insert(p, (goal, t)); } }
            }
        }
    }
    new
}

fn first_of(along_z: bool, first: (i32, i32)) -> i32 { if along_z { first.1 } else { first.0 } }

/// Heights at which level ground lies again and again with even distance: a hill of steps.
/// `level` are the heights of all nearly flat places in half metres above the lowest.
fn even_steps(level: &[u32]) -> Option<Vec<f32>> {
    let total: u32 = level.iter().sum();
    if total < 200 { return None; }
    let soft: Vec<f32> = (0..level.len()).map(|i| (i.saturating_sub(1)..(i + 2).min(level.len())).map(|k| level[k] as f32).sum::<f32>() / 3.0).collect();
    let mut peaks: Vec<usize> = Vec::new();
    for i in 0..soft.len() {
        let (a, b) = (i.saturating_sub(12), (i + 13).min(soft.len()));
        let mean = soft[a..b].iter().sum::<f32>() / (b - a) as f32;
        let top = soft[i.saturating_sub(3)..(i + 4).min(soft.len())].iter().copied().fold(0.0, f32::max);
        if soft[i] >= top && soft[i] > mean * 1.8 && soft[i] * 3.0 > total as f32 * 0.02 && peaks.last().is_none_or(|p| i - p > 3) { peaks.push(i); }
    }
    // The widest run of peaks with nearly the same distance.
    let mut best: &[usize] = &[];
    for a in 0..peaks.len() { for b in a + 4..=peaks.len() {
        let run = &peaks[a..b];
        let gaps: Vec<f32> = run.windows(2).map(|p| (p[1] - p[0]) as f32).collect();
        let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
        if run.len() > best.len() && gaps.iter().all(|g| (g - mean).abs() <= mean * 0.22 + 0.5) { best = run; }
    } }
    (best.len() >= 4).then(|| best.iter().map(|&p| p as f32 / 2.0).collect())
}

impl World<'_, '_, '_, '_, '_> {
    /// Takes the straight edges on cells out of an area. How many there were and how many are left.
    pub(super) fn soften(&mut self, low: Vec2, high: Vec2) -> Result<(usize, usize), String> {
        let low = (low / 32.0).floor() * 32.0;
        let high = (high / 32.0).ceil() * 32.0;
        let blocks = ((high - low) / 256.0).ceil().max(Vec2::ONE).as_ivec2();
        let mut before = None;
        for round in 0..4 {
            let mut new: HashMap<(i32, i32), (Texel, f32)> = HashMap::new();
            let mut count = 0;
            for bz in 0..blocks.y { for bx in 0..blocks.x {
                let from = low + Vec2::new(bx as f32, bz as f32) * 256.0;
                let to = (from + 256.0).min(high);
                // A cell more on every side, so that both sides of a line are seen. At the end of the
                // map there is less, and its last two metres have no points.
                let mut land = None;
                'sizes: for (ax, az) in [(32.0, 32.0), (0.0, 32.0), (32.0, 0.0), (0.0, 0.0)] {
                    for (bx, bz) in [32.0, 30.0, 0.0, -2.0].into_iter().flat_map(|a| [32.0, 30.0, 0.0, -2.0].map(|b| (a, b))) {
                        land = self.land(&json!({"area": [from.x - ax, from.y - az, to.x + bx, to.y + bz], "step": 0.5})).ok();
                        if land.is_some() { break 'sizes; }
                    }
                }
                let Some(land) = land else { return Err("Part of the area is not loaded, outside of the map or without ground".into()) };
                let side = (land.wide as i32, land.high as i32);
                let at = |x: i32, z: i32| land.texels[(z * side.0 + x) as usize];
                let own = |x: i32, z: i32| { let p = land.low + Vec2::new(x as f32, z as f32) / 2.0; p.cmpge(from).all() && (p.cmplt(to) | p.cmpge(high)).all() };
                let mut found = edges(side, (64, 64), &at);
                found.retain(|e| own(e.0, e.1));
                count += found.len();
                if round == 3 { continue; }
                let start = (land.low * 2.0).as_ivec2();
                let wave = |x: i32, z: i32| super::script::wave((start + IVec2::new(x, z)).as_vec2() / 14.0, 71);
                for (p, mix) in softened(side, (0, 0), &found, &at, &wave) {
                    let key = (start.x + p.0, start.y + p.1);
                    if new.get(&key).is_none_or(|n| n.1 < mix.1) { new.insert(key, mix); }
                }
            } }
            let first = *before.get_or_insert(count);
            if new.is_empty() { return Ok((first, count)); }
            let range = (low - 32.0, high + 32.0);
            self.painted(range, &mut |paint| paint.write_texels(range, &|at| { let k = (at * 2.0).floor().as_ivec2(); new.get(&(k.x, k.y)).copied() }));
        }
        Ok((before.unwrap_or(0), 0))
    }

    /// What looks wrong in an area of at most about a kilometre.
    pub(super) fn judge(&mut self, low: Vec2, high: Vec2, objects: &[Vec2]) -> Value {
        let (mut lines, mut bare, mut steps) = (Vec::new(), Vec::new(), Vec::new());
        let low = (low / 32.0).floor() * 32.0;
        let blocks = ((high - low) / 256.0).ceil().max(Vec2::ONE).as_ivec2();
        for bz in 0..blocks.y { for bx in 0..blocks.x {
            let from = low + Vec2::new(bx as f32, bz as f32) * 256.0;
            let to = (from + 256.0).min(high.max(from + 32.0));
            // A little more, so that the lines at the edge of a block are seen from both sides.
            let mut land = None;
            for more in [4.0, 0.0] {
                land = self.land(&json!({"area": [from.x - more, from.y - more, to.x + more, to.y + more], "step": 0.5})).ok().map(|l| (l, more));
                if land.is_some() { break; }
            }
            let Some((land, more)) = land else { continue };
            let (wide, tall) = (land.wide as i32, land.high as i32);
            let first = (more * 2.0) as i32;
            let first = if first == 0 { (64, 64) } else { (first, first) };
            let reach = to - land.low;
            for (x, z, along_z, strength) in edges((wide, tall), first, &|x, z| land.texels[(z * wide + x) as usize]) {
                let at = Vec2::new(x as f32, z as f32) / 2.0;
                // Those of the next block are found there.
                if at.cmpge(reach).any() && bx + 1 < blocks.x && bz + 1 < blocks.y { continue; }
                let at = land.low + at;
                lines.push((strength, json!({"x": at.x, "z": at.y, "runs_along": if along_z { "z" } else { "x" }, "strength": (strength * 100.0).round() / 100.0})));
            }
            let height = |x: i32, z: i32| land.heights[(z * wide + x) as usize];
            let (lowest, highest) = land.heights.iter().fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(*h), b.max(*h)));
            if highest - lowest > 18.0 && highest - lowest < 500.0 {
                let mut level = vec![0u32; ((highest - lowest) * 2.0) as usize + 1];
                for z in (4..tall - 4).step_by(4) { for x in (4..wide - 4).step_by(4) {
                    let tilt = Vec2::new(height(x + 4, z) - height(x - 4, z), height(x, z + 4) - height(x, z - 4)).length() / 4.0;
                    if tilt < 0.21 { level[((height(x, z) - lowest) * 2.0) as usize] += 1; }
                } }
                if let Some(found) = even_steps(&level) {
                    steps.push(json!({"x": from.x + 128.0, "z": from.y + 128.0, "heights": found.iter().map(|h| (h + lowest).round()).collect::<Vec<_>>()}));
                }
            }
            let mut z = first.1 % 64;
            while z + 128 <= tall { let mut x = first.0 % 64; while x + 128 <= wide {
                let middle = land.low + Vec2::new(x as f32 + 64.0, z as f32 + 64.0) / 2.0;
                let mut shares: Vec<(u32, f32)> = Vec::new();
                let (mut count, mut a, mut b) = (0.0, f32::MAX, f32::MIN);
                let (mut sum, mut square) = (0.0f32, 0.0f32);
                for pz in (z..z + 128).step_by(8) { for px in (x..x + 128).step_by(8) {
                    let i = (pz * wide + px) as usize;
                    for (id, share) in land.texels[i] { match shares.iter_mut().find(|s| s.0 == id) { Some(s) => s.1 += share, None => shares.push((id, share)) } }
                    let c = land.colors[i].iter().map(|c| f32::from(*c)).sum::<f32>() / 3.0;
                    (count, a, b, sum, square) = (count + 1.0, a.min(land.heights[i]), b.max(land.heights[i]), sum + c, square + c * c);
                } }
                let most = shares.iter().map(|s| s.1).fold(0.0, f32::max) / count;
                let spread = (square / count - (sum / count).powi(2)).max(0.0).sqrt();
                if most > 0.97 && spread < 3.0 && b - a < 2.5 && !objects.iter().any(|o| (*o - middle).abs().max_element() < 32.0) { bare.push(json!([middle.x, middle.y])); }
                x += 128;
            } z += 128; }
        } }
        lines.sort_by(|a, b| b.0.total_cmp(&a.0));
        json!({"hard_edges_on_cells": lines.len(), "hard_edges": lines.into_iter().take(16).map(|l| l.1).collect::<Vec<_>>(),
            "bare_places_of_64_m": bare.len(), "bare": bare.into_iter().take(16).collect::<Vec<_>>(), "hills_of_even_steps": steps})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRASS: Texel = [(1, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)];

    #[test]
    fn a_straight_edge_on_a_cell_is_found_and_a_soft_or_other_one_is_not() {
        let mix = |t: f32| [(1, 1.0 - t), (2, t), (0, 0.0), (0, 0.0)];
        let hard = edges((200, 200), (8, 8), &|x, _| if x < 72 { GRASS } else { mix(0.8) });
        assert!(!hard.is_empty() && hard.iter().all(|e| e.0 == 72 && e.2 && e.3 > 0.7), "{hard:?}");
        assert!(edges((200, 200), (8, 8), &|x, _| mix(((x - 60) as f32 / 24.0).clamp(0.0, 1.0))).is_empty());
        assert!(edges((200, 200), (8, 8), &|x, _| if x < 90 { GRASS } else { mix(0.8) }).is_empty(), "painted, not on a cell");
        assert_eq!(apart(&GRASS, &mix(1.0)), 1.0);
        assert_eq!(apart(&GRASS, &[(0, 0.0), (1, 1.0), (0, 0.0), (0, 0.0)]), 0.0);
    }

    #[test]
    fn a_softened_edge_is_gone_and_no_cell_gets_a_new_texture() {
        // Left cell: grass, road and a texture the right one lacks; right cell: grass and moss.
        let side = (128, 64);
        let mut ground: Vec<Texel> = (0..side.0 * side.1).map(|i| if i % side.0 < 64 { [(1, 0.2), (2, 0.8), (0, 0.0), (0, 0.0)] } else { [(1, 0.3), (3, 0.7), (0, 0.0), (0, 0.0)] }).collect();
        let look = |ground: &Vec<Texel>| { let ground = ground.clone(); edges(side, (64, 64), &move |x, z| ground[(z * side.0 + x) as usize]) };
        let found = look(&ground);
        assert_eq!(found.len(), 1);
        let new = softened(side, (0, 0), &found, &|x, z| ground[(z * side.0 + x) as usize], &|_, _| 0.0);
        for (&(x, z), &(goal, t)) in &new {
            assert!(goal.iter().all(|g| g.0 < 2), "{goal:?}");
            let texel = &mut ground[(z * side.0 + x) as usize];
            let old = *texel;
            let keep = |id: u32| old.iter().filter(|o| o.0 == id).map(|o| o.1).sum::<f32>() * (1.0 - t) + goal.iter().filter(|g| g.0 == id).map(|g| g.1).sum::<f32>() * t;
            *texel = [(1, keep(1)), (2, keep(2)), (3, keep(3)), (0, 0.0)];
        }
        assert!(look(&ground).is_empty());
        assert!(new.keys().all(|p| (42..86).contains(&p.0)), "only beside the edge");
    }

    #[test]
    fn even_steps_are_told_from_a_mountain_with_single_ledges() {
        let hill = |at: &[usize]| { let mut level = vec![4u32; 160]; for &a in at { level[a] += 120; level[a + 1] += 90; } level };
        assert_eq!(even_steps(&hill(&[4, 28, 52, 77, 100])).unwrap().len(), 5);
        assert!(even_steps(&hill(&[4, 30, 90])).is_none());
        assert!(even_steps(&hill(&[4, 20, 70, 84, 130])).is_none());
        assert!(even_steps(&vec![9; 160]).is_none());
    }
}
