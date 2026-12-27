//! The style of a piece of ground: which textures and ground colours it shows at
//! which slope and height, how they mix and how large their patches are. Measured
//! from a copy and laid on other ground, where every place gets a mix that the
//! original really has in such a spot, so contrast and variety stay.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use wildstar_formats::area::data_write::ROAD;

use crate::area_ops::{self, Heights, Key, Relief};
use crate::area_tool::{Copied, gather};
use crate::room::Room;
use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::terrain_tools::{NoiseKind, noise};

type Mix = [(u32, f32); 4];
/// Middles of the slope bands in degrees.
const SLOPES: [f32; 6] = [3.0, 11.0, 20.0, 30.0, 42.0, 58.0];
/// Bands from the lowest to the highest ground.
const LEVELS: usize = 5;
/// Mixes and colours kept of each texture in a band.
const KEPT: usize = 24;
const TEXEL: f32 = 0.5;

/// The places of a band where one texture is the strongest.
#[derive(Clone, Serialize, Deserialize)]
struct Group {
    id: u32,
    share: f32,
    /// From the least to the most of that texture.
    mixes: Vec<Mix>,
    /// From dark to light.
    colors: Vec<[u8; 3]>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Style {
    pub name: String,
    pub map: String,
    /// The ground it was measured on.
    pub low: [f32; 2],
    pub high: [f32; 2],
    /// Metres between low and high ground there.
    relief: f32,
    /// Metres of a patch of texture and of colour.
    pub patch: f32,
    pub color_patch: f32,
    bands: Vec<Vec<Group>>,
}

/// How to lay a style.
#[derive(Clone, Copy)]
pub struct Laying {
    /// 0 to 1.
    pub textures: f32,
    pub colors: f32,
    /// Metres over which the edge blends in.
    pub feather: f32,
    /// Another arrangement of the patches.
    pub seed: u32,
}

impl Default for Laying {
    fn default() -> Self { Self { textures: 1.0, colors: 1.0, feather: 12.0, seed: 0 } }
}

/// Values of the noise in order: what turns it into even shares.
static ORDER: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let mut values: Vec<f32> = (0..8192).map(|n| noise(Vec2::new((n % 91) as f32 * 7.31, (n / 91) as f32 * 9.17), 10.0, NoiseKind::Fbm)).collect();
    values.sort_by(f32::total_cmp);
    values
});

/// Patches of `size` metres, evenly spread over 0 to 1.
pub(crate) fn wave(at: Vec2, size: f32) -> f32 {
    let value = noise(at, size, NoiseKind::Fbm);
    ORDER.partition_point(|&v| v < value) as f32 / ORDER.len() as f32
}

/// Heights in order, to tell how high a place lies among the others.
struct Ranks { heights: Vec<f32>, relief: f32 }

impl Ranks {
    fn new(heights: impl Iterator<Item = f32>) -> Self {
        let mut all: Vec<f32> = heights.collect();
        all.sort_by(f32::total_cmp);
        let at = |share: f32| all.get(((all.len().max(1) - 1) as f32 * share) as usize).copied().unwrap_or(0.0);
        let relief = at(0.95) - at(0.05);
        Self { heights: (0..=64).map(|n| at(n as f32 / 64.0)).collect(), relief }
    }

    fn of(&self, height: f32) -> f32 {
        let n = self.heights.partition_point(|&h| h < height);
        if n == 0 { return 0.0; }
        if n >= self.heights.len() { return 1.0; }
        let (a, b) = (self.heights[n - 1], self.heights[n]);
        ((n - 1) as f32 + (height - a) / (b - a).max(1e-4)) / 64.0
    }
}

/// The two bands around a place and how far it is to the second.
fn between(slope: f32) -> (usize, f32) {
    let n = SLOPES.partition_point(|&s| s <= slope).clamp(1, SLOPES.len() - 1) - 1;
    (n, ((slope - SLOPES[n]) / (SLOPES[n + 1] - SLOPES[n])).clamp(0.0, 1.0))
}

fn strongest(mix: &Mix) -> Option<u32> {
    mix.iter().filter(|m| m.0 != 0 && m.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|m| m.0)
}

fn light(c: [u8; 3]) -> u32 { u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2]) }

/// Evenly picked from a sorted list, each standing for its part of it.
fn pick<T: Copy>(all: &[T]) -> Vec<T> {
    let n = all.len().min(KEPT);
    (0..n).map(|i| all[(i * 2 + 1) * all.len() / (n * 2)]).collect()
}

/// Height and slope of a piece around its middle.
fn relief_of(copied: &Copied) -> (Relief, Ranks) {
    let ground: Heights = copied.clip.points.iter().map(|(k, p)| (*k, p.0 + copied.clip.level)).collect();
    let range = area_ops::bounds(ground.keys()).map_or((Vec2::ZERO, Vec2::ZERO), |(a, b)| (area_ops::world(a), area_ops::world(b)));
    (Relief::new(&ground, range), Ranks::new(ground.values().copied()))
}

fn offset(texel: Key) -> Vec2 { (Vec2::new(texel.0 as f32, texel.1 as f32) + 0.5) * TEXEL }

/// Metres after which two places are as likely to look alike as not.
fn patch_size<T: PartialEq>(points: &HashMap<Key, T>) -> f32 {
    let step = (points.len() / 4000).max(1);
    let mut counted: Vec<&Key> = points.keys().collect();
    counted.sort_unstable();
    let from: Vec<&Key> = counted.into_iter().step_by(step).collect();
    let alike = |far: i32| {
        let (mut same, mut all) = (0u32, 0u32);
        for &&(x, z) in &from {
            for other in [(x + far, z), (x, z + far)] {
                let Some(value) = points.get(&other) else { continue };
                all += 1;
                same += u32::from(*value == points[&(x, z)]);
            }
        }
        (all > 50).then(|| same as f32 / all as f32)
    };
    let steps = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96, 128, 192];
    let seen: Vec<(i32, f32)> = steps.into_iter().map_while(|s| Some((s, alike(s)?))).collect();
    let (Some(first), Some(last)) = (seen.first(), seen.last()) else { return 12.0 };
    let half = (first.1 + last.1) / 2.0;
    seen.iter().find(|s| s.1 <= half).map_or(12.0, |s| s.0 as f32 * TEXEL)
}

impl Style {
    pub fn measure(name: String, map: String, copied: &Copied) -> Result<Self, String> {
        let (relief, ranks) = relief_of(copied);
        // Roads are drawn, not grown.
        let used: Vec<(&Key, &Mix)> = copied.textures.iter().filter(|(k, mix)| strongest(mix).is_some()
            && copied.marks.get(k).is_none_or(|m| m & ROAD == 0) && !copied.holes.contains(&area_ops::key(offset(**k)))).collect();
        if used.len() < 200 { return Err("There is too little textured ground in it to measure".into()); }
        let mut all: BTreeMap<u32, f32> = BTreeMap::new();
        for (id, share) in used.iter().flat_map(|u| u.1) { if *id != 0 { *all.entry(*id).or_default() += share; } }
        // Traces of a texture would only push others out of the 32 m cells.
        let least = used.len() as f32 * 0.004;
        let mut order: Vec<(u32, f32)> = all.into_iter().filter(|a| a.1 >= least).collect();
        order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        let place = |id: u32| order.iter().position(|o| o.0 == id);

        let mut tops: HashMap<Key, u32> = HashMap::new();
        let mut shades: HashMap<Key, u32> = HashMap::new();
        let mut found: Vec<BTreeMap<usize, (Vec<Mix>, Vec<[u8; 3]>)>> = vec![BTreeMap::new(); SLOPES.len() * LEVELS];
        for (&key, mix) in used {
            let mut mix = mix.map(|m| if place(m.0).is_some() { m } else { (0, 0.0) });
            let sum: f32 = mix.iter().map(|m| m.1).sum();
            if sum < 0.05 { continue; }
            for m in &mut mix { m.1 /= sum; }
            let (Some(top), Some((height, slope))) = (strongest(&mix), relief.at(offset(key))) else { continue };
            let (n, part) = between(slope);
            let slope = n + usize::from(part >= 0.5);
            let level = ((ranks.of(height) * LEVELS as f32) as usize).min(LEVELS - 1);
            let group = found[slope * LEVELS + level].entry(place(top).unwrap_or(0)).or_default();
            group.0.push(mix);
            if let Some(c) = copied.colors.get(&key) {
                group.1.push([c[0], c[1], c[2]]);
                shades.insert(key, light([c[0], c[1], c[2]]) / 80);
            }
            tops.insert(key, top);
        }
        let mut bands: Vec<Vec<Group>> = found.into_iter().map(|groups| {
            let all: usize = groups.values().map(|g| g.0.len()).sum();
            // A few texels say nothing about a whole band.
            if all < 40 { return Vec::new(); }
            // The commonest last.
            groups.into_iter().rev().filter(|(_, g)| g.0.len() * 200 >= all).map(|(n, (mut mixes, mut colors))| {
                let id = order[n].0;
                let of = |m: &Mix| m.iter().filter(|l| l.0 == id).map(|l| l.1).sum::<f32>();
                mixes.sort_by(|a, b| of(a).total_cmp(&of(b)));
                colors.sort_by_key(|c| light(*c));
                Group { id, share: mixes.len() as f32 / all as f32, mixes: pick(&mixes), colors: pick(&colors) }
            }).collect()
        }).collect();
        // Ground the original does not have takes the nearest band, first of the same slope.
        let filled: Vec<usize> = (0..bands.len()).filter(|&i| !bands[i].is_empty()).collect();
        if filled.is_empty() { return Err("There is too little textured ground in it to measure".into()); }
        for i in 0..bands.len() {
            if bands[i].is_empty() {
                let near = filled.iter().min_by_key(|&&f| (f / LEVELS).abs_diff(i / LEVELS) * 3 + (f % LEVELS).abs_diff(i % LEVELS));
                bands[i] = bands[*near.unwrap()].clone();
            }
        }
        for band in &mut bands {
            let all: f32 = band.iter().map(|g| g.share).sum();
            for group in band { group.share /= all; }
        }
        let (low, high) = area_ops::bounds(copied.clip.points.keys()).unwrap_or_default();
        let (low, high) = (copied.clip.centre + area_ops::world(low), copied.clip.centre + area_ops::world(high));
        // The widest waves of the noise are about four patches long.
        Ok(Self { name, map, low: low.to_array(), high: high.to_array(), relief: ranks.relief, patch: patch_size(&tops).clamp(2.0, 60.0),
            color_patch: patch_size(&shades).clamp(2.0, 60.0), bands })
    }

    /// The textures it uses with their share of the ground it knows.
    pub fn textures(&self) -> Vec<u32> {
        let ids: std::collections::BTreeSet<u32> = self.bands.iter().flatten().flat_map(|g| g.mixes.iter().flatten())
            .filter(|m| m.0 != 0 && m.1 > 0.0).map(|m| m.0).collect();
        ids.into_iter().collect()
    }

    /// What it shows on ground of this height (0 lowest, 1 highest) and slope.
    fn at(&self, at: Vec2, rank: f32, slope: f32, seed: u32) -> (Mix, Option<[u8; 3]>) {
        let far = Vec2::new((seed % 97) as f32 * 131.0, (seed % 89) as f32 * 173.0);
        let mut spots: Vec<(u32, f32)> = Vec::with_capacity(8);
        let mut spot = |id: u32| match spots.iter().find(|s| s.0 == id) {
            Some(s) => s.1,
            None => {
                let value = wave(at + far + Vec2::new((id % 61) as f32 * 97.0, (id % 53) as f32 * 71.0), self.patch * 4.0);
                spots.push((id, value));
                value
            }
        };
        // Not the same patches for the colour.
        let tone = wave(at + far + Vec2::new(911.0, -577.0), self.color_patch * 4.0);
        let (s, to) = between(slope);
        let level = (rank * LEVELS as f32 - 0.5).clamp(0.0, (LEVELS - 1) as f32);
        let (l, up) = ((level as usize).min(LEVELS - 2), level - (level as usize).min(LEVELS - 2) as f32);
        let mut mixed: Vec<(u32, f32)> = Vec::with_capacity(12);
        let (mut color, mut colored) = (Vec3::ZERO, 0.0);
        for (ds, dl, weight) in [(0, 0, (1.0 - to) * (1.0 - up)), (1, 0, to * (1.0 - up)), (0, 1, (1.0 - to) * up), (1, 1, to * up)] {
            if weight < 0.01 { continue; }
            let band = &self.bands[(s + ds) * LEVELS + l + dl];
            // The rare ones first, each in patches of its own; the last one is the ground between them.
            let mut left = 1.0;
            for (n, group) in band.iter().enumerate() {
                let limit = if n + 1 == band.len() { 1.0 } else { (group.share / left).min(1.0) };
                let own = spot(group.id);
                if own >= limit { left = (left - group.share).max(1e-4); continue; }
                // Purest in the middle of its patch.
                let pure = 1.0 - own / limit.max(1e-4);
                let mix = &group.mixes[((pure * group.mixes.len() as f32) as usize).min(group.mixes.len() - 1)];
                for &(id, share) in mix.iter().filter(|m| m.1 > 0.0) {
                    match mixed.iter_mut().find(|m| m.0 == id) { Some(m) => m.1 += share * weight, None => mixed.push((id, share * weight)) }
                }
                if !group.colors.is_empty() {
                    let place = tone * (group.colors.len() - 1) as f32;
                    let get = |n: usize| Vec3::from_array(group.colors[n.min(group.colors.len() - 1)].map(f32::from));
                    color += get(place as usize).lerp(get(place as usize + 1), place.fract()) * weight;
                    colored += weight;
                }
                break;
            }
        }
        mixed.sort_by(|a, b| b.1.total_cmp(&a.1));
        mixed.truncate(4);
        let sum: f32 = mixed.iter().map(|m| m.1).sum();
        let mix = std::array::from_fn(|i| mixed.get(i).map_or((0, 0.0), |m| (m.0, m.1 / sum.max(1e-4))));
        (mix, (colored > 0.0).then(|| (color / colored).to_array().map(|c| c.round() as u8)))
    }

    /// Almost level ground has no peaks and valleys to tell apart.
    fn rank(&self, ranks: &Ranks, height: f32) -> f32 {
        let trust = (ranks.relief / (self.relief * 0.4).max(0.5)).min(1.0);
        0.5 + (ranks.of(height) - 0.5) * trust
    }

    /// Lay it on the points as part of a stroke. Says whether something changed.
    pub fn lay(&self, points: &HashSet<Key>, how: Laying, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> bool {
        let Some((low, high)) = area_ops::bounds(points) else { return false };
        let range = (area_ops::world(low) - 1.0, area_ops::world(high) + 1.0);
        let ground = gather((area_ops::key(range.0 - 6.0), area_ops::key(range.1 + 6.0)), edit, paint, streaming);
        let ranks = Ranks::new(points.iter().filter_map(|k| ground.get(k).copied()));
        let relief = Relief::new(&ground, range);
        let edge = Relief::new(&area_ops::weights(points, how.feather), range);
        let mut any = false;
        let place = |at: Vec2| {
            if !points.contains(&area_ops::key(at)) { return None; }
            let ((height, slope), (share, _)) = (relief.at(at)?, edge.at(at)?);
            let (mix, color) = self.at(at, self.rank(&ranks, height), slope, how.seed);
            Some((mix, color, share))
        };
        // What remains of the old ground in a cell keeps its textures, or it would change up to the line of the cell.
        let room = if how.textures > 0.0 {
            Room::plan(range, edit, paint, streaming, &|at| place(at).map(|f| (f.0, f.2 * how.textures)), &|_, old, new| old * 4.0 + new)
        } else { Room::default() };
        streaming.for_tiles(range, edit, paint, &mut |edit, paint| {
            let corner = edit.origin - 256.0;
            let (from, to) = (((range.0 - corner) / TEXEL).floor().max(Vec2::ZERO), ((range.1 - corner) / TEXEL).ceil().min(Vec2::splat(1024.0)));
            if from.cmpge(to).any() { return (false, false); }
            let (left, top, wide, tall) = (from.x as usize, from.y as usize, (to.x - from.x) as usize, (to.y - from.y) as usize);
            let mut found: Vec<Option<(Mix, Option<[u8; 3]>, f32)>> = vec![None; wide * tall];
            let rows = tall.div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()));
            std::thread::scope(|scope| for (part, chunk) in found.chunks_mut(rows * wide).enumerate() {
                let place = &place;
                scope.spawn(move || for (i, out) in chunk.iter_mut().enumerate() {
                    let at = corner + (Vec2::new((left + i % wide) as f32, (top + part * rows + i / wide) as f32) + 0.5) * TEXEL;
                    *out = place(at);
                });
            });
            let get = |at: Vec2| {
                let p = (at - corner) / TEXEL;
                let (x, z) = ((p.x as usize).checked_sub(left)?, (p.y as usize).checked_sub(top)?);
                if x >= wide || z >= tall { return None; }
                found[z * wide + x]
            };
            let mut changed = false;
            if how.textures > 0.0 { changed |= paint.write_texels(range, &|at| get(at).map(|f| room.fit(at, (f.0, f.2 * how.textures)))); }
            if how.colors > 0.0 {
                changed |= paint.write_colors(range, &|at| get(at).and_then(|f| f.1.map(|[r, g, b]| ([r, g, b, 0], f.2 * how.colors))));
            }
            paint.end();
            any |= changed;
            (false, changed)
        });
        any
    }

    /// The same ground with this style instead of its own, to see how well it was learnt.
    pub fn dress(&self, copied: &Copied) -> Copied {
        let (relief, ranks) = relief_of(copied);
        let mut new = Copied { clip: copied.clip.clone(), ..Default::default() };
        for &key in copied.textures.keys() {
            let at = copied.clip.centre + offset(key);
            let Some((height, slope)) = relief.at(offset(key)) else { continue };
            let (mix, color) = self.at(at, self.rank(&ranks, height), slope, 0);
            new.textures.insert(key, mix);
            if let Some([r, g, b]) = color { new.colors.insert(key, [r, g, b, 0]); }
        }
        new
    }
}

/// How alike two pieces of ground look, in numbers.
pub struct Likeness {
    /// Texture, percent in the first and in the second.
    pub textures: Vec<(u32, f32, f32)>,
    /// Percent of the ground that shows the same textures, wherever they lie.
    pub same: f32,
    /// Mean ground colour and how far its brightness spreads.
    pub colors: [([u8; 3], f32); 2],
}

impl Likeness {
    pub fn new(a: &Copied, b: &Copied) -> Self {
        let shares = |c: &Copied| {
            let mut sum: BTreeMap<u32, f32> = BTreeMap::new();
            for (id, share) in c.textures.values().flatten().filter(|l| l.0 != 0) { *sum.entry(*id).or_default() += share; }
            let all: f32 = sum.values().sum::<f32>().max(1e-4);
            sum.values_mut().for_each(|v| *v *= 100.0 / all);
            sum
        };
        let color = |c: &Copied| {
            let n = c.colors.len().max(1) as f32;
            let mean = c.colors.values().map(|v| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32)).sum::<Vec3>() / n;
            let tone = |v: Vec3| v.dot(Vec3::new(0.3, 0.6, 0.1));
            let spread = (c.colors.values().map(|v| (tone(Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32)) - tone(mean)).powi(2)).sum::<f32>() / n).sqrt();
            (mean.to_array().map(|v| v.round() as u8), spread)
        };
        let (first, second) = (shares(a), shares(b));
        let ids: std::collections::BTreeSet<u32> = first.keys().chain(second.keys()).copied().collect();
        let get = |m: &BTreeMap<u32, f32>, id| m.get(&id).copied().unwrap_or(0.0);
        let mut textures: Vec<(u32, f32, f32)> = ids.into_iter().map(|id| (id, get(&first, id), get(&second, id))).collect();
        textures.sort_by(|a, b| (b.1.max(b.2)).total_cmp(&a.1.max(a.2)));
        Self { same: textures.iter().map(|t| t.1.min(t.2)).sum(), textures, colors: [color(a), color(b)] }
    }
}

/// Two pieces side by side, seen from above with the light from the north west.
pub fn pair(a: (&Copied, &crate::slice_view::Look), b: (&Copied, &crate::slice_view::Look), side: u32) -> image::RgbImage {
    const GAP: u32 = 8;
    let size = |c: &Copied| {
        let (low, high) = area_ops::bounds(c.clip.points.keys()).unwrap_or_default();
        (area_ops::world(low), area_ops::world(high) - area_ops::world(low))
    };
    // Both in the same scale.
    let step = [size(a.0).1, size(b.0).1].iter().map(|s| s.max_element()).fold(1.0, f32::max) / side as f32;
    let mut sheet = image::RgbImage::from_pixel(side * 2 + GAP, side, image::Rgb([26; 3]));
    for (n, (copied, look)) in [a, b].into_iter().enumerate() {
        let (low, _) = size(copied);
        for z in 0..side {
            for x in 0..side {
                let at = low + (Vec2::new(x as f32, z as f32) + 0.5) * step;
                let Some(color) = look.colour(at) else { continue };
                let (kx, kz) = area_ops::key(at);
                let height = |x, z| copied.clip.points.get(&(x, z)).map(|p| p.0);
                let Some(here) = height(kx, kz) else { continue };
                let near = |x, z| height(x, z).unwrap_or(here);
                let rise = (near(kx + 1, kz) - near(kx - 1, kz) + near(kx, kz + 1) - near(kx, kz - 1)) / 4.0;
                let light = (1.0 + rise * 0.6).clamp(0.5, 1.4);
                sheet.put_pixel(x + n as u32 * (side + GAP), z, image::Rgb(color.map(|c| (f32::from(c) * light).min(255.0) as u8)));
            }
        }
    }
    sheet
}

fn folder() -> Option<PathBuf> { Some(crate::chunk_file::folder()?.with_file_name("styles")) }

fn file(name: &str) -> Option<PathBuf> {
    Some(folder()?.join(crate::chunk_file::file_name(name)).with_extension("style"))
}

/// All kept styles and those of the parts folder, by name.
pub fn library() -> Vec<Style> {
    let mut all: Vec<Style> = folder().map(|f| crate::parts::below(&f, "style")).unwrap_or_default().into_iter()
        .chain(crate::parts::files("Styles", "style"))
        .filter_map(|p| serde_json::from_slice::<Style>(&std::fs::read(p).ok()?).ok()).filter(Style::sound).collect();
    // The user's own come first and hide a part of the same name.
    all.sort_by_key(|s| s.name.to_lowercase());
    all.dedup_by(|b, a| a.name.eq_ignore_ascii_case(&b.name));
    all
}

impl Style {
    /// A damaged or foreign file must not stop the editor.
    pub(crate) fn sound(&self) -> bool {
        self.bands.len() == SLOPES.len() * LEVELS && self.bands.iter().all(|b| !b.is_empty() && b.iter().all(|g| !g.mixes.is_empty()))
            && self.patch.is_finite() && self.color_patch.is_finite() && self.relief.is_finite()
    }

    pub fn keep(&self) -> Result<(), String> {
        let path = file(&self.name).ok_or("There is no folder for styles")?;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, serde_json::to_vec(self).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn forget(&self) -> Result<(), String> {
        std::fs::remove_file(file(&self.name).ok_or("There is no folder for styles")?).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hill with grass below, snow on top and rock where it is steep.
    fn hill() -> Copied {
        let middle = Vec2::new(620.0, -1300.0);
        let ground: Heights = area_ops::rectangle(middle - 80.0, middle + 80.0).into_iter()
            .map(|k| (k, 60.0 / (1.0 + (((area_ops::world(k) - middle).length() - 40.0) / 6.0).exp()))).collect();
        let keys: HashSet<Key> = ground.keys().copied().collect();
        let weights = area_ops::weights(&keys, 0.0);
        let clip = area_ops::Clip::copy(&keys, &weights, &ground).unwrap();
        let mut hill = Copied { clip, ..Default::default() };
        let (relief, _) = relief_of(&hill);
        for z in -160..160 {
            for x in -160..160 {
                let Some((height, slope)) = relief.at(offset((x, z))) else { continue };
                let (id, tone) = if slope > 35.0 { (3, 90) } else if height > 30.0 { (2, 200) } else { (1, 120) };
                hill.textures.insert((x, z), [(id, 0.8), (1, 0.2), (0, 0.0), (0, 0.0)]);
                hill.colors.insert((x, z), [tone, tone, tone, 0]);
            }
        }
        hill
    }

    #[test]
    fn a_style_is_learnt_and_laid_on_the_same_ground() {
        let hill = hill();
        let style = Style::measure("Hill".into(), "Test".into(), &hill).unwrap();
        assert_eq!(style.textures(), [1, 2, 3]);
        let new = style.dress(&hill);
        let like = Likeness::new(&hill, &new);
        assert!(like.same > 90.0, "{} {:?}", like.same, like.textures);
        for c in 0..3 { assert!(like.colors[0].0[c].abs_diff(like.colors[1].0[c]) < 10, "{:?}", like.colors); }
        // Rock where it is steep, snow on top.
        assert_eq!(strongest(&new.textures[&(0, 0)]), Some(2));
        assert_eq!(strongest(&new.textures[&(80, 0)]), Some(3));
        assert_eq!(strongest(&new.textures[&(150, 0)]), Some(1));
    }

    #[test]
    fn roads_are_left_out_and_files_come_back() {
        let mut hill = hill();
        for x in -160..160 { for z in 0..12 { hill.textures.insert((x, z), [(9, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]); hill.marks.insert((x, z), ROAD); } }
        let style = Style::measure("Hill".into(), "Test".into(), &hill).unwrap();
        assert!(!style.textures().contains(&9));
        let back: Style = serde_json::from_slice(&serde_json::to_vec(&style).unwrap()).unwrap();
        assert!(back.sound() && back.textures() == style.textures());
        assert!(!Style { bands: Vec::new(), ..back }.sound());
        assert!(Style::measure(String::new(), String::new(), &Copied::default()).is_err());
    }

    #[test]
    fn noise_is_spread_evenly() {
        let mut parts = [0; 4];
        for n in 0..4000 { parts[(wave(Vec2::new((n % 60) as f32 * 5.3, (n / 60) as f32 * 4.7), 9.0) * 3.999) as usize] += 1; }
        assert!(parts.iter().all(|&p| (700..1300).contains(&p)), "{parts:?}");
    }
}
