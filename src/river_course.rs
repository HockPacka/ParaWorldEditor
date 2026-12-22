//! The way water would take from a point, as points for the path tool.
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use bevy::prelude::*;

use crate::area_ops;
use crate::patch::Patch;

/// Metres a river drops per metre at least.
pub const FALL: f32 = 0.002;

/// Cost in tenths of a metre, so it can be ordered.
type Entry = Reverse<(i64, u32)>;

/// Heights along the line never rise, and fall a little everywhere. Returns
/// how deep this cuts into the ground at most.
pub fn downhill(points: &mut [Vec3]) -> f32 {
    let mut cut = 0.0f32;
    for i in 1..points.len() {
        let limit = points[i - 1].y - FALL * points[i - 1].xz().distance(points[i].xz());
        cut = cut.max(points[i].y - limit);
        points[i].y = points[i].y.min(limit);
    }
    cut.max(0.0)
}

/// Let the line end in the first dip it could only leave through a cut deeper
/// than `most`. Returns whether it does.
pub fn end_in_dip(points: &mut Vec<Vec3>, most: f32) -> bool {
    let mut lowest = 0;
    for i in 1..points.len() {
        if points[i].y < points[lowest].y { lowest = i; }
        if points[i].y > points[lowest].y + most && lowest > 0 {
            points.truncate(lowest + 1);
            return true;
        }
    }
    false
}

/// Follow the ground down from `from`: to `to`, or as far as the loaded map
/// goes. Dips are left over their lowest rim. The heights are those of the ground.
pub fn find(ground: &Patch, from: Vec2, to: Option<Vec2>) -> Option<Vec<Vec3>> {
    let side = ground.side;
    let index = |at: Vec2| {
        let key = area_ops::key(at);
        let (x, z) = (key.0 - ground.low.0, key.1 - ground.low.1);
        ((0..side as i32).contains(&x) && (0..side as i32).contains(&z)).then(|| z as usize * side + x as usize)
            .filter(|&i| !ground.now[i].is_nan())
    };
    let start = index(from)?;
    let goal = match to { Some(to) => Some(index(to)?), None => None };
    let near = |i: usize| {
        let (x, z) = ((i % side) as i32, (i / side) as i32);
        [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)].into_iter().filter_map(move |(dx, dz)| {
            let (nx, nz) = (x + dx, z + dz);
            ((0..side as i32).contains(&nx) && (0..side as i32).contains(&nz))
                .then(|| (nz as usize * side + nx as usize, if dx != 0 && dz != 0 { 2.83f32 } else { 2.0 }))
        })
    };
    // How far ground close by stands above a point: rivers keep off the walls,
    // so that their banks do not cut into them.
    let mut walls = vec![f32::NAN; side * side];
    let mut wall = |i: usize| {
        if walls[i].is_nan() {
            let (x, z) = ((i % side) as i32, (i / side) as i32);
            walls[i] = 0.0;
            for dz in -4..=4 {
                for dx in -4..=4 {
                    let (nx, nz) = (x + dx, z + dz);
                    if !(0..side as i32).contains(&nx) || !(0..side as i32).contains(&nz) { continue; }
                    // NaN never wins against a number.
                    walls[i] = walls[i].max(ground.now[nz as usize * side + nx as usize] - ground.now[i] - 4.0);
                }
            }
        }
        walls[i]
    };
    let mut parent = vec![u32::MAX; side * side];
    let mut best = vec![i64::MAX; side * side];
    let mut heap: BinaryHeap<Entry> = BinaryHeap::new();
    best[start] = 0;
    parent[start] = start as u32;
    heap.push(Reverse((0, start as u32)));
    let mut end = None;
    while let Some(Reverse((cost, i))) = heap.pop() {
        let i = i as usize;
        if cost > best[i] { continue; }
        let edge = near(i).filter(|&(n, _)| !ground.now[n].is_nan()).count() < 8;
        if goal.map_or(edge && i != start, |goal| goal == i) { end = Some(i); break; }
        for (n, distance) in near(i) {
            if ground.now[n].is_nan() { continue; }
            let next = if goal.is_some() {
                // A way round is worth it as long as it saves climbing.
                let climb = (ground.now[n] - ground.now[i]).max(0.0);
                cost + ((distance * (1.0 + wall(n).min(10.0) * 0.4) + climb * 40.0) * 10.0) as i64
            } else {
                // Water rises until it finds the lowest way out.
                let level = (ground.now[n] * 1000.0) as i64;
                if parent[n] != u32::MAX { continue; }
                level
            };
            if goal.is_none() || next < best[n] {
                best[n] = next;
                parent[n] = i as u32;
                heap.push(Reverse((next, n as u32)));
            }
        }
    }
    let mut way = vec![end?];
    while *way.last()? != start { way.push(parent[*way.last()?] as usize); }
    way.reverse();
    let at = |i: usize| Vec2::new((ground.low.0 + (i % side) as i32) as f32, (ground.low.1 + (i / side) as i32) as f32) * 2.0;
    // Corners of the grid are rounded off; both ends stay.
    let smooth = |k: usize| {
        let round = |reach: usize| way[k - reach..=k + reach].iter().map(|&i| at(i)).sum::<Vec2>() / (2 * reach + 1) as f32;
        let most = 5.min(k).min(way.len() - 1 - k);
        // Rounding must not lead over higher ground.
        (1..=most).rev().map(round)
            .find(|&p| index(p).is_some_and(|i| ground.now[i] < ground.now[way[k]] + 0.5)).unwrap_or(at(way[k]))
    };
    let every = 12.max(way.len() / 80);
    let mut picks: Vec<usize> = (0..way.len()).step_by(every).collect();
    if way.len() - 1 - picks[picks.len() - 1] < every / 2 && picks.len() > 1 { picks.pop(); }
    picks.push(way.len() - 1);
    picks.dedup();
    Some(picks.into_iter().map(|k| {
        let p = smooth(k);
        let height = index(p).map_or(ground.now[way[k]], |i| ground.now[i]);
        Vec3::new(p.x, height, p.y)
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_river_ends_in_a_deep_dip_but_leaves_a_shallow_one() {
        let line = |heights: &[f32]| heights.iter().enumerate().map(|(i, &y)| Vec3::new(i as f32 * 20.0, y, 0.0)).collect::<Vec<_>>();
        let mut deep = line(&[40.0, 20.0, 5.0, 9.0, 25.0, 3.0]);
        assert!(end_in_dip(&mut deep, 6.0) && deep.len() == 3);
        let mut shallow = line(&[40.0, 20.0, 5.0, 9.0, 3.0]);
        assert!(!end_in_dip(&mut shallow, 6.0) && shallow.len() == 5);
    }

    /// A slope falling towards +X with a wall across it that has one gap, and a
    /// pit before the wall.
    fn ground() -> Patch {
        let mut patch = Patch::new((0, 0), 129);
        for i in 0..129 * 129 {
            let (x, z) = ((i % 129) as f32 * 2.0, (i / 129) as f32 * 2.0);
            let wall = if (x - 130.0).abs() < 8.0 && (z - 200.0).abs() > 12.0 { 30.0 } else { 0.0 };
            let pit = 12.0 * (1.0 - Vec2::new(x - 70.0, z - 60.0).length() / 25.0).max(0.0);
            patch.put(i, 60.0 - x * 0.2 + wall - pit, 0.0, 0.0, 1.0);
        }
        patch
    }

    #[test]
    fn a_river_goes_through_the_gap_and_never_climbs() {
        let ground = ground();
        for to in [None, Some(Vec2::new(240.0, 60.0))] {
            let mut way = find(&ground, Vec2::new(20.0, 60.0), to).unwrap();
            assert_eq!(way[0].xz(), Vec2::new(20.0, 60.0));
            if let Some(to) = to {
                assert_eq!(way.last().unwrap().xz(), to);
                let samples = crate::terrain_tools::spline(&way);
                let at_wall = samples.iter().find(|p| p.x >= 130.0).unwrap();
                assert!((at_wall.z - 200.0).abs() < 10.0, "crosses the wall at {at_wall}");
            }
            let cut = downhill(&mut way);
            assert!(cut < 13.0, "{cut}");
            assert!(way.windows(2).all(|w| w[1].y < w[0].y));
        }
    }
}
