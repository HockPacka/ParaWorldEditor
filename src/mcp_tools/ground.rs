//! Pieces of ground for AI clients: copied with heights, textures, colour and
//! objects, kept by name while other maps are opened, and placed anywhere.
use std::collections::{BTreeMap, HashSet};

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{World, holds, needed, number, place, query, text, tool, within};
use crate::area_ops::{self, Key, Placement};
use crate::area_tool::{self, Copied, PasteParts};
use crate::chunk_file;
use crate::combine::Combine;
use crate::slice_view::Look;
use wildstar_formats::area::data_write::NO_CLUTTER;
use crate::mcp::Answer;

/// Height points one copy may hold, about 1200 x 1200 m.
const MOST: usize = 360_000;
const JOINS: [(&str, Combine); 6] = [("replace", Combine::Replace), ("raise", Combine::Raise), ("carve", Combine::Carve),
    ("soft_raise", Combine::MergeUp), ("soft_carve", Combine::MergeDown), ("add", Combine::Add)];

pub type Copies = BTreeMap<String, Copied>;

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    vec![
        tool("copy_ground", "Copy a piece of ground with its heights, textures, colour, objects, water, regions and sky, to reuse it here or in another map. \
            Kept under a name until the editor closes.", json!({"name": s("Name for paste_ground"),
            "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "[min_x, min_z, max_x, max_z]"},
            "outline": {"type": "array", "minItems": 3, "maxItems": 500, "description": "Instead of area: corners [x, z] of a closed line, \
                for example along the foot of a mountain", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}},
            "feather": n("Metres over which the copy fades out at its edge, 0 to 200, default 40")}), &["name"], true, false),
        tool("keep_copy", "Save a copy into the library of the editor for good, where the user finds it too. paste_ground takes it from there by name.", json!({
            "name": s("Name given to copy_ground"), "folder": s("Folder of the library, default none"),
            "replace": b("Replace a chunk of that name, default false")}), &["name"], false, false),
        tool("list_copies", "Pieces of ground copied so far, and those kept in the library: 200 at once, the own ones before the parts of the original maps.", json!({
            "query": s("Words of the name or folder"), "from": n("Leave out so many of the library, to see the next ones"),
            "original_parts": b("false leaves out the parts of the original maps, default true")}), &[], true, false),
        tool("show_copies", "Pictures of pieces of the library from above, north up, in the order of the names in the answer. Up to 4 are drawn large.", json!({
            "names": {"type": "array", "minItems": 1, "maxItems": 30, "items": {"type": "string"}, "description": "Name or folder/name"},
            "query": s("Or words of the name or folder; the first 30 are shown, the own ones before the parts of the original maps")}), &[], true, false),
        tool("move_copy", "Give a piece of the library another name or folder.", json!({"name": s("Name or folder/name"),
            "new_name": s("Default as before"), "folder": s("Default as before; empty for none")}), &["name"], false, false),
        tool("delete_copy", "Take a piece out of the library. Its file is kept in the folder chunks_removed beside the library.", json!({
            "name": s("Name or folder/name")}), &["name"], false, true),
        tool("paste_ground", "Place a copy, one undo step. The height of its edge follows the ground it lands on.", how(&[
            ("name", s("Name given to copy_ground, or name or folder/name from the library")), ("x", n("Place of its middle")), ("z", n("Place of its middle"))]),
            &["name", "x", "z"], false, false),
        tool("stack_ground", "Build new ground out of several copies, one undo step: they are laid one after the other, each turned, resized, stretched, tilted \
            and joined in its own way, over or into those before. With join soft_raise mountains grow together, raise stacks them, add puts one on the back of \
            another, carve cuts one out, strength below 1 mixes two. Angle and size of the whole turn and resize the arrangement, so it can be used again elsewhere. \
            Keep the result with copy_ground and keep_copy.", json!({
            "x": n("Middle of the arrangement"), "z": n("Middle of the arrangement"), "angle": n("Turn of the whole in degrees, default 0"),
            "size": n("Times the size of the whole, 0.25 to 4, default 1"),
            "pieces": {"type": "array", "minItems": 1, "maxItems": PIECES, "description": "From the lowest to the topmost", "items": {"type": "object",
                "required": ["name"], "properties": how(&[("name", s("Name of a copy, or name or folder/name from the library")),
                    ("x", n("Metres from the middle of the arrangement, default 0")), ("z", n("Metres from the middle of the arrangement, default 0"))])}}}),
            &["x", "z", "pieces"], false, false),
        tool("set_clutter", "Allow or forbid the small plants and stones that textures grow on their own (clutter), one undo step.", json!({
            "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "[min_x, min_z, max_x, max_z], at most 800 x 800 m"},
            "allowed": b("false keeps the ground bare")}), &["area", "allowed"], false, false),
    ]
}

/// Most copies in one arrangement.
const PIECES: usize = 24;

/// The ways to place a copy, for the tools that do.
fn how(first: &[(&str, Value)]) -> Value {
    let n = |about: &str| json!({"type": "number", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    let mut all = json!({
        "angle": n("Turn in degrees, default 0"), "mirror": b("Mirror it"), "stretch": n("Times its own heights, 0.1 to 4, default 1"),
        "size": n("Times its size with its objects, 0.25 to 4, default 1"), "length_x": n("Also times its length along its own x, 0.25 to 4, default 1; objects keep their form"),
        "length_z": n("The same along its own z"), "tilt": n("Degrees it leans, 0 to 45, default 0"), "tilt_towards": n("Direction in which it rises: 0 is +x, 90 is +z"),
        "strength": n("How much of it comes through, 0.05 to 1, default 1; below 1 it mixes with the ground there"),
        "seam": n("Metres over which its edge also blends in, 0 to 200, default 0"),
        "ragged": n("Breaks up the blended edge of its textures and colours, 0 to 1, default 0; needs a feather or seam"),
        "lift": n("Metres added to its height"), "join": {"type": "string", "enum": JOINS.map(|j| j.0), "description":
            "How it meets the ground: replace it, only raise, only carve, the same with a soft join, or add on top; default replace"},
        "softness": n("Metres of the soft joins, 0 to 60, default 12"),
        "look_everywhere": b("raise and carve: bring textures, colours and objects also where the old ground stays, default false"),
        "keep_height": b("Keep the height it was copied from"),
        "heights": b("Default true"), "textures": b("Default true"), "colors": b("Default true"),
        "objects": b("Bring its objects, default true"), "holes": b("Bring its holes in the ground, default as objects"),
        "water": b("Bring its water, default true unless it is tilted; a copy without water leaves what is there"),
        "regions": b("Bring its regions (names, music), default false"), "sky": b("Bring its sky, kept every 32 m, default false"),
        "clear_objects": b("Remove the objects that stand there now, default false")});
    for (name, about) in first { all[*name] = about.clone(); }
    all
}

fn placed(args: &Value) -> Result<(Placement, PasteParts), String> {
    let flag = |name: &str, default: bool| args[name].as_bool().unwrap_or(default);
    let join = args["join"].as_str().unwrap_or("replace");
    let join = JOINS.iter().find(|j| j.0 == join).ok_or("join has to be replace, raise, carve, soft_raise, soft_carve or add")?.1;
    let tilt = within(args, "tilt", 0.0, 0.0, 45.0)?;
    let placement = Placement { angle: number(args, "angle")?.unwrap_or(0.0), mirror_x: flag("mirror", false), mirror_z: false,
        lift: number(args, "lift")?.unwrap_or(0.0), join, softness: within(args, "softness", 12.0, 0.0, 60.0)?,
        absolute: flag("keep_height", false), stretch: within(args, "stretch", 1.0, 0.1, 4.0)?,
        size: within(args, "size", 1.0, 0.25, 4.0)?, seam: within(args, "seam", 0.0, 0.0, 200.0)?,
        shape: Vec2::new(within(args, "length_x", 1.0, 0.25, 4.0)?, within(args, "length_z", 1.0, 0.25, 4.0)?),
        strength: within(args, "strength", 1.0, 0.05, 1.0)?, ragged: within(args, "ragged", 0.0, 0.0, 1.0)?,
        tilt: Vec2::from_angle(number(args, "tilt_towards")?.unwrap_or(0.0).to_radians()) * tilt.to_radians().tan(),
        visible: !flag("look_everywhere", false) };
    let parts = PasteParts { height: flag("heights", true), textures: flag("textures", true), colors: flag("colors", true),
        objects: flag("objects", true),
        water: flag("water", tilt == 0.0), zones: flag("regions", false), sky: flag("sky", false),
        // Holes lead into caves that are objects.
        holes: flag("holes", flag("objects", true)), delete_existing: flag("clear_objects", false), ..Default::default() };
    Ok((placement, parts))
}

/// Every piece of an arrangement with its place on the map.
fn arranged(args: &Value) -> Result<Vec<(String, Vec2, Placement, PasteParts)>, String> {
    let middle = place(args)?;
    let (turn, size) = (number(args, "angle")?.unwrap_or(0.0), within(args, "size", 1.0, 0.25, 4.0)?);
    let pieces = args["pieces"].as_array().filter(|p| (1..=PIECES).contains(&p.len())).ok_or_else(|| format!("pieces has to be a list of 1 to {PIECES}"))?;
    pieces.iter().enumerate().map(|(i, piece)| {
        let read = || {
            let name = piece["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("name is missing")?.to_owned();
            let (mut placement, parts) = placed(piece)?;
            let offset = Vec2::new(number(piece, "x")?.unwrap_or(0.0), number(piece, "z")?.unwrap_or(0.0)) * size;
            placement.angle += turn;
            placement.size = (placement.size * size).clamp(0.25, 4.0);
            placement.tilt = Vec2::from_angle(turn.to_radians()).rotate(placement.tilt);
            (placement.lift, placement.softness) = (placement.lift * size, placement.softness * size);
            Ok((name, middle + Vec2::from_angle(turn.to_radians()).rotate(offset), placement, parts))
        };
        read().map_err(|e: String| format!("Piece {}: {e}", i + 1))
    }).collect()
}

pub(super) fn chosen(args: &Value) -> Result<HashSet<Key>, String> {
    let given = |name: &str| args.get(name).is_some_and(|v| !v.is_null());
    if given("area") == given("outline") { return Err("Give either area or outline".into()); }
    let number = |v: &Value| v.as_f64().map(|v| v as f32).filter(|v| v.abs() < 1e6);
    let line: Vec<Vec2> = if given("area") {
        let sides: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(number).collect();
        let [a, b, c, d] = sides[..] else { return Err("area has to be [min_x, min_z, max_x, max_z]".into()) };
        vec![Vec2::new(a, b), Vec2::new(c, d)]
    } else {
        args["outline"].as_array().into_iter().flatten().take(500)
            .map(|p| Some(Vec2::new(number(p.get(0)?)?, number(p.get(1)?)?))).collect::<Option<_>>()
            .ok_or("outline has to be a list of [x, z]")?
    };
    let (low, high) = line.iter().fold((line[0], line[0]), |(a, b), &p| (a.min(p), b.max(p)));
    let size = (high - low) / 2.0;
    if size.x * size.y > 4.0 * MOST as f32 { return Err("Too much ground for one call, at most 1200 x 1200 m".into()); }
    let points: HashSet<Key> = if given("area") { area_ops::rectangle(low, high) } else { area_ops::lasso(&line) }.into_iter().collect();
    match points.len() {
        0..9 => Err("That encloses no ground".into()),
        n if n > MOST => Err("Too much ground for one call, at most 1200 x 1200 m".into()),
        _ => Ok(points),
    }
}

pub(super) fn describe(name: &str, copied: &Copied) -> Value {
    let (low, high) = area_ops::bounds(copied.clip.points.keys()).unwrap_or_default();
    let size = area_ops::world(high) - area_ops::world(low);
    let (min, max) = copied.clip.points.values().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    json!({"name": name, "size_x": size.x, "size_z": size.y, "lowest_over_edge": min, "highest_over_edge": max,
        "copied_from": copied.clip.centre.to_array(), "edge_height": copied.clip.level, "objects": copied.objects.len(),
        "water": !copied.water.is_empty(), "regions": copied.zones.values().flatten().filter(|id| **id != 0).collect::<std::collections::BTreeSet<_>>(),
        "skies": copied.sky.values().flatten().flat_map(|c| c.0).filter(|id| *id != 0).collect::<std::collections::BTreeSet<_>>()})
}

/// Pieces of the library with these words, the user's own ones first.
fn own_first(words: &str) -> Vec<chunk_file::Entry> {
    let mut found: Vec<_> = chunk_file::library().into_iter().filter(|e| e.matches(words)).collect();
    found.sort_by_key(|e| !chunk_file::is_own(&e.path));
    found
}

impl World<'_, '_, '_, '_, '_> {
    /// Have a piece of the library at hand; the copies of this session are there already.
    fn fetch(&self, pieces: &mut Copies, name: &str) -> Result<(), String> {
        if self.state.mcp.copies.contains_key(name) || pieces.contains_key(name) { return Ok(()); }
        let file = chunk_file::find(name).ok_or_else(|| format!("There is no copy {name}, see list_copies"))?;
        pieces.insert(name.to_owned(), chunk_file::load(&file)?);
        Ok(())
    }

    fn lay_piece(&mut self, pieces: &mut Copies, name: &str, at: Vec2, placement: Placement, parts: PasteParts) -> Result<String, String> {
        if let Some(reason) = self.edit.blocked() { return Err(reason.into()); }
        self.fetch(pieces, name)?;
        let mine = self.state.mcp.copies.remove(name);
        let own = mine.is_some();
        let copied = mine.or_else(|| pieces.remove(name)).ok_or("It is gone")?;
        let (copied, told) = area_tool::lay(copied, at, placement, parts, self.state, self.edit, self.paint, self.streaming, self.loaded, self.props);
        if let Some(copied) = copied { if own { &mut self.state.mcp.copies } else { pieces }.insert(name.to_owned(), copied); }
        told
    }

    fn show_copies(&mut self, args: &Value) -> Answer {
        let chosen: Vec<chunk_file::Entry> = if let Some(names) = args["names"].as_array() {
            let mut all: Vec<_> = chunk_file::library().into_iter().map(Some).collect();
            names.iter().map(|name| {
                let name = name.as_str().ok_or("names has to be a list of names")?;
                let path = chunk_file::find(name).ok_or_else(|| format!("There is no piece {name} in the library, see list_copies"))?;
                all.iter_mut().find(|e| e.as_ref().is_some_and(|e| e.path == path)).and_then(Option::take).ok_or_else(|| format!("{name} cannot be shown, or is asked for twice"))
            }).collect::<Result<_, String>>()?
        } else { own_first(query(args)) };
        if chosen.is_empty() { return Err("No piece of the library has such a name".into()); }
        let shown = &chosen[..chosen.len().min(30)];
        // A few are drawn anew and large, many from the small pictures in their files.
        let (side, row) = if shown.len() <= 4 { (420, 2) } else { (192, 6) };
        if side > 192 { self.paint.ensure_library(self.client); }
        let across = shown.len().min(row) as u32;
        let mut sheet = image::RgbImage::from_pixel(across * (side + 6) - 6, (shown.len().div_ceil(row)) as u32 * (side + 6) - 6, image::Rgb([24, 24, 28]));
        for (n, entry) in shown.iter().enumerate() {
            let large: Option<Vec<u8>> = if side > 192 { chunk_file::load(&entry.path).ok().map(|c| {
                let look = Look::new(&c, &self.paint.library, self.client.index.as_deref());
                chunk_file::picture(&c, look.as_ref(), side as usize)
            }) } else { None };
            let (pixels, wide) = large.as_ref().map_or((&entry.picture, entry.side as u32), |p| (p, side));
            let (left, top) = ((n % row) as u32 * (side + 6), (n / row) as u32 * (side + 6));
            for y in 0..side { for x in 0..side {
                let at = ((y * wide / side * wide + x * wide / side) * 4) as usize;
                let Some(&[r, g, b, a]) = pixels.get(at..at + 4) else { continue };
                if a > 0 { sheet.put_pixel(left + x, top + y, image::Rgb([r, g, b])); }
            } }
        }
        let mut answer = super::png(&sheet)?;
        answer.push(json!({"type": "text", "text": json!({"in_a_row": row, "found": chosen.len(), "shown": shown.iter()
            .map(|e| json!({"name": e.name, "folder": e.folder, "about": e.info})).collect::<Vec<_>>()}).to_string()}));
        Ok(answer)
    }

    pub(super) fn ground_call(&mut self, name: &str, args: &Value) -> Result<(Answer, Option<&'static str>), String> {
        let title = args["name"].as_str().unwrap_or_default().trim().to_owned();
        match name {
            "list_copies" => {
                let from = within(args, "from", 0.0, 0.0, 1e5)? as usize;
                let parts = args["original_parts"].as_bool().unwrap_or(true);
                let found: Vec<_> = own_first(query(args)).into_iter().filter(|e| parts || chunk_file::is_own(&e.path)).collect();
                Ok((text(json!({"copies": self.state.mcp.copies.iter().filter(|c| holds(c.0, query(args)))
                .map(|(name, copied)| describe(name, copied)).collect::<Vec<_>>(),
                "found_in_library": found.len(), "from": from, "library": found.iter().skip(from).take(200)
                    .map(|e| json!({"name": e.name, "folder": e.folder, "about": e.info, "favourite": e.favourite})).collect::<Vec<_>>()})), None))
            }
            "show_copies" => Ok((self.show_copies(args), None)),
            "move_copy" => {
                let path = chunk_file::find(&title).ok_or_else(|| format!("There is no piece {title} in the library, see list_copies"))?;
                let told = chunk_file::rename(&path, args["new_name"].as_str().filter(|n| !n.trim().is_empty()), args["folder"].as_str())?;
                self.state.area.forget_library();
                Ok((text(json!({"now": told})), None))
            }
            "delete_copy" => {
                let path = chunk_file::find(&title).ok_or_else(|| format!("There is no piece {title} in the library, see list_copies"))?;
                let kept = chunk_file::take_out(&path)?;
                self.state.area.forget_library();
                Ok((text(json!({"taken_out": title, "kept_in": kept})), None))
            }
            "keep_copy" => {
                let copied = self.state.mcp.copies.get(&title).ok_or_else(|| format!("There is no copy {title}, see list_copies"))?;
                let folder = args["folder"].as_str().unwrap_or_default();
                let full = if folder.trim().is_empty() { title.clone() } else { format!("{}/{title}", folder.trim()) };
                if !args["replace"].as_bool().unwrap_or(false) && chunk_file::library().iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&title) && e.folder.eq_ignore_ascii_case(folder.trim())) {
                    return Err(format!("The library already has {full}; use another name or replace"));
                }
                self.paint.ensure_library(self.client);
                let look = Look::new(copied, &self.paint.library, self.client.index.as_deref());
                let name = chunk_file::keep(folder, &title, copied, look.as_ref())?;
                self.state.area.forget_library();
                Ok((text(json!({"kept": name})), None))
            }
            "copy_ground" => {
                if title.is_empty() { return Err("name is missing".into()); }
                let points = chosen(args)?;
                let feather = within(args, "feather", 40.0, 0.0, 200.0)?;
                let whole = points.len();
                let first = points.iter().copied().find(|&k| self.ground(area_ops::world(k)).is_some())
                    .ok_or("None of this ground is loaded, use set_camera first")?;
                self.workable(area_ops::world(first))?;
                let copied = area_tool::take(points, feather, self.state, self.edit, self.paint, self.streaming, self.loaded, self.props)
                    .ok_or("Nothing could be copied there")?;
                let mut told = describe(&title, &copied);
                let part = copied.clip.points.len() as f32 / whole as f32;
                if part < 0.999 { told["note"] = json!(format!("Only {:.0}% of it is loaded", part * 100.0)); }
                if self.state.mcp.copies.len() >= 24 && !self.state.mcp.copies.contains_key(&title) {
                    return Err("There are 24 copies already; reuse one of their names".into());
                }
                self.state.mcp.copies.insert(title, copied);
                Ok((text(told), None))
            }
            "paste_ground" => {
                let at = place(args)?;
                let (placement, parts) = placed(args)?;
                needed(args, "x")?;
                self.workable(at)?;
                let mut pieces = Copies::new();
                Ok((text(self.lay_piece(&mut pieces, &title, at, placement, parts)?), Some("AI: ground placed")))
            }
            "stack_ground" => {
                needed(args, "x")?;
                let all = arranged(args)?;
                // Nothing is touched before it is clear that all of it can be done.
                let mut pieces = Copies::new();
                for (i, (name, at, ..)) in all.iter().enumerate() {
                    self.workable(*at).and_then(|()| self.fetch(&mut pieces, name)).map_err(|e| format!("Piece {}: {e}", i + 1))?;
                }
                let mut told = Vec::new();
                for (name, at, placement, parts) in all {
                    let done = self.lay_piece(&mut pieces, &name, at, placement, parts);
                    let failed = done.is_err();
                    told.push(json!({"name": name, "at": at.to_array(), "done": !failed, "about": done.unwrap_or_else(|e| e)}));
                    if failed && told.len() == 1 { return Err(told[0]["about"].as_str().unwrap_or_default().to_owned()); }
                    if failed { break; }
                }
                Ok((text(json!({"pieces": told})), Some("AI: ground stacked")))
            }
            "set_clutter" => {
                let sides: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(|v| v.as_f64()).map(|v| v as f32).collect();
                let [x0, z0, x1, z1] = sides[..] else { return Err("area has to be [min_x, min_z, max_x, max_z]".into()) };
                let (low, high) = (Vec2::new(x0, z0), Vec2::new(x1, z1));
                let size = high - low;
                if !(size.min_element() >= 0.5 && size.max_element() <= 800.0) { return Err("Each side has to be 0.5 to 800 m".into()); }
                let allowed = args["allowed"].as_bool().ok_or("allowed has to be true or false")?;
                self.workable((low + high) / 2.0)?;
                let mut marks = Vec::new();
                for j in 0..(size.y * 2.0) as i32 {
                    for i in 0..(size.x * 2.0) as i32 {
                        let at = low + Vec2::new(i as f32 + 0.5, j as f32 + 0.5) / 2.0;
                        let Some((_, old)) = self.state.data.sample(self.streaming, self.loaded, self.edit, at) else { continue };
                        let new = if allowed { old & !NO_CLUTTER } else { old | NO_CLUTTER };
                        if new != old { marks.push((at, new)); }
                    }
                }
                if marks.is_empty() { return Err("Nothing to change there".into()); }
                self.state.data.lay(self.streaming, self.loaded, self.edit, &[], &marks);
                Ok((text(json!({"changed_square_metres": marks.len() / 4})), Some("AI: clutter")))
            }
            _ => Err(format!("There is no tool {name}")),
        }
    }
}

/// Whether a tool is one of these.
pub fn is_mine(name: &str) -> bool { matches!(name, "copy_ground" | "keep_copy" | "list_copies" | "show_copies" | "move_copy" | "delete_copy" | "paste_ground" | "stack_ground" | "set_clutter") }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrangement_turns_and_grows_as_a_whole() {
        let args = json!({"x": 100, "z": 50, "angle": 90, "size": 2, "pieces": [{"name": "a"},
            {"name": "b", "x": 10, "angle": 45, "size": 1.5, "length_x": 2, "tilt": 45, "join": "soft_raise", "strength": 0.5}]});
        let all = arranged(&args).unwrap();
        assert_eq!((all[0].1, all[0].2.angle, all[0].2.size, all[0].3.water), (Vec2::new(100.0, 50.0), 90.0, 2.0, true));
        let (name, at, p, parts) = &all[1];
        assert!(name == "b" && at.distance(Vec2::new(100.0, 70.0)) < 1e-3 && p.tilt.distance(Vec2::new(0.0, 1.0)) < 1e-3);
        assert_eq!((p.angle, p.size, p.shape, p.strength, p.join, parts.water), (135.0, 3.0, Vec2::new(2.0, 1.0), 0.5, Combine::MergeUp, false));
        for wrong in [json!({"x": 0, "z": 0, "pieces": []}), json!({"x": 0, "z": 0, "pieces": [{"x": 1}]}), json!({"x": 0, "z": 0, "pieces": [{"name": "a", "tilt": 80}]})] {
            assert!(arranged(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn ground_is_chosen_by_rectangle_or_outline() {
        assert_eq!(chosen(&json!({"area": [0, 0, 20, 10]})).unwrap().len(), 11 * 6);
        let triangle = chosen(&json!({"outline": [[0, 0], [100, 0], [0, 100]]})).unwrap();
        assert!(triangle.contains(&(10, 10)) && !triangle.contains(&(45, 45)));
        for wrong in [json!({}), json!({"area": [0, 0, 9000, 9000]}), json!({"area": [0, 0]}), json!({"outline": [[0, "a"], [1, 1], [2, 0]]}),
            json!({"area": [0, 0, 20, 10], "outline": [[0, 0], [100, 0], [0, 100]]})] {
            assert!(chosen(&wrong).is_err(), "{wrong}");
        }
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap())); }
    }
}
