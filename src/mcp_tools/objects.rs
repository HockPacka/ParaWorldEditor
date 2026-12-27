//! Many objects at once for AI clients: strewn over ground that fits, in rows along
//! a line, saved as groups, moved together, and set down on the ground again.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use serde_json::{Value, json};
use wildstar_formats::area::AreaProp;

use super::look::{stands, world_box};
use super::shape::{Done, Limits, given, only, region, with_place};
use super::{Line, World, holds, id, number, query, text, tool, within};
use crate::area_ops::{self, Key};
use crate::mcp::Answer;
use crate::prop_edit::Pose;
use crate::prop_sets::{MAX_ITEMS, PropSet, SetItem};
use crate::strew::{Bounds, Kind, Spread, leaning, spread, square, standing};
use crate::terrain_tools::{self, NoiseKind};

/// Objects one call may place.
const MOST: usize = 2000;
/// Objects one call may move.
const MOST_MOVED: usize = 500;
/// Metres the water is looked for around a region.
const SHORE: f32 = 100.0;

/// The parameters that name placed objects.
fn with_objects(more: Value) -> Value {
    let mut all = with_place(json!({
        "ids": {"type": "array", "minItems": 1, "maxItems": 5000, "items": {"type": "integer"}, "description": "Objects from list_objects, or instead a place"},
        "query": {"type": "string", "description": "With a place: only models with these words in their path"}}));
    all.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
    all
}

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    let pair = |about: &str| json!({"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}, "description": about});
    let line = |about: &str| json!({"type": "array", "minItems": 2, "maxItems": 500, "description": about,
        "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}});
    vec![
        tool("scatter_objects", "Strew models over ground that fits, one undo step: forests, bushes, rocks, reeds. Keeps off steep ground, water, \
            holes, marked roads and other objects by itself. Plant from large to small: trees, then rocks, then bushes.", with_place(json!({
            "models": {"type": "array", "minItems": 1, "maxItems": 20, "description": "What to strew; mix a few kinds", "items": {"type": "object", "required": ["model"],
                "properties": {"model": s("Path from find_models"), "share": n("How often compared to the others, default 1"),
                    "scale": pair("[smallest, largest], default [0.85, 1.15]"), "spacing": n("Own distance instead of the common one"),
                    "sink": n("Metres into the ground at scale 1, default 0.1"), "lean": n("0 upright (trees) to 1 along the slope (rocks), default 0"),
                    "tint": s("Colour laid over the model, such as #5a4a78; #808080 is neutral, darker darkens")}}},
            "count": n("At most this many, 1 to 2000, default 100"), "spacing": n("Metres between two of them, 0.5 to 200, default 6"),
            "clumps": n("0 even to 1 in groves with clearings, default 0.4"), "clump_size": n("Metres of a grove, 8 to 300, default 50"),
            "feather": n("Metres over which it thins out to the edge of the place, 0 to 200, default 10"),
            "only": only(), "avoid_textures": {"type": "array", "maxItems": 20, "items": {"type": "integer"}, "description": "Ids of painted textures to keep off, such as that of a road"},
            "keep_off": {"type": "array", "maxItems": 20, "description": "Roads and places to keep free", "items": {"type": "object", "required": ["points", "distance"],
                "properties": {"points": {"type": "array", "minItems": 1, "maxItems": 500, "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3},
                    "description": "A place or a line of [x, z]"}, "distance": n("Metres around it")}}},
            "water": {"type": "string", "enum": ["avoid", "only", "ignore"], "description": "avoid (default), only on ground under water, or ignore it"},
            "shore": pair("Only [from, to] metres away from water, up to 100, for reeds and willows"),
            "clear": n("Metres free around other objects, 0 to 50, default 0.5"),
            "ignore_objects": s("Words in the path of objects that may stand in the same place, such as tree for undergrowth; all for every object"),
            "seed": n("Another number gives another pattern")})), &["models"], false, false),
        tool("place_along_line", "Place models in a row along a line, one undo step: fences, walls, lamps, avenues. Each one is turned along the line.", json!({
            "points": line("The line as [x, z]"), "models": {"type": "array", "minItems": 1, "maxItems": 20, "items": {"type": "string"}, "description": "Placed in turn"},
            "spacing": n("Metres from one to the next, 0.5 to 200; default end to end, for fences"), "curved": b("Round the corners"),
            "offset": n("Metres beside the line, default 0"), "side": {"type": "string", "enum": ["right", "left", "both"], "description": "Side of the offset, default right"},
            "turn": n("Degrees added to each"), "scale": n("Default 1"), "sink": n("Metres into the ground, default 0"),
            "tilt": b("Rise and fall with the ground; default only when end to end")}), &["points", "models"], false, false),
        tool("move_objects", "Move, turn or scale placed objects together, one undo step. They keep their arrangement and their height above the ground.", with_objects(json!({
            "by": pair("Metres [x, z]"), "to": pair("Or the place [x, z] for their middle"), "turn": n("Degrees around their middle"),
            "scale": n("Factor for sizes and distances, 0.05 to 20"), "lift": n("Metres up or down")})), &[], false, false),
        tool("settle_objects", "Set placed objects down on the ground, one undo step, for example after it was reshaped. Without all only those that float or are sunk by more than a third of their height.",
            with_objects(json!({"all": b("Also those that stand well"), "lean": n("0 upright to 1 along the slope; default as they are"),
            "sink": n("Metres into the ground, default 0.1")})), &[], false, false),
        tool("save_group", "Keep placed objects as a named group, such as a camp, which can be placed again on any map.", with_objects(json!({"name": s("Its name"),
            "replace": b("Overwrite the group of that name")})), &["name"], false, true),
        tool("place_group", "Place a saved group, one undo step.", json!({"name": s("From list_groups"), "places": {"type": "array", "minItems": 1, "maxItems": 100,
            "items": {"type": "object", "required": ["x", "z"], "properties": {"x": n(""), "z": n(""), "yaw": n("Degrees"), "scale": n("Default 1")}}},
            "level": b("Keep all at the height of its middle instead of each on the ground, for houses with furniture")}), &["name", "places"], false, false),
        tool("list_groups", "Saved groups with their size and models.", json!({}), &[], true, false),
        tool("delete_group", "Delete a saved group. Objects placed from it stay. Cannot be undone.", json!({"name": s("From list_groups")}), &["name"], false, true),
        tool("delete_objects", "Remove placed objects with those attached to them, one undo step.", with_objects(json!({})), &[], false, true),
    ]
}

/// Whether a tool is one of these.
/// The colour an object is to have, as its record keeps it (ARGB).
pub(super) fn tint(item: &Value) -> Result<u32, String> {
    if item["tint"].is_null() { return Ok(crate::prop_edit::NEUTRAL_TINT); }
    let [r, g, b] = item["tint"].as_str().and_then(super::paint::hex).ok_or("tint has to look like #7f8a90")?;
    Ok(u32::from_be_bytes([0xFF, r, g, b]))
}

pub fn is_mine(name: &str) -> bool {
    matches!(name, "scatter_objects" | "place_along_line" | "move_objects" | "settle_objects" | "save_group" | "place_group" | "list_groups"
        | "delete_group" | "delete_objects")
}

/// A numeric pair `[from, to]`.
fn range(args: &Value, name: &str, (low, high): (f32, f32)) -> Result<Option<(f32, f32)>, String> {
    if !given(args, name) { return Ok(None); }
    let list: Vec<f32> = args[name].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
    match list[..] {
        [a, b] if a <= b && a >= low && b <= high => Ok(Some((a, b))),
        _ => Err(format!("{name} has to be [from, to] between {low} and {high}")),
    }
}

fn point(args: &Value, name: &str) -> Result<Option<Vec2>, String> {
    if !given(args, name) { return Ok(None); }
    let list: Vec<f32> = args[name].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).filter(|v| v.abs() < 1e6).collect();
    match list[..] { [x, z] => Ok(Some(Vec2::new(x, z))), _ => Err(format!("{name} has to be [x, z]")) }
}

/// Chosen places and why there are not more.
pub(super) struct Spots {
    /// Index of the kind, place, two rolls for its turn and size.
    pub chosen: Vec<(usize, Vec2, f32, f32)>,
    /// Square metres that fit.
    pub room: usize,
    /// Places taken by other objects.
    pub blocked: usize,
    unread: usize,
}

/// Metres from each point of a grid to the nearest wet one.
fn shore(wet: &[bool], wide: usize) -> Vec<f32> {
    let high = wet.len() / wide.max(1);
    let mut far: Vec<f32> = wet.iter().map(|&w| if w { 0.0 } else { f32::MAX }).collect();
    let mut pass = |x: usize, z: usize, near: [(i32, i32); 4]| {
        for (dx, dz) in near {
            let (a, b) = (x as i32 + dx, z as i32 + dz);
            if a < 0 || b < 0 || a >= wide as i32 || b >= high as i32 { continue; }
            let step = if dx != 0 && dz != 0 { std::f32::consts::SQRT_2 * 2.0 } else { 2.0 };
            far[z * wide + x] = far[z * wide + x].min(far[b as usize * wide + a as usize] + step);
        }
    };
    for z in 0..high { for x in 0..wide { pass(x, z, [(-1, 0), (0, -1), (-1, -1), (1, -1)]); } }
    for z in (0..high).rev() { for x in (0..wide).rev() { pass(x, z, [(1, 0), (0, 1), (1, 1), (-1, 1)]); } }
    far
}

/// Whether more than a third of an object, and at least a metre, is in the ground.
fn sunk((low, high): (Vec3, Vec3), ground: Option<f32>) -> bool { ground.is_some_and(|g| g - low.y > ((high.y - low.y) / 3.0).max(1.0)) }

/// Objects sorted by place, for what is already there.
#[derive(Default)]
struct Others { squares: HashMap<(i32, i32), Vec<usize>>, all: Vec<(Vec3, Quat, f32, Bounds)> }

impl Others {
    fn add(&mut self, at: Vec3, turn: Quat, scale: f32, size: Bounds, clear: f32) {
        let around = size.map_or((at, at), |size| world_box(size, at, turn, scale));
        let (low, high) = (square(around.0.xz() - clear), square(around.1.xz() + clear));
        for z in low.1..=high.1 { for x in low.0..=high.0 { self.squares.entry((x, z)).or_default().push(self.all.len()); } }
        self.all.push((at, turn, scale, size));
    }

    /// Whether something stands on this place at the height of the ground.
    fn hit(&self, at: Vec3, clear: f32) -> bool {
        self.squares.get(&square(at.xz())).into_iter().flatten().any(|&i| {
            let (middle, turn, scale, size) = self.all[i];
            let Some(size) = size else { return middle.xz().distance(at.xz()) < clear + 0.5 };
            let (bottom, top) = world_box(size, middle, turn, scale);
            // Bridges high above and cellars below leave the ground free.
            if bottom.y > at.y + 8.0 || top.y < at.y - 0.2 { return false; }
            let local = turn.inverse() * Vec3::new(at.x - middle.x, 0.0, at.z - middle.z);
            local.x > size.0.x * scale - clear && local.x < size.1.x * scale + clear
                && local.z > size.0.z * scale - clear && local.z < size.1.z * scale + clear
        })
    }
}

/// Everything grouped with these objects, themselves included.
fn families(props: &[AreaProp], wanted: &BTreeSet<usize>) -> BTreeSet<usize> {
    let mut found = wanted.clone();
    let mut ids: HashSet<u32> = props.iter().filter(|p| wanted.contains(&p.index)).map(|p| p.id()).filter(|&i| i != 0).collect();
    loop {
        let before = found.len();
        for prop in props {
            // One over a border is kept in both tiles, with one id.
            if (ids.contains(&prop.parent_id()) || ids.contains(&prop.id())) && found.insert(prop.index) && prop.id() != 0 { ids.insert(prop.id()); }
        }
        if found.len() == before { return found; }
    }
}

/// Those of the objects that no other one of them carries along.
fn roots(props: &[AreaProp], wanted: &BTreeSet<usize>) -> Vec<usize> {
    let ids: HashSet<u32> = props.iter().filter(|p| wanted.contains(&p.index)).map(|p| p.id()).filter(|&i| i != 0).collect();
    let mut seen = HashSet::new();
    props.iter().filter(|p| wanted.contains(&p.index) && !ids.contains(&p.parent_id()) && (p.id() == 0 || seen.insert(p.id()))).map(|p| p.index).collect()
}

/// One spot of a row: middle, direction along it, side it stands on.
fn row(line: &[Vec2], spacing: f32, piece: f32, offset: f32, sides: &[f32]) -> Vec<(Vec2, Vec2, f32)> {
    let mut along = vec![0.0f32];
    for w in line.windows(2) { along.push(along.last().unwrap() + w[0].distance(w[1])); }
    let whole = *along.last().unwrap();
    let place = |d: f32| {
        let i = along.partition_point(|&a| a <= d).clamp(1, line.len() - 1);
        line[i - 1].lerp(line[i], ((d - along[i - 1]) / (along[i] - along[i - 1]).max(1e-4)).clamp(0.0, 1.0))
    };
    // Pieces end to end begin with an edge at the start, single ones with their middle.
    let first = piece / 2.0;
    let count = ((whole - piece).max(0.0) / spacing + 1e-3).floor() as usize + 1;
    // The rest is shared out, so the row ends where the line ends.
    let step = if count > 1 { (whole - piece).max(0.0) / (count - 1) as f32 } else { spacing };
    let reach = (piece / 2.0).max(0.5);
    (0..count.min(MOST + 1)).flat_map(|n| {
        let d = (first + n as f32 * step).min(whole);
        let (a, b) = (place((d - reach).max(0.0)), place((d + reach).min(whole)));
        let ahead = (b - a).normalize_or(Vec2::X);
        let middle = if piece > 0.0 && whole > piece { (a + b) / 2.0 } else { place(d) };
        sides.iter().map(move |&side| (middle + Vec2::new(-ahead.y, ahead.x) * offset * side, ahead, side))
    }).collect()
}

impl World<'_, '_, '_, '_, '_> {
    fn props_here(&self) -> &[AreaProp] { if self.zone() { &self.streaming.zone_props } else { &self.loaded.props } }

    /// Size of a model at scale 1, read once.
    fn size_of(&mut self, model: &str) -> Bounds {
        self.state.mcp.known.size(self.client.index.as_deref(), model)
    }

    /// Models of the client anywhere, scenes of the Godot project only in a `.ParaT` tile.
    pub(super) fn may_place(&self, index: &wildstar_formats::assets::AssetIndex, model: &str) -> bool {
        crate::props::known_model(index, model) && (!crate::godot_project::is_scene(model) || self.scenes_fit())
    }
    pub(super) fn scenes_fit(&self) -> bool { crate::godot_project::fits(self.edit.source.as_deref()) }

    pub(super) fn known_model(&self, model: &Value) -> Result<String, String> {
        let model = model.as_str().unwrap_or_default();
        let index = self.client.index.as_ref().ok_or("The client files are not ready")?;
        let right = self.may_place(index, model);
        if right { Ok(model.to_owned()) } else { Err(format!("No model {model:?}, see find_models")) }
    }

    /// The objects a call is about.
    fn named(&self, args: &Value) -> Result<BTreeSet<usize>, String> {
        let there = |p: &&AreaProp| !self.props.edit.is_removed(p.index);
        if given(args, "ids") {
            let wanted = args["ids"].as_array().filter(|i| !i.is_empty()).ok_or("ids has to be a list")?
                .iter().map(|v| id(v, "ids").map(|v| v as usize)).collect::<Result<BTreeSet<_>, _>>()?;
            let known: HashSet<usize> = self.props_here().iter().filter(there).map(|p| p.index).collect();
            return match wanted.iter().find(|i| !known.contains(i)) {
                Some(missing) => Err(format!("No object {missing}, see list_objects")),
                None => Ok(wanted),
            };
        }
        let points = region(args).map_err(|e| format!("{e}, or ids"))?;
        let found: BTreeSet<usize> = self.props_here().iter().filter(there)
            .filter(|p| points.contains(&area_ops::key(Vec2::new(p.position_xyz[0], p.position_xyz[2]))))
            .filter(|p| holds(p.model_path.as_deref().unwrap_or_default(), query(args))).map(|p| p.index).collect();
        if found.is_empty() { Err("There are no such objects".into()) } else { Ok(found) }
    }

    /// Metres to the nearest water over the box of these points, and the box.
    fn to_water(&self, low: Key, high: Key, margin: f32) -> (Vec<f32>, Key, usize) {
        let more = (margin / 2.0).ceil() as i32 + 1;
        let (low, high) = ((low.0 - more, low.1 - more), (high.0 + more, high.1 + more));
        let (wide, deep) = ((high.0 - low.0 + 1) as usize, (high.1 - low.1 + 1) as usize);
        let over = super::look::water_over(&self.waters(), area_ops::world(low) - 1.0, 2.0, wide, deep);
        let wet: Vec<bool> = over.iter().enumerate().map(|(i, level)| level.is_some_and(|level|
            self.ground(area_ops::world((low.0 + (i % wide) as i32, low.1 + (i / wide) as i32))).is_some_and(|g| g < level))).collect();
        (shore(&wet, wide), low, wide)
    }

    fn scatter_objects(&mut self, args: &Value) -> Done {
        let common = within(args, "spacing", 6.0, 0.5, 200.0)?;
        let count = within(args, "count", 100.0, 1.0, MOST as f32)? as usize;
        let mut kinds = Vec::new();
        let mut colours = Vec::new();
        for item in args["models"].as_array().filter(|m| (1..=20).contains(&m.len())).ok_or("models has to be a list of 1 to 20")? {
            let model = self.known_model(&item["model"])?;
            let size = self.size_of(&model);
            colours.push(tint(item)?);
            kinds.push(Kind { model, size, share: within(item, "share", 1.0, 0.001, 1000.0)?, scale: range(item, "scale", (0.05, 100.0))?.unwrap_or((0.85, 1.15)),
                spacing: within(item, "spacing", common, 0.5, 200.0)?, sink: within(item, "sink", 0.1, -20.0, 50.0)?, lean: within(item, "lean", 0.0, 0.0, 1.0)? });
        }
        let Spots { chosen, room, blocked, unread } = self.spots(args, &kinds, count, Vec::new())?;
        let ground = |at: Vec2| self.ground(at);
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut tints = Vec::new();
        let poses: Vec<(String, Pose)> = chosen.iter().filter_map(|&(which, at, turn, size)| {
            let kind = &kinds[which];
            let scale = kind.scale.0 + (kind.scale.1 - kind.scale.0) * size;
            let rotation = (leaning(&ground, at, kind.lean) * Quat::from_rotation_y(turn * std::f32::consts::TAU)).normalize();
            let y = standing(&ground, at, rotation, scale, kind.size, kind.lean)? - kind.sink * scale;
            *counts.entry(&kind.model).or_default() += 1;
            tints.push(colours[which]);
            Some((kind.model.clone(), Pose { position: Vec3::new(at.x, y, at.y), rotation, scale }))
        }).collect();
        if poses.is_empty() {
            return Err(format!("No room was found. {blocked} places were taken by other objects; use a smaller spacing or ignore_objects"));
        }
        let mut told = json!({"placed": poses.len(), "of_each": counts, "fitting_square_metres": room, "places_taken_by_other_objects": blocked});
        if poses.len() < count { told["note"] = json!("There is no more room for this spacing"); }
        if unread > 0 { told["unmeasured_objects"] = json!(unread); }
        self.put_down(&poses, &tints, told, "AI: objects strewn")
    }

    /// Choose places for `kinds` in the place and with the limits of a call. `taken`
    /// are places with the distance to keep from them.
    pub(super) fn spots(&mut self, args: &Value, kinds: &[Kind], count: usize, mut taken: Vec<(Vec2, f32)>) -> Result<Spots, String> {
        let (clumps, clump_size) = (within(args, "clumps", 0.4, 0.0, 1.0)?, within(args, "clump_size", 50.0, 8.0, 300.0)?);
        let feather = within(args, "feather", 10.0, 0.0, 200.0)?;
        let clear = within(args, "clear", 0.5, 0.0, 50.0)?;
        let seed = within(args, "seed", 1.0, 0.0, 999_999.0)?;
        let near = range(args, "shore", (0.0, SHORE))?;
        let water = args["water"].as_str().unwrap_or("avoid");
        if !["avoid", "only", "ignore"].contains(&water) { return Err("water has to be avoid, only or ignore".into()); }
        let mut limits = Limits::read(args)?;
        limits.slope.get_or_insert([0.0, 35.0]);
        let avoid = args["avoid_textures"].as_array().into_iter().flatten().map(|v| id(v, "avoid_textures")).collect::<Result<Vec<_>, _>>()?;
        let mut free_lines = Vec::new();
        for item in args["keep_off"].as_array().into_iter().flatten() {
            free_lines.push((Line::read(item)?, within(item, "distance", 0.0, 0.0, 600.0)?));
        }

        let points = region(args)?;
        let ground = self.around(&points, limits.margin())?;
        let mut weights = area_ops::weights(&points, feather);
        weights.retain(|k, _| ground.contains_key(k));
        self.limited(&limits, &mut weights, &ground);
        if weights.is_empty() { return Err("No loaded ground fits the limits; without only.slope it has to be flatter than 35 degrees".into()); }
        if !avoid.is_empty() {
            let shares = self.shares(&weights, &|t| avoid.contains(&t));
            weights.retain(|k, _| shares.get(k).is_none_or(|s| *s < 0.3));
        }
        weights.retain(|&k, _| { let at = area_ops::world(k); free_lines.iter().all(|(line, far)| line.nearest(at).0 > *far) });
        if water != "ignore" || near.is_some() {
            let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
            let (far, corner, wide) = self.to_water(low, high, near.map_or(4.0, |n| n.1));
            weights.retain(|k, _| {
                let far = far[(k.1 - corner.1) as usize * wide + (k.0 - corner.0) as usize];
                (match water { "avoid" => far > 1.0, "only" => far == 0.0, _ => true }) && near.is_none_or(|(a, b)| (a..=b).contains(&far))
            });
        }
        if weights.is_empty() { return Err("Nothing is left after keeping off water, textures and lines".into()); }
        if clumps > 0.0 {
            let shift = Vec2::new(seed * 37.7, seed * -91.3) % 10_000.0;
            for (key, weight) in &mut weights {
                let t = ((terrain_tools::noise(area_ops::world(*key) + shift, clump_size, NoiseKind::Fbm) + 0.12) / 0.3).clamp(0.0, 1.0);
                *weight *= 1.0 - clumps + clumps * t * t * (3.0 - 2.0 * t);
            }
        }
        let room = weights.len() * 4;

        // What stands there already.
        let ignored = args["ignore_objects"].as_str().unwrap_or_default().trim().to_owned();
        let (low, high) = area_ops::bounds(&points).map(|(a, b)| (area_ops::world(a), area_ops::world(b))).ok_or("That encloses no ground")?;
        let same = |a: &str, b: &str| a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"));
        let mut there: Vec<(String, Vec3, Quat, f32)> = self.props_here().iter().filter(|p| !self.props.edit.is_removed(p.index))
            // Large buildings reach far from their middle.
            .filter(|p| { let at = Vec2::new(p.position_xyz[0], p.position_xyz[2]); at.distance(at.clamp(low, high)) < 250.0 })
            .filter_map(|p| { let pose = Pose::of(p); Some((p.model_path.clone()?, pose.position, pose.rotation, pose.scale)) }).collect();
        there.sort_by(|a, b| a.1.xz().distance_squared((low + high) / 2.0).total_cmp(&b.1.xz().distance_squared((low + high) / 2.0)));
        let began = Instant::now();
        let (mut others, mut unread) = (Others::default(), 0);
        for (model, at, turn, scale) in there {
            if let Some(kind) = kinds.iter().find(|k| same(&k.model, &model)) { taken.push((at.xz(), kind.spacing)); continue; }
            if ignored.eq_ignore_ascii_case("all") || (!ignored.is_empty() && holds(&model, &ignored)) { continue; }
            // The window stands still meanwhile.
            let size = if self.state.mcp.known.bounds.contains_key(&model) || began.elapsed() < Duration::from_secs(4) { self.size_of(&model) }
                else { unread += 1; None };
            others.add(at, turn, scale, size, clear);
        }

        let blocked = std::cell::Cell::new(0usize);
        let free = |at: Vec2| {
            let Some(height) = self.ground(at) else { return false };
            if others.hit(Vec3::new(at.x, height, at.y), clear) { blocked.set(blocked.get() + 1); return false; }
            self.state.data.sample(self.streaming, self.loaded, self.edit, at).is_none_or(|(hole, marks)| !hole && marks & wildstar_formats::area::data_write::ROAD == 0)
        };
        let chosen = spread(&Spread { weights: &weights, kinds, count, seed: seed as u64, free: &free }, &taken);
        Ok(Spots { chosen, room, blocked: blocked.get(), unread })
    }

    /// Place models and tell their ids.
    fn put_down(&mut self, poses: &[(String, Pose)], tints: &[u32], mut told: Value, label: &'static str) -> Done {
        let ids = self.with_props(|world, props, entities| world.props.place_tinted(props, poses, tints, entities));
        told["first_id"] = json!(ids.first());
        told["last_id"] = json!(ids.last());
        Ok((text(told), Some(label)))
    }

    fn place_along_line(&mut self, args: &Value) -> Done {
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        let models = args["models"].as_array().filter(|m| (1..=20).contains(&m.len())).ok_or("models has to be a list of 1 to 20")?
            .iter().map(|m| self.known_model(m)).collect::<Result<Vec<_>, _>>()?;
        let sizes: Vec<Bounds> = models.iter().map(|m| self.size_of(m)).collect();
        let scale = within(args, "scale", 1.0, 0.05, 100.0)?;
        let (offset, sink) = (within(args, "offset", 0.0, 0.0, 200.0)?, within(args, "sink", 0.0, -50.0, 50.0)?);
        let turn = within(args, "turn", 0.0, -360.0, 360.0)?.to_radians();
        let sides: &[f32] = match args["side"].as_str().unwrap_or("right") {
            "right" => &[1.0], "left" => &[-1.0], "both" if offset > 0.0 => &[1.0, -1.0],
            "both" => return Err("both sides need an offset".into()), _ => return Err("side has to be right, left or both".into()),
        };
        // The longer side of the first model lies along the line.
        let extent = sizes[0].map(|(a, b)| b - a);
        let spacing = match number(args, "spacing")? {
            Some(s) if (0.5..=200.0).contains(&s) => Some(s),
            Some(_) => return Err("spacing has to be 0.5 to 200".into()),
            None => None,
        };
        let longest = extent.map(|e| e.x.max(e.z) * scale);
        let piece = if spacing.is_some() { 0.0 } else { longest.filter(|l| *l >= 0.3).ok_or("The size of the first model is unknown, give a spacing")? };
        let tilt = args["tilt"].as_bool().unwrap_or(spacing.is_none());
        let mut way: Vec<Vec2> = line.0.iter().map(|p| p.0).collect();
        if args["curved"].as_bool() == Some(true) {
            way = terrain_tools::spline(&way.iter().map(|p| Vec3::new(p.x, 0.0, p.y)).collect::<Vec<_>>()).iter().map(|p| p.xz()).collect();
        }
        way.dedup_by(|a, b| a.distance(*b) < 0.01);
        if way.len() < 2 { return Err("The points lie in one place".into()); }
        let spots = row(&way, spacing.unwrap_or(piece), piece, offset, sides);
        if spots.len() > MOST { return Err(format!("That would be more than {MOST} objects, split it up")); }
        let ground = |at: Vec2| self.ground(at);
        let mut missing = 0;
        let poses: Vec<(String, Pose)> = spots.iter().enumerate().filter_map(|(n, &(at, ahead, side))| {
            let kind = n / sides.len() % models.len();
            let Some(here) = ground(at) else { missing += 1; return None };
            let long_x = sizes[kind].is_none_or(|(a, b)| b.x - a.x >= b.z - a.z);
            let yaw = if long_x { (-ahead.y).atan2(ahead.x) } else { ahead.x.atan2(ahead.y) } + if side < 0.0 { std::f32::consts::PI } else { 0.0 };
            let mut rotation = Quat::from_rotation_y(yaw + turn);
            // The middle of the box, not of the model, belongs on the line.
            let middle = if piece > 0.0 { sizes[kind].map_or(Vec3::ZERO, |(a, b)| (a + b) / 2.0 * Vec3::new(1.0, 0.0, 1.0) * scale) } else { Vec3::ZERO };
            let mut y = here;
            if tilt {
                let reach = (longest.unwrap_or(2.0) / 2.0).max(0.5);
                let (a, b) = (ground(at - ahead * reach).unwrap_or(here), ground(at + ahead * reach).unwrap_or(here));
                let flat = Vec3::new(ahead.x, 0.0, ahead.y);
                rotation = (Quat::from_rotation_arc(flat, (flat * reach * 2.0 + Vec3::Y * (b - a)).normalize()) * rotation).normalize();
                y = (a + b) / 2.0;
            } else if let Some(stand) = standing(&ground, at, rotation, scale, sizes[kind], 0.0) { y = stand; }
            let position = Vec3::new(at.x, y - sink, at.y) - rotation * middle;
            Some((models[kind].clone(), Pose { position, rotation, scale }))
        }).collect();
        if poses.is_empty() { return Err("None of this ground is loaded, use set_camera first".into()); }
        let told = json!({"placed": poses.len(), "without_ground": missing,
            "metres_between": way.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() as f64 / (spots.len() / sides.len()).max(1) as f64});
        self.put_down(&poses, &[], told, "AI: row of objects")
    }

    fn move_objects(&mut self, args: &Value) -> Done {
        let (by, to) = (point(args, "by")?, point(args, "to")?);
        if by.is_some() && to.is_some() { return Err("Give either by or to".into()); }
        let turn = Quat::from_rotation_y(within(args, "turn", 0.0, -360.0, 360.0)?.to_radians());
        let factor = within(args, "scale", 1.0, 0.05, 20.0)?;
        let lift = within(args, "lift", 0.0, -1000.0, 1000.0)?;
        if by.is_none() && to.is_none() && turn == Quat::IDENTITY && factor == 1.0 && lift == 0.0 { return Err("Give by, to, turn, scale or lift".into()); }
        let wanted = self.named(args)?;
        let roots = self.moved(&wanted)?;
        let middle = roots.iter().map(|r| r.1.position.xz()).sum::<Vec2>() / roots.len() as f32;
        let goal = to.unwrap_or(middle + by.unwrap_or_default());
        let mut moves = Vec::new();
        for (index, pose) in &roots {
            let from = pose.position;
            let spot = (turn * Vec3::new(from.x - middle.x, 0.0, from.z - middle.y) * factor).xz() + goal;
            let new = self.ground(spot).ok_or_else(|| format!("No loaded ground at {:.0}, {:.0}; nothing was moved", spot.x, spot.y))?;
            let above = self.ground(from.xz()).map_or(0.0, |g| from.y - g);
            moves.push((*index, Pose { position: Vec3::new(spot.x, new + above * factor + lift, spot.y),
                rotation: (turn * pose.rotation).normalize(), scale: (pose.scale * factor).clamp(0.05, 100.0) }));
        }
        let count = self.with_props(|world, props, _| world.props.move_all(props, &moves));
        Ok((text(json!({"moved": count, "middle": [goal.x, goal.y]})), Some("AI: objects moved")))
    }

    /// The objects to move, without those that others carry along.
    fn moved(&self, wanted: &BTreeSet<usize>) -> Result<Vec<(usize, Pose)>, String> {
        let roots: BTreeSet<usize> = roots(self.props_here(), wanted).into_iter().collect();
        if roots.len() > MOST_MOVED { return Err(format!("These are {} objects, at most {MOST_MOVED} for one call", roots.len())); }
        Ok(self.props_here().iter().filter(|p| roots.contains(&p.index)).map(|p| (p.index, Pose::of(p))).collect())
    }

    fn settle_objects(&mut self, args: &Value) -> Done {
        let all = args["all"].as_bool() == Some(true);
        let lean = if given(args, "lean") { Some(within(args, "lean", 0.0, 0.0, 1.0)?) } else { None };
        let sink = within(args, "sink", 0.1, -20.0, 50.0)?;
        let wanted = self.named(args)?;
        let found = roots(self.props_here(), &wanted);
        let found: HashSet<usize> = found.into_iter().collect();
        let list: Vec<(usize, String, Pose)> = self.props_here().iter().filter(|p| found.contains(&p.index))
            .filter_map(|p| Some((p.index, p.model_path.clone()?, Pose::of(p)))).collect();
        let began = Instant::now();
        let mut unread = 0;
        let mut own = Vec::new();
        for (index, model, pose) in list {
            if !self.state.mcp.known.bounds.contains_key(&model) && began.elapsed() > Duration::from_secs(4) { unread += 1; continue; }
            if let Some(size) = self.size_of(&model) { own.push((index, pose, size, world_box(size, pose.position, pose.rotation, pose.scale))); }
        }
        // Neighbours that could carry them; only those already measured count.
        let near: Vec<(usize, (Vec3, Vec3))> = if all { Vec::new() } else { self.props_here().iter().filter(|p| !self.props.edit.is_removed(p.index)).filter_map(|p| {
            let size = (*self.state.mcp.known.bounds.get(p.model_path.as_deref()?)?)?;
            let pose = Pose::of(p);
            Some((p.index, world_box(size, pose.position, pose.rotation, pose.scale)))
        }).collect() };
        let ground = |at: Vec2| self.ground(at);
        let mut moves = Vec::new();
        for (index, pose, size, around) in &own {
            if !all {
                let what = stands(*around, &ground).map(|s| s.0);
                let wrong = match what {
                    Some("floating") => !super::look::carried(*index, *around, &near),
                    Some("buried") => true,
                    Some(_) => false,
                    None => sunk(*around, ground(pose.position.xz())),
                };
                if !wrong { continue; }
            }
            let at = pose.position.xz();
            let yaw = pose.rotation.to_euler(EulerRot::YXZ).0;
            let rotation = lean.map_or(pose.rotation, |lean| (leaning(&ground, at, lean) * Quat::from_rotation_y(yaw)).normalize());
            let Some(y) = standing(&ground, at, rotation, pose.scale, Some(*size), lean.unwrap_or(0.0)) else { continue };
            let new = Pose { position: Vec3::new(at.x, y - sink * pose.scale, at.y), rotation, ..*pose };
            if new.position.distance(pose.position) > 0.01 || rotation.angle_between(pose.rotation) > 0.01 { moves.push((*index, new)); }
        }
        let left = moves.len().saturating_sub(MOST_MOVED);
        moves.truncate(MOST_MOVED);
        let mut told = json!({"checked": own.len(), "settled": moves.len()});
        if left + unread > 0 { told["note"] = json!(format!("{} more are left, call it again to go on", left + unread)); }
        if moves.is_empty() { return Ok((text(told), None)); }
        self.with_props(|world, props, _| world.props.move_all(props, &moves));
        Ok((text(told), Some("AI: objects settled")))
    }

    fn save_group(&mut self, args: &Value) -> Answer {
        let name = args["name"].as_str().unwrap_or_default().replace(['\t', '\n', '\r'], " ").trim().to_owned();
        if name.is_empty() || name.chars().count() > 60 { return Err("name has to be 1 to 60 letters".into()); }
        if args["replace"].as_bool() != Some(true) && self.props.edit.sets.all().iter().any(|s| s.name == name) {
            return Err(format!("There is a group {name:?} already; choose another name or set replace"));
        }
        let wanted = families(self.props_here(), &self.named(args)?);
        let mut seen = HashSet::new();
        let poses: Vec<(String, Pose)> = self.props_here().iter().filter(|p| wanted.contains(&p.index) && !self.props.edit.is_removed(p.index))
            .filter(|p| p.id() == 0 || seen.insert(p.id())).filter_map(|p| Some((p.model_path.clone()?, Pose::of(p)))).collect();
        if poses.is_empty() { return Err("None of these has a model".into()); }
        if poses.len() > MAX_ITEMS { return Err(format!("These are {} objects, at most {MAX_ITEMS} for one group", poses.len())); }
        let middle = poses.iter().map(|p| p.1.position.xz()).sum::<Vec2>() / poses.len() as f32;
        let items: Vec<SetItem> = poses.into_iter().map(|(model, pose)| SetItem { model, offset: pose.position.xz() - middle,
            lift: self.ground(pose.position.xz()).map_or(0.0, |g| pose.position.y - g), rotation: pose.rotation, scale: pose.scale }).collect();
        let count = items.len();
        self.props.edit.sets.add(PropSet { name: name.clone(), items });
        if !self.props.edit.sets.message.is_empty() { return Err(format!("It could not be written: {}", self.props.edit.sets.message)); }
        text(json!({"saved": name, "objects": count, "middle": [middle.x, middle.y]}))
    }

    fn place_group(&mut self, args: &Value) -> Done {
        let set = self.group(args)?;
        let places = args["places"].as_array().filter(|p| (1..=100).contains(&p.len())).ok_or("places has to be a list of 1 to 100")?;
        if places.len() * set.items.len() > MOST { return Err(format!("That would be more than {MOST} objects, split it up")); }
        let level = args["level"].as_bool() == Some(true);
        let mut poses = Vec::new();
        for spot in places {
            let at = super::place(spot)?;
            let base = self.ground(at).ok_or_else(|| format!("No loaded ground at {:.0}, {:.0}", at.x, at.y))?;
            let turn = Quat::from_rotation_y(within(spot, "yaw", 0.0, -3600.0, 3600.0)?.to_radians());
            poses.extend(set.poses(Vec3::new(at.x, base, at.y), turn, within(spot, "scale", 1.0, 0.05, 20.0)?,
                &|at| if level { None } else { self.ground(at) }));
        }
        let told = json!({"placed": poses.len(), "groups": places.len()});
        self.put_down(&poses, &[], told, "AI: group placed")
    }

    fn group(&mut self, args: &Value) -> Result<PropSet, String> {
        let name = args["name"].as_str().unwrap_or_default();
        self.props.edit.sets.all().iter().find(|s| s.name == name).cloned().ok_or_else(|| format!("No group {name:?}, see list_groups"))
    }

    pub(super) fn object_call(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "scatter_objects" => self.scatter_objects(args),
            "place_along_line" => self.place_along_line(args),
            "move_objects" => self.move_objects(args),
            "settle_objects" => self.settle_objects(args),
            "save_group" => Ok((self.save_group(args), None)),
            "place_group" => self.place_group(args),
            "list_groups" => Ok((text(json!(self.props.edit.sets.all().iter().map(|s| {
                let mut models: BTreeMap<&str, usize> = BTreeMap::new();
                for i in &s.items { *models.entry(&i.model).or_default() += 1; }
                json!({"name": s.name, "objects": s.items.len(), "reaches": s.items.iter().map(|i| i.offset.length()).fold(0.0, f32::max).round(),
                    "models": models.into_iter().take(12).collect::<BTreeMap<_, _>>()})
            }).collect::<Vec<_>>())), None)),
            "delete_group" => {
                let set = self.group(args)?;
                self.props.edit.sets.remove(&set.name);
                Ok((text(format!("Group {:?} deleted", set.name)), None))
            }
            _ => {
                let gone: Vec<usize> = families(self.props_here(), &self.named(args)?).into_iter().collect();
                self.with_props(|world, _, _| world.props.remove_group(&gone));
                Ok((text(format!("{} object(s) removed, with those attached to them", gone.len())), Some("AI: objects removed")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(share: f32, spacing: f32) -> Kind {
        Kind { model: String::new(), share, scale: (1.0, 1.0), spacing, sink: 0.0, lean: 0.0, size: None }
    }

    #[test]
    fn strewn_objects_keep_their_distance_and_repeat() {
        let weights: area_ops::Heights = area_ops::disc(Vec2::ZERO, 80.0).into_iter().map(|k| (k, if k.0 < 0 { 0.0 } else { 1.0 })).collect();
        let kinds = [kind(3.0, 5.0), kind(1.0, 12.0)];
        let plan = |seed| Spread { weights: &weights, kinds: &kinds, count: 200, seed, free: &|at| at.y < 40.0 };
        let taken = [(Vec2::new(20.0, 0.0), 20.0)];
        let found = spread(&plan(1), &taken);
        assert!(found.len() > 80, "{}", found.len());
        for (i, a) in found.iter().enumerate() {
            assert!(a.1.x >= -1.0 && a.1.y < 40.0 && a.1.distance(taken[0].0) >= 12.5);
            for b in &found[..i] { assert!(a.1.distance(b.1) >= (kinds[a.0].spacing + kinds[b.0].spacing) / 2.0); }
        }
        let first = found.iter().filter(|f| f.0 == 0).count();
        assert!(first > found.len() / 2 && first < found.len());
        assert!(spread(&plan(1), &taken) == found && spread(&plan(2), &taken) != found);
    }

    #[test]
    fn water_distance_grows_from_the_shore() {
        let mut wet = vec![false; 11 * 11];
        wet[5 * 11 + 5] = true;
        let far = shore(&wet, 11);
        assert_eq!((far[5 * 11 + 5], far[5 * 11 + 8], far[2 * 11 + 5]), (0.0, 6.0, 6.0));
        assert!((far[0] - 5.0 * 2.0 * std::f32::consts::SQRT_2).abs() < 1e-3);
        assert!(shore(&[false; 9], 3).iter().all(|&f| f > 1e6));
    }

    #[test]
    fn a_turned_house_blocks_its_own_ground_only() {
        let mut others = Others::default();
        let size = Some((Vec3::new(-20.0, 0.0, -3.0), Vec3::new(20.0, 10.0, 3.0)));
        others.add(Vec3::ZERO, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), 1.0, size, 0.5);
        assert!(others.hit(Vec3::new(0.0, 0.0, 18.0), 0.5) && others.hit(Vec3::new(3.3, 0.0, 0.0), 0.5));
        assert!(!others.hit(Vec3::new(18.0, 0.0, 0.0), 0.5) && !others.hit(Vec3::new(4.0, 0.0, 0.0), 0.5));
        assert!(!others.hit(Vec3::new(0.0, -20.0, 0.0), 0.5), "high above");
    }

    #[test]
    fn an_object_takes_the_colour_it_is_given() {
        assert_eq!(tint(&json!({})), Ok(crate::prop_edit::NEUTRAL_TINT));
        assert_eq!(tint(&json!({"tint": "#5a4a78"})), Ok(0xFF5A_4A78));
        assert!(tint(&json!({"tint": "red"})).is_err() && tint(&json!({"tint": 5})).is_err());
    }

    #[test]
    fn a_fence_runs_end_to_end_and_an_avenue_has_two_sides() {
        let line = [Vec2::ZERO, Vec2::new(20.0, 0.0), Vec2::new(20.0, 20.0)];
        let fence = row(&line, 4.0, 4.0, 0.0, &[1.0]);
        assert_eq!(fence.len(), 10);
        assert!(fence[0].0.distance(Vec2::new(2.0, 0.0)) < 1e-3 && fence[9].0.distance(Vec2::new(20.0, 18.0)) < 1e-3);
        assert!(fence[0].1.distance(Vec2::X) < 1e-3 && fence[9].1.distance(Vec2::Y) < 1e-3);
        let avenue = row(&line[..2], 10.0, 0.0, 3.0, &[1.0, -1.0]);
        let places: Vec<Vec2> = avenue.iter().map(|a| a.0.round()).collect();
        assert_eq!(places, [[0, 3], [0, -3], [10, 3], [10, -3], [20, 3], [20, -3]].map(|[x, z]: [i32; 2]| Vec2::new(x as f32, z as f32)));
    }

    #[test]
    fn objects_stand_without_a_gap_on_a_slope() {
        let slope = |at: Vec2| Some(at.x * 0.5);
        let size = Some((Vec3::new(-5.0, 0.0, -5.0), Vec3::new(5.0, 10.0, 5.0)));
        let y = standing(&slope, Vec2::ZERO, Quat::IDENTITY, 1.0, size, 0.0).unwrap();
        assert!((y + 0.5).abs() < 1e-3, "{y}");
        assert_eq!(standing(&slope, Vec2::ZERO, Quat::IDENTITY, 1.0, size, 1.0), Some(0.0));
        let up = leaning(&slope, Vec2::ZERO, 1.0) * Vec3::Y;
        assert!(up.x < -0.4 && up.y > 0.8);
        let tree = (Vec3::ZERO, Vec3::new(4.0, 24.0, 4.0));
        assert!(sunk(tree, Some(12.0)) && !sunk(tree, Some(5.0)) && !sunk(tree, None) && !sunk((Vec3::ZERO, Vec3::ONE), Some(0.9)));
        // One that begins above its middle point is let down.
        assert_eq!(standing(&|_| Some(3.0), Vec2::ZERO, Quat::IDENTITY, 2.0, Some((Vec3::Y, Vec3::splat(2.0))), 0.0), Some(1.0));
    }

    fn prop(index: usize, id: u32, parent: u32) -> AreaProp {
        let mut raw_record = [0; 104];
        raw_record[..4].copy_from_slice(&id.to_le_bytes());
        raw_record[4..8].copy_from_slice(&parent.to_le_bytes());
        AreaProp { index, model_path: None, scale: 1.0, rotation_xyzw: [0.0, 0.0, 0.0, 1.0], position_xyz: [0.0; 3], tint: 0, name_offset: 0,
            raw_record, extra: Vec::new() }
    }

    #[test]
    fn what_hangs_on_an_object_goes_along_once() {
        // 3 hangs on 2 on 1; 9 is the copy of 1 in the next tile; 4 is free, 5 and 6 have no id.
        let props = [prop(1, 10, 0), prop(3, 30, 20), prop(2, 20, 10), prop(4, 40, 0), prop(9, 10, 0), prop(5, 0, 0), prop(6, 0, 0)];
        assert_eq!(families(&props, &[1].into()), [1, 2, 3, 9].into());
        assert_eq!(families(&props, &[5].into()), [5].into());
        assert_eq!(roots(&props, &[1, 2, 3, 4, 5, 6, 9].into()), [1, 3, 4, 5, 6].into_iter().filter(|i| *i != 3).collect::<Vec<_>>());
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
    }
}
