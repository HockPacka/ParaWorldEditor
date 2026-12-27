//! Eyes for AI clients: the ground from above as a map, pictures of models before
//! they are placed, and a check that finds mistakes a screenshot hides.
use std::collections::HashMap;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use image::{Rgb, RgbImage};
use serde_json::{Value, json};
use wildstar_formats::area::WaterBody;
use wildstar_formats::zone::ZoneTileCoords;

use super::{Line, World, number, png, text, tool, within};
use crate::area_ops::{self, Heights, Key};
use crate::mcp::Answer;

use crate::strew::Bounds;

/// What was read from files once and is asked for again and again.
#[derive(Default)]
pub struct Known { pub(super) bounds: HashMap<String, Bounds>, colors: HashMap<u32, Option<Vec3>> }

impl Known {
    /// Size of a model at scale 1, read once.
    pub fn size(&mut self, index: Option<&wildstar_formats::assets::AssetIndex>, model: &str) -> Bounds {
        if let Some(found) = self.bounds.get(model) { return *found; }
        let found = index.and_then(|i| crate::props::model_bounds(i, model).ok())
            .map(|(a, b)| (Vec3::from(a), Vec3::from(b))).filter(|(a, b)| a.cmple(*b).all());
        self.bounds.insert(model.to_owned(), found);
        found
    }
}

const SHOWS: [&str; 4] = ["height", "slope", "ground", "textures"];
/// Pixels left of and below the map for the coordinates.
const EDGE: u32 = 34;
/// Pictures of models beside each other.
const COLUMNS: u32 = 4;

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let area = |about: &str| json!({"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": about});
    vec![
        tool("map_view", "Picture of the ground from straight above with coordinates at its edges: +x to the right, +z down. Use it to plan \
            and to see the whole layout; lines join places of the same height.", json!({
            "area": area("[min_x, min_z, max_x, max_z], default all loaded ground"),
            "show": {"type": "string", "enum": SHOWS, "description": "height: green low to white high. slope: green flat, yellow 30 degrees, \
                red 50 and more. ground: its real colours. textures: one plain colour for each texture, named in the answer. Default height"},
            "lines": n("Metres between height lines, 0 for none, default fitting"),
            "objects": {"type": "boolean", "description": "Mark placed objects with pink dots, default true"}}), &[], true, false),
        tool("show_models", "Pictures of models side by side, four in a row, in the order asked for, with their sizes in metres. Look at models before placing them.",
            json!({"models": {"type": "array", "minItems": 1, "maxItems": 12, "items": {"type": "string"}, "description": "Paths from find_models"}}),
            &["models"], true, false),
        tool("check_map", "Look for mistakes: objects that float, are buried, stand twice in one place or lie off the ground; holes, spikes and \
            gaps between tiles; water that hangs in the air. For an area up to 1100 m also what looks wrong, in look: straight texture edges on the 32 m cells (soften_edges takes them out), bare places, hills of even steps. Boxes around the models are compared, so look at a finding before correcting it.",
            json!({"area": area("[min_x, min_z, max_x, max_z], default all loaded ground, at most 2600 x 2600 m")}), &[], true, false),
        tool("check_path", "How steep a way over the ground is, and where it is too steep to walk or leads through water.", json!({
            "points": {"type": "array", "minItems": 2, "maxItems": 500, "description": "[x, z] places, joined by a line",
                "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}},
            "max_slope": n("Degrees still fine, default 35")}), &["points"], true, false),
    ]
}

/// Whether a tool is one of these. `show_models` answers later and is not.
pub fn is_mine(name: &str) -> bool { matches!(name, "map_view" | "check_map" | "check_path") }

/// Metres between lines so that about a dozen fit, as a round number.
fn line_step(range: f32) -> f32 {
    [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0].into_iter().find(|s| range / s <= 14.0).unwrap_or(200.0)
}

fn mix(stops: &[(f32, [f32; 3])], at: f32) -> Vec3 {
    let after = stops.iter().position(|s| s.0 >= at).unwrap_or(stops.len() - 1).max(1);
    let (a, b) = (stops[after - 1], stops[after]);
    Vec3::from(a.1).lerp(Vec3::from(b.1), ((at - a.0) / (b.0 - a.0)).clamp(0.0, 1.0))
}

fn height_color(share: f32) -> Vec3 {
    mix(&[(0.0, [52.0, 98.0, 66.0]), (0.35, [128.0, 160.0, 90.0]), (0.65, [176.0, 140.0, 96.0]), (1.0, [246.0, 244.0, 240.0])], share)
}

fn slope_color(degrees: f32) -> Vec3 {
    mix(&[(0.0, [70.0, 130.0, 80.0]), (15.0, [120.0, 175.0, 95.0]), (30.0, [235.0, 215.0, 90.0]), (50.0, [205.0, 60.0, 45.0]),
        (80.0, [110.0, 25.0, 60.0])], degrees)
}

/// Clearly different plain colours.
fn plain_color(n: usize) -> Vec3 {
    let (hue, light) = (n as f32 * 137.5 % 360.0, [0.55, 0.38, 0.72][n / 8 % 3]);
    let color = Color::hsl(hue, 0.65, light).to_srgba();
    Vec3::new(color.red, color.green, color.blue) * 255.0
}

/// Small digits, five rows of three pixels.
fn write_number(image: &mut RgbImage, left: i32, top: i32, value: i32) {
    const DIGITS: [u16; 11] = [0b111101101101111, 0b010110010010111, 0b111001111100111, 0b111001111001111, 0b101101111001001,
        0b111100111001111, 0b111100111101111, 0b111001001001001, 0b111101111101111, 0b111101111001111, 0b000000111000000];
    for (n, letter) in value.to_string().bytes().enumerate() {
        let shape = DIGITS[if letter == b'-' { 10 } else { (letter - b'0') as usize }];
        for bit in 0..15 {
            if shape >> (14 - bit) & 1 == 0 { continue; }
            // Twice their size, to be read easily.
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (x, y) = (left + n as i32 * 8 + bit % 3 * 2 + dx, top + bit / 3 * 2 + dy);
                if x >= 0 && y >= 0 && (x as u32) < image.width() && (y as u32) < image.height() {
                    image.put_pixel(x as u32, y as u32, Rgb([235; 3]));
                }
            }
        }
    }
}

/// The points that lie under water.
pub fn wet_points(bodies: &[WaterBody], points: &std::collections::HashSet<crate::area_ops::Key>, ground: &crate::area_ops::Heights) -> std::collections::HashSet<crate::area_ops::Key> {
    let Some((low, high)) = crate::area_ops::bounds(points) else { return Default::default() };
    if bodies.is_empty() { return Default::default(); }
    let wide = (high.0 - low.0 + 1) as usize;
    water_over(bodies, crate::area_ops::world(low) - 1.0, 2.0, wide, (high.1 - low.1 + 1) as usize).iter().enumerate().filter_map(|(i, level)| {
        let key = (low.0 + (i % wide) as i32, low.1 + (i / wide) as i32);
        ground.get(&key).is_some_and(|g| level.is_some_and(|l| *g < l + 0.4)).then_some(key)
    }).collect()
}

/// The surface of water over the pixels of a map, where there is some.
pub(super) fn water_over(bodies: &[WaterBody], low: Vec2, step: f32, wide: usize, high: usize) -> Vec<Option<f32>> {
    let mut out = vec![None; wide * high];
    for body in bodies {
        for corner in body.indices.chunks_exact(3) {
            let Some(p) = corner.iter().map(|&i| body.vertices.get(i as usize).map(|v| Vec3::from(v.position)))
                .collect::<Option<Vec<_>>>() else { continue };
            let flat: [Vec2; 3] = std::array::from_fn(|n| (Vec2::new(p[n].x, p[n].z) - low) / step);
            let whole = (flat[1] - flat[0]).perp_dot(flat[2] - flat[0]);
            if whole.abs() < 1e-9 { continue; }
            let (a, b) = (flat[0].min(flat[1]).min(flat[2]).max(Vec2::ZERO), flat[0].max(flat[1]).max(flat[2]).max(Vec2::ZERO));
            for z in a.y as usize..(b.y.ceil() as usize).min(high) {
                for x in a.x as usize..(b.x.ceil() as usize).min(wide) {
                    let at = Vec2::new(x as f32 + 0.5, z as f32 + 0.5);
                    let part = |i: usize, j: usize| (flat[j] - flat[i]).perp_dot(at - flat[i]) / whole;
                    let share = [part(1, 2), part(2, 0), part(0, 1)];
                    if share.iter().any(|&s| s < -1e-4) { continue; }
                    let y = share[0] * p[0].y + share[1] * p[1].y + share[2] * p[2].y;
                    let old = &mut out[z * wide + x];
                    *old = Some(old.map_or(y, |o: f32| o.max(y)));
                }
            }
        }
    }
    out
}

/// The box around a turned and scaled model in the world.
pub(super) fn world_box((low, high): (Vec3, Vec3), at: Vec3, turn: Quat, scale: f32) -> (Vec3, Vec3) {
    (0..8).map(|n| at + turn * (Vec3::new(if n & 1 == 0 { low.x } else { high.x }, if n & 2 == 0 { low.y } else { high.y },
        if n & 4 == 0 { low.z } else { high.z }) * scale)).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)))
}

/// How an object stands on the ground below its middle. Names the mistake and its metres.
pub(super) fn stands((low, high): (Vec3, Vec3), ground: &dyn Fn(Vec2) -> Option<f32>) -> Option<(&'static str, f32)> {
    let (middle, half) = ((low + high) / 2.0, (high - low) / 2.0);
    // Crowns and roofs reach further than what carries them.
    let under: Vec<f32> = (0..25).filter_map(|n| ground(Vec2::new(middle.x + half.x * 0.35 * (n % 5 - 2) as f32 / 2.0,
        middle.z + half.z * 0.35 * (n / 5 - 2) as f32 / 2.0))).collect();
    if under.is_empty() { return Some(("off_the_ground", 0.0)); }
    let (lowest, highest) = under.iter().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
    if low.y > highest + 0.3 { return Some(("floating", low.y - highest)); }
    (high.y < lowest).then(|| ("buried", lowest - high.y))
}

/// Whether an object off the ground stands on another one.
pub(super) fn carried(id: usize, around: (Vec3, Vec3), boxes: &[(usize, (Vec3, Vec3))]) -> bool {
    boxes.iter().any(|(other, below)| *other != id && below.0.y < around.0.y - 0.1
        && below.1.y > around.0.y - 0.6 && below.0.x < around.1.x && below.1.x > around.0.x
        && below.0.z < around.1.z && below.1.z > around.0.z)
}

/// Points far off the four beside them.
fn spikes(ground: &Heights) -> Vec<(Key, f32)> {
    ground.iter().filter_map(|(&(x, z), &height)| {
        let near = [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].map(|k| ground.get(&k).copied());
        let near = [near[0]?, near[1]?, near[2]?, near[3]?];
        let (low, high) = near.iter().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
        let off = (height - high).max(low - height);
        (off > 3.0).then_some(((x, z), off))
    }).collect()
}

/// Tenths, wide enough to be written without a tail of digits.
fn round(value: f32) -> f64 { (f64::from(value) * 10.0).round() / 10.0 }

impl World<'_, '_, '_, '_, '_> {
    /// The rectangle of the call, or all that is loaded.
    fn seen(&self, args: &Value) -> Result<(Vec2, Vec2), String> {
        if args.get("area").is_some_and(|a| !a.is_null()) {
            let sides: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(Value::as_f64)
                .map(|v| v as f32).filter(|v| v.abs() < 1e6).collect();
            return match sides[..] {
                [a, b, c, d] if c - a >= 8.0 && d - b >= 8.0 && c - a <= 4000.0 && d - b <= 4000.0 => Ok((Vec2::new(a, b), Vec2::new(c, d))),
                _ => Err("area has to be [min_x, min_z, max_x, max_z], 8 to 4000 m to each side".into()),
            };
        }
        if !self.zone() {
            if !self.edit.is_ready() { return Err("Nothing is open".into()); }
            return Ok((self.edit.origin - 256.0, self.edit.origin + 256.0));
        }
        self.streaming.loaded_tiles.keys().map(|t| { let c = t.world_center(); Vec2::new(c[0], c[2]) })
            .map(|c| (c - 256.0, c + 256.0)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))).ok_or_else(|| "No ground is loaded".into())
    }

    pub(super) fn waters(&self) -> Vec<WaterBody> {
        if self.zone() { return self.streaming.loaded_tiles.values().flat_map(|t| t.raw_area.all_water_bodies()).collect(); }
        self.loaded.tile.as_ref().map(|t| t.all_water_bodies()).unwrap_or_default()
    }

    /// The colour a texture has from afar.
    pub(super) fn texture_color(&mut self, id: u32) -> Option<Vec3> {
        if let Some(&color) = self.state.mcp.known.colors.get(&id) { return color; }
        let picture = self.paint.library.iter().find(|l| l.id == id).and_then(|layer|
            if crate::own_materials::is_own(&layer.color_map) { crate::own_materials::load_colour(&layer.color_map, 16).ok() } else {
                let asset = self.client.index.as_deref()?.resolve(&layer.color_map)?;
                wildstar_formats::tex::decode_tex(&std::fs::read(&asset.path).ok()?, 16).ok()
            });
        let color = picture.map(|p| p.rgba.chunks_exact(4).map(|c| Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32)).sum::<Vec3>()
            / (p.rgba.len() / 4).max(1) as f32);
        self.state.mcp.known.colors.insert(id, color);
        color
    }

    fn map_view(&mut self, args: &Value) -> Answer {
        let show = args["show"].as_str().unwrap_or("height");
        if !SHOWS.contains(&show) { return Err(format!("show has to be one of {}", SHOWS.join(", "))); }
        let (low, high) = self.seen(args)?;
        let size = high - low;
        let step = (size.max_element() / 760.0).max(0.25);
        let (wide, tall) = ((size.x / step).ceil() as usize, (size.y / step).ceil() as usize);
        let place = |x: usize, z: usize| low + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * step;
        let heights: Vec<Option<f32>> = (0..wide * tall).map(|n| self.ground(place(n % wide, n / wide))).collect();
        let (lowest, highest) = heights.iter().flatten().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
        if lowest > highest { return Err("No ground is loaded there, use set_camera first".into()); }
        let lines = number(args, "lines")?.unwrap_or_else(|| line_step(highest - lowest));
        if lines != 0.0 && !(0.1..=1000.0).contains(&lines) { return Err("lines has to be 0, or 0.1 to 1000".into()); }

        // The strongest texture and its mixed colour, only where they are asked for.
        let mut painted: Vec<Option<([(u32, f32); 4], Option<[u8; 4]>)>> = Vec::new();
        let mut shares: Vec<(u32, u32)> = Vec::new();
        if matches!(show, "ground" | "textures") {
            self.paint.ensure_library(self.client);
            painted = vec![None; wide * tall];
            let first = heights.iter().position(Option::is_some).unwrap_or_default();
            self.workable(place(first % wide, first / wide))?;
            self.streaming.for_tiles((low, high), self.edit, self.paint, &mut |edit, paint| {
                let (a, b) = ((edit.origin - 256.0 - low) / step, (edit.origin + 256.0 - low) / step);
                for z in a.y.max(0.0) as usize..(b.y.max(0.0).ceil() as usize).min(tall) {
                    for x in a.x.max(0.0) as usize..(b.x.max(0.0).ceil() as usize).min(wide) {
                        let at = place(x, z);
                        if let Some(texel) = paint.texel_at(at) { painted[z * wide + x] = Some((texel, paint.color_texel(at))); }
                    }
                }
                (false, false)
            });
            let mut count: HashMap<u32, u32> = HashMap::new();
            for (texel, _) in painted.iter().flatten() {
                if let Some(top) = strongest(texel) { *count.entry(top).or_default() += 1; }
            }
            shares = count.into_iter().collect();
            shares.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        let mut colors: HashMap<u32, Vec3> = HashMap::new();
        if show == "textures" {
            colors.extend(shares.iter().enumerate().map(|(n, s)| (s.0, plain_color(n))));
        } else {
            let mut used: Vec<u32> = painted.iter().flatten().flat_map(|p| p.0).filter(|t| t.1 > 0.0).map(|t| t.0).collect();
            used.sort_unstable();
            used.dedup();
            for id in used { if let Some(color) = self.texture_color(id) { colors.insert(id, color); } }
        }

        let water = water_over(&self.waters(), low, step, wide, tall);
        let mut sheet = RgbImage::from_pixel(wide as u32 + EDGE, tall as u32 + EDGE, Rgb([26; 3]));
        for n in 0..wide * tall {
            let Some(height) = heights[n] else { continue };
            let (x, z) = (n % wide, n / wide);
            // Over two metres at least: that is how far apart the points of the ground are.
            let far = (2.0 / step).ceil() as usize;
            let near = |x: usize, z: usize| heights[z.min(tall - 1) * wide + x.min(wide - 1)].unwrap_or(height);
            let rise = Vec2::new(near(x + far, z) - near(x.saturating_sub(far), z), near(x, z + far) - near(x, z.saturating_sub(far)))
                / (2.0 * far as f32 * step);
            let mut color = match show {
                "slope" => slope_color(rise.length().atan().to_degrees()),
                "height" => height_color((height - lowest) / (highest - lowest).max(0.1)),
                _ => painted[n].map_or(Vec3::splat(90.0), |(texel, tint)| if show == "textures" {
                    strongest(&texel).and_then(|id| colors.get(&id)).copied().unwrap_or(Vec3::splat(90.0))
                } else {
                    let (sum, all) = texel.iter().filter_map(|t| Some((*colors.get(&t.0)? * t.1, t.1)))
                        .fold((Vec3::ZERO, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
                    // Neutral ground colour is 128.
                    let tint = tint.map_or(Vec3::ONE, |t| Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32) / 128.0);
                    if all > 0.01 { sum / all * tint } else { Vec3::splat(116.0) }
                }),
            };
            // Light from the north west.
            color *= (1.0 + (rise.x + rise.y) * 0.6).clamp(0.5, 1.4);
            if let Some(depth) = water[n].map(|w| w - height).filter(|&d| d > 0.0) {
                color = color.lerp(Vec3::new(40.0, 110.0, 190.0), (0.45 + depth * 0.1).min(0.85));
            }
            if lines > 0.0 {
                let band = |h: f32| (h / lines).floor();
                if band(near(x + 1, z)) != band(height) || band(near(x, z + 1)) != band(height) { color *= 0.62; }
            }
            sheet.put_pixel(x as u32 + EDGE, z as u32, Rgb(color.clamp(Vec3::ZERO, Vec3::splat(255.0)).to_array().map(|c| c as u8)));
        }
        let mut marked = 0;
        if args["objects"].as_bool().unwrap_or(true) {
            let props = if self.zone() { &self.streaming.zone_props } else { &self.loaded.props };
            for prop in props.iter().filter(|p| !self.props.edit.is_removed(p.index)) {
                let at = (Vec2::new(prop.position_xyz[0], prop.position_xyz[2]) - low) / step;
                if at.min_element() < 1.0 || at.x + 2.0 > wide as f32 || at.y + 2.0 > tall as f32 { continue; }
                marked += 1;
                for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    sheet.put_pixel(at.x as u32 + dx + EDGE, at.y as u32 + dz, Rgb([255, 60, 190]));
                }
            }
        }
        // Coordinates at the left and below.
        let grid = [10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0].into_iter().find(|g| size.max_element() / g <= 12.0).unwrap_or(1000.0);
        let marks = |from: f32, to: f32| ((from / grid).ceil() as i32..=(to / grid).floor() as i32).map(move |n| n as f32 * grid);
        for value in marks(low.x, high.x) {
            let x = ((value - low.x) / step) as u32 + EDGE;
            for y in tall as u32..tall as u32 + 5 { if x < sheet.width() { sheet.put_pixel(x, y, Rgb([235; 3])); } }
            write_number(&mut sheet, x as i32 - value.to_string().len() as i32 * 4, tall as i32 + 8, value as i32);
        }
        for value in marks(low.y, high.y) {
            let y = ((value - low.y) / step) as u32;
            for x in EDGE - 5..EDGE { if y < tall as u32 { sheet.put_pixel(x, y, Rgb([235; 3])); } }
            // Above the mark, as long numbers would run into it.
            write_number(&mut sheet, 0, (y as i32 - 12).max(0), value as i32);
        }
        let mut told = json!({"area": [low.x, low.y, high.x, high.y], "metres_per_pixel": step, "lowest": round(lowest),
            "highest": round(highest), "metres_between_lines": lines, "coordinates_every": grid, "objects_marked": marked});
        if show == "textures" {
            let all: u32 = shares.iter().map(|s| s.1).sum();
            told["textures"] = json!(shares.iter().take(24).map(|&(id, count)| {
                let [r, g, b] = colors[&id].to_array().map(|c| c as u8);
                json!({"id": id, "color": format!("#{r:02x}{g:02x}{b:02x}"), "percent": round(count as f32 / all.max(1) as f32 * 100.0),
                    "file": self.paint.library.iter().find(|l| l.id == id).map(|l| l.color_map.as_str())})
            }).collect::<Vec<_>>());
        }
        let mut answer = png(&sheet)?;
        answer.push(json!({"type": "text", "text": told.to_string()}));
        Ok(answer)
    }

    fn check_map(&mut self, args: &Value) -> Answer {
        let (low, high) = self.seen(args)?;
        if (high - low).max_element() > 2600.0 { return Err("At most 2600 x 2600 m for one check".into()); }
        let (first, last) = (area_ops::key(low), area_ops::key(high));

        // The ground of each tile on its own: shared points have to agree.
        let mut ground = Heights::new();
        let mut gaps: Vec<(Key, f32)> = Vec::new();
        let middle = (low + high) / 2.0;
        let start = if self.ground(middle).is_some() { middle } else {
            let steps = 32;
            (0..=steps * steps).map(|n| low + (high - low) * Vec2::new((n % steps) as f32, (n / steps) as f32) / steps as f32)
                .find(|&at| self.ground(at).is_some()).ok_or("No ground is loaded there, use set_camera first")?
        };
        self.workable(start)?;
        self.streaming.for_tiles((low, high), self.edit, self.paint, &mut |edit, _| {
            let mut own = Heights::new();
            edit.read_points((first, last), &mut own);
            for (key, height) in own {
                match ground.insert(key, height) {
                    Some(other) if (other - height).abs() > 0.05 => gaps.push((key, (other - height).abs())),
                    _ => {}
                }
            }
            (false, false)
        });
        let mut holes: HashMap<Key, u32> = HashMap::new();
        let mut not_loaded = 0u32;
        for z in first.1..=last.1 { for x in first.0..=last.0 {
            let at = area_ops::world((x, z));
            if ground.contains_key(&(x, z)) {
                // Cut out by a mark; the height stays.
                if self.state.data.sample(self.streaming, self.loaded, self.edit, at).is_some_and(|s| s.0) {
                    *holes.entry((x.div_euclid(16), z.div_euclid(16))).or_default() += 1;
                }
                continue;
            }
            let there = if self.zone() { self.streaming.loaded_tiles.contains_key(&ZoneTileCoords::from_world_pos(at.x, at.y)) }
                else { (at - self.edit.origin).abs().max_element() <= 256.0 };
            if there { *holes.entry((x.div_euclid(16), z.div_euclid(16))).or_default() += 1; } else { not_loaded += 1; }
        } }

        // Objects. Those hung to others are carried by them.
        let props: Vec<(usize, String, Vec3, Quat, f32)> = (if self.zone() { &self.streaming.zone_props } else { &self.loaded.props }).iter()
            .filter(|p| p.parent_id() == 0 && !self.props.edit.is_removed(p.index))
            .filter(|p| p.position_xyz[0] >= low.x && p.position_xyz[0] < high.x && p.position_xyz[2] >= low.y && p.position_xyz[2] < high.y)
            .filter_map(|p| Some((p.index, p.model_path.clone()?, Vec3::from(p.position_xyz), Quat::from_array(p.rotation_xyzw), p.scale))).collect();
        let began = Instant::now();
        let mut boxes = Vec::new();
        let mut unread = 0;
        let mut findings: Vec<(&'static str, f32, usize, &str, Vec3)> = Vec::new();
        for (id, model, at, turn, scale) in &props {
            if !self.state.mcp.known.bounds.contains_key(model) {
                // The window stands still meanwhile; the next check goes on from here.
                if began.elapsed() > Duration::from_secs(4) { unread += 1; continue; }
                let found = self.client.index.as_deref().and_then(|i| crate::props::model_bounds(i, model).ok())
                    .map(|(a, b)| (Vec3::from(a), Vec3::from(b))).filter(|(a, b)| a.cmple(*b).all());
                self.state.mcp.known.bounds.insert(model.clone(), found);
            }
            match self.state.mcp.known.bounds[model] {
                Some(size) => boxes.push((*id, model.as_str(), *at, world_box(size, *at, *turn, *scale))),
                None => findings.push(("unreadable_model", 0.0, *id, model, *at)),
            }
        }
        let plain: Vec<_> = boxes.iter().map(|b| (b.0, b.3)).collect();
        for (id, model, at, around) in &boxes {
            let Some((what, metres)) = stands(*around, &|p| self.ground(p)) else { continue };
            if what == "buried" || !carried(*id, *around, &plain) { findings.push((what, metres, *id, model, *at)); }
        }
        let mut places: HashMap<(&str, IVec3), Vec<usize>> = HashMap::new();
        for (id, model, at, _, _) in &props { places.entry((model, (*at * 10.0).round().as_ivec3())).or_default().push(*id); }
        for ((model, _), ids) in &places {
            // One over a border is kept in both tiles, with one id.
            let list = if self.zone() { &self.streaming.zone_props } else { &self.loaded.props };
            let mut own: Vec<u32> = list.iter().filter(|p| ids.contains(&p.index)).map(|p| p.id()).collect();
            let all = own.len();
            own.sort_unstable();
            own.dedup();
            if all > 1 && (own.len() > 1 || own == [0]) {
                let at = props.iter().find(|p| p.0 == ids[1]).map_or(Vec3::ZERO, |p| p.2);
                findings.push(("twice_in_one_place", 0.0, ids[1], model, at));
            }
        }
        findings.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut counts: std::collections::BTreeMap<&str, u32> = Default::default();
        for f in &findings { *counts.entry(f.0).or_default() += 1; }
        let mut peaks = spikes(&ground);
        for list in [&mut gaps, &mut peaks] { list.sort_by(|a, b| b.1.total_cmp(&a.1)); }
        let named = |list: &[(Key, f32)]| list.iter().take(12).map(|&(k, m)| { let at = area_ops::world(k);
            json!({"x": at.x, "z": at.y, "metres": round(m)}) }).collect::<Vec<_>>();
        let mut holes: Vec<_> = holes.into_iter().collect();
        holes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut told = json!({"area": [low.x, low.y, high.x, high.y], "objects_checked": boxes.len(), "object_findings": counts,
            "objects": findings.iter().take(60).map(|(what, metres, id, model, at)| json!({"what": what, "metres": round(*metres), "id": id,
                "model": model, "position": at.to_array().map(round)})).collect::<Vec<_>>(),
            "gaps_between_tiles": gaps.len(), "gaps": named(&gaps), "spikes_found": peaks.len(), "spikes": named(&peaks),
            "cells_with_holes": holes.len(), "holes": holes.iter().take(20).map(|&((x, z), points)|
                json!({"min_x": x * 32, "min_z": z * 32, "square_metres": points * 4})).collect::<Vec<_>>()});
        let air: Vec<_> = super::water::hanging(&self.waters(), &|at| self.ground(at)).into_iter()
            .filter(|(at, _)| at.cmpge(low).all() && at.cmple(high).all()).collect();
        told["edges_of_water_in_the_air"] = json!(air.len());
        told["water_in_the_air"] = json!(air.iter().take(12).map(|(at, m)| json!({"x": at.x, "z": at.y, "metres": round(*m)})).collect::<Vec<_>>());
        // The eye needs a closer look than is quick for a whole map.
        if (high - low).max_element() <= 1100.0 {
            let places: Vec<Vec2> = props.iter().map(|p| Vec2::new(p.2.x, p.2.z)).collect();
            told["look"] = self.judge(low, high, &places);
        }
        if unread > 0 { told["note"] = json!(format!("{unread} objects are not checked yet, call check_map again to go on")); }
        if not_loaded > 0 { told["not_loaded_square_metres"] = json!(u64::from(not_loaded) * 4); }
        Ok(text(told)?)
    }

    fn check_path(&mut self, args: &Value) -> Answer {
        let line = Line::read(args)?;
        if line.0.len() < 2 { return Err("points needs at least two places".into()); }
        let most = within(args, "max_slope", 35.0, 1.0, 89.0)?;
        let waters: Vec<(Vec2, Vec2, WaterBody)> = self.waters().into_iter().map(|w| {
            let (low, high) = w.vertices.iter().map(|v| Vec2::new(v.position[0], v.position[2]))
                .fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
            (low, high, w)
        }).collect();
        let mut way: Vec<(f32, Vec2, Option<f32>)> = Vec::new();
        let mut along = 0.0;
        for pair in line.0.windows(2) {
            let (a, b) = (pair[0].0, pair[1].0);
            let steps = (a.distance(b) / 2.0).ceil().max(1.0) as usize;
            if way.len() + steps > 20_000 { return Err("The way is too long, at most 40 km".into()); }
            for n in if way.is_empty() { 0 } else { 1 }..=steps {
                let at = a.lerp(b, n as f32 / steps as f32);
                way.push((along + a.distance(b) * n as f32 / steps as f32, at, self.ground(at)));
            }
            along += a.distance(b);
        }
        let spot = |at: Vec2| json!([round(at.x), round(at.y)]);
        let (mut steep, mut wet) = (Vec::<(f32, f32, Vec2, Vec2, f32)>::new(), Vec::<(f32, f32, Vec2, Vec2, f32)>::new());
        // Mistakes next to each other are one stretch.
        let stretch = |list: &mut Vec<(f32, f32, Vec2, Vec2, f32)>, a: &(f32, Vec2, Option<f32>), b: &(f32, Vec2, Option<f32>), value: f32| match list.last_mut() {
            Some(last) if a.0 - last.1 < 4.1 => { (last.1, last.3, last.4) = (b.0, b.1, last.4.max(value)); }
            _ => list.push((a.0, b.0, a.1, b.1, value)),
        };
        let mut steepest = 0.0f32;
        for pair in way.windows(2) {
            let (Some(from), Some(to)) = (pair[0].2, pair[1].2) else { continue };
            let slope = ((to - from).abs() / (pair[1].0 - pair[0].0).max(0.01)).atan().to_degrees();
            steepest = steepest.max(slope);
            if slope > most { stretch(&mut steep, &pair[0], &pair[1], slope); }
            let at = pair[1].1;
            let over = waters.iter().filter(|(low, high, _)| low.cmple(at).all() && high.cmpge(at).all())
                .filter_map(|(.., body)| water_over(std::slice::from_ref(body), at - 0.25, 0.5, 1, 1)[0]).reduce(f32::max);
            if let Some(depth) = over.map(|w| w - to).filter(|&d| d > 0.2) {
                stretch(&mut wet, &pair[0], &pair[1], depth);
            }
        }
        let show = |list: &[(f32, f32, Vec2, Vec2, f32)], name: &str| list.iter().take(30).map(|s|
            json!({"from": spot(s.2), "to": spot(s.3), "metres": round(s.1 - s.0), name: round(s.4)})).collect::<Vec<_>>();
        let gone = way.iter().filter(|w| w.2.is_none()).count();
        let every = (way.len() / 24).max(1);
        text(json!({"length": round(along), "steepest_degrees": round(steepest), "too_steep": show(&steep, "degrees"),
            "through_water": show(&wet, "deepest"), "without_ground_points": gone,
            "profile": way.iter().step_by(every).map(|w| json!([round(w.0), w.2.map(round)])).collect::<Vec<_>>()}))
    }

    pub(super) fn look_call(&mut self, name: &str, args: &Value) -> Answer {
        match name {
            "map_view" => self.map_view(args),
            "check_map" => self.check_map(args),
            _ => self.check_path(args),
        }
    }

    /// The pictures of models, once all of them are drawn.
    pub(super) fn model_pictures(&mut self, models: &[String], late: bool) -> Option<Answer> {
        let missing = models.iter().filter(|m| self.thumbs.picture(m).is_none()).count();
        if missing > 0 && !late { return None; }
        if missing == models.len() { return Some(Err("The pictures were not drawn. Is the window minimised?".into())); }
        const SIDE: u32 = crate::thumbnails::SIZE;
        let count = models.len() as u32;
        let mut sheet = RgbImage::new(count.min(COLUMNS) * (SIDE + 4) - 4, count.div_ceil(COLUMNS) * (SIDE + 4) - 4);
        let index = self.client.index.as_deref();
        let mut told = Vec::new();
        for (n, model) in models.iter().enumerate() {
            let size = index.and_then(|i| crate::props::model_bounds(i, model).ok());
            let picture = self.thumbs.picture(model).flatten();
            told.push(json!({"model": model, "picture": picture.is_some(),
                "size": size.map(|(a, b)| [b[0] - a[0], b[1] - a[1], b[2] - a[2]].map(round)), "lowest": size.map(|s| round(s.0[1]))}));
            let Some(picture) = picture else { continue };
            let (left, top) = (n as u32 % COLUMNS * (SIDE + 4), n as u32 / COLUMNS * (SIDE + 4));
            for (i, pixel) in picture.chunks_exact(4).take((SIDE * SIDE) as usize).enumerate() {
                sheet.put_pixel(left + i as u32 % SIDE, top + i as u32 / SIDE, Rgb([pixel[0], pixel[1], pixel[2]]));
            }
            write_number(&mut sheet, left as i32 + 5, top as i32 + 5, n as i32 + 1);
        }
        Some(png(&sheet).map(|mut answer| {
            answer.push(json!({"type": "text", "text": json!({"models": told}).to_string()}));
            answer
        }))
    }
}

fn strongest(texel: &[(u32, f32); 4]) -> Option<u32> {
    texel.iter().filter(|t| t.0 != 0 && t.1 > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|t| t.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_float_are_buried_or_stand() {
        let slope = |at: Vec2| (at.x < 100.0).then_some(at.x * 0.5);
        let cube = |y: f32, x: f32| world_box((Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0)), Vec3::new(x, y, 0.0), Quat::IDENTITY, 2.0);
        assert_eq!(stands(cube(0.0, 0.0), &slope), None);
        assert_eq!(stands(cube(5.0, 0.0), &slope).unwrap().0, "floating");
        assert_eq!(stands(cube(-9.0, 0.0), &slope).unwrap().0, "buried");
        assert_eq!(stands(cube(0.0, 500.0), &slope).unwrap().0, "off_the_ground");
        // Turned on its side the box is as high as it was wide.
        let (low, high) = world_box((Vec3::ZERO, Vec3::new(1.0, 10.0, 1.0)), Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), 1.0);
        assert!((high.y - low.y - 1.0).abs() < 1e-4 && (high.x - low.x - 10.0).abs() < 1e-4);
    }

    #[test]
    fn a_spike_is_found_and_a_cliff_is_not() {
        let mut ground: Heights = (0..20).flat_map(|z| (0..20).map(move |x| ((x, z), if x < 10 { 0.0 } else { 40.0 }))).collect();
        assert!(spikes(&ground).is_empty());
        ground.insert((5, 5), 7.0);
        assert_eq!(spikes(&ground), [((5, 5), 7.0)]);
    }

    #[test]
    fn water_covers_its_triangles_only() {
        let vertex = |x: f32, z: f32| wildstar_formats::area::WaterVertex { position: [x, 3.0, z], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], raw: [0; 72] };
        let body = WaterBody { header: [0; 80], min: [0.0; 3], max: [8.0, 3.0, 8.0], indices: vec![0, 1, 2],
            vertices: vec![vertex(0.0, 0.0), vertex(8.0, 0.0), vertex(0.0, 8.0)] };
        let found = water_over(&[body], Vec2::ZERO, 1.0, 10, 10);
        assert!((found[11].unwrap() - 3.0).abs() < 1e-4 && found[99].is_none() && found[77].is_none());
    }

    #[test]
    fn numbers_colours_and_lines_fit() {
        let mut image = RgbImage::new(40, 12);
        write_number(&mut image, 0, 0, -17);
        write_number(&mut image, 36, 8, 88); // over the edge
        assert!(image.pixels().any(|p| p.0[0] > 0));
        assert_eq!((line_step(6.0), line_step(100.0), line_step(9000.0)), (0.5, 10.0, 200.0));
        assert_eq!(height_color(0.0).x, 52.0);
        assert_eq!(slope_color(90.0).x, 110.0);
        assert_ne!(plain_color(0), plain_color(1));
        for tool in list() { let name = tool["name"].as_str().unwrap(); assert!(is_mine(name) || name == "show_models"); }
    }
}
