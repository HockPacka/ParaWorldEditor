//! Landforms for AI clients: ridges, weather, rock layers, ways and river beds,
//! holes, and the means to keep changes where they belong: limits, protected
//! ground and zone layers.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{Await, Line, World, needed, number, place, text, tool, within};
use crate::area_ops::{self, Heights, Key, Op, OpSettings};
use crate::erosion::{self, Water};
use crate::mcp::Answer;
use crate::ridge::{self, Ridge};
use crate::terrain_layers::Blend;
use crate::terrain_tools::{self, Strata};
use crate::zone_layers::Request;

pub(super) type Done = Result<(Answer, Option<&'static str>), String>;

/// Height points one call may change, about 1200 x 1200 m.
const MOST: usize = 360_000;
const FORMS: [(&str, Op); 16] = [("smooth", Op::Smooth), ("noise", Op::Noise), ("flatten", Op::Level), ("exaggerate", Op::Scale),
    ("terraces", Op::Terrace), ("landslide", Op::Erode), ("mountain", Op::Mountain), ("hills", Op::Range), ("canyon", Op::Canyon),
    ("island", Op::Island), ("coast", Op::Coast),
    ("domes", Op::Domes), ("blocks", Op::Blocks), ("shards", Op::Shards), ("tables", Op::Tables), ("crescents", Op::Crescents)];
const LAYER_ACTIONS: [&str; 15] = ["list", "new", "choose", "leave", "show", "hide", "strength", "join", "rename", "lock", "unlock", "up", "down", "merge", "delete"];
const BLENDS: [(&str, Blend); 3] = [("add", Blend::Add), ("raise", Blend::RaiseOnly), ("lower", Blend::LowerOnly)];

/// Water erosion under way in the background.
pub struct Weather {
    result: Mutex<Receiver<Option<erosion::Result>>>,
    stop: Arc<AtomicBool>,
    /// What the ground was like when it began.
    ground: Heights,
}

impl Drop for Weather {
    fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); }
}

/// The parameters that say where a tool works.
pub(super) fn with_place(more: Value) -> Value {
    let pair = json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
    let mut all = json!({
        "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "Where: [min_x, min_z, max_x, max_z]"},
        "outline": {"type": "array", "minItems": 3, "maxItems": 500, "items": pair, "description": "Or where: corners [x, z] of a closed line"},
        "points": {"type": "array", "minItems": 1, "maxItems": 500, "items": pair, "description": "Or where: a line [x, z] with radius around it"},
        "radius": {"type": "number", "description": "Metres around points, 2 to 600"}});
    all.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap_or_default());
    all
}

/// The parameter that limits a change to fitting ground.
pub(super) fn only() -> Value {
    let pair = |about: &str| json!({"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}, "description": about});
    json!({"type": "object", "description": "Change only ground that fits all of these, with soft edges", "properties": {
        "slope": pair("[from, to] degrees"), "height": pair("[from, to] metres"),
        "texture": {"type": "integer", "description": "Only where this texture is painted"},
        "form": {"type": "string", "enum": ["ridges", "hollows"], "description": "Only on edges and crests, or only in hollows"},
        "form_size": {"type": "number", "description": "How wide those are in metres, 4 to 60, default 8"}}})
}

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    let line = |about: &str| json!({"type": "array", "minItems": 2, "maxItems": 500, "description": about,
        "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}});
    vec![
        tool("make_ridge", "Raise a mountain ridge or dig a valley along a line, with side branches like real spurs, one undo step. \
            Let weather_ground run over it afterwards.", json!({"points": line("Crest or valley floor as [x, z]"),
            "valley": b("Dig a valley instead"), "height": n("Metres up or down, 1 to 600, default 40"),
            "width": n("Metres from crest to foot, 8 to 600, default 90"), "spacing": n("Metres between branches, 0 for none, default 60"),
            "branches": n("Length of the branches as share of the width, 0 to 2, default 1"),
            "rough": n("How uneven, 0 to 1, default 0.5"), "seed": n("Another number gives another shape"), "only": only()}), &["points"], false, false),
        tool("weather_ground", "Let rain wash gullies and valleys into the ground and fill its foot, one undo step. Makes hills look real; \
            takes up to 45 seconds for large ground.", with_place(json!({"strength": n("0.1 to 3, default 1"),
            "spacing": n("Metres between gullies, 16 to 200, default 60"), "settle": n("How much is left at the foot, 0 to 1, default 0.5"),
            "soften": n("Roundness between the gullies, 0 to 1, default 0.3"), "steepest": n("Degrees that hold without sliding, 20 to 80, default 45"),
            "feather": n("Soft edge in metres, 0 to 200, default 24"), "seed": n("Another number gives another pattern"), "only": only()})), &[], false, false),
        tool("form_ground", "Give a whole piece of ground a form, one undo step. smooth, noise, flatten (to its mean height), exaggerate, terraces, \
            landslide (steep ground slides down), strata (rock layers stand out on slopes), mountain, hills, canyon, island, coast. \
            Mountains of a few large pieces, with size as the width of one piece: domes (round, pressed together), blocks (square, stacked), shards (wedges that break off \
            towards angle), tables (winding ridges with level tops along angle), crescents (leaning hills in steps). Give each mountain one form and one rock, see dress_mountain.",
            with_place(json!({"form": {"type": "string", "enum": FORMS.iter().map(|f| f.0).chain(["strata"]).collect::<Vec<_>>()},
            "height": n("Metres of noise, mountains, hills, canyon, island and coast, 0.1 to 600, default 30; of one step for terraces and strata, 1 to 60, default 6"),
            "size": n("Metres of the unevenness, 4 to 400, default 40"),
            "amount": n("flatten and strata: 0 to 1, default 0.7. exaggerate: factor 0 to 4, default 1.5"),
            "passes": n("smooth and landslide: 1 to 32, default 4"), "steepest": n("landslide: degrees that hold, default 35"),
            "angle": n("Turn of hills, canyon, coast, blocks, shards, tables and crescents, or towards where strata lean, in degrees"),
            "feather": n("Soft edge in metres, 0 to 200, default 16"), "seed": n("Another number gives another shape"), "only": only()})), &["form"], false, false),
        tool("make_path", "Press a road, ramp or river bed into the ground, one undo step. It follows the ground evenly, is never steeper than asked for, \
            and is flat across. Paint it afterwards with paint_texture along the same points.", json!({
            "points": line("Middle of the way as [x, z], or [x, z, height] to lead it through a height"),
            "width": n("Metres, 1 to 100, default 6"), "widths": {"type": "array", "maxItems": 500, "items": {"type": "number"}, "description": "Instead: a width for each point"},
            "shoulder": n("Metres beside it that join the ground, 1 to 100, default 10"), "max_slope": n("Degrees along it, 1 to 60, default 20"),
            "even": n("Metres over which bumps are evened out, 0 to 200, default 30"), "depth": n("Metres below that height, for beds, -20 to 40, default 0"),
            "downhill": b("Never rises from the first point to the last, for river beds")}), &["points"], false, false),
        tool("find_river_course", "The way water would take over the ground, as points for make_river. Changes nothing.", json!({
            "x": n("Where it begins"), "z": n("Where it begins"), "to_x": n("Where it should end, else as far as it runs"), "to_z": n("Where it should end")}), &["x", "z"], true, false),
        tool("set_holes", "Open or close holes in the ground, for caves and cellars, one undo step.", with_place(json!({"open": b("false closes them")})), &["open"], false, false),
        tool("protect_ground", "Protect ground from changes of height by every tool and brush, or release what was protected here. \
            Ground protected by the user stays so. Lasts until the editor closes.", with_place(json!({
            "release": b("Release it; without a place all of it")})), &[], false, false),
        tool("sculpt_layer", "Layers of height over the whole zone, which can be changed or taken back later on their own. A new or chosen layer takes \
            all changes of height that follow, until leave.", json!({
            "action": {"type": "string", "enum": LAYER_ACTIONS, "description": "leave: back to the ground itself. merge: put it into the ground below. \
                strength, join and rename need value"}, "name": s("Name of the layer"),
            "value": {"description": "strength: 0 to 1. join: add, raise or lower. rename: the new name"}}), &["action"], false, false),
    ]
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool {
    matches!(name, "make_ridge" | "weather_ground" | "form_ground" | "make_path" | "find_river_course" | "set_holes" | "protect_ground" | "sculpt_layer")
}

pub(super) fn given(args: &Value, name: &str) -> bool { args.get(name).is_some_and(|v| !v.is_null()) }

/// The points a call is about.
pub(super) fn region(args: &Value) -> Result<HashSet<Key>, String> {
    if ["area", "outline", "points"].iter().filter(|n| given(args, n)).count() != 1 {
        return Err("Give one of area, outline, or points with radius".into());
    }
    if !given(args, "points") { return super::ground::chosen(args); }
    let line = Line::read(args)?;
    let radius = needed(args, "radius")?;
    if !(2.0..=600.0).contains(&radius) { return Err("radius has to be 2 to 600".into()); }
    line.range(radius)?;
    let mut points = HashSet::new();
    if line.0.len() == 1 { points.extend(area_ops::disc(line.0[0].0, radius)); }
    for pair in line.0.windows(2) {
        let (a, b) = (pair[0].0, pair[1].0);
        points.extend(area_ops::rectangle(a.min(b) - radius, a.max(b) + radius).into_iter()
            .filter(|&k| { let at = area_ops::world(k); at.distance(a + (b - a) * share(a, b, at)) <= radius }));
    }
    match points.len() {
        0 => Err("That encloses no ground".into()),
        n if n > MOST => Err("Too much ground for one call, at most 1.4 square kilometres".into()),
        _ => Ok(points),
    }
}

/// Rings around a slanted edge have steps; round them off.
pub(super) fn even_edge(weights: &mut Heights) {
    for _ in 0..4 {
        *weights = weights.iter().map(|(&(x, z), &here)| {
            let near = [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].map(|k| weights.get(&k).copied().unwrap_or(0.0));
            ((x, z), (here * 2.0 + near.iter().sum::<f32>()) / 6.0)
        }).collect();
    }
}

/// How far along from `a` to `b` the nearest place to `at` lies.
fn share(a: Vec2, b: Vec2, at: Vec2) -> f32 { ((at - a).dot(b - a) / (b - a).length_squared().max(1e-6)).clamp(0.0, 1.0) }

/// 1 inside the range, fading to 0 over `soft` outside it.
fn band(value: f32, [low, high]: [f32; 2], soft: f32) -> f32 {
    (1.0 - (low - value).max(value - high).max(0.0) / soft).clamp(0.0, 1.0)
}

fn slope(ground: &Heights, (x, z): Key) -> f32 {
    let Some(&here) = ground.get(&(x, z)) else { return 0.0 };
    let rise = |a: Key, b: Key| {
        let (a, b) = (ground.get(&a), ground.get(&b));
        (b.unwrap_or(&here) - a.unwrap_or(&here)) / if a.is_some() && b.is_some() { 4.0 } else { 2.0 }
    };
    rise((x - 1, z), (x + 1, z)).hypot(rise((x, z - 1), (x, z + 1))).atan().to_degrees()
}

/// Limits read from `only`.
#[derive(Default)]
pub(super) struct Limits { pub(super) slope: Option<[f32; 2]>, height: Option<[f32; 2]>, texture: Option<u32>, form: Option<(bool, i32)> }

impl Limits {
    pub(super) fn read(args: &Value) -> Result<Self, String> {
        let only = &args["only"];
        if only.is_null() { return Ok(Self::default()); }
        let known = ["slope", "height", "texture", "form", "form_size"];
        if let Some(wrong) = only.as_object().ok_or("only has to be an object")?.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(format!("only knows no {wrong}, but {}", known.join(", ")));
        }
        let range = |name: &str| -> Result<Option<[f32; 2]>, String> {
            if !given(only, name) { return Ok(None); }
            let list: Vec<f32> = only[name].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
            match list[..] { [a, b] if a <= b => Ok(Some([a, b])), _ => Err(format!("only.{name} has to be [from, to]")) }
        };
        let form = match only["form"].as_str() {
            None => None,
            Some(form @ ("ridges" | "hollows")) => Some((form == "ridges", (within(only, "form_size", 8.0, 4.0, 60.0)? / 2.0).round() as i32)),
            _ => return Err("only.form has to be ridges or hollows".into()),
        };
        Ok(Self { slope: range("slope")?, height: range("height")?, form,
            texture: given(only, "texture").then(|| super::id(&only["texture"], "only.texture")).transpose()? })
    }

    fn any(&self) -> bool { self.slope.is_some() || self.height.is_some() || self.texture.is_some() || self.form.is_some() }

    /// Points needed around those that change.
    pub(super) fn margin(&self) -> i32 { self.form.map_or(1, |f| f.1 + 1) }

    /// Everything but the texture, which is not known here.
    fn weight(&self, ground: &Heights, key: Key) -> f32 {
        let Some(&here) = ground.get(&key) else { return 0.0 };
        let mut weight = 1.0;
        if let Some(range) = self.slope { weight *= band(slope(ground, key), range, 5.0); }
        if let Some(range) = self.height { weight *= band(here, range, 4.0); }
        if let Some((ridges, reach)) = self.form {
            // Opposite points in pairs, so an even slope counts as flat.
            let pairs: Vec<f32> = [(1.0, 0.0), (0.7, 0.7), (0.0, 1.0), (-0.7, 0.7)].iter().filter_map(|&(x, z): &(f32, f32)| {
                let (x, z) = ((x * reach as f32).round() as i32, (z * reach as f32).round() as i32);
                Some((ground.get(&(key.0 + x, key.1 + z))? + ground.get(&(key.0 - x, key.1 - z))?) / 2.0)
            }).collect();
            if pairs.is_empty() { return 0.0; }
            let above = (here - pairs.iter().sum::<f32>() / pairs.len() as f32) / (reach as f32 * 2.0);
            let t = (if ridges { above } else { -above } * 20.0 - 1.0).clamp(0.0, 1.0);
            weight *= t * t * (3.0 - 2.0 * t);
        }
        weight
    }
}

/// The width at each point.
pub(super) fn widths(args: &Value, width: f32, count: usize) -> Result<Vec<f32>, String> {
    let Some(list) = args["widths"].as_array() else { return Ok(vec![width; count]) };
    list.iter().map(|w| w.as_f64().map(|w| w as f32).filter(|w| (1.0..=100.0).contains(w))).collect::<Option<Vec<_>>>()
        .filter(|w| w.len() == count).ok_or_else(|| "widths has to hold a width of 1 to 100 for each point".into())
}

/// The heights along a way: over the ground, or straight between two points that
/// both have a height, evened out and nowhere steeper than `steepest`.
pub(super) fn grade(way: &mut [Vec3], even: f32, steepest: f32) {
    let mut along = vec![0.0f32; way.len()];
    for i in 1..way.len() { along[i] = along[i - 1] + way[i].xz().distance(way[i - 1].xz()); }
    let Some(&whole) = along.last() else { return };
    let raw: Vec<f32> = way.iter().map(|p| p.y).collect();
    let mut sums = vec![0.0f64];
    for h in &raw { sums.push(sums.last().unwrap() + *h as f64); }
    let mut soft: Vec<f32> = (0..way.len()).map(|i| {
        // As far to both sides, so both ends keep their height.
        let reach = (even / 2.0).min(along[i]).min(whole - along[i]);
        let a = along.partition_point(|&d| d < along[i] - reach - 1e-3);
        let b = along.partition_point(|&d| d <= along[i] + reach + 1e-3);
        ((sums[b] - sums[a]) / (b - a).max(1) as f64) as f32
    }).collect();
    // The mean of the lowest line above and the highest below that are both flat enough.
    let rise = steepest.to_radians().tan();
    let (mut upper, mut lower) = (soft.clone(), soft.clone());
    for i in (1..soft.len()).chain((0..soft.len().saturating_sub(1)).rev().map(|i| i + soft.len())) {
        let (i, from) = if i < soft.len() { (i, i - 1) } else { (i - soft.len(), i - soft.len() + 1) };
        let step = rise * (along[i] - along[from]).abs();
        upper[i] = upper[i].max(upper[from] - step);
        lower[i] = lower[i].min(lower[from] + step);
    }
    for i in 0..soft.len() { soft[i] = (upper[i] + lower[i]) / 2.0; }
    for (p, h) in way.iter_mut().zip(soft) { p.y = h; }
}

/// For each point near the way: distance to its middle, its height and width there.
pub(super) fn beside(way: &[Vec3], widths: &[f32], shoulder: f32) -> HashMap<Key, (f32, f32, f32)> {
    let mut out: HashMap<Key, (f32, f32, f32)> = HashMap::new();
    for i in 1..way.len() {
        let (a, b) = (way[i - 1], way[i]);
        let reach = widths[i - 1].max(widths[i]) / 2.0 + shoulder;
        for key in area_ops::rectangle(a.xz().min(b.xz()) - reach, a.xz().max(b.xz()) + reach) {
            let at = area_ops::world(key);
            let t = share(a.xz(), b.xz(), at);
            let distance = at.distance(a.xz().lerp(b.xz(), t));
            if distance <= reach && out.get(&key).is_none_or(|o| distance < o.0) {
                out.insert(key, (distance, a.y + (b.y - a.y) * t, widths[i - 1] + (widths[i] - widths[i - 1]) * t));
            }
        }
    }
    out
}

impl World<'_, '_, '_, '_, '_> {
    /// Get ready to change these points and read the ground around them.
    pub(super) fn begin(&mut self, points: &HashSet<Key>, margin: i32) -> Result<Heights, String> {
        let ground = self.around(points, margin)?;
        if let Some(reason) = self.edit.blocked() { return Err(reason.into()); }
        Ok(ground)
    }

    /// The ground around these points.
    pub(super) fn around(&mut self, points: &HashSet<Key>, margin: i32) -> Result<Heights, String> {
        let first = points.iter().copied().find(|&k| self.ground(area_ops::world(k)).is_some())
            .ok_or("None of this ground is loaded, use set_camera first")?;
        self.workable(area_ops::world(first))?;
        let (low, high) = area_ops::bounds(points).ok_or("That encloses no ground")?;
        let range = ((low.0 - margin, low.1 - margin), (high.0 + margin, high.1 + margin));
        Ok(crate::area_tool::gather(range, self.edit, self.paint, self.streaming))
    }

    /// How much of these textures is painted at each point.
    pub(super) fn shares(&mut self, points: &Heights, wanted: &dyn Fn(u32) -> bool) -> Heights {
        let mut shares = Heights::new();
        let Some((low, high)) = area_ops::bounds(points.keys()) else { return shares };
        self.streaming.for_tiles((area_ops::world(low), area_ops::world(high)), self.edit, self.paint, &mut |edit, paint| {
            for &key in points.keys() {
                let at = area_ops::world(key);
                if (at - edit.origin).abs().max_element() > 256.0 { continue; }
                // The far edge reads the place just inside it.
                let Some(texel) = paint.texel_at(at.min(edit.origin + 255.75)) else { continue };
                shares.insert(key, texel.iter().filter(|t| wanted(t.0)).map(|t| t.1).sum());
            }
            (false, false)
        });
        shares
    }

    /// How far each point may change.
    pub(super) fn limited(&mut self, limits: &Limits, weights: &mut Heights, ground: &Heights) {
        if !limits.any() { return; }
        for (&key, weight) in weights.iter_mut() { *weight *= limits.weight(ground, key); }
        if let Some(texture) = limits.texture {
            let shares = self.shares(weights, &|t| t == texture);
            for (key, weight) in weights.iter_mut() { *weight *= shares.get(key).copied().unwrap_or(0.0).clamp(0.0, 1.0); }
        }
        weights.retain(|_, w| *w > 0.0);
    }

    fn write(&mut self, new: &Heights, ground: &Heights, label: &'static str) -> Done {
        let changed = crate::area_tool::write_heights(new, self.edit, self.paint, self.streaming);
        self.finish();
        if !changed { return Err("Nothing changed. The ground may be protected, or no ground fits the limits.".into()); }
        let (mut up, mut down, mut count) = (0.0f32, 0.0f32, 0);
        let (mut min, mut max) = (f32::MAX, f32::MIN);
        for (key, &height) in new {
            let Some(old) = ground.get(key) else { continue };
            (up, down) = (up.max(height - old), down.max(old - height));
            (min, max) = (min.min(height), max.max(height));
            if (height - old).abs() > 0.05 { count += 1; }
        }
        let tenth = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        Ok((text(json!({"changed_square_metres": count * 4, "most_raised": tenth(up), "most_lowered": tenth(down),
            "lowest": tenth(min), "highest": tenth(max), "layer": self.edit.zone_target.as_ref().map(|l| &l.name)})), Some(label)))
    }

    /// Keep a change where the limits allow it.
    pub(super) fn keep_limits(&mut self, args: &Value, new: &mut Heights) -> Result<(), String> {
        let limits = Limits::read(args)?;
        if !limits.any() || new.is_empty() { return Ok(()); }
        let ground = self.begin(&new.keys().copied().collect(), limits.margin())?;
        let mut weights: Heights = new.keys().map(|&k| (k, 1.0)).collect();
        self.limited(&limits, &mut weights, &ground);
        new.retain(|key, height| match (weights.get(key), ground.get(key)) {
            (Some(weight), Some(old)) => { *height = old + (*height - old) * weight; true }
            _ => false,
        });
        Ok(())
    }

    fn make_ridge(&mut self, args: &Value) -> Done {
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        line.range(0.0)?;
        let ridge = Ridge { valley: args["valley"].as_bool().unwrap_or(false), height: within(args, "height", 40.0, 1.0, 600.0)?,
            width: within(args, "width", 90.0, 8.0, 600.0)?, spacing: within(args, "spacing", 60.0, 0.0, 600.0)?,
            branches: within(args, "branches", 1.0, 0.0, 2.0)?, rough: within(args, "rough", 0.5, 0.0, 1.0)?,
            seed: within(args, "seed", 1.0, 0.0, 9999.0)? as u32 };
        let points: Vec<Vec3> = line.0.iter().map(|p| Vec3::new(p.0.x, 0.0, p.0.y)).collect();
        let (low, high) = ridge::reach(&points, &ridge).ok_or("The line is too short")?;
        if (high.0 - low.0) as f32 * (high.1 - low.1) as f32 > super::MOST_POINTS { return Err("Too much ground for one call, split it up".into()); }
        let near: HashSet<Key> = line.0.iter().map(|p| area_ops::key(p.0)).collect();
        self.begin(&near, 1)?;
        let ground = crate::area_tool::gather((low, high), self.edit, self.paint, self.streaming);
        let mut new = ridge::apply(&points, &ridge, &ground);
        self.keep_limits(args, &mut new)?;
        self.write(&new, &ground, "AI: ridge")
    }

    /// Weights of the chosen points and the ground around them.
    fn chosen(&mut self, args: &Value, feather: f32) -> Result<(Heights, Heights), String> {
        let (points, limits) = (region(args)?, Limits::read(args)?);
        let feather = within(args, "feather", feather, 0.0, 200.0)?;
        let ground = self.begin(&points, limits.margin())?;
        let mut weights = area_ops::weights(&points, feather);
        if feather >= 4.0 { even_edge(&mut weights); }
        weights.retain(|key, _| ground.contains_key(key));
        self.limited(&limits, &mut weights, &ground);
        if weights.is_empty() { return Err("No ground there fits the limits".into()); }
        Ok((weights, ground))
    }

    fn form_ground(&mut self, args: &Value) -> Done {
        let form = args["form"].as_str().unwrap_or_default();
        let op = FORMS.iter().find(|f| f.0 == form).map(|f| f.1);
        if op.is_none() && form != "strata" { return Err(format!("form has to be strata, {}", FORMS.map(|f| f.0).join(", "))); }
        let steps = matches!(form, "terraces" | "strata");
        let height = if steps { within(args, "height", 6.0, 1.0, 60.0)? } else { within(args, "height", 30.0, 0.1, 600.0)? };
        let size = within(args, "size", 40.0, 4.0, 400.0)?;
        let amount = if form == "exaggerate" { within(args, "amount", 1.5, 0.0, 4.0)? } else { within(args, "amount", 0.7, 0.0, 1.0)? };
        let angle = number(args, "angle")?.unwrap_or(0.0);
        let settings = OpSettings { op: op.unwrap_or_default(), angle, seed: within(args, "seed", 1.0, 0.0, 9999.0)? as u32,
            // The operations share their numbers: a terrace is a quarter of the size, noise a quarter of the height.
            height: if form == "noise" { height * 4.0 } else { height }, size: if steps { height * 4.0 } else { size },
            amount: if form == "flatten" { amount * 2.0 } else { amount },
            passes: within(args, "passes", 4.0, 1.0, 32.0)? as u32, talus: within(args, "steepest", 35.0, 5.0, 80.0)? };
        let (weights, ground) = self.chosen(args, 16.0)?;
        let new = if op.is_some() { area_ops::apply(&settings, &weights, &ground) } else {
            let strata = Strata { thickness: height, relief: amount, towards: angle, ..default() };
            weights.iter().map(|(&key, &weight)| {
                let old = ground[&key];
                let steep = band(slope(&ground, key), [strata.slope, 90.0], 10.0);
                (key, old + (strata.carve(old, area_ops::world(key)) - old) * weight * steep)
            }).collect()
        };
        self.write(&new, &ground, "AI: ground formed")
    }

    /// Starts the weather; `weathered` answers when it is over.
    pub(super) fn weather_ground(&mut self, args: &Value) -> Result<Await, String> {
        let water = Water { strength: within(args, "strength", 1.0, 0.1, 3.0)?, spacing: within(args, "spacing", 60.0, 16.0, 200.0)?,
            settle: within(args, "settle", 0.5, 0.0, 1.0)?, soften: within(args, "soften", 0.3, 0.0, 1.0)?,
            talus: within(args, "steepest", 45.0, 20.0, 80.0)?, seed: within(args, "seed", 1.0, 0.0, 9999.0)? as u32 };
        let (weights, ground) = self.chosen(args, 24.0)?;
        let (send, result) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (asked, before) = (stop.clone(), ground.clone());
        std::thread::spawn(move || { let _ = send.send(erosion::run(&water, &weights, &before, &AtomicU32::new(0), &asked)); });
        Ok(Await::Weather(Weather { result: Mutex::new(result), stop, ground }))
    }

    pub(super) fn weathered(&mut self, weather: &Weather, late: bool) -> Option<Answer> {
        let result = match weather.result.lock().unwrap().try_recv() {
            Err(TryRecvError::Empty) if !late => return None,
            Err(TryRecvError::Empty) => return Some(Err("That takes too long. Choose less ground at once.".into())),
            Ok(Some(result)) => result,
            _ => return Some(Err("The weather could not be computed".into())),
        };
        let points: HashSet<Key> = result.heights.keys().copied().collect();
        let now = match self.begin(&points, 0) { Ok(now) => now, Err(error) => return Some(Err(error)) };
        if points.iter().any(|k| now.get(k) != weather.ground.get(k)) {
            return Some(Err("The ground was changed meanwhile; nothing was done".into()));
        }
        Some(match self.write(&result.heights, &now, "AI: weather") {
            Ok((answer, label)) => {
                self.edit.options.masks.traces = Some(Arc::new(result.traces));
                self.state.mcp.label = label;
                answer
            }
            Err(error) => Err(error),
        })
    }

    fn make_path(&mut self, args: &Value) -> Done {
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        let width = within(args, "width", 6.0, 1.0, 100.0)?;
        let widths = widths(args, width, line.0.len())?;
        let shoulder = within(args, "shoulder", 10.0, 1.0, 100.0)?;
        let steepest = within(args, "max_slope", 20.0, 1.0, 60.0)?;
        let even = within(args, "even", 30.0, 0.0, 200.0)?;
        let depth = within(args, "depth", 0.0, -20.0, 40.0)?;
        let length: f32 = line.0.windows(2).map(|w| w[0].0.distance(w[1].0)).sum();
        if length < 2.0 || length > 6000.0 { return Err("The way has to be 2 to 6000 m long".into()); }
        let points: Vec<Vec3> = line.0.iter().map(|p| Vec3::new(p.0.x, p.1.unwrap_or(0.0), p.0.y)).collect();
        // Both are laid out by the same steps.
        let mut way = terrain_tools::spline(&points);
        let widths = terrain_tools::sample_widths(&points, &widths, width, way.len());
        let mut at = 0;
        for (i, pair) in points.windows(2).enumerate() {
            let steps = terrain_tools::spline(pair).len() - 1;
            let straight = line.0[i].1.is_some() && line.0[i + 1].1.is_some();
            for n in 0..=steps {
                if straight || (n == 0 && line.0[i].1.is_some()) || (n == steps && line.0[i + 1].1.is_some()) { continue; }
                let p = &mut way[at + n];
                p.y = self.ground(p.xz()).ok_or_else(|| format!("No loaded ground at {:.0}, {:.0}; use set_camera with load_radius", p.x, p.z))?;
            }
            at += steps;
        }
        grade(&mut way, even, steepest);
        if args["downhill"].as_bool().unwrap_or(false) { crate::river_course::downhill(&mut way); }
        let steep = way.windows(2).map(|w| (w[1].y - w[0].y).abs() / w[1].xz().distance(w[0].xz()).max(0.01)).fold(0.0, f32::max);
        let near = beside(&way, &widths, shoulder);
        if near.len() > MOST { return Err("Too much ground for one call, split it up".into()); }
        let ground = self.begin(&near.keys().copied().collect(), 0)?;
        let new: Heights = near.into_iter().filter_map(|(key, (distance, height, width))| {
            let old = *ground.get(&key)?;
            Some((key, old + (height - depth - old) * terrain_tools::path_weight(distance, width, shoulder)))
        }).collect();
        let (answer, label) = self.write(&new, &ground, "AI: way")?;
        let mut answer = answer?;
        answer.push(json!({"type": "text", "text": json!({"length": length.round(), "steepest_degrees": steep.atan().to_degrees().round(),
            "from_height": (way[0].y - depth).round(), "to_height": (way[way.len() - 1].y - depth).round()}).to_string()}));
        Ok((Ok(answer), label))
    }

    fn find_river_course(&mut self, args: &Value) -> Answer {
        let from = place(args)?;
        let to = match (number(args, "to_x")?, number(args, "to_z")?) {
            (Some(x), Some(z)) => Some(Vec2::new(x, z)),
            (None, None) => None,
            _ => return Err("Give both to_x and to_z".into()),
        };
        self.workable(from)?;
        let reach = to.map_or(1024.0, |to| to.distance(from) * 0.5 + 256.0);
        if reach > 2048.0 { return Err("The end is too far away".into()); }
        let middle = to.map_or(from, |to| (from + to) / 2.0);
        let mut ground = crate::patch::Patch::new(area_ops::key(middle - reach), reach as usize + 2);
        self.streaming.read_patch(&mut ground, self.edit);
        let mut way = crate::river_course::find(&ground, from, to).ok_or("There is no way over the loaded ground")?;
        let dip = to.is_none() && crate::river_course::end_in_dip(&mut way, 6.0);
        let cut = crate::river_course::downhill(&mut way);
        let tenth = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
        // No more than another tool takes.
        let every = way.len().div_ceil(400).max(1);
        let last = way.len() - 1;
        let length: f32 = way.windows(2).map(|w| w[0].xz().distance(w[1].xz())).sum();
        text(json!({"points": way.iter().enumerate().filter(|(i, _)| i % every == 0 || *i == last)
            .map(|(_, p)| [tenth(p.x), tenth(p.z), tenth(p.y)]).collect::<Vec<_>>(), "length": length.round(),
            "deepest_cut": tenth(cut), "ends_in_a_dip": dip}))
    }

    fn set_holes(&mut self, args: &Value) -> Done {
        let open = args["open"].as_bool().ok_or("open has to be true or false")?;
        let points = region(args)?;
        self.begin(&points, 0)?;
        let holes: Vec<(Vec2, bool)> = points.iter().map(|&k| area_ops::world(k))
            .filter(|&at| self.state.data.sample(self.streaming, self.loaded, self.edit, at).is_some_and(|s| s.0 != open))
            .map(|at| (at, open)).collect();
        if holes.is_empty() { return Err("Nothing to change there".into()); }
        self.state.data.lay(self.streaming, self.loaded, self.edit, &holes, &[]);
        Ok((text(json!({"changed_square_metres": holes.len() * 4})), Some("AI: holes")))
    }

    fn protect_ground(&mut self, args: &Value) -> Answer {
        let release = args["release"].as_bool().unwrap_or(false);
        let everywhere = release && !["area", "outline", "points"].iter().any(|n| given(args, n));
        let points = if everywhere { self.state.mcp.protected.clone() } else { region(args)? };
        let masks = &mut self.edit.options.masks;
        let (all, own) = (Arc::make_mut(&mut masks.protected), &mut self.state.mcp.protected);
        for key in points {
            if release { if own.remove(&key) { all.remove(&key); } } else if all.insert(key) { own.insert(key); }
        }
        masks.serial += 1;
        text(json!({"protected_square_metres": own.len() * 4, "with_those_of_the_user": all.len() * 4}))
    }

    fn sculpt_layer(&mut self, args: &Value) -> Done {
        if !self.zone() { return Err("Open a zone first".into()); }
        let action = args["action"].as_str().unwrap_or_default();
        let name = args["name"].as_str().unwrap_or_default().trim();
        let mut label = None;
        if action == "leave" {
            self.edit.end_stroke();
            self.edit.zone_target = None;
        } else if action != "list" {
            if !LAYER_ACTIONS.contains(&action) { return Err(format!("action has to be {}", LAYER_ACTIONS.join(", "))); }
            if name.is_empty() || name.len() > 60 { return Err("name has to be 1 to 60 letters".into()); }
            let same: Vec<u64> = self.streaming.zone.living().filter(|l| l.name == name).map(|l| l.id).collect();
            self.workable(Vec2::new(self.orbit.focus.x, self.orbit.focus.z))?;
            if action == "new" {
                if !same.is_empty() { return Err(format!("There is a layer {name} already")); }
                label = self.change_layer(Request::Add);
                let id = self.edit.zone_target.as_ref().ok_or("No layer was made")?.id;
                self.change_layer(Request::Rename(id, name.to_owned()));
            } else {
                let [id] = same[..] else { return Err(format!("There {} layer {name}, see list", if same.is_empty() { "is no" } else { "is more than one" })) };
                let value = &args["value"];
                label = self.change_layer(match action {
                    "choose" => Request::Select(id),
                    "show" | "hide" => Request::Show(id, action == "show"),
                    "strength" => Request::Strength(id, value.as_f64().filter(|v| (0.0..=1.0).contains(v)).ok_or("value has to be 0 to 1")? as f32),
                    "join" => Request::Blend(id, BLENDS.iter().find(|b| Some(b.0) == value.as_str()).ok_or("value has to be add, raise or lower")?.1),
                    "rename" => {
                        let new = value.as_str().map(str::trim).filter(|v| !v.is_empty() && v.len() <= 60).ok_or("value has to be the new name")?;
                        if self.streaming.zone.living().any(|l| l.name == new) { return Err(format!("There is a layer {new} already")); }
                        Request::Rename(id, new.to_owned())
                    }
                    "lock" | "unlock" => Request::Lock(id, action == "lock"),
                    "up" | "down" => Request::Shift(id, action == "up"),
                    "merge" => Request::Bake(id),
                    _ => Request::Remove(id),
                });
            }
        }
        let current = self.edit.zone_target.as_ref().map(|l| l.id);
        Ok((text(json!({"changes_go_to": self.edit.zone_target.as_ref().map_or("the ground itself", |l| &l.name),
            "layers_from_below": self.streaming.zone.living().map(|l| json!({"name": l.name, "visible": l.visible, "strength": l.opacity,
                "join": BLENDS.iter().find(|b| b.1 == l.blend).map(|b| b.0), "locked": l.locked, "chosen": Some(l.id) == current})).collect::<Vec<_>>()})), label))
    }

    fn change_layer(&mut self, request: Request) -> Option<&'static str> {
        crate::zone_layers::carry_out(request, self.edit, self.paint, self.streaming)
    }

    pub(super) fn shape_call(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "make_ridge" => self.make_ridge(args),
            "form_ground" => self.form_ground(args),
            "make_path" => self.make_path(args),
            "set_holes" => self.set_holes(args),
            "sculpt_layer" => self.sculpt_layer(args),
            "protect_ground" => Ok((self.protect_ground(args), None)),
            _ => Ok((self.find_river_course(args), None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(height: impl Fn(Vec2) -> f32) -> Heights {
        area_ops::rectangle(Vec2::splat(-60.0), Vec2::splat(60.0)).into_iter().map(|k| (k, height(area_ops::world(k)))).collect()
    }

    #[test]
    fn a_way_is_even_and_never_too_steep() {
        let mut way: Vec<Vec3> = (0..200).map(|i| Vec3::new(i as f32, if i > 100 { 30.0 } else { 0.0 }, 0.0)).collect();
        grade(&mut way, 20.0, 15.0);
        let most = 15f32.to_radians().tan() + 1e-3;
        assert!(way.windows(2).all(|w| (w[1].y - w[0].y).abs() <= most));
        assert!(way[0].y < 1.0 && way[199].y > 29.0, "{} {}", way[0].y, way[199].y);
        // What is flat enough already keeps its ends.
        let mut ramp: Vec<Vec3> = (0..50).map(|i| Vec3::new(i as f32, i as f32 * 0.1, 0.0)).collect();
        grade(&mut ramp, 20.0, 15.0);
        assert!(ramp.iter().enumerate().all(|(i, p)| (p.y - i as f32 * 0.1).abs() < 1e-2));
    }

    #[test]
    fn points_beside_a_way_know_its_height_and_width() {
        let near = beside(&[Vec3::ZERO, Vec3::new(40.0, 10.0, 0.0)], &[4.0, 8.0], 6.0);
        let (distance, height, width) = near[&(10, 2)];
        assert!((distance - 4.0).abs() < 1e-3 && (height - 5.0).abs() < 1e-3 && (width - 6.0).abs() < 1e-3);
        assert!(!near.contains_key(&(10, 6)));
    }

    #[test]
    fn limits_find_slopes_heights_and_forms() {
        let read = |only: Value| Limits::read(&json!({"only": only}));
        let slope_ground = ground(|p| if p.x > 0.0 { p.x } else { 0.0 });
        let steep = read(json!({"slope": [30, 90]})).unwrap();
        assert_eq!((steep.weight(&slope_ground, (10, 0)), steep.weight(&slope_ground, (-10, 0))), (1.0, 0.0));
        let high = read(json!({"height": [20, 90]})).unwrap();
        assert_eq!((high.weight(&slope_ground, (20, 0)), high.weight(&slope_ground, (2, 0))), (1.0, 0.0));
        let roof = ground(|p| -p.x.abs());
        let (crest, hollow) = (read(json!({"form": "ridges"})).unwrap(), read(json!({"form": "hollows"})).unwrap());
        assert!(crest.weight(&roof, (0, 0)) > 0.9 && crest.weight(&roof, (12, 0)) == 0.0 && hollow.weight(&roof, (0, 0)) == 0.0);
        for wrong in [json!(3), json!({"slop": [1, 2]}), json!({"slope": [5, 2]}), json!({"form": "round"}), json!({"texture": "grass"})] {
            assert!(read(wrong.clone()).is_err(), "{wrong}");
        }
        assert!(!Limits::read(&json!({})).unwrap().any());
    }

    #[test]
    fn a_slanted_edge_has_no_steps() {
        let points = region(&json!({"outline": [[0, 0], [200, 60], [0, 200]]})).unwrap();
        let mut soft = area_ops::weights(&points, 16.0);
        // Along the slanted edge, 10 m inside of it.
        let roughness = |w: &Heights| (20..70).map(|x| w[&(x, (x as f32 * 0.3) as i32 + 5)]).collect::<Vec<_>>()
            .windows(2).map(|p| (p[1] - p[0]).abs()).fold(0.0, f32::max);
        let before = roughness(&soft);
        even_edge(&mut soft);
        assert!(roughness(&soft) < before * 0.9, "{before} {}", roughness(&soft));
        assert!((soft[&(20, 50)] - 1.0).abs() < 1e-4 && soft.values().all(|w| (0.0..=1.0001).contains(w)));
    }

    #[test]
    fn a_place_is_an_area_an_outline_or_a_line() {
        assert_eq!(region(&json!({"area": [0, 0, 20, 10]})).unwrap().len(), 66);
        let line = region(&json!({"points": [[0, 0], [100, 0]], "radius": 10})).unwrap();
        assert!(line.contains(&(25, 5)) && line.contains(&(-5, 0)) && !line.contains(&(25, 6)));
        assert!(region(&json!({"points": [[0, 0]], "radius": 10})).unwrap().contains(&(3, 3)));
        for wrong in [json!({}), json!({"points": [[0, 0]]}), json!({"area": [0, 0, 20, 10], "points": [[0, 0]], "radius": 5}),
            json!({"points": [[0, 0], [5000, 5000]], "radius": 600})] { assert!(region(&wrong).is_err(), "{wrong}"); }
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
    }
}
