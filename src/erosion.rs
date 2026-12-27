//! Water erosion of a piece of ground: rain gathers into streams, streams cut
//! valleys, and what they carry settles where the ground gets flat.
//!
//! Every round finds the way of the water from each point to the edge (through
//! dips as well), adds up how much runs through it, cuts by that amount and
//! lets the load settle. Cutting is solved from the outlet upwards, so even
//! large steps stay stable and water never has to climb afterwards.
use std::collections::BinaryHeap;
use std::cmp::Reverse;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use bevy::prelude::*;

use crate::area_ops::{Heights, Key, bounds};
use crate::terrain_tools;

/// Metres between two points.
const STEP: f32 = 2.0;
/// Rounds on every grid.
const ROUNDS: u32 = 40;
/// Share of a drop in height cut per round and metre of stream width.
const CUT: f32 = 0.024;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Water {
    /// How deep the streams cut, 1 is a good deal of weather.
    pub strength: f32,
    /// Metres between neighbouring gullies.
    pub spacing: f32,
    /// Share of the load that settles, 0..1.
    pub settle: f32,
    /// How round the ground between the streams gets, 0..1.
    pub soften: f32,
    /// Steepest slope that holds, in degrees.
    pub talus: f32,
    pub seed: u32,
}

impl Default for Water {
    fn default() -> Self {
        Self { strength: 1.0, spacing: 60.0, settle: 0.5, soften: 0.3, talus: 45.0, seed: 1 }
    }
}

/// What the water did to each point, 0..1.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Trace {
    /// Ground taken away.
    pub worn: f32,
    /// Ground left behind.
    pub settled: f32,
    /// Water running through.
    pub stream: f32,
}

/// Heights and traces of the eroded points.
#[derive(Default, Debug)]
pub struct Result {
    pub heights: Heights,
    pub traces: std::collections::HashMap<Key, Trace>,
}

/// Points in a rectangle; those outside the selection are NaN or fixed.
struct Field {
    low: Key,
    /// Metres between two points of this grid.
    step: f32,
    wide: usize,
    high: usize,
    heights: Vec<f32>,
    /// 0 for points that must not change.
    weight: Vec<f32>,
}

const AROUND: [(isize, isize); 8] = [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];

/// f32 with an order, for the heap.
#[derive(PartialEq, Clone, Copy)]
struct Level(f32);
impl Eq for Level {}
impl PartialOrd for Level { fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) } }
impl Ord for Level { fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.0.total_cmp(&other.0) } }

fn random(i: usize, seed: u32) -> f32 {
    let mut h = (i as u32).wrapping_mul(0x9E37_79B1) ^ seed.wrapping_mul(0x85EB_CA6B);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) >> 8) as f32 / (1u32 << 24) as f32
}

impl Field {
    fn new(weights: &Heights, ground: &Heights) -> Option<Self> {
        let (low, high) = bounds(weights.keys())?;
        // One ring more, whose heights stay as they are.
        let low = (low.0 - 1, low.1 - 1);
        let (wide, tall) = ((high.0 - low.0 + 2) as usize, (high.1 - low.1 + 2) as usize);
        let mut field = Self { low, step: STEP, wide, high: tall, heights: vec![f32::NAN; wide * tall], weight: vec![0.0; wide * tall] };
        for i in 0..wide * tall {
            let key = field.key(i);
            if let Some(&height) = ground.get(&key) {
                field.heights[i] = height;
                field.weight[i] = weights.get(&key).copied().unwrap_or(0.0);
            }
        }
        Some(field)
    }

    /// The same ground with half as many points each way.
    fn coarser(&self) -> Self {
        let (wide, high) = (self.wide.div_ceil(2), self.high.div_ceil(2));
        let mut out = Self { low: self.low, step: self.step * 2.0, wide, high,
            heights: vec![f32::NAN; wide * high], weight: vec![0.0; wide * high] };
        for z in 0..high {
            for x in 0..wide {
                let (mut height, mut weight, mut count) = (0.0, 0.0, 0.0);
                for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (fx, fz) = (x * 2 + dx, z * 2 + dz);
                    if fx >= self.wide || fz >= self.high || self.heights[fz * self.wide + fx].is_nan() { continue; }
                    height += self.heights[fz * self.wide + fx];
                    weight += self.weight[fz * self.wide + fx];
                    count += 1.0;
                }
                if count > 0.0 {
                    out.heights[z * wide + x] = height / count;
                    out.weight[z * wide + x] = weight / count;
                }
            }
        }
        out
    }

    /// Add what happened on the coarser grid to this one.
    fn take_change(&mut self, coarse: &Self, before: &[f32]) {
        for i in 0..self.heights.len() {
            if self.weight[i] <= 0.0 { continue; }
            // A coarse point lies in the middle of its four fine ones.
            let at = (Vec2::new((i % self.wide) as f32, (i / self.wide) as f32) - 0.5) / 2.0;
            let cell = at.floor();
            let part = at - cell;
            let (mut sum, mut total) = (0.0, 0.0);
            for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (x, z) = (cell.x as i32 + dx, cell.y as i32 + dz);
                if x < 0 || z < 0 || x >= coarse.wide as i32 || z >= coarse.high as i32 { continue; }
                let n = z as usize * coarse.wide + x as usize;
                if before[n].is_nan() { continue; }
                let share = (if dx == 1 { part.x } else { 1.0 - part.x }) * (if dz == 1 { part.y } else { 1.0 - part.y });
                sum += (coarse.heights[n] - before[n]) * share;
                total += share;
            }
            if total > 0.0 { self.heights[i] += sum / total; }
        }
    }

    fn movable(&self) -> Vec<usize> {
        (0..self.heights.len()).filter(|&i| self.weight[i] > 0.0 && !self.heights[i].is_nan()).collect()
    }

    fn key(&self, i: usize) -> Key { (self.low.0 + (i % self.wide) as i32, self.low.1 + (i / self.wide) as i32) }

    /// The points around `i` with ground, and their distance in metres.
    fn near(&self, i: usize) -> impl Iterator<Item = (usize, f32)> + '_ {
        let (x, z) = ((i % self.wide) as isize, (i / self.wide) as isize);
        AROUND.iter().filter_map(move |&(dx, dz)| {
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0 || nz < 0 || nx >= self.wide as isize || nz >= self.high as isize { return None; }
            let n = nz as usize * self.wide + nx as usize;
            (!self.heights[n].is_nan()).then_some((n, if dx != 0 && dz != 0 { self.step * std::f32::consts::SQRT_2 } else { self.step }))
        })
    }

    /// Where the water of every point goes, and the points from the outlets
    /// upwards. Dips fill until they spill over; `level` is that water level.
    fn drain(&self, seed: u32, level: &mut Vec<f32>) -> (Vec<u32>, Vec<u32>) {
        let count = self.heights.len();
        level.clear();
        level.resize(count, f32::NAN);
        let mut to: Vec<u32> = (0..count as u32).collect();
        let mut order = Vec::with_capacity(count);
        let mut heap = BinaryHeap::new();
        for i in 0..count {
            // Water leaves at points that stay as they are and at the end of the map.
            if self.heights[i].is_nan() || self.weight[i] > 0.0 && self.near(i).count() == 8 { continue; }
            level[i] = self.heights[i];
            heap.push(Reverse((Level(level[i]), i as u32)));
        }
        while let Some(Reverse((Level(here), i))) = heap.pop() {
            order.push(i);
            for (n, _) in self.near(i as usize) {
                if !level[n].is_nan() { continue; }
                level[n] = self.heights[n].max(here + 1e-4);
                to[n] = i;
                heap.push(Reverse((Level(level[n]), n as u32)));
            }
        }
        // On open slopes the water takes the steepest way. A little chance
        // keeps streams from running along the eight directions of the grid.
        for i in 0..count {
            if self.weight[i] <= 0.0 || level[i] > self.heights[i] { continue; }
            let mut best = 0.0;
            for (n, distance) in self.near(i) {
                let fall = (level[i] - level[n]) / distance * (0.85 + 0.3 * random(i * 8 + n % 8, seed));
                if level[n] < level[i] && fall > best {
                    best = fall;
                    to[i] = n as u32;
                }
            }
        }
        (to, order)
    }

    /// Square metres of ground whose water runs through each point.
    fn gather(&self, to: &[u32], order: &[u32], level: &[f32]) -> Vec<f32> {
        let mut area: Vec<f32> = self.heights.iter().map(|h| if h.is_nan() { 0.0 } else { self.step * self.step }).collect();
        // `order` goes up the water levels, and water only moves down them.
        for &i in order.iter().rev() {
            let next = to[i as usize];
            if next == i { continue; }
            let here = i as usize;
            // Shared among all lower points, the steeper the more: water does
            // not know the eight directions of the grid.
            let steep = |n: usize, distance: f32| ((level[here] - level[n]) / distance).max(0.0).powf(1.5);
            let sum: f32 = self.near(here).map(|(n, d)| steep(n, d)).sum();
            if sum > 1e-9 {
                for (n, d) in self.near(here) { area[n] += area[here] * steep(n, d) / sum; }
            } else {
                area[next as usize] += area[here];
            }
        }
        area
    }
}

/// Square metres of ground whose water runs through each point. Dips where water
/// would stand are left out: its way through them is chance.
pub fn flow(ground: &Heights) -> std::collections::HashMap<Key, f32> {
    let weights: Heights = ground.keys().map(|&k| (k, 1.0)).collect();
    let Some(field) = Field::new(&weights, ground) else { return Default::default() };
    let mut level = Vec::new();
    let (to, order) = field.drain(1, &mut level);
    let area = field.gather(&to, &order, &level);
    (0..area.len()).filter(|&i| !field.heights[i].is_nan() && level[i] < field.heights[i] + 0.3).map(|i| (field.key(i), area[i])).collect()
}

/// The weather on one grid. `done` is told after each.
fn weather(field: &mut Field, water: &Water, strength: f32, done: &dyn Fn() -> bool) -> Option<()> {
    let count = field.heights.len();
    let movable = field.movable();
    // Wide valleys need rounder ground between them, or small ones join in.
    let creep = (water.soften * 0.2 * (water.spacing / (field.step * 8.0)).clamp(1.0, 2.0)).min(0.5);
    // Rain on less ground than this soaks away; more of it leaves fewer streams.
    let soaks = water.spacing.powi(2) * 0.02;
    let mut level = Vec::new();
    for round in 0..ROUNDS {
        if !done() { return None; }
        let (to, order) = field.drain(water.seed.wrapping_mul(977).wrapping_add(round), &mut level);
        let area = field.gather(&to, &order, &level);
        // Cut, from the outlets upwards.
        let mut load = vec![0.0f32; count];
        // Standing water, which the load may fill.
        let pools: Vec<f32> = level.iter().zip(&field.heights).map(|(l, h)| (l - h).max(0.0)).collect();
        for &i in &order {
            let (i, next) = (i as usize, to[i as usize] as usize);
            if field.weight[i] <= 0.0 || next == i { continue; }
            let (here, below) = (field.heights[i], field.heights[next]);
            if here <= below { continue; }
            let distance = if i.abs_diff(next) == 1 || i.abs_diff(next) == field.wide { field.step }
                else { field.step * std::f32::consts::SQRT_2 };
            let flow = (area[i] - soaks.max(field.step * field.step * 2.0)).max(0.0);
            let cut = strength * CUT * flow.sqrt() / distance;
            let lower = (here + cut * below) / (1.0 + cut);
            load[i] = here - lower;
            field.heights[i] = lower;
        }
        // Carry the load down and leave part of it where the ground is flat.
        if water.settle > 0.0 {
            for &i in order.iter().rev() {
                let (i, next) = (i as usize, to[i as usize] as usize);
                if next == i || field.weight[i] <= 0.0 { continue; }
                let fall = ((field.heights[i] - field.heights[next]) / field.step).max(0.0);
                let share = water.settle * 0.35 * (-fall / 0.12).exp();
                // Hardly more than fills the pools, so no dam forms in a fresh bed.
                let room = pools[i] + 0.15;
                let left = (load[i] * share).min(room);
                field.heights[i] += left;
                load[next] += load[i] - left;
            }
        }
        // Slopes creep, and what stands too steep slides.
        if water.soften > 0.0 {
            let before = field.heights.clone();
            for &i in &movable {
                let (mut sum, mut weight) = (0.0, 0.0);
                for (n, distance) in field.near(i) {
                    sum += (before[n] - before[i]) / distance;
                    weight += 1.0 / distance;
                }
                if weight > 0.0 { field.heights[i] += sum / weight * field.step * creep; }
            }
        }
        slide(field, water.talus, &movable);
    }
    Some(())
}

/// Let water run over the selected points. `progress` counts to 100; `stop`
/// ends the work early without a result.
pub fn run(water: &Water, weights: &Heights, ground: &Heights, progress: &AtomicU32, stop: &AtomicBool)
    -> Option<Result> {
    let Some(mut field) = Field::new(weights, ground) else { return Some(Result::default()) };
    let start = field.heights.clone();
    let movable = field.movable();
    if water.strength > 0.0 {
        // Even planes need a first unevenness, or all streams run side by side.
        for &i in &movable {
            let at = crate::area_ops::world(field.key(i)) + Vec2::splat(water.seed as f32 * 53.7);
            field.heights[i] += terrain_tools::noise(at, water.spacing * 1.5, terrain_tools::NoiseKind::Fbm)
                * (water.spacing * 0.03).min(5.0) * water.strength.min(1.0);
        }
        // Large valleys form on a coarse grid, then finer ones join in.
        let mut grids = vec![field];
        while grids.last().unwrap().step * 2.0 <= (water.spacing / 8.0).min(8.0) && grids.last().unwrap().wide.min(grids.last().unwrap().high) > 24 {
            grids.push(grids.last().unwrap().coarser());
        }
        let count = grids.len();
        // Work grows fourfold with every finer grid.
        let total: f32 = (0..count).map(|k| ROUNDS as f32 * grids[count - 1 - k].heights.len() as f32).sum();
        let mut before_this = 0.0;
        for k in 0..count {
            let at = count - 1 - k;
            let mut grid = grids.pop().unwrap();
            let before = grid.heights.clone();
            let cost = grid.heights.len() as f32;
            let round = std::cell::Cell::new(0.0f32);
            weather(&mut grid, water, water.strength * (water.spacing / 60.0).max(1.0).sqrt() * 0.45f32.powi(k as i32), &|| {
                progress.store(((before_this + round.get() * cost) / total * 99.0) as u32, Ordering::Relaxed);
                round.set(round.get() + 1.0);
                !stop.load(Ordering::Relaxed)
            })?;
            before_this += ROUNDS as f32 * cost;
            if at == 0 { grids.push(grid); break; }
            grids.last_mut().unwrap().take_change(&grid, &before);
        }
        field = grids.pop().unwrap();
    }
    let mut level = Vec::new();
    let mut out = Result::default();
    // Streams step along the grid; rounding what changed hides that and keeps
    // the detail the ground had before.
    for _ in 0..2 {
        let change: Vec<f32> = field.heights.iter().zip(&start).map(|(h, s)| h - s).collect();
        for &i in &movable {
            let (mut sum, mut total) = (change[i] * 4.0, 4.0);
            for (n, distance) in field.near(i) {
                let share = if distance > field.step { 1.0 } else { 2.0 };
                sum += change[n] * share;
                total += share;
            }
            field.heights[i] = start[i] + sum / total;
        }
    }
    for &i in &movable {
        field.heights[i] = start[i] + (field.heights[i] - start[i]) * field.weight[i];
    }
    // The course of the water over the ground as it is now.
    let (to, order) = field.drain(water.seed, &mut level);
    let area = field.gather(&to, &order, &level);
    let change = |i: usize| field.heights[i] - start[i];
    // Full where the strongest twentieth begins, so single pits do not count.
    let scale = |values: &mut Vec<f32>| {
        values.retain(|&v| v > 0.125);
        values.sort_unstable_by(f32::total_cmp);
        values.get(values.len() * 19 / 20).copied().unwrap_or(1.0).max(0.5)
    };
    let most_worn = scale(&mut movable.iter().map(|&i| -change(i)).collect());
    let most_settled = scale(&mut movable.iter().map(|&i| change(i)).collect());
    // The wettest points of this selection, however small it is.
    let mut wet: Vec<f32> = movable.iter().map(|&i| area[i]).collect();
    wet.sort_unstable_by(f32::total_cmp);
    let share = |part: f32| wet.get((wet.len() as f32 * part) as usize).copied().unwrap_or(1.0);
    let (least, largest) = (share(0.88), share(0.995));
    let range = (largest / least).max(1.5).ln();
    let mut stream: Vec<f32> = area.iter().map(|&a| ((a / least).ln() / range).clamp(0.0, 1.0)).collect();
    // A stream is wider than one point.
    let thin = stream.clone();
    for &i in &movable {
        for (n, _) in field.near(i) { stream[i] = stream[i].max(thin[n] * 0.5); }
    }
    for &i in &movable {
        let key = field.key(i);
        out.heights.insert(key, field.heights[i]);
        out.traces.insert(key, Trace { worn: (-change(i) / most_worn).clamp(0.0, 1.0),
            settled: (change(i) / most_settled).clamp(0.0, 1.0), stream: stream[i] });
    }
    progress.store(100, Ordering::Relaxed);
    Some(out)
}

/// Material moves to lower neighbours where a slope is steeper than `talus`.
fn slide(field: &mut Field, talus: f32, movable: &[usize]) {
    let steepest = talus.clamp(5.0, 85.0).to_radians().tan();
    let mut moved = vec![0.0f32; field.heights.len()];
    for &i in movable {
        let here = field.heights[i];
        let (mut sum, mut most) = (0.0, 0.0f32);
        let excess = |n: usize, distance: f32| if field.weight[n] > 0.0 {
            (here - field.heights[n] - steepest * distance).max(0.0) } else { 0.0 };
        for (n, distance) in field.near(i) {
            let e = excess(n, distance);
            sum += e;
            most = most.max(e);
        }
        if sum <= 0.0 { continue; }
        for (n, distance) in field.near(i) { moved[n] += most * 0.25 * excess(n, distance) / sum; }
        moved[i] -= most * 0.25;
    }
    for (height, change) in field.heights.iter_mut().zip(moved) { *height += change; }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area_ops;

    fn hill(half: f32) -> (Heights, Heights) {
        let selection: std::collections::HashSet<Key> =
            area_ops::rectangle(Vec2::splat(-half), Vec2::splat(half)).into_iter().collect();
        let ground = area_ops::rectangle(Vec2::splat(-half - 2.0), Vec2::splat(half + 2.0)).into_iter().map(|k| {
            let at = area_ops::world(k);
            let r = at.length() / half;
            (k, 80.0 * (1.0 - r * r).max(0.0) + 6.0 * terrain_tools::noise(at, 120.0, terrain_tools::NoiseKind::Fbm))
        }).collect();
        (area_ops::weights(&selection, 12.0), ground)
    }

    fn go(water: &Water, weights: &Heights, ground: &Heights) -> Result {
        run(water, weights, ground, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn water_digs_streams_and_leaves_the_surroundings() {
        let (weights, ground) = hill(126.0);
        let water = Water::default();
        let out = go(&water, &weights, &ground);
        // Only selected points, and the edge hardly moves.
        assert_eq!(out.heights.len(), weights.values().filter(|w| **w > 0.0).count());
        let change = |k: &Key| out.heights[k] - ground[k];
        for (key, weight) in weights.iter().filter(|(_, w)| **w > 0.0 && **w < 0.02) {
            assert!(change(key).abs() < 0.6, "{key:?} {weight} {}", change(key));
        }
        let deepest = out.heights.keys().map(change).fold(0.0, f32::min);
        assert!(deepest < -2.0, "{deepest}");
        assert!(out.heights.values().all(|h| h.is_finite()));
        // Traces say what happened: worn where it went down, settled where up.
        for (key, trace) in &out.traces {
            assert!(trace.worn == 0.0 || change(key) < 0.0);
            assert!(trace.settled == 0.0 || change(key) > 0.0);
        }
        // Streams lie lower than the ground around them.
        let below: Vec<f32> = out.traces.iter().filter(|(k, t)| t.stream > 0.4 && weights[*k] >= 0.9).filter_map(|(k, _)| {
            let ring: Option<Vec<f32>> = [(5, 0), (-5, 0), (0, 5), (0, -5)].iter()
                .map(|(x, z)| out.heights.get(&(k.0 + x, k.1 + z)).copied()).collect();
            Some(ring?.iter().sum::<f32>() / 4.0 - out.heights[k])
        }).collect();
        let mean = below.iter().sum::<f32>() / below.len() as f32;
        println!("{} stream points, {mean:.2} m below, deepest {deepest:.1}", below.len());
        assert!(below.len() > 50 && mean > 0.3, "{} {mean}", below.len());
        // The same settings always give the same ground, another seed another.
        assert_eq!(out.heights, go(&water, &weights, &ground).heights);
        assert_ne!(out.heights, go(&Water { seed: 2, ..water }, &weights, &ground).heights);
    }

    #[test]
    fn stopped_empty_and_flat_work() {
        let (weights, ground) = hill(40.0);
        assert!(run(&Water::default(), &weights, &ground, &AtomicU32::new(0), &AtomicBool::new(true)).is_none());
        assert!(go(&Water::default(), &Heights::new(), &ground).heights.is_empty());
        // Ground that ends at the selection drains over its edge.
        let alone: Heights = weights.keys().map(|k| (*k, 5.0)).collect();
        let full: Heights = weights.keys().map(|k| (*k, 1.0)).collect();
        let out = go(&Water::default(), &full, &alone);
        assert_eq!(out.heights.len(), alone.len());
        assert!(out.heights.values().all(|h| (h - 5.0).abs() < 6.0));
    }

    /// `PARAWORLD_EROSION_PNG=<folder>` writes shaded pictures.
    #[test]
    #[ignore]
    fn erosion_pictures_and_timing() {
        let (weights, ground) = hill(254.0);
        let folder = std::env::var_os("PARAWORLD_EROSION_PNG").map(std::path::PathBuf::from);
        let sets = [("still", Water { strength: 0.0, ..Default::default() }), ("default", Water::default()),
            ("strong", Water { strength: 3.0, ..Default::default() }),
            ("wide", Water { spacing: 120.0, strength: 1.0, ..Default::default() }),
            ("settle", Water { settle: 0.5, spacing: 25.0, ..Default::default() })];
        for (name, water) in sets {
            let start = std::time::Instant::now();
            let out = go(&water, &weights, &ground);
            let (mut least, mut most) = (0.0f32, 0.0f32);
            for (k, h) in &out.heights { least = least.min(h - ground[k]); most = most.max(h - ground[k]); }
            println!("{name}: {:.2} s, {least:.1} to {most:.1} m", start.elapsed().as_secs_f32());
            let Some(folder) = &folder else { continue };
            let side = 253;
            let at = |x: i32, z: i32| out.heights[&(x - 126, z - 126)];
            let mut pixels = Vec::new();
            for z in 0..side {
                for x in 0..side * 2 {
                    if x < side {
                        let (dx, dz) = (at(x + 1, z) - at(x.max(1) - 1, z), at(x, z + 1) - at(x, z.max(1) - 1));
                        let n = Vec3::new(-dx, 4.0, -dz).normalize();
                        let v = (n.dot(Vec3::new(-0.6, 0.6, -0.5).normalize()).max(0.0) * 220.0 + 20.0) as u8;
                        pixels.extend([v, v, v]);
                    } else {
                        let t = out.traces[&(x - side - 126, z - 126)];
                        pixels.extend([t.worn, t.settled, t.stream].map(|v| (v * 255.0) as u8));
                    }
                }
            }
            image::save_buffer(folder.join(format!("{name}.png")), &pixels, side as u32 * 2, side as u32,
                image::ColorType::Rgb8).unwrap();
        }
    }
}
