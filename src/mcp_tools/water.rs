//! Water for AI clients: lakes that fill a hollow or a basin dug for them,
//! rivers with bed and banks, and changes to the water that is there.
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use bevy::prelude::*;
use serde_json::{Value, json};
use wildstar_formats::area::WaterBody;
use wildstar_formats::area::water_write::{CellWater, Points, WaterStyle, tile_origin};

use super::shape::{Done, beside, even_edge, given, grade, region, with_place};
use super::{Line, World, number, place, text, tool, within};
use crate::area_ops::{self, Heights, Key};
use crate::mcp::Answer;
use crate::terrain_tools;

/// Names of `WaterStyle::presets`, in its order.
const KINDS: [&str; 6] = ["pond", "lake", "river", "rapids", "poison", "tar"];
/// Points one lake may cover, 1.4 square kilometres.
const MOST: usize = 360_000;

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let kind = |about: &str| json!({"type": "string", "enum": KINDS, "description": about});
    let line = json!({"type": "array", "minItems": 2, "maxItems": 500, "description": "Middle of the river from its source to its mouth as [x, z]; \
        heights given as a third number are ignored", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}});
    let like = |more: Value| {
        let mut all = json!({"like_x": n("Take the look of the water at this place instead of kind"), "like_z": n("The same place")});
        all.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
        all
    };
    vec![
        tool("make_lake", "Make a lake, one undo step. With x and z the hollow around that place is filled as high as it holds. With area, outline or points \
            and radius a basin is dug first and then filled. Water only lies where the ground is lower and never runs over a rim.", with_place(like(json!({
            "x": n("Place in a hollow to fill"), "z": n("Place in a hollow to fill"), "level": n("Height of the water, default as high as the rim allows"),
            "most_area": n("Square metres a filled hollow may cover, 100 to 1400000, default 90000"),
            "depth": n("Metres of the dug basin, 0.5 to 80, default 6"), "shore": n("Metres from the edge of the basin to its full depth, 4 to 200, default 20"),
            "natural": n("How uneven the edge of the basin is, 0 to 1, default 0.5"), "kind": kind("Look, default lake; pond for small ones")}))), &[], false, false),
        tool("make_river", "Dig a river bed along a line and let water flow in it, one undo step. The water always runs down from the first point to the last. \
            Make lakes first: a river that begins or ends in one takes its height and joins it. Points come from find_river_course or are your own.",
            like(json!({"points": line, "width": n("Metres of the bed, 2 to 100, default 8"),
            "widths": {"type": "array", "maxItems": 500, "items": {"type": "number"}, "description": "Instead: a width for each point, for example wider downstream"},
            "depth": n("Metres from the bank to the bed, 1 to 30, default 2.5"), "below": n("Metres from the bank to the water, 0.2 to 20, default 0.6"),
            "bank": n("Metres over which the banks rise, 2 to 100, default 8"), "even": n("Metres over which steps of the ground are evened out, 0 to 200, default 20"),
            "kind": kind("Look, default river; rapids for steep ones")})), &["points"], false, false),
        tool("list_water", "Lakes and rivers with their place, height and kind.", json!({"x": n("Centre, default all loaded ground"), "z": n("Centre"),
            "radius": n("Metres, default 300")}), &[], true, false),
        tool("change_water", "Give a whole lake or river another look, one undo step.", like(json!({"x": n("A place on it"), "z": n("A place on it"),
            "kind": kind("New look")})), &["x", "z"], false, false),
        tool("remove_water", "Take water away, one undo step; the ground stays. With x and z the whole lake or river there, with a place only the water in it.",
            with_place(json!({"x": n("A place on it"), "z": n("A place on it")})), &[], false, false),
    ]
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool { matches!(name, "make_lake" | "make_river" | "list_water" | "change_water" | "remove_water") }

fn tenth(v: f32) -> f64 { (f64::from(v) * 10.0).round() / 10.0 + 0.0 }
fn around((x, z): Key) -> [Key; 4] { [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)] }
fn snap(v: f32) -> i32 { (v / 2.0).round() as i32 }

/// Ordered by height, the lowest first out of a heap.
#[derive(PartialEq)]
struct Low(f32, Key);
impl Eq for Low {}
impl PartialOrd for Low { fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) } }
impl Ord for Low { fn cmp(&self, other: &Self) -> std::cmp::Ordering { self.0.total_cmp(&other.0).then(self.1.cmp(&other.1)) } }

/// Let water rise from `start`. Returns the highest level that covers no more than
/// `most` points and stays on known ground, and where it would run over.
fn highest(ground: &dyn Fn(Key) -> Option<f32>, start: Key, most: usize) -> Option<(f32, Key)> {
    let mut open = BinaryHeap::from([Reverse(Low(ground(start)?, start))]);
    let mut seen = HashSet::from([start]);
    let (mut level, mut count) = (ground(start)?, 0);
    // The level that was reached last with all of its shore known.
    let mut good = (level, start);
    while let Some(Reverse(Low(height, at))) = open.pop() {
        if height > level { level = height; good = (level, at); }
        count += 1;
        if count > most { return Some(good); }
        for near in around(at) {
            if !seen.insert(near) { continue; }
            match ground(near) {
                Some(h) => {
                    // From here it runs down.
                    if height == level && h < level { good.1 = at; }
                    open.push(Reverse(Low(h, near)));
                }
                None => return Some(good),
            }
        }
    }
    Some(good)
}

/// The points below `level` joined to `start`, or `None` if there are too many
/// or they reach unknown ground.
fn pool(ground: &dyn Fn(Key) -> Option<f32>, start: Key, level: f32, most: usize) -> Option<HashSet<Key>> {
    let mut found = HashSet::from([start]);
    let mut open = vec![start];
    while let Some(at) = open.pop() {
        for near in around(at) {
            if ground(near)? < level && found.insert(near) { open.push(near); }
        }
        if found.len() > most { return None; }
    }
    Some(found)
}

/// Bend the edge of a region in and out.
fn uneven(points: &HashSet<Key>, natural: f32) -> HashSet<Key> {
    let Some((low, high)) = area_ops::bounds(points) else { return HashSet::new() };
    let size = ((high.0 - low.0).min(high.1 - low.1)) as f32 * 2.0;
    let far = natural * (size * 0.16).min(24.0);
    if far < 1.0 { return points.clone(); }
    let more = (far / 2.0).ceil() as i32 + 1;
    let wave = |at: Vec2, shift: f32| terrain_tools::noise(at + shift, (size * 0.35).clamp(12.0, 120.0), terrain_tools::NoiseKind::Fbm) * far * 1.6;
    let bent: HashSet<Key> = (low.1 - more..=high.1 + more).flat_map(|z| (low.0 - more..=high.0 + more).map(move |x| (x, z))).filter(|&key| {
        let at = area_ops::world(key);
        points.contains(&area_ops::key(at + Vec2::new(wave(at, 0.0), wave(at, 517.0))))
    }).collect();
    if bent.len() * 2 > points.len() { bent } else { points.clone() }
}

/// Edges of the water with lower ground beneath, where it would hang in the air.
pub(super) fn hanging(bodies: &[WaterBody], ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec<(Vec2, f32)> {
    let mut edges: HashMap<(Key, Key), Vec<f32>> = HashMap::new();
    for body in bodies {
        for corner in body.indices.chunks_exact(3) {
            let Some(p) = corner.iter().map(|&i| body.vertices.get(i as usize).map(|v| Vec3::from(v.position))).collect::<Option<Vec<_>>>() else { continue };
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                // In pieces of 2 m, as neighbours can have finer meshes.
                let parts = (snap(b.x) - snap(a.x)).abs().max((snap(b.z) - snap(a.z)).abs()).clamp(1, 64);
                for n in 0..parts {
                    let (from, to) = (a.lerp(b, n as f32 / parts as f32), a.lerp(b, (n + 1) as f32 / parts as f32));
                    let (mut one, mut two) = ((snap(from.x), snap(from.z)), (snap(to.x), snap(to.z)));
                    if two < one { std::mem::swap(&mut one, &mut two); }
                    edges.entry((one, two)).or_default().push((from.y + to.y) / 2.0);
                }
            }
        }
    }
    let mut found: Vec<(Vec2, f32)> = edges.into_iter().filter_map(|((a, b), levels)| {
        // Water of another height at the same edge does not hold it.
        let alone = |i: usize| levels.iter().enumerate().all(|(k, l)| k == i || (l - levels[i]).abs() > 0.5);
        let level = (0..levels.len()).filter(|&i| alone(i)).map(|i| levels[i]).reduce(f32::max)?;
        let at = (area_ops::world(a) + area_ops::world(b)) / 2.0;
        let gap = level - ground(at)?;
        (gap > 0.4).then_some((at, gap))
    }).collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.x.total_cmp(&b.0.x)));
    found
}

fn style_name(header: &[u8; 80]) -> String {
    WaterStyle::presets().iter().position(|p| p.1.header[..20] == header[..20]).map_or_else(
        || format!("other ({})", u32::from_le_bytes(header[..4].try_into().unwrap())), |n| KINDS[n].to_owned())
}

/// One surface of a loaded tile.
struct Piece { tile: usize, cell: usize, surface: usize, body: WaterBody }

impl Piece {
    fn over(&self, at: Vec2) -> Option<f32> {
        super::look::water_over(std::slice::from_ref(&self.body), at - 0.25, 0.5, 1, 1)[0]
    }
}

/// Which pieces are one lake or river: they look the same and share corners.
fn groups(pieces: &[Piece]) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..pieces.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i { parent[i] = parent[parent[i]]; i = parent[i]; }
        i
    }
    let mut corners: HashMap<(Key, [u8; 20]), Vec<(usize, f32)>> = HashMap::new();
    for (i, piece) in pieces.iter().enumerate() {
        let look: [u8; 20] = piece.body.header[..20].try_into().unwrap();
        for v in &piece.body.vertices {
            let here = corners.entry(((snap(v.position[0]), snap(v.position[2])), look)).or_default();
            for &(other, y) in here.iter() {
                if other != i && (y - v.position[1]).abs() < 0.5 {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, other));
                    parent[a] = b;
                }
            }
            if here.last().is_none_or(|l| l.0 != i) { here.push((i, v.position[1])); }
        }
    }
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..pieces.len() { let r = root(&mut parent, i); out.entry(r).or_default().push(i); }
    out.into_values().collect()
}

impl World<'_, '_, '_, '_, '_> {
    fn pieces(&self) -> Vec<Piece> {
        crate::water_tool::tiles(self.edit, self.streaming, self.loaded).iter().enumerate().flat_map(|(tile, (_, area, ..))|
            area.cells.iter().flatten().flat_map(move |c| c.water_bodies().into_iter().enumerate()
                .map(move |(surface, body)| Piece { tile, cell: c.index, surface, body }))).collect()
    }

    /// Edges of water in the air near these points, for an answer.
    fn in_the_air(&self, points: &Points) -> Vec<Value> {
        let bodies: Vec<WaterBody> = self.pieces().into_iter().map(|p| p.body).collect();
        hanging(&bodies, &|at| self.ground(at)).into_iter().filter(|(at, _)| {
            let key = area_ops::key(*at);
            (-2..=2).any(|z| (-2..=2).any(|x| points.contains(&(key.0 + x, key.1 + z))))
        }).take(8).map(|(at, gap)| json!({"x": tenth(at.x), "z": tenth(at.y), "metres": tenth(gap)})).collect()
    }

    /// Leave out the points where water stands higher already, such as a river that flows in.
    fn below_other_water(&self, points: &mut HashSet<Key>, level: f32) {
        let Some((low, high)) = area_ops::bounds(&*points) else { return };
        let bodies: Vec<WaterBody> = self.pieces().into_iter().map(|p| p.body)
            .filter(|b| b.vertices.iter().any(|v| v.position[1] > level + 0.05)).collect();
        let (wide, deep) = ((high.0 - low.0 + 1) as usize, (high.1 - low.1 + 1) as usize);
        let over = super::look::water_over(&bodies, area_ops::world(low) - 1.0, 2.0, wide, deep);
        points.retain(|k| over[(k.1 - low.1) as usize * wide + (k.0 - low.0) as usize].is_none_or(|h| h <= level + 0.05));
    }

    /// The surface of the water at a place.
    fn water_at(&self, at: Vec2) -> Option<f32> { self.pieces().iter().filter_map(|p| p.over(at)).reduce(f32::max) }

    /// The look asked for with `kind`, or that of other water.
    fn look_of(&self, args: &Value, default: Option<usize>) -> Result<WaterStyle, String> {
        if let (Some(x), Some(z)) = (number(args, "like_x")?, number(args, "like_z")?) {
            let pieces = self.pieces();
            let piece = pieces.iter().find(|p| p.over(Vec2::new(x, z)).is_some()).ok_or("There is no water at like_x, like_z")?;
            let raw = &piece.body.vertices.first().ok_or("That water is empty")?.raw;
            return Ok(WaterStyle { header: piece.body.header, colour: raw[0x38..0x3c].try_into().unwrap(), weights: raw[0x44..0x48].try_into().unwrap() });
        }
        let kind = match args["kind"].as_str() {
            Some(kind) => KINDS.iter().position(|k| *k == kind).ok_or_else(|| format!("kind has to be {}", KINDS.join(", ")))?,
            None => default.ok_or("Give kind, or like_x and like_z")?,
        };
        Ok(WaterStyle::presets()[kind].1)
    }

    /// Change the water of cells; `water` gets the low corner of each and its place in the file.
    fn pour(&mut self, water: &dyn Fn(usize, Vec2, usize) -> Option<CellWater>) -> Result<usize, String> {
        let mut count = 0;
        for (tile, (path, area, heights, open)) in crate::water_tool::tiles(self.edit, self.streaming, self.loaded).into_iter().enumerate() {
            let Some(origin) = tile_origin(&path) else { continue };
            let cells: BTreeMap<usize, CellWater> = (0..area.cells.len().min(256)).filter(|&i| area.cells[i].is_some())
                .filter_map(|i| Some((i, water(tile, Vec2::from(origin) + Vec2::new((i % 16) as f32, (i / 16) as f32) * 32.0, i)?))).collect();
            if cells.is_empty() { continue; }
            count += cells.len();
            let result = self.state.water_tool.join(&path, &area, &heights, cells);
            let after = match result { Ok(after) => after, Err(error) => { self.state.water_tool.end_step(); return Err(error); } };
            crate::water_tool::put(&mut self.state.water_tool, &path, after, open, self.streaming, self.loaded);
        }
        self.state.water_tool.end_step();
        Ok(count)
    }

    /// Lay `ops` over all cells these points touch.
    fn pour_over(&mut self, points: &Points, water: CellWater) -> Result<usize, String> {
        // A point on a border belongs to both cells.
        let cells: HashSet<Key> = points.iter().flat_map(|&(x, z)| [(x, z), (x - 1, z), (x, z - 1), (x - 1, z - 1)])
            .map(|(x, z)| (x.div_euclid(16), z.div_euclid(16))).collect();
        self.pour(&|_, corner, _| cells.contains(&((corner.x / 32.0).round() as i32, (corner.y / 32.0).round() as i32)).then(|| water.clone()))
    }

    fn make_lake(&mut self, args: &Value) -> Done {
        let style = self.look_of(args, Some(1))?;
        let level = number(args, "level")?;
        let spot = given(args, "x") || given(args, "z");
        let dig = ["area", "outline", "points"].iter().any(|n| given(args, n));
        if spot == dig { return Err("Give either x and z in a hollow, or the place of a basin to dig".into()); }
        let mut told = json!({});
        let (start, level) = if spot {
            let at = place(args)?;
            self.workable(at)?;
            let most = within(args, "most_area", 90_000.0, 100.0, 1_400_000.0)? as usize / 4;
            let ground = |key: Key| self.ground(area_ops::world(key));
            let start = area_ops::key(at);
            let bottom = ground(start).ok_or("No loaded ground there")?;
            let (rim, over) = highest(&ground, start, most).ok_or("No loaded ground there")?;
            let runs = area_ops::world(over);
            let level = level.unwrap_or(rim - 0.3);
            if level > rim { return Err(format!("At {level:.1} m it would run out or grow larger than most_area; {rim:.1} m at {:.0}, {:.0} is the most", runs.x, runs.y)); }
            if level < bottom + 0.4 {
                return Err(format!("There is no hollow for water: the ground is {bottom:.1} m high and holds it only to {rim:.1} m, at {:.0}, {:.0} it runs away. \
                    Give area, outline or points to dig a basin.", runs.x, runs.y));
            }
            told["rim"] = json!({"height": tenth(rim), "x": runs.x, "z": runs.y});
            (start, level)
        } else {
            let depth = within(args, "depth", 6.0, 0.5, 80.0)?;
            let shore = within(args, "shore", 20.0, 4.0, 200.0)?;
            let points = uneven(&region(args)?, within(args, "natural", 0.5, 0.0, 1.0)?);
            if points.len() > MOST { return Err("Too much ground for one lake, at most 1.4 square kilometres".into()); }
            let ground = self.begin(&points, 2)?;
            if points.iter().any(|k| !ground.contains_key(k)) { return Err("Not all of this ground is loaded, use set_camera with load_radius".into()); }
            // The lowest place around it is where it would run out.
            let (over, rim) = points.iter().flat_map(|&k| around(k)).filter(|k| !points.contains(k))
                .filter_map(|k| Some((k, *ground.get(&k)?))).min_by(|a, b| a.1.total_cmp(&b.1)).ok_or("That encloses no ground")?;
            let runs = area_ops::world(over);
            let level = level.unwrap_or(rim - 0.4);
            if level > rim - 0.1 {
                return Err(format!("The rim is only {rim:.1} m high at {:.0}, {:.0}; choose a lower level or raise the ground there first", runs.x, runs.y));
            }
            let mut weights = area_ops::weights(&points, shore);
            even_edge(&mut weights);
            let new: Heights = weights.iter().map(|(&key, &weight)| {
                let old = ground[&key];
                (key, old.min(old + (level - depth - old) * weight))
            }).collect();
            let start = new.iter().min_by(|a, b| a.1.total_cmp(b.1).then(a.0.cmp(b.0))).map(|n| *n.0).ok_or("That encloses no ground")?;
            crate::area_tool::write_heights(&new, self.edit, self.paint, self.streaming);
            self.finish();
            told["rim"] = json!({"height": tenth(rim), "x": runs.x, "z": runs.y});
            told["most_dug"] = json!(tenth(new.iter().map(|(k, h)| ground[k] - h).fold(0.0, f32::max)));
            (start, level)
        };
        // A failure after digging still leaves one step to undo.
        let filled = (|| {
            let ground = |key: Key| self.ground(area_ops::world(key));
            if ground(start).is_none_or(|h| h >= level) { return Err("The ground there stays above the water; it may be protected".to_owned()); }
            let mut found = pool(&ground, start, level, MOST).ok_or("The water would run out of the loaded ground")?;
            if spot {
                self.below_other_water(&mut found, level);
                if found.is_empty() { return Err("Higher water is there already, remove_water takes it away".into()); }
            }
            let deepest = found.iter().filter_map(|&k| ground(k)).fold(f32::MAX, f32::min);
            Ok((found, deepest))
        })();
        let answer = filled.and_then(|(found, deepest)| {
            let area = found.len() * 4;
            let found = Arc::new(found);
            self.pour_over(&found, CellWater::Area { inside: found.clone(), height: level, style })?;
            told["water_in_the_air"] = json!(self.in_the_air(&found));
            told["level"] = json!(tenth(level));
            told["deepest"] = json!(tenth(level - deepest));
            told["square_metres"] = json!(area);
            let at = area_ops::world(start);
            told["place_on_it"] = json!([at.x, at.y]);
            text(told)
        });
        Ok((answer, Some("AI: lake")))
    }

    fn make_river(&mut self, args: &Value) -> Done {
        let style = self.look_of(args, Some(2))?;
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        let width = within(args, "width", 8.0, 2.0, 100.0)?;
        let widths = super::shape::widths(args, width, line.0.len())?;
        let below = within(args, "below", 0.6, 0.2, 20.0)?;
        let depth = within(args, "depth", 2.5, 1.0, 30.0)?;
        if depth < below + 0.4 { return Err("depth has to be at least 0.4 more than below, or the river is dry".into()); }
        let bank = within(args, "bank", 8.0, 2.0, 100.0)?;
        let even = within(args, "even", 20.0, 0.0, 200.0)?;
        let length: f32 = line.0.windows(2).map(|w| w[0].0.distance(w[1].0)).sum();
        if !(8.0..=6000.0).contains(&length) { return Err("The river has to be 8 to 6000 m long".into()); }
        let points: Vec<Vec3> = line.0.iter().map(|p| Vec3::new(p.0.x, 0.0, p.0.y)).collect();
        let mut way = terrain_tools::spline(&points);
        let widths = terrain_tools::sample_widths(&points, &widths, width, way.len());
        // The water stays below the lower bank, so it never hangs over a slope.
        let mut most = Vec::with_capacity(way.len());
        for i in 0..way.len() {
            let ahead = (way[(i + 2).min(way.len() - 1)] - way[i.saturating_sub(2)]).xz().normalize_or_zero();
            let side = Vec2::new(-ahead.y, ahead.x) * (widths[i] / 2.0 + bank);
            let at = way[i].xz();
            let middle = self.ground(at).ok_or_else(|| format!("No loaded ground at {:.0}, {:.0}; use set_camera with load_radius", at.x, at.y))?;
            most.push([at + side, at - side].into_iter().filter_map(|p| self.ground(p)).fold(middle, f32::min) - below);
            way[i].y = most[i];
        }
        let (from, to) = (self.water_at(way[0].xz()), self.water_at(way[way.len() - 1].xz()));
        if let (Some(a), Some(b)) = (from, to) && a < b { return Err(format!("It would run up from {a:.1} to {b:.1} m; turn the points around")); }
        grade(&mut way, even, 80.0);
        for (p, most) in way.iter_mut().zip(&most) { p.y = p.y.min(*most); }
        if let Some(level) = from { way[0].y = way[0].y.min(level); }
        crate::river_course::downhill(&mut way);
        if let Some(level) = to {
            for p in &mut way { p.y = p.y.max(level); }
            // The lake it comes from is still the highest.
            if let Some(from) = from { for p in &mut way { p.y = p.y.min(from); } }
        }
        let near = beside(&way, &widths, bank);
        if near.len() > MOST { return Err("Too much ground for one river, split it up".into()); }
        let ground = self.begin(&near.keys().copied().collect(), 0)?;
        let bed = depth - below;
        let new: Heights = near.iter().filter_map(|(&key, &(distance, level, width))| {
            let old = *ground.get(&key)?;
            // Deepest in the middle.
            let across = (distance / (width / 2.0)).min(1.0);
            let goal = level - bed * (1.0 - 0.4 * across * across);
            Some((key, old.min(old + (goal - old) * terrain_tools::path_weight(distance, width, bank))))
        }).collect();
        crate::area_tool::write_heights(&new, self.edit, self.paint, self.streaming);
        self.finish();
        let samples: Arc<Vec<[f32; 3]>> = Arc::new(way.iter().map(|p| p.to_array()).collect());
        let half: Arc<Vec<f32>> = Arc::new(widths.iter().map(|w| w / 2.0 + bank * 0.75).collect());
        let points: Points = near.into_keys().collect();
        let poured = self.pour_over(&points, CellWater::River { samples, half_widths: half, style });
        let answer = poured.and_then(|_| {
            let deep = new.iter().filter_map(|(k, h)| Some(ground.get(k)? - h)).fold(0.0, f32::max);
            let air = self.in_the_air(&points);
            let steepest = way.windows(2).map(|w| (w[0].y - w[1].y) / w[0].xz().distance(w[1].xz()).max(0.01)).fold(0.0, f32::max);
            text(json!({"length": length.round(), "level_at_source": tenth(way[0].y), "level_at_mouth": tenth(way[way.len() - 1].y),
                "steepest_degrees": tenth(steepest.atan().to_degrees()), "most_dug": tenth(deep), "begins_in_water": from.is_some(), "ends_in_water": to.is_some(),
                "water_in_the_air": air}))
        });
        Ok((answer, Some("AI: river")))
    }

    fn list_water(&self, args: &Value) -> Answer {
        let near = if given(args, "x") || given(args, "z") { Some((place(args)?, within(args, "radius", 300.0, 1.0, 5000.0)?)) } else { None };
        let pieces = self.pieces();
        let mut found = Vec::new();
        for group in groups(&pieces) {
            let (mut low, mut high, mut area) = (Vec3::MAX, Vec3::MIN, 0.0);
            let mut spot = Vec3::ZERO;
            let mut largest = 0.0;
            for body in group.iter().map(|&i| &pieces[i].body) {
                for t in body.indices.chunks_exact(3) {
                    let Some(p) = t.iter().map(|&i| body.vertices.get(i as usize).map(|v| Vec3::from(v.position))).collect::<Option<Vec<_>>>() else { continue };
                    let size = ((p[1] - p[0]).xz().perp_dot((p[2] - p[0]).xz()) / 2.0).abs();
                    area += size;
                    let middle = (p[0] + p[1] + p[2]) / 3.0;
                    // A place where the water is seen, not one below the ground.
                    let deep = self.ground(middle.xz()).map_or(-1.0, |g| middle.y - g);
                    if largest == 0.0 || deep > largest { (largest, spot) = (deep.max(1e-3), middle); }
                    for p in p { (low, high) = (low.min(p), high.max(p)); }
                }
            }
            if area == 0.0 || near.is_some_and(|(at, r)| at.distance(at.clamp(low.xz(), high.xz())) > r) { continue; }
            found.push((area, json!({"kind": style_name(&pieces[group[0]].body.header), "place_on_it": [tenth(spot.x), tenth(spot.z)],
                "deepest": tenth(largest), "lowest_level": tenth(low.y), "highest_level": tenth(high.y),
                "area": [tenth(low.x), tenth(low.z), tenth(high.x), tenth(high.z)], "square_metres_with_shore": area.round()})));
        }
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        text(json!({"found": found.len(), "water": found.into_iter().take(60).map(|f| f.1).collect::<Vec<_>>()}))
    }

    /// Restyle the whole water at a place, or take it away.
    fn edit_water(&mut self, at: Vec2, style: Option<WaterStyle>) -> Result<usize, String> {
        self.workable(at)?;
        let pieces = self.pieces();
        let hit = (0..pieces.len()).filter_map(|i| Some((i, pieces[i].over(at)?))).max_by(|a, b| a.1.total_cmp(&b.1))
            .ok_or("There is no water there, see list_water")?.0;
        let group = groups(&pieces).into_iter().find(|g| g.contains(&hit)).unwrap_or_default();
        let mut which: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        for i in group { which.entry((pieces[i].tile, pieces[i].cell)).or_default().push(pieces[i].surface); }
        self.pour(&|tile, _, cell| which.get(&(tile, cell)).map(|w| CellWater::Surfaces { which: w.clone(), style }))
    }

    pub(super) fn water_call(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "make_lake" => self.make_lake(args),
            "make_river" => self.make_river(args),
            "list_water" => Ok((self.list_water(args), None)),
            "change_water" => {
                let style = self.look_of(args, None)?;
                let cells = self.edit_water(place(args)?, Some(style))?;
                Ok((text(json!({"changed_cells": cells})), Some("AI: water")))
            }
            _ => {
                let cells = if given(args, "x") || given(args, "z") { self.edit_water(place(args)?, None)? } else {
                    let points = region(args)?;
                    let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
                    let first = area_ops::world(*points.iter().next().ok_or("That encloses no ground")?);
                    let wet = self.pieces().iter().any(|p| p.body.vertices.iter().any(|v| {
                        let key = (snap(v.position[0]), snap(v.position[2]));
                        (low.0..=high.0).contains(&key.0) && (low.1..=high.1).contains(&key.1)
                    }));
                    if !wet { return Err("There is no water in it".into()); }
                    self.workable(first)?;
                    self.pour_over(&points.clone(), CellWater::Cut(Arc::new(points)))?
                };
                Ok((text(json!({"changed_cells": cells})), Some("AI: water removed")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bowl 40 m wide with a gap in its rim, on ground 100 m around.
    fn bowl(key: Key) -> Option<f32> {
        let at = area_ops::world(key);
        if at.abs().max_element() > 100.0 { return None; }
        let rim = if at.x > 0.0 && at.y.abs() < 5.0 { 6.0 } else { 10.0 };
        Some(if at.length() < 40.0 { at.length() * 0.25 } else { (rim - (at.length() - 40.0) * 0.2).max(-5.0) }.min(rim))
    }

    #[test]
    fn a_hollow_fills_to_the_lowest_place_of_its_rim() {
        let (level, over) = highest(&bowl, (0, 0), 5000).unwrap();
        assert!((level - 6.0).abs() < 0.3 && over.0 > 0 && over.1.abs() <= 2, "{level} {over:?}");
        let wet = pool(&bowl, (0, 0), level - 0.3, 5000).unwrap();
        assert!(wet.iter().all(|k| area_ops::world(*k).length() < 40.0) && wet.contains(&(5, 5)));
        assert!(pool(&bowl, (0, 0), 7.0, 50_000).is_none(), "it runs out");
        // Small ponds are kept small.
        let (small, _) = highest(&bowl, (0, 0), 100).unwrap();
        assert!(small < 4.0 && pool(&bowl, (0, 0), small, 100).is_some());
    }

    #[test]
    fn a_bent_edge_keeps_the_size() {
        let round: HashSet<Key> = area_ops::disc(Vec2::ZERO, 60.0).into_iter().collect();
        let bent = uneven(&round, 1.0);
        assert!(bent != round && bent.len() as f32 > round.len() as f32 * 0.7 && (bent.len() as f32) < round.len() as f32 * 1.4);
        assert_eq!(uneven(&round, 0.0), round);
    }

    fn sheet(x: f32, y: f32, kind: usize) -> Piece {
        let vertices = [(0.0, 0.0), (8.0, 0.0), (0.0, 8.0), (8.0, 8.0)].map(|(dx, dz)| wildstar_formats::area::WaterVertex {
            position: [x + dx, y, dz], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], raw: [0; 72] }).to_vec();
        Piece { tile: 0, cell: 0, surface: 0, body: WaterBody { header: WaterStyle::presets()[kind].1.header, min: [0.0; 3], max: [0.0; 3],
            indices: vec![0, 1, 2, 2, 1, 3], vertices } }
    }

    #[test]
    fn touching_water_of_one_kind_belongs_together() {
        let pieces = [sheet(0.0, 1.0, 1), sheet(8.0, 1.2, 1), sheet(16.0, 1.0, 2), sheet(40.0, 1.0, 1)];
        let mut sizes: Vec<usize> = groups(&pieces).iter().map(Vec::len).collect();
        sizes.sort_unstable();
        assert_eq!(sizes, [1, 1, 2]);
        assert_eq!((style_name(&pieces[2].body.header), pieces[0].over(Vec2::splat(4.0))), ("river".into(), Some(1.0)));
    }

    #[test]
    fn water_over_lower_ground_hangs() {
        let bodies: Vec<WaterBody> = [sheet(0.0, 5.0, 1), sheet(8.0, 5.0, 1)].into_iter().map(|p| p.body).collect();
        assert!(hanging(&bodies, &|_| Some(6.0)).is_empty());
        let found = hanging(&bodies, &|at| Some(if at.x > 12.0 { 2.0 } else { 6.0 }));
        assert!(!found.is_empty() && found.iter().all(|(at, gap)| at.x > 12.0 && *gap == 3.0));
        // The shared side is no edge.
        assert!(hanging(&bodies, &|at| Some(if at.x == 8.0 && at.y > 0.5 && at.y < 7.5 { 0.0 } else { 6.0 })).is_empty());
        // Lower water beside it does not hold it up.
        let step: Vec<WaterBody> = [sheet(0.0, 5.0, 1), sheet(8.0, 2.0, 1)].into_iter().map(|p| p.body).collect();
        let found = hanging(&step, &|at| Some(if at.x < 8.0 { 6.0 } else { 1.0 }));
        assert!(found.iter().any(|(at, gap)| at.x == 8.0 && *gap == 4.0), "{found:?}");
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
    }
}
