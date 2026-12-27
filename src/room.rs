//! A cell of 32 m holds four textures. Where new ones and the old ground need more, one that
//! is dropped inside the cell ends in a straight line. A `Room` finds those cells before
//! anything is laid, so that what has no room there fades out in the cells around.
use std::collections::HashMap;

use bevy::prelude::*;

use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;

const CELL: f32 = 32.0;
/// Looks across a cell.
const STEP: usize = 16;

pub type Mix = [(u32, f32); 4];

/// What every full cell at a corner shows, and the strongest new texture among it.
struct Corner { kept: Vec<u32>, main: Option<u32> }

#[derive(Default)]
pub struct Room(HashMap<(i32, i32), Corner>);

/// Weight for `Room::plan`: old ground that still shows keeps its place, because only new textures
/// fade towards a full cell; an old one that is dropped would end in a straight line. A new texture
/// that covers much of the cell counts the same. The shares are sums over all looks at a cell.
pub fn weigh_old_first(_: u32, old: f32, new: f32) -> f32 {
    let looks = (STEP * STEP) as f32;
    old + new + if old > looks * 0.01 || new > looks * 0.25 { looks * 4.0 } else { 0.0 }
}

const AROUND: [(i32, i32); 4] = [(0, 0), (1, 0), (0, 1), (1, 1)];

impl Room {
    /// `source` is what will be laid and how far it covers. `weight` says how much a texture matters for
    /// the share the old ground keeps of it and the share that is new.
    pub fn plan(range: (Vec2, Vec2), edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
        source: &dyn Fn(Vec2) -> Option<(Mix, f32)>, weight: &dyn Fn(u32, f32, f32) -> f32) -> Self {
        let mut room = Self::default();
        let mut news: HashMap<(i32, i32), Vec<(u32, f32)>> = HashMap::new();
        streaming.for_tiles(range, edit, paint, &mut |edit, paint| {
            let corner = edit.origin - 256.0;
            let first = ((range.0 - corner) / CELL).floor().max(Vec2::ZERO).as_ivec2();
            let last = ((range.1 - corner) / CELL).ceil().min(Vec2::splat(16.0)).as_ivec2();
            for z in first.y..last.y { for x in first.x..last.x {
                let from = corner + Vec2::new(x as f32, z as f32) * CELL;
                let mut found: Vec<(u32, f32, f32)> = Vec::new();
                let mut add = |id: u32, old: f32, new: f32| if id != 0 && old + new > 0.0 {
                    match found.iter_mut().find(|f| f.0 == id) { Some(f) => { f.1 += old; f.2 += new; } None => found.push((id, old, new)) }
                };
                for i in 0..STEP * STEP {
                    let at = from + (Vec2::new((i % STEP) as f32, (i / STEP) as f32) + 0.5) * CELL / STEP as f32;
                    let new = source(at);
                    let left = 1.0 - new.map_or(0.0, |n| n.1);
                    for (id, share) in paint.texel_at(at).into_iter().flatten() { add(id, share * left, 0.0); }
                    if let Some((layers, blend)) = new { for (id, share) in layers { add(id, 0.0, share * blend); } }
                }
                let key = (from / CELL).round().as_ivec2();
                news.insert((key.x, key.y), found.iter().filter(|f| f.2 > 0.0).map(|f| (f.0, f.2)).collect());
                if found.len() <= 4 { continue; }
                let mut ranked: Vec<(u32, f32)> = found.into_iter().map(|(id, old, new)| (id, weight(id, old, new))).collect();
                ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
                for at in AROUND {
                    let kept: Vec<u32> = ranked[..4].iter().map(|r| r.0).collect();
                    room.0.entry((key.x + at.0, key.y + at.1)).and_modify(|c| c.kept.retain(|id| kept.contains(id)))
                        .or_insert_with(|| Corner { kept: kept.clone(), main: None });
                }
            } }
            (false, false)
        });
        for (at, corner) in &mut room.0 {
            let mut sum: Vec<(u32, f32)> = Vec::new();
            for &(id, share) in AROUND.iter().filter_map(|a| news.get(&(at.0 - a.0, at.1 - a.1))).flatten().filter(|n| corner.kept.contains(&n.0)) {
                match sum.iter_mut().find(|s| s.0 == id) { Some(s) => s.1 += share, None => sum.push((id, share)) }
            }
            corner.main = sum.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))).map(|s| s.0);
        }
        room
    }

    /// How much of a texture has room at a place, 0 to 1.
    pub fn share(&self, at: Vec2, id: u32) -> f32 {
        if self.0.is_empty() { return 1.0; }
        let p = at / CELL;
        let (base, part) = (p.floor(), p - p.floor());
        let get = |x: i32, z: i32| if self.0.get(&(base.x as i32 + x, base.y as i32 + z)).is_some_and(|c| !c.kept.contains(&id)) { 0.0 } else { 1.0f32 };
        let (top, low) = (get(0, 0).lerp(get(1, 0), part.x), get(0, 1).lerp(get(1, 1), part.x));
        top.lerp(low, part.y)
    }

    /// A mix of what has room. The strongest texture of the cells around stands in for the
    /// rest; the old ground stays only where none of the new ones has room.
    pub fn fit(&self, at: Vec2, (layers, blend): (Mix, f32)) -> (Mix, f32) {
        if self.0.is_empty() { return (layers, blend); }
        let before: f32 = layers.iter().map(|l| l.1).sum();
        let mut fits: Vec<(u32, f32)> = layers.iter().map(|&(id, share)| (id, share * self.share(at, id))).filter(|l| l.1 > 0.0).collect();
        let missing = before - fits.iter().map(|l| l.1).sum::<f32>();
        if missing <= before * 0.001 { return (layers, blend); }
        let p = at / CELL;
        let (base, part) = (p.floor(), p - p.floor());
        for (x, z) in AROUND {
            let near = if x == 1 { part.x } else { 1.0 - part.x } * if z == 1 { part.y } else { 1.0 - part.y };
            // A corner without an entry takes everything; the others fill in for it.
            let Some(id) = self.0.get(&(base.x as i32 + x, base.y as i32 + z)).and_then(|c| c.main) else { continue };
            match fits.iter_mut().find(|f| f.0 == id) { Some(f) => f.1 += missing * near, None => fits.push((id, missing * near)) }
        }
        fits.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        fits.truncate(4);
        let after: f32 = fits.iter().map(|l| l.1).sum();
        if after <= before * 0.001 { return (layers, 0.0); }
        (std::array::from_fn(|i| fits.get(i).map_or((0, 0.0), |f| (f.0, f.1 * before / after))), blend * (after / before / 0.3).min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_ground_that_shows_keeps_its_place() {
        // A little of an old road beats a new detail, but not the new main texture.
        assert!(weigh_old_first(1, 6.0, 0.0) > weigh_old_first(2, 0.0, 50.0));
        assert!(weigh_old_first(1, 6.0, 0.0) < weigh_old_first(2, 0.0, 120.0));
        // Remains nobody sees make room.
        assert!(weigh_old_first(1, 1.0, 0.0) < weigh_old_first(2, 0.0, 20.0));
    }

    #[test]
    fn what_has_no_room_is_replaced_without_a_line() {
        let mut room = Room::default();
        for at in AROUND { room.0.insert(at, Corner { kept: vec![3], main: Some(3) }); }
        let mix = [(7, 0.6), (3, 0.4), (0, 0.0), (0, 0.0)];
        // Inside the full cell only the other one is left.
        let (inside, blend) = room.fit(Vec2::splat(16.0), (mix, 0.8));
        assert_eq!((inside[0].0, blend), (3, 0.8));
        assert!((inside[0].1 - 1.0).abs() < 1e-5 && inside[1].1 == 0.0);
        // Beside it, it comes back bit by bit.
        let seven = |x: f32| room.fit(Vec2::new(x, 16.0), (mix, 1.0)).0.iter().filter(|l| l.0 == 7).map(|l| l.1).sum::<f32>();
        assert!(seven(32.01) < 0.01 && (seven(48.0) - 0.35).abs() < 0.01 && (seven(65.0) - 0.6).abs() < 0.01, "{} {} {}", seven(32.01), seven(48.0), seven(65.0));
        // Nothing new fits: the old ground stays.
        room.0.values_mut().for_each(|c| (c.kept, c.main) = (vec![1], None));
        assert_eq!(room.fit(Vec2::splat(16.0), (mix, 1.0)).1, 0.0);
    }
}
