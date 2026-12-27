//! Painting that follows the ground, for AI clients: hollows, ridges, the way the water
//! takes, the foot of slopes, ways with worn edges, shores, and what grows on a texture.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::prelude::*;
use serde_json::{Value, json};
use wildstar_formats::area::data_write::{NO_CLUTTER, ROAD};

use super::paint::{Shape, hex};
use super::shape::{Done, given, region, widths, with_place};
use super::{Line, World, holds, id, query, text, tool, within};
use crate::area_ops::{self, Relief, Heights, Key};
use crate::erosion::Trace;
use crate::shaping::Traces;
use crate::terrain_tools::{self, NoiseKind, noise};

pub const FORMS: [&str; 6] = ["hollows", "ridges", "streams", "foot", "worn", "settled"];
/// Metres of ground read around a place to know where its water comes from.
const UPHILL: f32 = 120.0;

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    vec![
        tool("shade_ground", "Tint the ground by its form, one undo step: hollows and streams darker, ridges and crests lighter, with soft patches. \
            Gives painted ground depth. Do it once, after shaping and texturing; each call adds to the one before.", json!({
            "points": {"type": "array", "minItems": 1, "maxItems": 500, "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3},
                "description": "Brush: one or more [x, z], joined by a line; needs radius"}, "radius": n("Metres to each side of the points, 1 to 600"),
            "core": n("Share of the radius with the full strength, 0 to 0.95, default 0.5"),
            "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "Instead of points: [min_x, min_z, max_x, max_z]"},
            "feather": n("Metres over which the edge of area fades out, 0 to 200, default 0"),
            "hollows": n("0 to 1, default 0.45"), "ridges": n("0 to 1, default 0.35"), "streams": n("0 to 1, default 0.3"), "vary": n("Soft patches, 0 to 1, default 0.15"),
            "size": n("Metres of the forms, 4 to 60, default 12"), "shadow_color": s("#rrggbb the dark parts go towards, default only darker"),
            "light_color": s("#rrggbb the light parts go towards, default only lighter")}), &[], false, false),
        tool("paint_way", "Paint a road or path with worn, uneven edges, one undo step. Use the points and widths given to make_path. \
            Marks it as road, so no plants grow on it and scatter_objects keeps off.", json!({
            "points": {"type": "array", "minItems": 2, "maxItems": 500, "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}, "description": "Middle of the way as [x, z]"},
            "width": n("Metres, 1 to 100, default 6"), "widths": {"type": "array", "maxItems": 500, "items": {"type": "number"}, "description": "Instead: a width for each point"},
            "texture": i("Texture id of the way"), "edge_texture": i("Texture id beside it, such as gravel or trampled grass"),
            "edge": n("Metres of the edge to each side, 0.5 to 40, default 2.5"), "ragged": n("How uneven, 0 to 1, default 0.6"),
            "tint": s("#rrggbb colour of the way"), "tint_strength": n("0 to 1, default 0.5"), "strength": n("0 to 1, default 1"),
            "mark": b("Mark it as road without plants, default true")}), &["points", "texture"], false, false),
        tool("paint_shore", "Paint the bed and the shores of all water in a place, one undo step: the bed below the water, a band beside it, both darker where wet. \
            Do it after make_lake and make_river.", with_place(json!({
            "bed": i("Texture id below the water, such as mud or pebbles"), "shore": i("Texture id beside the water, such as sand"),
            "width": n("Metres of the band beside the water, 1 to 40, default 4"), "rise": n("Metres above the water it reaches at most, 0.2 to 20, default 1.5"),
            "wet": n("How much darker, 0 to 1, default 0.35"), "ragged": n("How uneven, 0 to 1, default 0.5"), "strength": n("0 to 1, default 1")})), &[], false, false),
        tool("list_clutter", "Small plants and stones that textures can grow (clutter), by name, or those of one texture.", json!({
            "query": s("Words, for example grass or fern"), "texture": i("Instead: what this texture grows now")}), &[], true, false),
        tool("set_texture_clutter", "Let a texture grow another clutter. Changes every map that uses this texture, is written to the game folder at once \
            and is not part of undo; only when the user wants that. set_clutter keeps single places bare instead.", json!({
            "texture": i("Texture id"), "clutter": i("Id from list_clutter, 0 for none")}), &["texture", "clutter"], false, true),
    ]
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool { matches!(name, "shade_ground" | "paint_way" | "paint_shore" | "list_clutter" | "set_texture_clutter") }

fn smooth(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

/// A value for each point of the 2 m grid.
pub struct Form { low: Key, wide: usize, values: Vec<f32> }

impl Form {
    fn new((low, high): (Key, Key), value: impl Fn(Key) -> f32) -> Self {
        let values = (low.1..=high.1).flat_map(|z| (low.0..=high.0).map(move |x| (x, z))).map(value).collect();
        Self { low, wide: (high.0 - low.0 + 1) as usize, values }
    }

    fn get(&self, (x, z): Key) -> f32 {
        let (x, z) = (x - self.low.0, z - self.low.1);
        if x < 0 || z < 0 || x as usize >= self.wide { return f32::NAN; }
        self.values.get(z as usize * self.wide + x as usize).copied().unwrap_or(f32::NAN)
    }

    /// Even between the points; those without a value do not count.
    pub fn at(&self, at: Vec2) -> f32 {
        let (cell, part) = ((at / 2.0).floor(), (at / 2.0).fract_gl());
        let (mut sum, mut total) = (0.0, 0.0);
        for (dx, dz, share) in [(0, 0, (1.0 - part.x) * (1.0 - part.y)), (1, 0, part.x * (1.0 - part.y)), (0, 1, (1.0 - part.x) * part.y), (1, 1, part.x * part.y)] {
            let value = self.get((cell.x as i32 + dx, cell.y as i32 + dz));
            if !value.is_nan() { sum += value * share; total += share; }
        }
        if total > 1e-4 { sum / total } else { 0.0 }
    }
}

/// How far a point lies above (or below) the ground around it, as rise per metre.
/// Opposite points in pairs, so an even slope counts as flat.
fn bend(ground: &Form, (x, z): Key, metres: f32) -> f32 {
    let here = ground.get((x, z));
    let reach = (metres / 2.0).max(1.0);
    let (mut sum, mut count) = (0.0, 0.0);
    for (dx, dz) in [(1.0, 0.0), (0.7, 0.7), (0.0, 1.0), (-0.7, 0.7)] {
        let (dx, dz) = ((dx * reach as f32).round() as i32, (dz * reach as f32).round() as i32);
        let pair = (ground.get((x + dx, z + dz)) + ground.get((x - dx, z - dz))) / 2.0;
        if !pair.is_nan() { sum += pair; count += 1.0; }
    }
    if count == 0.0 || here.is_nan() { 0.0 } else { (here - sum / count) / (reach * 2.0) }
}

/// Degrees.
fn slope(ground: &Form, (x, z): Key) -> f32 {
    let here = ground.get((x, z));
    let or = |k| { let h = ground.get(k); if h.is_nan() { here } else { h } };
    let rise = Vec2::new(or((x + 1, z)) - or((x - 1, z)), or((x, z + 1)) - or((x, z - 1))) / 4.0;
    if rise.is_nan() { 0.0 } else { rise.length().atan().to_degrees() }
}

/// Where water runs, 0 to 1, with a gully about every `spacing` metres.
fn streams(heights: &Heights, ground: &Form, range: (Key, Key), spacing: f32) -> Form {
    let flow = crate::erosion::flow(heights);
    let least = spacing * spacing * 0.5;
    let thin = Form::new(((range.0.0 - 2, range.0.1 - 2), (range.1.0 + 2, range.1.1 + 2)), |key| {
        let Some(area) = flow.get(&key) else { return 0.0 };
        // On level ground its course is chance.
        smooth((area / least).max(1.0).ln() / 12f32.ln()) * smooth((slope(ground, key) - 1.5) / 3.0)
    });
    let around = |(x, z): Key| (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| ((x + dx, z + dz), [4.0, 2.0, 1.0][(dx as i32).abs() as usize + (dz as i32).abs() as usize])));
    // A stream is wider than one point, and runs softly instead of along the grid.
    let wide = Form::new(((range.0.0 - 1, range.0.1 - 1), (range.1.0 + 1, range.1.1 + 1)), |key|
        around(key).map(|(k, _)| thin.get(k)).filter(|v| !v.is_nan()).fold(0.0, f32::max));
    Form::new(range, |key| smooth(around(key).map(|(k, share)| wide.get(k) * share).sum::<f32>() / 16.0 * 1.2 - 0.1))
}

/// Where a form of the ground is found, 0 to 1.
pub(super) fn find(kind: &str, heights: &Heights, range: (Key, Key), size: f32, traces: Option<&HashMap<Key, Trace>>) -> Result<Form, String> {
    let Some(all) = area_ops::bounds(heights.keys()) else { return Err("No ground is loaded there".into()) };
    let ground = Form::new(all, |k| heights.get(&k).copied().unwrap_or(f32::NAN));
    Ok(match kind {
        "hollows" => Form::new(range, |k| smooth(-bend(&ground, k, size) * 20.0 - 0.6)),
        "ridges" => Form::new(range, |k| smooth(bend(&ground, k, size) * 20.0 - 0.6)),
        "streams" => streams(heights, &ground, range, size),
        "foot" => Form::new(range, |(x, z)| {
            let here = ground.get((x, z));
            let reach = size / 2.0;
            let steepest = (0..16).filter_map(|n| {
                let to = Vec2::from_angle((n % 8) as f32 * std::f32::consts::FRAC_PI_4) * if n < 8 { reach } else { reach / 2.0 };
                let (dx, dz) = (to.x.round() as i32, to.y.round() as i32);
                let rise = (ground.get((x + dx, z + dz)) - here) / (Vec2::new(dx as f32, dz as f32).length() * 2.0).max(2.0);
                (!rise.is_nan()).then_some(rise)
            }).fold(0.0, f32::max);
            smooth((steepest - 0.25) / 0.35) * (1.0 - smooth((slope(&ground, (x, z)) - 14.0) / 14.0))
        }),
        "worn" | "settled" => {
            let traces = traces.filter(|t| t.keys().any(|k| k.0 >= range.0.0 && k.0 <= range.1.0 && k.1 >= range.0.1 && k.1 <= range.1.1))
                .ok_or("weather_ground has left no traces here since the editor started; use hollows, streams or foot instead")?;
            let which = if kind == "worn" { Traces::Worn } else { Traces::Settled };
            Form::new(range, |k| traces.get(&k).map_or(0.0, |t| which.of(t)))
        }
        _ => return Err(format!("on has to be one of {}", FORMS.join(", "))),
    })
}

/// A line with a width, asked for its distance at many places.
struct Way { points: Vec<(Vec2, f32)>, squares: HashMap<(i32, i32), Vec<usize>>, reach: f32 }

impl Way {
    const SQUARE: f32 = 8.0;

    fn new(points: Vec<(Vec2, f32)>, beside: f32) -> Self {
        let reach = points.iter().map(|p| p.1).fold(0.0, f32::max) / 2.0 + beside;
        let mut squares: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, pair) in points.windows(2).enumerate() {
            let (low, high) = (((pair[0].0.min(pair[1].0) - reach) / Self::SQUARE).floor(), ((pair[0].0.max(pair[1].0) + reach) / Self::SQUARE).floor());
            for z in low.y as i32..=high.y as i32 { for x in low.x as i32..=high.x as i32 { squares.entry((x, z)).or_default().push(i); } }
        }
        Self { points, squares, reach }
    }

    fn range(&self) -> (Vec2, Vec2) {
        self.points.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p.0 - self.reach), b.max(p.0 + self.reach)))
    }

    /// Distance to the middle, and the width there.
    fn at(&self, at: Vec2) -> Option<(f32, f32)> {
        let square = (at / Self::SQUARE).floor();
        self.squares.get(&(square.x as i32, square.y as i32))?.iter().map(|&i| {
            let ((a, from), (b, to)) = (self.points[i], self.points[i + 1]);
            let t = ((at - a).dot(b - a) / (b - a).length_squared().max(1e-6)).clamp(0.0, 1.0);
            (at.distance(a.lerp(b, t)), from + (to - from) * t)
        }).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|f| f.0 <= self.reach)
    }
}

/// Shares of the way itself and of its edge at a distance from the middle.
fn across(at: Vec2, distance: f32, width: f32, edge: f32, ragged: f32) -> (f32, f32) {
    let wander = noise(at, 7.0, NoiseKind::Fbm) * ragged * (width * 0.35).min(2.0);
    let fade = 0.5 + edge * 0.25;
    let way = smooth((width / 2.0 + wander - distance) / fade + 0.5);
    let beside = ((width / 2.0 + edge - distance) / edge).clamp(0.0, 1.0);
    let patch = noise(at + 300.0, 3.5, NoiseKind::Fbm) + 0.5;
    let torn = ((beside * 1.3 - patch) * 4.0).clamp(0.0, 1.0);
    (way, (smooth(beside) + (torn - smooth(beside)) * ragged) * (1.0 - way))
}

/// Metres to the water and its level, for points of a grid that have some within reach.
fn from_shore(wet: &[Option<f32>], wide: usize) -> Vec<(f32, f32)> {
    let high = wet.len() / wide.max(1);
    let mut far: Vec<(f32, f32)> = wet.iter().map(|w| w.map_or((f32::MAX, f32::NAN), |level| (0.0, level))).collect();
    let mut pass = |x: usize, z: usize, near: [(i32, i32); 4]| for (dx, dz) in near {
        let (a, b) = (x as i32 + dx, z as i32 + dz);
        if a < 0 || b < 0 || a >= wide as i32 || b >= high as i32 { continue; }
        let other = far[b as usize * wide + a as usize];
        let distance = other.0 + if dx != 0 && dz != 0 { std::f32::consts::SQRT_2 * 2.0 } else { 2.0 };
        if distance < far[z * wide + x].0 { far[z * wide + x] = (distance, other.1); }
    };
    for z in 0..high { for x in 0..wide { pass(x, z, [(-1, 0), (0, -1), (-1, -1), (1, -1)]); } }
    for z in (0..high).rev() { for x in (0..wide).rev() { pass(x, z, [(1, 0), (0, 1), (1, 1), (-1, 1)]); } }
    far
}

fn color(args: &Value, name: &str) -> Result<Option<[u8; 3]>, String> {
    if !given(args, name) { return Ok(None); }
    args[name].as_str().and_then(hex).map(Some).ok_or_else(|| format!("{name} has to look like #7f8a90"))
}

/// A colour on its way from `now` to `goal`.
fn towards(now: [f32; 3], goal: [f32; 3], share: f32) -> [f32; 3] { std::array::from_fn(|i| now[i] + (goal[i] - now[i]) * share.clamp(0.0, 1.0)) }
fn bytes(color: [f32; 3]) -> [u8; 3] { color.map(|c| c.round().clamp(0.0, 255.0) as u8) }

impl World<'_, '_, '_, '_, '_> {
    /// The form named by `on`, over a range.
    pub(super) fn form(&mut self, args: &Value, range: (Vec2, Vec2)) -> Result<Option<Form>, String> {
        if !given(args, "on") { return Ok(None); }
        let kind = args["on"].as_str().unwrap_or_default().to_owned();
        let default = match kind.as_str() { "streams" => 30.0, "foot" => 16.0, _ => 12.0 };
        let size = within(args, "on_size", default, 4.0, 200.0)?;
        self.form_of(&kind, range, size).map(Some)
    }

    fn form_of(&mut self, kind: &str, range: (Vec2, Vec2), size: f32) -> Result<Form, String> {
        let more = if kind == "streams" { UPHILL } else { size + 6.0 };
        let heights = crate::area_tool::gather((area_ops::key(range.0 - more), area_ops::key(range.1 + more)), self.edit, self.paint, self.streaming);
        let traces: Option<Arc<HashMap<Key, Trace>>> = self.edit.options.masks.traces.clone();
        find(kind, &heights, (area_ops::key(range.0 - 2.0), area_ops::key(range.1 + 2.0)), size, traces.as_deref())
    }

    fn shade_ground(&mut self, args: &Value) -> Done {
        let part = |name: &str, default: f32| within(args, name, default, 0.0, 1.0);
        let (hollows, ridges, wet, vary) = (part("hollows", 0.45)?, part("ridges", 0.35)?, part("streams", 0.3)?, part("vary", 0.15)?);
        let size = within(args, "size", 12.0, 4.0, 60.0)?;
        let (shadow, light) = (color(args, "shadow_color")?, color(args, "light_color")?);
        let shape = Shape::read(args)?;
        let range = shape.range()?;
        let left_out = self.start(range)?;
        let more = UPHILL.max(size * 3.0);
        let heights = crate::area_tool::gather((area_ops::key(range.0 - more), area_ops::key(range.1 + more)), self.edit, self.paint, self.streaming);
        let all = area_ops::bounds(heights.keys()).ok_or("No ground is loaded there")?;
        let ground = Form::new(all, |k| heights.get(&k).copied().unwrap_or(f32::NAN));
        let keys = (area_ops::key(range.0 - 2.0), area_ops::key(range.1 + 2.0));
        // Fine and wide forms together.
        let bends = Form::new(keys, |k| ((bend(&ground, k, size) + bend(&ground, k, size * 3.0)) * 6.0).clamp(-1.0, 1.0));
        let runs = if wet > 0.0 { Some(streams(&heights, &ground, keys, 30.0)) } else { None };
        let mut without = 0;
        let changed = self.painted(range, &mut |paint| {
            if !paint.colors_ready() { without += 1; return false; }
            paint.color_where(range, &|at, now| {
                let share = shape.share(at);
                if share <= 0.0 { return (now, 0.0); }
                let start = now.map(f32::from);
                let bend = bends.at(at);
                let dark = (-bend).max(0.0) * hollows + runs.as_ref().map_or(0.0, |r| r.at(at)) * wet;
                let mut goal = towards(start, shadow.map_or(start.map(|c| c * 0.4), |c| c.map(f32::from)), dark);
                goal = towards(goal, light.map_or(goal.map(|c| c + (255.0 - c) * 0.6), |c| c.map(f32::from)), bend.max(0.0) * ridges);
                let wave = 1.0 + noise(at, 18.0, NoiseKind::Fbm) * vary;
                (bytes(goal.map(|c| c * wave)), share)
            })
        });
        let note = if without > 0 { format!(" {without} tile(s) hold no ground colour.") } else { String::new() };
        if !changed { return Err(format!("Nothing changed there.{note}{left_out}")); }
        Ok((text(format!("Shaded.{note}{left_out}")), Some("AI: ground shaded")))
    }

    fn paint_way(&mut self, args: &Value) -> Done {
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        let texture = id(&args["texture"], "texture")?;
        let beside = if given(args, "edge_texture") { id(&args["edge_texture"], "edge_texture")? } else { 0 };
        self.known(&[texture, beside].into_iter().filter(|t| *t != 0).collect::<Vec<_>>())?;
        let width = within(args, "width", 6.0, 1.0, 100.0)?;
        let own = widths(args, width, line.0.len())?;
        let (edge, ragged) = (within(args, "edge", 2.5, 0.5, 40.0)?, within(args, "ragged", 0.6, 0.0, 1.0)?);
        let (strength, tint) = (within(args, "strength", 1.0, 0.0, 1.0)?, color(args, "tint")?);
        let tinted = within(args, "tint_strength", 0.5, 0.0, 1.0)?;
        // The same curve as make_path.
        let points: Vec<Vec3> = line.0.iter().map(|p| Vec3::new(p.0.x, 0.0, p.0.y)).collect();
        let way = terrain_tools::spline(&points);
        let own = terrain_tools::sample_widths(&points, &own, width, way.len());
        let way = Way::new(way.iter().map(|p| p.xz()).zip(own).collect(), edge + 2.0);
        let range = way.range();
        if (range.1 - range.0).element_product() > 4.0 * super::MOST_POINTS { return Err("Too much ground for one call, split it up".into()); }
        let left_out = self.start(range)?;
        let changed = self.painted(range, &mut |paint| {
            let painted = paint.write_texels(range, &|at| {
                let (distance, width) = way.at(at)?;
                let (road, side) = across(at, distance, width, edge, ragged);
                let side = if beside == 0 { 0.0 } else { side };
                let sum = road + side;
                (sum > 0.01).then(|| ([(texture, road / sum), (beside, side / sum), (0, 0.0), (0, 0.0)], sum * strength))
            });
            let Some(tint) = tint.filter(|_| paint.colors_ready()) else { return painted };
            paint.color_where(range, &|at, _| (tint, way.at(at).map_or(0.0, |(d, w)| across(at, d, w, edge, ragged).0 * tinted))) | painted
        });
        let mut marked = 0;
        if args["mark"].as_bool() != Some(false) {
            let mut marks = Vec::new();
            let size = ((range.1 - range.0) * 2.0).ceil();
            let corner = (range.0 * 2.0).floor() / 2.0;
            for z in 0..=size.y as i32 { for x in 0..=size.x as i32 {
                let at = corner + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) / 2.0;
                if way.at(at).is_none_or(|(distance, width)| distance > width / 2.0) { continue; }
                let Some((_, old)) = self.state.data.sample(self.streaming, self.loaded, self.edit, at) else { continue };
                if old != old | ROAD | NO_CLUTTER { marks.push((at, old | ROAD | NO_CLUTTER)); }
            } }
            marked = marks.len() / 4;
            if !marks.is_empty() { self.state.data.lay(self.streaming, self.loaded, self.edit, &[], &marks); }
        }
        if !changed && marked == 0 { return Err(format!("Nothing changed there.{left_out}")); }
        Ok((text(format!("Way painted, {marked} square metres marked as road.{left_out}")), Some("AI: way painted")))
    }

    fn paint_shore(&mut self, args: &Value) -> Done {
        let layer = |name: &str| if given(args, name) { id(&args[name], name) } else { Ok(0) };
        let (bed, shore) = (layer("bed")?, layer("shore")?);
        self.known(&[bed, shore].into_iter().filter(|t| *t != 0).collect::<Vec<_>>())?;
        let (width, rise) = (within(args, "width", 4.0, 1.0, 40.0)?, within(args, "rise", 1.5, 0.2, 20.0)?);
        let (wet, ragged) = (within(args, "wet", 0.35, 0.0, 1.0)?, within(args, "ragged", 0.5, 0.0, 1.0)?);
        let strength = within(args, "strength", 1.0, 0.0, 1.0)?;
        if bed == 0 && shore == 0 && wet == 0.0 { return Err("Give bed, shore or wet".into()); }
        let points = region(args)?;
        let (low, high) = area_ops::bounds(&points).ok_or("That encloses no ground")?;
        let range = (area_ops::world(low), area_ops::world(high));
        let left_out = self.start(range)?;
        let more = (width / 2.0).ceil() as i32 + 2;
        let (low, high) = ((low.0 - more, low.1 - more), (high.0 + more, high.1 + more));
        let heights = crate::area_tool::gather((low, high), self.edit, self.paint, self.streaming);
        let wide = (high.0 - low.0 + 1) as usize;
        let over = super::look::water_over(&self.waters(), area_ops::world(low) - 1.0, 2.0, wide, (high.1 - low.1 + 1) as usize);
        let under: Vec<Option<f32>> = over.iter().enumerate().map(|(i, level)| level.filter(|level|
            heights.get(&(low.0 + (i % wide) as i32, low.1 + (i / wide) as i32)).is_some_and(|g| g < level))).collect();
        if under.iter().all(Option::is_none) { return Err("There is no water in it, see list_water".into()); }
        let far = from_shore(&under, wide);
        let distance = Form { low, wide, values: far.iter().map(|f| f.0.min(1000.0)).collect() };
        let level = Form { low, wide, values: far.iter().map(|f| f.1).collect() };
        let relief = Relief::new(&heights, (area_ops::world(low), area_ops::world(high)));
        // Shares of the bed and of the band beside it.
        let shares = |at: Vec2| -> Option<(f32, f32)> {
            if !points.contains(&area_ops::key(at)) { return None; }
            let distance = distance.at(at);
            if distance > width + 2.0 { return None; }
            let deep = level.at(at) - relief.at(at)?.0;
            let below = smooth(deep / 0.4);
            // The first dry point lies up to 2 m beyond the edge of the water.
            let away = (1.0 - (distance - 1.0).max(0.0) / width).clamp(0.0, 1.0) * (1.0 - smooth((-deep - rise * 0.6) / (rise * 0.4)));
            let patch = noise(at, 5.0, NoiseKind::Fbm) + 0.5;
            let torn = ((away * 1.4 - patch) * 4.0).clamp(0.0, 1.0);
            Some((below, (smooth(away * 1.5) + (torn - smooth(away * 1.5)) * ragged) * (1.0 - below)))
        };
        let changed = self.painted(range, &mut |paint| {
            let painted = (bed != 0 || shore != 0) && paint.write_texels(range, &|at| {
                let (below, beside) = shares(at)?;
                let (below, beside) = (if bed == 0 { 0.0 } else { below }, if shore == 0 { 0.0 } else { beside });
                let sum = below + beside;
                (sum > 0.01).then(|| ([(bed, below / sum), (shore, beside / sum), (0, 0.0), (0, 0.0)], sum * strength))
            });
            if wet == 0.0 || !paint.colors_ready() { return painted; }
            paint.color_where(range, &|at, now| {
                let Some((below, _)) = shares(at) else { return (now, 0.0) };
                // Wet a hand's breadth above the water, too.
                let near = relief.at(at).map_or(0.0, |r| 1.0 - smooth((r.0 - level.at(at)) / 0.5));
                (bytes(now.map(|c| f32::from(c) * 0.45)), below.max(near) * wet)
            }) | painted
        });
        if !changed { return Err(format!("Nothing changed there.{left_out}")); }
        Ok((text(format!("Bed and shore painted.{left_out}")), Some("AI: shore painted")))
    }

    fn clutter_call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let tables = crate::clutter_native::load_catalog(&index)?;
        let shown = |id: u32| match tables.presets.get(&id) {
            None => json!({"id": id, "name": if id == 0 { "none" } else { "unknown" }}),
            Some(c) => json!({"id": id, "name": c.name, "density": c.density, "models": c.assets.iter().filter(|a| !a.path.is_empty() && a.weight > 0.0)
                .map(|a| a.path.as_str()).collect::<Vec<_>>()}),
        };
        if name == "list_clutter" && !given(args, "texture") {
            let mut found: Vec<(&str, u32)> = tables.presets.iter().filter(|(_, c)| c.assets.iter().any(|a| !a.path.is_empty() && a.weight > 0.0))
                .filter(|(_, c)| holds(&format!("{} {}", c.name, c.assets.iter().map(|a| a.path.as_str()).collect::<Vec<_>>().join(" ")), query(args)))
                .map(|(id, c)| (c.name.as_str(), *id)).collect();
            found.sort_unstable();
            return Ok(json!({"found": found.len(), "clutter": found.iter().take(40).map(|f| shown(f.1)).collect::<Vec<_>>()}));
        }
        let texture = id(&args["texture"], "texture")?;
        let layer = tables.layers.get(&texture).ok_or_else(|| format!("No texture {texture}, see list_textures"))?;
        if name == "list_clutter" {
            let mut entries: BTreeMap<u32, Value> = BTreeMap::new();
            for id in layer.clutter_ids { entries.entry(id).or_insert_with(|| shown(id)); }
            return Ok(json!({"texture": texture, "file": layer.color_map, "grows": entries.into_values().collect::<Vec<_>>()}));
        }
        let clutter = id(&args["clutter"], "clutter")?;
        if clutter != 0 && !tables.presets.contains_key(&clutter) { return Err(format!("No clutter {clutter}, see list_clutter")); }
        let before = layer.clutter_ids;
        crate::clutter_native::set_layer_clutter(&index, texture, 0, clutter, true)?;
        Ok(json!({"texture": texture, "grows": shown(clutter), "before": before, "note": "Shown in the game after the next Play"}))
    }

    pub(super) fn form_call(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "shade_ground" => self.shade_ground(args),
            "paint_way" => self.paint_way(args),
            "paint_shore" => self.paint_shore(args),
            _ => Ok((text(self.clutter_call(name, args)?), None)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ground(height: impl Fn(Vec2) -> f32) -> Heights {
        area_ops::rectangle(Vec2::splat(-120.0), Vec2::splat(120.0)).into_iter().map(|k| (k, height(area_ops::world(k)))).collect()
    }
    const RANGE: (Key, Key) = ((-40, -40), (40, 40));

    #[test]
    fn forms_are_found_where_they_are() {
        // A valley along z at x = 0 that falls towards +z, with a crest at x = 40.
        let land = ground(|at| (at.x.abs() - (at.x - 40.0).max(0.0) * 2.0) * 0.6 - at.y * 0.1);
        let of = |kind: &str| find(kind, &land, RANGE, 12.0, None);
        let (hollows, ridges) = (of("hollows").unwrap(), of("ridges").unwrap());
        assert!(hollows.at(Vec2::ZERO) > 0.9 && hollows.at(Vec2::new(20.0, 0.0)) == 0.0 && hollows.at(Vec2::new(40.0, 0.0)) == 0.0);
        assert!(ridges.at(Vec2::new(40.0, 7.0)) > 0.9 && ridges.at(Vec2::ZERO) == 0.0);
        let water = find("streams", &land, RANGE, 40.0, None).unwrap();
        assert!(water.at(Vec2::new(0.0, 60.0)) > 0.8 && water.at(Vec2::new(24.0, 60.0)) < 0.1, "{} {}", water.at(Vec2::new(0.0, 60.0)), water.at(Vec2::new(24.0, 60.0)));
        assert!(of("worn").is_err() && of("nose").is_err());
        let flat = ground(|_| 3.0);
        for kind in ["hollows", "ridges", "streams", "foot"] { assert_eq!(find(kind, &flat, RANGE, 12.0, None).unwrap().at(Vec2::ZERO), 0.0, "{kind}"); }
    }

    #[test]
    fn the_foot_lies_below_the_cliff_only() {
        let land = ground(|at| at.x.clamp(0.0, 20.0) * 1.5);
        let foot = find("foot", &land, RANGE, 16.0, None).unwrap();
        assert!(foot.at(Vec2::new(-4.0, 0.0)) > 0.8);
        for x in [-30.0, 10.0, 30.0] { assert!(foot.at(Vec2::new(x, 0.0)) < 0.05, "{x}"); }
    }

    #[test]
    fn traces_are_used_where_weather_left_some() {
        let traces: HashMap<Key, Trace> = [((0, 0), Trace { worn: 0.0, settled: 1.0, stream: 0.0 })].into();
        let land = ground(|_| 0.0);
        assert!(find("settled", &land, RANGE, 12.0, Some(&traces)).unwrap().at(Vec2::ZERO) > 0.99);
        assert_eq!(find("worn", &land, RANGE, 12.0, Some(&traces)).unwrap().at(Vec2::ZERO), 0.0);
        assert!(find("settled", &land, ((10, 10), (20, 20)), 12.0, Some(&traces)).is_err());
    }

    #[test]
    fn a_way_is_full_in_the_middle_and_fades_beside() {
        let way = Way::new(vec![(Vec2::ZERO, 4.0), (Vec2::new(40.0, 0.0), 8.0)], 5.0);
        let (distance, width) = way.at(Vec2::new(20.0, 3.0)).unwrap();
        assert!((distance - 3.0).abs() < 1e-4 && (width - 6.0).abs() < 1e-4);
        assert!(way.at(Vec2::new(20.0, 12.0)).is_none() && way.at(Vec2::new(500.0, 0.0)).is_none());
        for n in 0..50 {
            let at = Vec2::new(n as f32 * 3.1, 0.0);
            let (road, side) = across(at, 0.0, 6.0, 2.5, 1.0);
            assert!(road > 0.95 && side < 0.05);
            assert_eq!(across(at, 9.0, 6.0, 2.5, 1.0), (0.0, 0.0));
        }
        let (road, side) = across(Vec2::ZERO, 4.0, 6.0, 2.5, 0.0);
        assert!(road < 0.3 && side > 0.3);
    }

    #[test]
    fn the_shore_knows_its_nearest_water() {
        let mut wet = vec![None; 9];
        (wet[0], wet[8]) = (Some(5.0), Some(9.0));
        let far = from_shore(&wet, 9);
        assert_eq!((far[0], far[2], far[6]), ((0.0, 5.0), (4.0, 5.0), (4.0, 9.0)));
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
    }
}
