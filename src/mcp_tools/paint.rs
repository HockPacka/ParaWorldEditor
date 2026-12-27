//! Textures and ground colour for AI clients: brushes, whole areas, rules by height
//! and slope, grids of textures. Every call is one step of the undo history.
use std::collections::HashSet;

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{Line, World, id, needed_or, number, png, query, holds, text, tool, weight, within};
use crate::area_ops::{self, Relief};
use crate::mcp::Answer;
use crate::terrain_paint::TerrainPaint;
use crate::terrain_tools::{NoiseKind, SplatRules, noise};

type Done = Result<(Answer, Option<&'static str>), String>;

const COLOR_MODES: [&str; 7] = ["color", "darken", "lighten", "saturate", "desaturate", "contrast", "vary"];

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    // Where to paint: the same words in all tools that paint.
    let place = |mut own: Value, limits: bool| {
        let fields = own.as_object_mut().unwrap();
        fields.insert("points".into(), json!({"type": "array", "minItems": 1, "maxItems": 500,
            "description": "Brush: one or more [x, z], joined by a line; needs radius",
            "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}}));
        fields.insert("radius".into(), n("Metres to each side of the points, 1 to 600"));
        fields.insert("core".into(), n("Share of the radius with the full strength, 0 to 0.95, default 0.5; the rest fades out"));
        fields.insert("area".into(), json!({"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"},
            "description": "Instead of points: the rectangle [min_x, min_z, max_x, max_z]"}));
        super::masks::fields(fields);
        if limits {
            fields.insert("feather".into(), n("Metres over which the edge of area fades out, 0 to 200, default 0"));
            fields.insert("strength".into(), n("0 to 1, default 1"));
            fields.insert("min_slope".into(), n("Only ground at least this steep, in degrees"));
            fields.insert("max_slope".into(), n("Only ground at most this steep, in degrees"));
            fields.insert("min_height".into(), n("Only ground from this height"));
            fields.insert("max_height".into(), n("Only ground up to this height"));
            fields.insert("on".into(), json!({"type": "string", "enum": super::form::FORMS, "description": "Only on this form of the ground: hollows, ridges, \
                streams (where water runs down), foot (level ground below slopes), worn or settled (what weather_ground took away or left)"}));
            fields.insert("on_size".into(), n("Metres of that form, 4 to 200, default 12; for streams the distance between them, default 30"));
            fields.insert("fade".into(), n("Degrees and metres over which these limits fade, 0 to 50, default 3"));
            fields.insert("break_up".into(), n("0 to 1: irregular, patchy edges instead of even ones, default 0"));
            fields.insert("patch_size".into(), n("Metres of one patch for break_up and vary, default 12"));
        }
        own
    };
    vec![
        tool("list_textures", "Ground textures by name, with the id for painting and the metres after which they repeat.",
            json!({"query": s("Words, for example grass or rock")}), &[], true, false),
        tool("show_textures", "Picture of ground textures side by side, four in a row, in the order asked for.", json!({
            "textures": {"type": "array", "minItems": 1, "maxItems": 16, "items": {"type": "integer"}, "description": "Ids from list_textures"}}),
            &["textures"], true, false),
        tool("list_masks", "Brush pictures for mask in the painting tools: strokes, fans, crescents, drifts and more, eight in a row in the order of the names. \
            Stamp them with a purpose: a fan below a wall, a drift along a way, a crescent round a rock.", json!({"query": s("Words, for example zug")}), &[], true, false),
        tool("get_textures", "Which textures show on the ground: their shares, and a grid of the strongest one. Rows go along +z, \
            columns along +x; null is not loaded.", json!({"x": n("Centre"), "z": n("Centre"), "size": n("Side in metres, default 100, up to 1500"),
                "count": i("Points per side, 1 to 33, default 9")}), &["x", "z"], true, false),
        tool("paint_texture", "Paint a ground texture with a brush, or lay it on an area. A 32 m cell holds four textures.", place(json!({
            "texture": i("Id from list_textures"),
            "mode": {"type": "string", "enum": ["paint", "erase"], "description": "erase takes the texture away where another lies under it; default paint"},
            "make_room": b("In cells with four other textures push out the one that shows least, which can leave straight edges; else the paint fades out before them")}), true),
            &["texture"], false, false),
        tool("replace_texture", "Swap one texture for another in all 32 m cells the area or the brush touches.", place(json!({
            "from": i("Id of the texture to take away"), "to": i("Id of the texture that takes its place")}), false), &["from", "to"], false, false),
        tool("texture_by_rules", "Texture ground by height and slope, all at once: low ground, middle, high ground and cliffs. Replaces what is there.",
            place(json!({"middle": i("Texture id, the base"), "low": i("Texture id below low_top"), "high": i("Texture id above high_bottom"),
            "cliff": i("Texture id for steep ground"), "low_top": n("Height"), "high_bottom": n("Height"),
            "blend": n("Metres over which the bands fade, default 6"), "cliff_slope": n("Degrees from which it is a cliff, default 40"),
            "roughness": n("Metres by which the borders between the bands wander up and down, default 0"),
            "strength": n("0 to 1, default 1")}), false), &["middle"], false, false),
        tool("set_textures", "Lay textures from a grid, softly blended between the values. For whole landscapes.", json!({
            "min_x": n("Place of the first value"), "min_z": n("Place of the first value"), "step": n("Metres between values, 1 to 64"),
            "textures": {"type": "array", "minItems": 1, "maxItems": 64, "items": {"type": "integer"}, "description": "The ids used"},
            "rows": {"type": "array", "description": "Rows along +z of positions in textures (0 is the first) along +x; null leaves the ground as it is",
                "items": {"type": "array", "items": {"type": ["integer", "null"]}}}}), &["min_x", "min_z", "step", "textures", "rows"], false, false),
        tool("set_colors", "Tint the ground from a grid of colours, evenly blended between them, whatever its texture. For whole landscapes. #808080 is neutral.", json!({
            "min_x": n("Place of the first value"), "min_z": n("Place of the first value"), "step": n("Metres between values, 1 to 64"),
            "strength": n("0 to 1, default 1"),
            "rows": {"type": "array", "description": "Rows along +z of #rrggbb along +x; null leaves the ground as it is",
                "items": {"type": "array", "items": {"type": ["string", "null"]}}}}), &["min_x", "min_z", "step", "rows"], false, false),
        tool("paint_texture_size", "Draw the textures on the ground smaller or larger there. Small may lie right beside large. With mix_size both sizes are spread in patches, which breaks up the repeats of large meadows and walls. Only .ParaT maps can hold it.", place(json!({
            "size": n("0.25 to 10 times the size of the material, 1 = normal"),
            "mix_size": n("A second size, laid beside the first in patches"), "mix_patch": n("Metres of these patches, 3 to 200, default 20"),
            "soft": {"type": "boolean", "description": "Lead over through the sizes in between instead of a direct border, default true"},
            "only_texture": i("Texture id: only where it is the strongest"),
            "percent": {"type": "integer", "enum": crate::texture_size::PERCENT, "description": "Old way to give the size, in Terrain3D's steps"}}), true), &[], false, false),
        tool("paint_color", "Tint the ground without changing its texture. #808080 is neutral, darker darkens, lighter lightens.", place(json!({
            "mode": {"type": "string", "enum": COLOR_MODES, "description": "color goes towards the colour, vary makes soft light and dark patches; default color"},
            "color": s("#rrggbb for mode color")}), true), &[], false, false),
    ]
}

/// The brush or the rectangle of a call.
pub(super) enum Shape { Brush(Line, f32, f32), Area(Vec2, Vec2, f32), Stamps(super::masks::Stamps) }

impl Shape {
    pub(super) fn read(args: &Value) -> Result<Self, String> {
        let given = |name: &str| args.get(name).is_some_and(|v| !v.is_null());
        if [given("points"), given("area"), given("mask") || given("stamps")].into_iter().filter(|&g| g).count() != 1 {
            return Err("Give either points with a radius, or area, or a mask with stamps".into());
        }
        if !given("points") && !given("area") { return Ok(Self::Stamps(super::masks::Stamps::read(args)?)); }
        if given("points") {
            if !given("radius") { return Err("radius is missing".into()); }
            return Ok(Self::Brush(Line::read(args)?, within(args, "radius", 0.0, 1.0, 600.0)?, within(args, "core", 0.5, 0.0, 0.95)?));
        }
        let sides: Vec<f32> = args["area"].as_array().into_iter().flatten()
            .filter_map(Value::as_f64).map(|v| v as f32).filter(|v| v.abs() < 1e6).collect();
        match sides[..] {
            [a, b, c, d] if a < c && b < d => Ok(Self::Area(Vec2::new(a, b), Vec2::new(c, d), within(args, "feather", 0.0, 0.0, 200.0)?)),
            _ => Err("area has to be [min_x, min_z, max_x, max_z]".into()),
        }
    }

    pub(super) fn range(&self) -> Result<(Vec2, Vec2), String> {
        match self {
            Self::Brush(line, radius, _) => line.range(*radius),
            Self::Area(low, high, _) => together(*low, *high),
            Self::Stamps(stamps) => { let (low, high) = stamps.range(); together(low, high) }
        }
    }

    pub(super) fn share(&self, at: Vec2) -> f32 {
        match self {
            Self::Brush(line, radius, core) => weight(line.nearest(at).0, *radius, *core),
            Self::Area(low, high, feather) => {
                let inside = (at - *low).min(*high - at).min_element();
                if inside < 0.0 { return 0.0; }
                let t = if *feather > 0.0 { (inside / feather).min(1.0) } else { 1.0 };
                t * t * (3.0 - 2.0 * t)
            }
            Self::Stamps(stamps) => stamps.share(at),
        }
    }
}

fn together(low: Vec2, high: Vec2) -> Result<(Vec2, Vec2), String> {
    if (high - low).element_product() > 4.0 * super::MOST_POINTS {
        return Err("Too much ground for one call, at most 2000 x 2000 m. Split it up.".into());
    }
    Ok((low, high))
}

/// How strongly a call paints at a place.
struct Share { shape: Shape, strength: f32, limits: [Option<f32>; 4], fade: f32, break_up: f32, patch: f32, relief: Option<Relief>, form: Option<super::form::Form> }

impl Share {
    fn read(args: &Value, shape: Shape) -> Result<Self, String> {
        Ok(Self { shape, strength: within(args, "strength", 1.0, 0.0, 1.0)?,
            limits: [number(args, "min_slope")?, number(args, "max_slope")?, number(args, "min_height")?, number(args, "max_height")?],
            fade: within(args, "fade", 3.0, 0.0, 50.0)?, break_up: within(args, "break_up", 0.0, 0.0, 1.0)?,
            patch: within(args, "patch_size", 12.0, 2.0, 1000.0)?, relief: None, form: None })
    }

    fn at(&self, at: Vec2) -> f32 {
        let mut share = self.shape.share(at);
        if share <= 0.0 { return 0.0; }
        if self.limits.iter().any(Option::is_some) {
            let Some((height, slope)) = self.relief.as_ref().and_then(|r| r.at(at)) else { return 0.0 };
            // Half at the limit itself, fading to both sides.
            let over = |value: f32, limit: f32| ((value - limit) / self.fade.max(0.01) + 0.5).clamp(0.0, 1.0);
            let [steep, flat, low, high] = self.limits;
            share *= steep.map_or(1.0, |v| over(slope, v)) * flat.map_or(1.0, |v| over(v, slope))
                * low.map_or(1.0, |v| over(height, v)) * high.map_or(1.0, |v| over(v, height));
        }
        if let Some(form) = &self.form { share *= form.at(at); }
        if self.break_up > 0.0 && share > 0.0 {
            // The weaker the brush, the more patches it loses: full in the core, ragged at the edge.
            let patch = (noise(at, self.patch, NoiseKind::Fbm) + 0.5).clamp(0.0, 1.0);
            let ragged = ((share * 1.3 - patch) * 5.0).clamp(0.0, 1.0);
            share += (share.min(1.0) * ragged - share) * self.break_up;
        }
        share * self.strength
    }
}

/// How much of a paint is left near 32 m cells that cannot take it: 0 at their edge,
/// all of it 12 m away. Without that the paint would end in a straight line.
fn beside_full(at: Vec2, full: &HashSet<(i32, i32)>) -> f32 {
    if full.is_empty() { return 1.0; }
    let cell = (at / 32.0).floor();
    let mut left = 1.0f32;
    for dz in -1..=1 { for dx in -1..=1 {
        let other = (cell.x as i32 + dx, cell.y as i32 + dz);
        if !full.contains(&other) { continue; }
        let low = Vec2::new(other.0 as f32, other.1 as f32) * 32.0;
        // An uneven edge does not show the square it stops at.
        let wander = (noise(at, 9.0, NoiseKind::Fbm) + 0.5).clamp(0.0, 1.0) * 7.0;
        left = left.min(((at.distance(at.clamp(low, low + 32.0)) - wander) / 5.0).clamp(0.0, 1.0));
    } }
    left * left * (3.0 - 2.0 * left)
}

/// Textures in a grid, blended between its values.
struct Grid { low: Vec2, step: f32, wide: usize, high: usize, ids: Vec<u32> }

impl Grid {
    fn read(args: &Value) -> Result<Self, String> {
        let step = within(args, "step", 0.0, 1.0, 64.0)?;
        let low = Vec2::new(super::needed(args, "min_x")?, super::needed(args, "min_z")?);
        let textures = args["textures"].as_array().filter(|t| (1..=64).contains(&t.len())).ok_or("textures has to be a list of 1 to 64 ids")?
            .iter().map(|v| id(v, "textures")).collect::<Result<Vec<_>, _>>()?;
        let rows: Vec<&Vec<Value>> = args["rows"].as_array().into_iter().flatten().filter_map(Value::as_array).collect();
        let (wide, high) = (rows.first().map_or(0, |r| r.len()), rows.len());
        if wide < 2 || high < 2 || rows.iter().any(|r| r.len() != wide) || Some(high) != args["rows"].as_array().map(Vec::len) {
            return Err("rows has to hold at least 2 by 2 values, all rows equally long".into());
        }
        let ids = rows.into_iter().flatten().map(|v| if v.is_null() { Ok(0) } else {
            v.as_u64().and_then(|n| textures.get(n as usize)).copied()
                .ok_or(format!("A value in rows is no position in textures (0 to {})", textures.len() - 1))
        }).collect::<Result<_, String>>()?;
        Ok(Self { low, step, wide, high, ids })
    }

    fn range(&self) -> (Vec2, Vec2) {
        (self.low, self.low + Vec2::new((self.wide - 1) as f32, (self.high - 1) as f32) * self.step)
    }

    fn at(&self, at: Vec2) -> Option<([(u32, f32); 4], f32)> {
        let local = (at - self.low) / self.step;
        if local.min_element() < 0.0 { return None; }
        let (x, z) = (local.x as usize, local.y as usize);
        if x + 1 >= self.wide || z + 1 >= self.high { return None; }
        let part = local.fract();
        let part = part * part * (3.0 - 2.0 * part);
        let id = |x: usize, z: usize| self.ids[z * self.wide + x];
        let mut found = [(id(x, z), (1.0 - part.x) * (1.0 - part.y)), (id(x + 1, z), part.x * (1.0 - part.y)),
            (id(x, z + 1), (1.0 - part.x) * part.y), (id(x + 1, z + 1), part.x * part.y)];
        let blend: f32 = found.iter().filter(|f| f.0 != 0).map(|f| f.1).sum();
        if blend < 1e-3 { return None; }
        for f in &mut found { f.1 /= blend; }
        Some((found, blend))
    }
}

/// Ground colours in a grid, blended between its values.
struct ColorGrid { low: Vec2, step: f32, wide: usize, high: usize, colors: Vec<Option<[u8; 3]>> }

impl ColorGrid {
    fn read(args: &Value) -> Result<Self, String> {
        let step = within(args, "step", 0.0, 1.0, 64.0)?;
        let low = Vec2::new(super::needed(args, "min_x")?, super::needed(args, "min_z")?);
        let rows: Vec<&Vec<Value>> = args["rows"].as_array().into_iter().flatten().filter_map(Value::as_array).collect();
        let (wide, high) = (rows.first().map_or(0, |r| r.len()), rows.len());
        if wide < 2 || high < 2 || rows.iter().any(|r| r.len() != wide) || Some(high) != args["rows"].as_array().map(Vec::len) {
            return Err("rows has to hold at least 2 by 2 values, all rows equally long".into());
        }
        let colors = rows.into_iter().flatten().map(|v| if v.is_null() { Ok(None) } else {
            v.as_str().and_then(hex).map(Some).ok_or("Every value in rows has to look like #7f8a90 or be null".to_owned())
        }).collect::<Result<_, String>>()?;
        Ok(Self { low, step, wide, high, colors })
    }

    fn range(&self) -> (Vec2, Vec2) {
        (self.low, self.low + Vec2::new((self.wide - 1) as f32, (self.high - 1) as f32) * self.step)
    }

    /// The colour of a place and how far it counts there, less towards values that are left out.
    fn at(&self, at: Vec2) -> Option<([u8; 3], f32)> {
        let local = (at - self.low) / self.step;
        let last = Vec2::new((self.wide - 1) as f32, (self.high - 1) as f32);
        if local.min_element() < -1e-3 || local.cmpgt(last + 1e-3).any() { return None; }
        let local = local.clamp(Vec2::ZERO, last);
        let (x, z) = ((local.x as usize).min(self.wide - 2), (local.y as usize).min(self.high - 2));
        let part = local - Vec2::new(x as f32, z as f32);
        let (mut sum, mut share) = ([0.0f32; 3], 0.0f32);
        for (x, z, w) in [(x, z, (1.0 - part.x) * (1.0 - part.y)), (x + 1, z, part.x * (1.0 - part.y)),
            (x, z + 1, (1.0 - part.x) * part.y), (x + 1, z + 1, part.x * part.y)] {
            let Some(color) = self.colors[z * self.wide + x] else { continue };
            for n in 0..3 { sum[n] += color[n] as f32 * w; }
            share += w;
        }
        (share > 1e-3).then(|| (sum.map(|c| (c / share).round() as u8), share))
    }
}

pub(super) fn hex(color: &str) -> Option<[u8; 3]> {
    let digits = color.trim().trim_start_matches('#');
    if digits.len() != 6 || !digits.is_ascii() { return None; }
    let part = |n: usize| u8::from_str_radix(&digits[n..n + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

/// The colour a mode aims at.
fn tint(mode: &str, now: [u8; 3], color: [u8; 3], wave: f32) -> [u8; 3] {
    let grey = 0.299 * now[0] as f32 + 0.587 * now[1] as f32 + 0.114 * now[2] as f32;
    let each = |f: &dyn Fn(f32) -> f32| now.map(|c| f(c as f32).round().clamp(0.0, 255.0) as u8);
    match mode {
        "darken" => each(&|c| c * 0.4),
        "lighten" => each(&|c| c + (255.0 - c) * 0.6),
        "saturate" => each(&|c| grey + (c - grey) * 1.65),
        "desaturate" => each(&|_| grey),
        "contrast" => each(&|c| 128.0 + (c - 128.0) * 1.5),
        "vary" => each(&|c| c * (1.0 + wave * 0.5)),
        _ => color,
    }
}

impl World<'_, '_, '_, '_, '_> {
    /// The textures the client has; an error names the first one it has not.
    pub(super) fn known(&mut self, ids: &[u32]) -> Result<(), String> {
        self.paint.ensure_library(self.client);
        match ids.iter().find(|&&id| !self.paint.library.iter().any(|l| l.id == id)) {
            Some(id) => Err(format!("No texture {id}, see list_textures")),
            None => Ok(()),
        }
    }

    /// Make sure something in the range is loaded, and say when not all of it is.
    pub(super) fn start(&mut self, (low, high): (Vec2, Vec2)) -> Result<&'static str, String> {
        let steps = ((high - low) / 64.0).ceil().max(Vec2::ONE);
        let places: Vec<Vec2> = (0..=steps.y as i32).flat_map(|z| (0..=steps.x as i32)
            .map(move |x| low + (high - low) * Vec2::new(x as f32, z as f32) / steps)).collect();
        let first = places.iter().copied().find(|&at| self.ground(at).is_some());
        self.workable(first.unwrap_or((low + high) / 2.0))?;
        Ok(if places.iter().all(|&at| self.ground(at).is_some()) { "" } else { " Part of it is not loaded or outside of the map and was left out." })
    }

    fn relief(&mut self, range: (Vec2, Vec2)) -> Relief {
        let keys = (area_ops::key(range.0 - 6.0), area_ops::key(range.1 + 6.0));
        Relief::new(&crate::area_tool::gather(keys, self.edit, self.paint, self.streaming), range)
    }

    /// Paint all loaded tiles of the range as one step. Says whether something changed.
    pub(super) fn painted(&mut self, range: (Vec2, Vec2), work: &mut dyn FnMut(&mut TerrainPaint) -> bool) -> bool {
        let mut any = false;
        self.streaming.for_tiles(range, self.edit, self.paint, &mut |edit, paint| {
            if (range.0.max(edit.origin - 256.0)).cmpge(range.1.min(edit.origin + 256.0)).any() { return (false, false); }
            let changed = work(paint);
            paint.end();
            any |= changed;
            (false, changed)
        });
        self.finish();
        any
    }

    pub(super) fn paint_call(&mut self, name: &str, args: &Value) -> Done {
        const STEP: Option<&str> = Some("AI: paint");
        match name {
            "list_textures" => {
                self.paint.ensure_library(self.client);
                let found: Vec<_> = self.paint.library.iter().filter(|l| holds(&l.color_map, query(args))).collect();
                Ok((text(json!({"found": found.len(), "textures": found.iter().take(60)
                    .map(|l| json!({"id": l.id, "file": l.color_map, "metres": l.meters_per_tile})).collect::<Vec<_>>()})), None))
            }
            "show_textures" => {
                let ids = args["textures"].as_array().filter(|t| (1..=16).contains(&t.len())).ok_or("textures has to be a list of 1 to 16 ids")?
                    .iter().map(|v| id(v, "textures")).collect::<Result<Vec<_>, _>>()?;
                self.known(&ids)?;
                Ok((self.swatches(&ids), None))
            }
            "list_masks" => Ok((super::masks::show(args), None)),
            "get_textures" => Ok((text(self.look_up(args)?), None)),
            "paint_texture" => {
                let texture = id(&args["texture"], "texture")?;
                self.known(&[texture])?;
                let mut share = Share::read(args, Shape::read(args)?)?;
                let range = share.shape.range()?;
                let left_out = self.start(range)?;
                if share.limits.iter().any(Option::is_some) { share.relief = Some(self.relief(range)); }
                share.form = self.form(args, range)?;
                let room = args["make_room"].as_bool().unwrap_or(false);
                let mode = args["mode"].as_str().unwrap_or("paint");
                let mut full = 0;
                let changed = match mode {
                    "paint" if room => self.painted(range, &mut |paint| paint.write_texels(range, &|at| {
                        let share = share.at(at);
                        (share > 0.0).then_some(([(texture, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)], share))
                    })),
                    "paint" => {
                        let mut cells: HashSet<(i32, i32)> = HashSet::new();
                        self.streaming.for_tiles((range.0 - 12.0, range.1 + 12.0), self.edit, self.paint, &mut |_, paint| {
                            let corner = ((paint.origin - 256.0) / 32.0).round();
                            cells.extend(paint.cells_with_full_slots().into_iter().filter(|&c| !paint.can_take(c, texture))
                                .map(|c| (corner.x as i32 + (c % 16) as i32, corner.y as i32 + (c / 16) as i32)));
                            (false, false)
                        });
                        self.painted(range, &mut |paint| {
                            let mut asked = HashSet::new();
                            let corner = paint.origin - 256.0;
                            // Only cells that would have shown it are told.
                            for &(x, z) in &cells {
                                let low = Vec2::new(x as f32, z as f32) * 32.0;
                                if (low - corner).min_element() < 0.0 || (low - corner).max_element() >= 512.0 { continue; }
                                if (0..64).any(|n| share.at(low + Vec2::new((n % 8) as f32 + 0.5, (n / 8) as f32 + 0.5) * 4.0) > 0.05) { asked.insert((x, z)); }
                            }
                            full += asked.len();
                            paint.paint_where(texture, &|at| {
                                let share = share.at(at);
                                if share > 0.0 { share * beside_full(at, &cells) } else { 0.0 }
                            }).0
                        })
                    }
                    "erase" => self.painted(range, &mut |paint| paint.fade_where(texture, &|at| share.at(at))),
                    _ => return Err("mode has to be paint or erase".into()),
                };
                let note = if full > 0 {
                    format!(" {full} cell(s) already hold four other textures and stay as they are; make_room pushes one out.")
                } else { String::new() };
                if !changed { return Err(format!("Nothing changed there.{note}{left_out}")); }
                Ok((text(format!("{}{note}{left_out}", if mode == "erase" { "Taken away." } else { "Painted." })), STEP))
            }
            "replace_texture" => {
                let (from, to) = (id(&args["from"], "from")?, id(&args["to"], "to")?);
                self.known(&[to])?;
                if from == to { return Err("from and to are the same texture".into()); }
                let shape = Shape::read(args)?;
                let range = shape.range()?;
                let left_out = self.start(range)?;
                let mut cells = 0;
                self.painted(range, &mut |paint| {
                    let corner = paint.origin - 256.0;
                    let count = paint.replace_texture_in(from, to, &|cell| {
                        let low = corner + Vec2::new((cell % 16) as f32, (cell / 16) as f32) * 32.0;
                        match &shape {
                            Shape::Area(a, b, _) => low.cmplt(*b).all() && (low + 32.0).cmpgt(*a).all(),
                            Shape::Brush(line, radius, _) => (0..81).any(|n| {
                                let at = low + Vec2::new((n % 9) as f32, (n / 9) as f32) * 4.0;
                                line.nearest(at).0 <= *radius
                            }),
                            Shape::Stamps(stamps) => (0..1089).any(|n| stamps.share(low + Vec2::new((n % 33) as f32, (n / 33) as f32)) > 0.0),
                        }
                    }).unwrap_or(0);
                    cells += count;
                    count > 0
                });
                if cells == 0 { return Err(format!("Texture {from} is not painted there.{left_out}")); }
                Ok((text(format!("Swapped in {cells} cell(s).{left_out}")), STEP))
            }
            "texture_by_rules" => {
                let layer = |name: &str| if args.get(name).is_none_or(Value::is_null) { Ok(0) } else { id(&args[name], name) };
                let layers = [layer("low")?, id(&args["middle"], "middle")?, layer("high")?, layer("cliff")?];
                let used: Vec<u32> = layers.into_iter().filter(|&v| v != 0).collect();
                self.known(&used)?;
                if layers[0] != 0 { super::needed(args, "low_top")?; }
                if layers[2] != 0 { super::needed(args, "high_bottom")?; }
                let rules = SplatRules { layers, low_top: needed_or(args, "low_top", 0.0)?, high_bottom: needed_or(args, "high_bottom", 0.0)?,
                    blend: within(args, "blend", 6.0, 0.1, 500.0)?, cliff_slope: within(args, "cliff_slope", 40.0, 5.0, 85.0)? };
                let rough = within(args, "roughness", 0.0, 0.0, 500.0)?;
                let strength = within(args, "strength", 1.0, 0.0, 1.0)?;
                let shape = Shape::read(args)?;
                let range = shape.range()?;
                let left_out = self.start(range)?;
                let relief = self.relief(range);
                let changed = self.painted(range, &mut |paint| paint.write_texels(range, &|at| {
                    let share = shape.share(at) * strength;
                    if share <= 0.0 { return None; }
                    let (height, slope) = relief.at(at)?;
                    let height = if rough > 0.0 { height + rough * noise(at, 40.0, NoiseKind::Fbm) } else { height };
                    let weights = rules.weights(height, slope);
                    Some((std::array::from_fn(|n| (rules.layers[n], weights[n] as f32 / 255.0)), share))
                }));
                if !changed { return Err(format!("Nothing changed there.{left_out}")); }
                Ok((text(format!("Textured by height and slope.{left_out}")), STEP))
            }
            "set_textures" => {
                let grid = Grid::read(args)?;
                let mut used = grid.ids.clone();
                used.sort_unstable();
                used.dedup();
                used.retain(|&v| v != 0);
                self.known(&used)?;
                let range = Shape::Area(grid.range().0, grid.range().1, 0.0).range()?;
                let left_out = self.start(range)?;
                let changed = self.painted(range, &mut |paint| paint.write_texels(range, &|at| grid.at(at)));
                if !changed { return Err(format!("Nothing changed there.{left_out}")); }
                Ok((text(format!("Textures laid.{left_out}")), STEP))
            }
            "set_colors" => {
                let grid = ColorGrid::read(args)?;
                let strength = within(args, "strength", 1.0, 0.0, 1.0)?;
                let range = Shape::Area(grid.range().0, grid.range().1, 0.0).range()?;
                let left_out = self.start(range)?;
                let mut without = 0;
                let changed = self.painted(range, &mut |paint| {
                    if !paint.colors_ready() { without += 1; return false; }
                    paint.color_where(range, &|at, now| grid.at(at).map_or((now, 0.0), |(color, share)| (color, share * strength)))
                });
                let note = if without > 0 { format!(" {without} tile(s) hold no ground colour.") } else { String::new() };
                if !changed { return Err(format!("Nothing changed there.{note}{left_out}")); }
                Ok((text(format!("Tinted.{note}{left_out}")), STEP))
            }
            "paint_texture_size" => {
                if !crate::texture_size::allowed() { return Err("Only .ParaT maps can hold painted texture sizes".into()); }
                use crate::texture_size::{Brush, PERCENT, label, nearest};
                let size = |name: &str| -> Result<Option<u8>, String> {
                    if number(args, name)?.is_none() { return Ok(None); }
                    Ok(Some(nearest(within(args, name, 1.0, 0.25, 10.0)?)))
                };
                let step = match (size("size")?, args["percent"].as_i64()) {
                    (Some(step), None) => step,
                    (None, Some(percent)) => PERCENT.iter().position(|&p| i64::from(p) == percent)
                        .ok_or("percent has to be one of -60, -40, -20, 0, 20, 40, 60, 80")? as u8,
                    _ => return Err("size is missing, for example 0.5".into()),
                };
                let patch = within(args, "mix_patch", 20.0, 3.0, 200.0)? as u16;
                let only = if args["only_texture"].is_null() { None } else { Some(id(&args["only_texture"], "only_texture")?) };
                let brush = Brush { step, mix: size("mix_size")?.map(|other| (other, patch)),
                    soft: args["soft"].as_bool().unwrap_or(true), only };
                let mut share = Share::read(args, Shape::read(args)?)?;
                let range = share.shape.range()?;
                let left_out = self.start(range)?;
                if share.limits.iter().any(Option::is_some) { share.relief = Some(self.relief(range)); }
                share.form = self.form(args, range)?;
                let changed = self.painted(range, &mut |paint| paint.size_dab(range, only, &|at, now| {
                    let share = share.at(at);
                    (share > 0.0).then(|| brush.dab(at, now, now, share))
                }));
                if !changed { return Err(format!("Nothing changed there.{left_out}")); }
                Ok((text(format!("Texture size set to {}.{left_out}", label(step))), STEP))
            }
            "paint_color" => {
                let mode = args["mode"].as_str().unwrap_or("color").to_owned();
                if !COLOR_MODES.contains(&mode.as_str()) { return Err(format!("mode has to be one of {}", COLOR_MODES.join(", "))); }
                let color = args["color"].as_str().map(|c| hex(c).ok_or("color has to look like #7f8a90")).transpose()?;
                if mode == "color" && color.is_none() { return Err("color is missing, for example #7f8a90".into()); }
                let color = color.unwrap_or([128; 3]);
                let mut share = Share::read(args, Shape::read(args)?)?;
                let range = share.shape.range()?;
                let left_out = self.start(range)?;
                if share.limits.iter().any(Option::is_some) { share.relief = Some(self.relief(range)); }
                share.form = self.form(args, range)?;
                let mut without = 0;
                let changed = self.painted(range, &mut |paint| {
                    if !paint.colors_ready() { without += 1; return false; }
                    paint.color_where(range, &|at, now| {
                        let wave = if mode == "vary" { noise(at, share.patch, NoiseKind::Fbm) } else { 0.0 };
                        (tint(&mode, now, color, wave), share.at(at))
                    })
                });
                let note = if without > 0 { format!(" {without} tile(s) hold no ground colour.") } else { String::new() };
                if !changed { return Err(format!("Nothing changed there.{note}{left_out}")); }
                Ok((text(format!("Tinted.{note}{left_out}")), STEP))
            }
            _ => Err(format!("There is no tool {name}")),
        }
    }

    fn look_up(&mut self, args: &Value) -> Result<Value, String> {
        let centre = super::place(args)?;
        let size = within(args, "size", 100.0, 0.0, 1500.0)?;
        let count = within(args, "count", 9.0, 1.0, 33.0)? as usize;
        let range = (centre - size / 2.0, centre + size / 2.0 + 0.5);
        self.start(range)?;
        self.paint.ensure_library(self.client);
        // Shares from a finer grid than the one shown.
        let fine = 64usize;
        let spot = |x: usize, z: usize, per: usize| if per < 2 { centre }
            else { range.0 + Vec2::new(x as f32, z as f32) * size / (per - 1) as f32 };
        let mut rows = vec![vec![Value::Null; count]; count];
        let mut colors = vec![vec![Value::Null; count]; count];
        let mut shares: std::collections::BTreeMap<u32, f32> = Default::default();
        let (mut seen, mut full) = (0u32, 0);
        self.streaming.for_tiles(range, self.edit, self.paint, &mut |_, paint| {
            for z in 0..count { for x in 0..count {
                let at = spot(x, z, count);
                if let Some(texel) = paint.texel_at(at) {
                    let top = texel.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    rows[z][x] = json!(top.0);
                }
                if let Some([r, g, b, _]) = paint.color_texel(at) { colors[z][x] = json!(format!("#{r:02x}{g:02x}{b:02x}")); }
            } }
            for z in 0..fine { for x in 0..fine {
                let Some(texel) = paint.texel_at(spot(x, z, fine)) else { continue };
                seen += 1;
                for (id, share) in texel { if share > 0.0 { *shares.entry(id).or_default() += share; } }
            } }
            full += paint.cells_with_full_slots().into_iter().filter(|&cell| {
                let low = paint.origin - 256.0 + Vec2::new((cell % 16) as f32, (cell / 16) as f32) * 32.0;
                low.cmplt(range.1).all() && (low + 32.0).cmpgt(range.0).all()
            }).count();
            (false, false)
        });
        let mut shares: Vec<_> = shares.into_iter().collect();
        shares.sort_by(|a, b| b.1.total_cmp(&a.1));
        let name = |id: u32| self.paint.library.iter().find(|l| l.id == id).map(|l| l.color_map.as_str());
        Ok(json!({"textures": shares.iter().map(|&(id, share)| json!({"id": id, "file": name(id),
                "percent": (share / seen.max(1) as f32 * 1000.0).round() / 10.0})).collect::<Vec<_>>(),
            "cells_with_four_textures": full, "min_x": range.0.x, "min_z": range.0.y,
            "step": if count > 1 { size / (count - 1) as f32 } else { 0.0 }, "strongest": rows, "colors": colors}))
    }

    /// One picture of several textures, each 256 pixels wide.
    fn swatches(&mut self, ids: &[u32]) -> Answer {
        const SIDE: u32 = 256;
        let index = self.client.index.as_deref().ok_or("The client files are not ready")?;
        let columns = ids.len().min(4) as u32;
        let mut sheet = image::RgbImage::new(columns * (SIDE + 4) - 4, (ids.len() as u32).div_ceil(4) * (SIDE + 4) - 4);
        let mut names = Vec::new();
        for (n, &id) in ids.iter().enumerate() {
            let Some(layer) = self.paint.library.iter().find(|l| l.id == id) else { continue };
            let picture = if crate::own_materials::is_own(&layer.color_map) {
                crate::own_materials::load_colour(&layer.color_map, SIDE as usize).ok()
            } else {
                index.resolve(&layer.color_map).and_then(|asset| std::fs::read(&asset.path).ok())
                    .and_then(|bytes| wildstar_formats::tex::decode_tex(&bytes, SIDE as usize).ok())
            };
            names.push(json!({"id": id, "file": layer.color_map, "metres": layer.meters_per_tile, "readable": picture.is_some()}));
            let Some(picture) = picture else { continue };
            let (left, top) = (n as u32 % 4 * (SIDE + 4), n as u32 / 4 * (SIDE + 4));
            for y in 0..SIDE { for x in 0..SIDE {
                let color = picture.sample_wrapped((x as f32 + 0.5) / SIDE as f32, (y as f32 + 0.5) / SIDE as f32);
                sheet.put_pixel(left + x, top + y, image::Rgb([color[0], color[1], color[2]]));
            } }
        }
        let mut answer = png(&sheet)?;
        answer.push(json!({"type": "text", "text": json!({"textures": names}).to_string()}));
        Ok(answer)
    }
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool {
    matches!(name, "list_textures" | "show_textures" | "list_masks" | "get_textures" | "paint_texture" | "replace_texture"
        | "texture_by_rules" | "set_textures" | "set_colors" | "paint_color" | "paint_texture_size")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hill() -> Relief {
        // Flat up to x = 0, then 45 degrees.
        let ground: area_ops::Heights = (-20..=20).flat_map(|z| (-20..=20).map(move |x| ((x, z), (x.max(0) * 2) as f32))).collect();
        Relief::new(&ground, (Vec2::splat(-30.0), Vec2::splat(30.0)))
    }

    #[test]
    fn the_ground_is_even_between_its_points() {
        let relief = hill();
        let (height, slope) = relief.at(Vec2::new(11.0, 3.3)).unwrap();
        assert!((height - 11.0).abs() < 1e-3 && (slope - 45.0).abs() < 1e-3);
        // The slope grows evenly, not in steps of 2 m.
        let (a, b) = (relief.at(Vec2::new(0.5, 0.0)).unwrap().1, relief.at(Vec2::new(1.0, 0.0)).unwrap().1);
        assert!(a < b && b < 45.0);
        assert!(relief.at(Vec2::splat(500.0)).is_none());
    }

    #[test]
    fn limits_fade_and_patches_keep_the_core() {
        let read = |args: Value| { let mut s = Share::read(&args, Shape::read(&args).unwrap()).unwrap(); s.relief = Some(hill()); s };
        let steep = read(json!({"area": [-30, -30, 30, 30], "min_slope": 30, "fade": 4}));
        assert_eq!((steep.at(Vec2::new(-10.0, 0.0)), steep.at(Vec2::new(10.0, 0.0))), (0.0, 1.0));
        let ragged = read(json!({"points": [[0, 0]], "radius": 20, "core": 0.5, "break_up": 1}));
        assert!(ragged.at(Vec2::ZERO) > 0.99);
        assert_eq!(ragged.at(Vec2::new(25.0, 0.0)), 0.0);
        for wrong in [json!({}), json!({"points": [[0, 0]]}), json!({"points": [[0, 0]], "radius": 5, "area": [0, 0, 1, 1]}), json!({"mask": "zug_lang_1"}),
            json!({"area": [0, 0, 1, 1], "stamps": [[0, 0, 5]]}), json!({"area": [5, 0, 1, 1]})] {
            assert!(Shape::read(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn paint_fades_before_full_cells_and_at_the_edge_of_an_area() {
        let full: HashSet<(i32, i32)> = [(1, 0)].into();
        assert_eq!((beside_full(Vec2::new(31.99, 5.0), &full) < 0.01, beside_full(Vec2::new(40.0, 5.0), &full)), (true, 0.0));
        assert_eq!((beside_full(Vec2::new(19.0, 5.0), &full), beside_full(Vec2::new(-20.0, 5.0), &full)), (1.0, 1.0));
        let shape = Shape::read(&json!({"area": [0, 0, 100, 100], "feather": 10})).unwrap();
        assert!((shape.share(Vec2::new(5.0, 50.0)) - 0.5).abs() < 1e-4 && shape.share(Vec2::splat(50.0)) == 1.0 && shape.share(Vec2::new(-1.0, 50.0)) == 0.0);
    }

    #[test]
    fn a_grid_blends_and_leaves_holes() {
        let args = json!({"min_x": 0, "min_z": 0, "step": 10, "textures": [7, 9], "rows": [[0, 1, null], [0, 1, null]]});
        let grid = Grid::read(&args).unwrap();
        let (layers, blend) = grid.at(Vec2::new(5.0, 5.0)).unwrap();
        let of = |id| layers.iter().filter(|l| l.0 == id).map(|l| l.1).sum::<f32>();
        assert!((of(7) - 0.5).abs() < 1e-4 && (of(9) - 0.5).abs() < 1e-4 && (blend - 1.0).abs() < 1e-4);
        assert!((grid.at(Vec2::new(15.0, 5.0)).unwrap().1 - 0.5).abs() < 1e-4, "half towards the hole");
        assert!(grid.at(Vec2::new(25.0, 5.0)).is_none());
        assert!(Grid::read(&json!({"min_x": 0, "min_z": 0, "step": 10, "textures": [7], "rows": [[0, 1], [0, 0]]})).is_err());
    }

    #[test]
    fn a_grid_of_colours_blends_up_to_its_edge() {
        let grid = ColorGrid::read(&json!({"min_x": 0, "min_z": 0, "step": 10, "rows": [["#000000", "#648040", null], ["#000000", "#648040", null]]})).unwrap();
        assert_eq!(grid.at(Vec2::new(5.0, 5.0)), Some(([50, 64, 32], 1.0)));
        let (color, share) = grid.at(Vec2::new(15.0, 10.0)).unwrap();
        assert!(color == [100, 128, 64] && (share - 0.5).abs() < 1e-4, "half towards the hole");
        assert!(grid.at(Vec2::new(20.0, 5.0)).is_none() && grid.at(Vec2::new(0.0, 10.0)).is_some() && grid.at(Vec2::new(-1.0, 5.0)).is_none());
        assert!(ColorGrid::read(&json!({"min_x": 0, "min_z": 0, "step": 10, "rows": [["#000000", "red"], ["#000000", "#000000"]]})).is_err());
    }

    #[test]
    fn colours_are_read_and_mixed() {
        assert_eq!(hex("#7F8a90"), Some([127, 138, 144]));
        assert_eq!((hex("red"), hex("#12345")), (None, None));
        assert_eq!(tint("color", [1, 2, 3], [9; 3], 0.0), [9; 3]);
        assert_eq!(tint("desaturate", [100; 3], [0; 3], 0.0), [100; 3]);
        assert!(tint("lighten", [100; 3], [0; 3], 0.0)[0] > 100);
    }

    #[test]
    fn every_paint_tool_is_routed() {
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap()), "{tool}"); }
    }
}
