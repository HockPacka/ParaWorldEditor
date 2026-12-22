//! Pieces of ground for AI clients: copied with heights, textures, colour and
//! objects, kept by name while other maps are opened, and placed anywhere.
use std::collections::{BTreeMap, HashSet};

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{World, holds, needed, number, place, query, text, tool, within};
use crate::area_ops::{self, Key, Placement};
use crate::area_tool::{self, Copied, PasteParts};
use crate::combine::Combine;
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
        tool("copy_ground", "Copy a piece of ground with its heights, textures, colour and objects, to reuse it here or in another map. \
            Kept under a name until the editor closes.", json!({"name": s("Name for paste_ground"),
            "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "[min_x, min_z, max_x, max_z]"},
            "outline": {"type": "array", "minItems": 3, "maxItems": 500, "description": "Instead of area: corners [x, z] of a closed line, \
                for example along the foot of a mountain", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}},
            "feather": n("Metres over which the copy fades out at its edge, 0 to 200, default 40")}), &["name"], true, false),
        tool("list_copies", "Pieces of ground copied so far.", json!({"query": s("Words of the name")}), &[], true, false),
        tool("paste_ground", "Place a copy, one undo step. The height of its edge follows the ground it lands on.", json!({
            "name": s("Name given to copy_ground"), "x": n("Place of its middle"), "z": n("Place of its middle"),
            "angle": n("Turn in degrees, default 0"), "mirror": b("Mirror it"), "stretch": n("Times its own heights, 0.1 to 4, default 1"),
            "lift": n("Metres added to its height"), "join": {"type": "string", "enum": JOINS.map(|j| j.0), "description":
                "How it meets the ground: replace it, only raise, only carve, the same with a soft join, or add on top; default replace"},
            "softness": n("Metres of the soft joins, 0 to 60, default 12"),
            "keep_height": b("Keep the height it was copied from"),
            "heights": b("Default true"), "textures": b("Default true"), "colors": b("Default true"),
            "objects": b("Bring its objects, default true"), "holes": b("Bring its holes in the ground, default as objects"), "clear_objects": b("Remove the objects that stand there now, default false")}),
            &["name", "x", "z"], false, false),
        tool("set_clutter", "Allow or forbid the small plants and stones that textures grow on their own (clutter), one undo step.", json!({
            "area": {"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": "[min_x, min_z, max_x, max_z], at most 800 x 800 m"},
            "allowed": b("false keeps the ground bare")}), &["area", "allowed"], false, false),
    ]
}

fn chosen(args: &Value) -> Result<HashSet<Key>, String> {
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
    if size.x * size.y > 4.0 * MOST as f32 { return Err("Too much ground for one copy, at most 1200 x 1200 m".into()); }
    let points: HashSet<Key> = if given("area") { area_ops::rectangle(low, high) } else { area_ops::lasso(&line) }.into_iter().collect();
    match points.len() {
        0..9 => Err("That encloses no ground".into()),
        n if n > MOST => Err("Too much ground for one copy, at most 1200 x 1200 m".into()),
        _ => Ok(points),
    }
}

fn describe(name: &str, copied: &Copied) -> Value {
    let (low, high) = area_ops::bounds(copied.clip.points.keys()).unwrap_or_default();
    let size = area_ops::world(high) - area_ops::world(low);
    let (min, max) = copied.clip.points.values().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    json!({"name": name, "size_x": size.x, "size_z": size.y, "lowest_over_edge": min, "highest_over_edge": max,
        "copied_from": copied.clip.centre.to_array(), "edge_height": copied.clip.level, "objects": copied.objects.len()})
}

impl World<'_, '_, '_, '_, '_> {
    pub(super) fn ground_call(&mut self, name: &str, args: &Value) -> Result<(Answer, Option<&'static str>), String> {
        let title = args["name"].as_str().unwrap_or_default().trim().to_owned();
        match name {
            "list_copies" => Ok((text(json!({"copies": self.state.mcp.copies.iter().filter(|c| holds(c.0, query(args)))
                .map(|(name, copied)| describe(name, copied)).collect::<Vec<_>>()})), None)),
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
                let flag = |name: &str, default: bool| args[name].as_bool().unwrap_or(default);
                let join = args["join"].as_str().unwrap_or("replace");
                let join = JOINS.iter().find(|j| j.0 == join).ok_or("join has to be replace, raise, carve, soft_raise, soft_carve or add")?.1;
                let placement = Placement { angle: number(args, "angle")?.unwrap_or(0.0), mirror_x: flag("mirror", false), mirror_z: false,
                    lift: number(args, "lift")?.unwrap_or(0.0), join, softness: within(args, "softness", 12.0, 0.0, 60.0)?,
                    absolute: flag("keep_height", false), stretch: within(args, "stretch", 1.0, 0.1, 4.0)? };
                let parts = PasteParts { height: flag("heights", true), textures: flag("textures", true), colors: flag("colors", true),
                    objects: flag("objects", true),
                    // Holes lead into caves that are objects.
                    holes: flag("holes", flag("objects", true)), delete_existing: flag("clear_objects", false), ..Default::default() };
                needed(args, "x")?;
                self.workable(at)?;
                if let Some(reason) = self.edit.blocked() { return Err(reason.into()); }
                let copied = self.state.mcp.copies.remove(&title).ok_or_else(|| format!("There is no copy {title}, see list_copies"))?;
                let (copied, told) = area_tool::lay(copied, at, placement, parts, self.state, self.edit, self.paint, self.streaming,
                    self.loaded, self.props);
                if let Some(copied) = copied { self.state.mcp.copies.insert(title, copied); }
                Ok((text(told?), Some("AI: ground placed")))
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
pub fn is_mine(name: &str) -> bool { matches!(name, "copy_ground" | "list_copies" | "paste_ground" | "set_clutter") }

#[cfg(test)]
mod tests {
    use super::*;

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
