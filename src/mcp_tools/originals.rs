//! Ground of maps that are not open, for AI clients: seen from above, copied, and its
//! style measured and laid on the open map.
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use serde_json::{Value, json};

use super::{Await, World, holds, png, query, text, tool, within};
use super::ground::{chosen, describe};
use crate::area_ops::{self, Key};
use crate::area_tool::{self, Copied};
use crate::mcp::Answer;
use crate::originals;
use crate::slice_view::Look;
use crate::style::{self, Laying, Likeness, Style};

type Step = Option<&'static str>;
/// Copies made on other threads, until the next call takes them.
pub type Arrived = Arc<Mutex<Vec<(String, Copied)>>>;

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let area = |about: &str| json!({"type": "array", "minItems": 4, "maxItems": 4, "items": {"type": "number"}, "description": about});
    let outline = json!({"type": "array", "minItems": 3, "maxItems": 500, "description": "Instead of area: corners [x, z] of a closed line",
        "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}});
    vec![
        tool("find_regions", "Where the named regions of all maps lie (Whitevale, Thayd...), to view or copy their ground without opening the map.",
            json!({"query": s("Words of the name or the map")}), &["query"], true, false),
        tool("view_original", "Picture of any map from above, north up, without opening it.", json!({"map": s("Name from list_zones or find_regions"),
            "area": area("[min_x, min_z, max_x, max_z], 32 to 12000 m to each side; default the whole map")}), &["map"], true, false),
        tool("copy_original", "Copy ground of any map from its files while the own map stays open; place it with paste_ground.", json!({
            "name": s("Name for paste_ground"), "map": s("Name from list_zones or find_regions"), "area": area("[min_x, min_z, max_x, max_z], at most 1200 x 1200 m"),
            "outline": outline, "feather": n("Metres over which the copy fades out at its edge, 0 to 200, default 40")}), &["name", "map"], true, false),
        tool("measure_style", "Learn from ground of any map which textures and ground colours it shows at which slope and height. Kept under a name for good, \
            the user finds it too. Choose ground of one kind without towns, 200 to 800 m wide.", json!({"name": s("Name for apply_style; replaces a style of that name"),
            "map": s("Name from list_zones or find_regions"), "area": area("[min_x, min_z, max_x, max_z], at most 1200 x 1200 m"), "outline": outline}), &["name", "map"], false, false),
        tool("list_styles", "Styles measured so far with their textures.", json!({"query": s("Words of the name")}), &[], true, false),
        tool("apply_style", "Paint ground of the open map like the original a style was measured on: textures and colour by slope and height, one undo step. \
            Shape the ground first.", json!({"style": s("Name given to measure_style"), "area": area("[min_x, min_z, max_x, max_z], at most 1200 x 1200 m"),
            "outline": outline, "feather": n("Metres over which the edge blends in, 0 to 200, default 12"), "textures": n("0 to 1, default 1"),
            "colors": n("0 to 1, default 1"), "variation": n("Any whole number: another arrangement of the patches")}), &["style"], false, false),
        tool("compare_style", "Picture of the original on the left and own ground on the right, with the share of each texture and the ground colour in numbers.", json!({
            "style": s("Name given to measure_style"), "area": area("Ground of the open map; without it the style is laid on the ground of the original itself, to see how well it was learnt")}),
            &["style"], true, false),
    ]
}

pub fn is_mine(name: &str) -> bool {
    matches!(name, "find_regions" | "view_original" | "copy_original" | "measure_style" | "list_styles" | "apply_style" | "compare_style")
}

fn styled(args: &Value) -> Result<Style, String> {
    let name = args["style"].as_str().unwrap_or_default().trim().to_lowercase();
    style::library().into_iter().find(|s| s.name.to_lowercase() == name).ok_or_else(|| format!("There is no style {name:?}, see list_styles"))
}

/// The answer to a comparison: picture and numbers.
fn compared(a: &Copied, b: &Copied, library: &[wildstar_formats::tbl::WorldLayer], index: Option<&wildstar_formats::assets::AssetIndex>) -> Answer {
    let looks = [a, b].map(|c| Look::new(c, library, index));
    let [Some(first), Some(second)] = &looks else { return Err("There is no textured ground to compare".into()) };
    let like = Likeness::new(a, b);
    let round = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
    let color = |c: &([u8; 3], f32)| json!({"mean": format!("#{:02x}{:02x}{:02x}", c.0[0], c.0[1], c.0[2]), "brightness_spread": round(c.1)});
    let mut answer = png(&style::pair((a, first), (b, second), 520))?;
    answer.push(json!({"type": "text", "text": json!({"left": "original", "right": "own", "same_textures_percent": round(like.same),
        "textures": like.textures.iter().filter(|t| t.1.max(t.2) >= 0.5).take(16).map(|t| json!({"id": t.0,
            "file": library.iter().find(|l| l.id == t.0).map(|l| l.color_map.as_str()), "original_percent": round(t.1), "own_percent": round(t.2)})).collect::<Vec<_>>(),
        "original_color": color(&like.colors[0]), "own_color": color(&like.colors[1])}).to_string()}));
    Ok(answer)
}

/// Answer from another thread.
fn work(job: impl FnOnce() -> Answer + Send + 'static) -> Await {
    let (send, result) = channel();
    std::thread::spawn(move || { let _ = send.send(job()); });
    Await::Work(Mutex::new(result))
}

impl World<'_, '_, '_, '_, '_> {
    /// The map as it is called in the files.
    fn map_named(&mut self, args: &Value) -> Result<String, String> {
        if self.streaming.available_maps.is_empty() { self.streaming.refresh_available_maps(self.client); }
        let name = args["map"].as_str().unwrap_or_default().trim();
        self.streaming.available_maps.iter().find(|m| m.eq_ignore_ascii_case(name)).cloned()
            .ok_or_else(|| format!("There is no map {name:?}, see list_zones"))
    }

    pub(super) fn original_call(&mut self, name: &str, args: &Value) -> Result<Result<(Answer, Step), Await>, String> {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let title = args["name"].as_str().unwrap_or_default().trim().to_owned();
        match name {
            "find_regions" => {
                let query = query(args).to_owned();
                if query.trim().is_empty() { return Err("query is missing".into()); }
                if self.streaming.available_maps.is_empty() { self.streaming.refresh_available_maps(self.client); }
                let maps = self.streaming.available_maps.clone();
                Ok(Err(work(move || {
                    let found: Vec<_> = originals::spots(&index)?.into_iter().filter(|s| maps.iter().any(|m| m.eq_ignore_ascii_case(&s.map)) && holds(&format!("{} {}", s.name, s.map), &query)).collect();
                    text(json!({"found": found.len(), "regions": found.iter().take(60).map(|s|
                        json!({"name": s.name, "map": s.map, "x": s.at.x.round(), "z": s.at.y.round(), "about_metres_wide": s.size.round()})).collect::<Vec<_>>()}))
                })))
            }
            "view_original" => {
                let map = originals::find(&self.map_named(args)?, self.client)?;
                let area = if args.get("area").is_none_or(Value::is_null) { None } else {
                    let sides: Vec<f32> = args["area"].as_array().into_iter().flatten().filter_map(Value::as_f64).map(|v| v as f32).collect();
                    match sides[..] {
                        [a, b, c, d] if (32.0..=12000.0).contains(&(c - a)) && (32.0..=12000.0).contains(&(d - b)) => Some((Vec2::new(a, b), Vec2::new(c, d))),
                        _ => return Err("area has to be [min_x, min_z, max_x, max_z], 32 to 12000 m to each side".into()),
                    }
                };
                Ok(Err(work(move || {
                    let (low, high) = area.unwrap_or_else(|| originals::whole(&map));
                    let (image, step) = originals::from_above(&map, low, high, &index)?;
                    let mut answer = png(&image)?;
                    answer.push(json!({"type": "text", "text": json!({"map": map.name, "area": [low.x, low.y, high.x, high.y], "metres_per_pixel": step}).to_string()}));
                    Ok(answer)
                })))
            }
            "copy_original" => {
                if title.is_empty() { return Err("name is missing".into()); }
                let points = chosen(args)?;
                let feather = within(args, "feather", 40.0, 0.0, 200.0)?;
                let map = originals::find(&self.map_named(args)?, self.client)?;
                if self.state.mcp.copies.len() >= 24 && !self.state.mcp.copies.contains_key(&title) {
                    return Err("There are 24 copies already; reuse one of their names".into());
                }
                let arrived = Arc::clone(&self.state.mcp.arrived);
                Ok(Err(work(move || {
                    let copied = originals::piece(&map, points, feather)?;
                    let told = describe(&title, &copied);
                    arrived.lock().unwrap().push((title, copied));
                    text(told)
                })))
            }
            "measure_style" => {
                if title.is_empty() { return Err("name is missing".into()); }
                let points = chosen(args)?;
                let map = originals::find(&self.map_named(args)?, self.client)?;
                self.paint.ensure_library(self.client);
                let library = self.paint.library.clone();
                self.state.area.forget_styles();
                self.state.landform.forget();
                Ok(Err(work(move || {
                    let copied = originals::piece(&map, points, 0.0)?;
                    let style = Style::measure(title, map.name.clone(), &copied)?;
                    style.keep()?;
                    text(about(&style, &library))
                })))
            }
            "list_styles" => {
                self.paint.ensure_library(self.client);
                Ok(Ok((text(json!(style::library().iter().filter(|s| holds(&s.name, query(args))).take(60)
                    .map(|s| about(s, &self.paint.library)).collect::<Vec<_>>())), None)))
            }
            "apply_style" => {
                let style = styled(args)?;
                let points = chosen(args)?;
                let (low, high) = area_ops::bounds(&points).unwrap_or_default();
                let left_out = self.start((area_ops::world(low), area_ops::world(high)))?;
                self.known(&style.textures())?;
                let how = Laying { textures: within(args, "textures", 1.0, 0.0, 1.0)?, colors: within(args, "colors", 1.0, 0.0, 1.0)?,
                    feather: within(args, "feather", 12.0, 0.0, 200.0)?, seed: within(args, "variation", 0.0, 0.0, 1e6)? as u32 };
                let changed = style.lay(&points, how, self.edit, self.paint, self.streaming);
                self.finish();
                if !changed { return Err(format!("Nothing changed there.{left_out}")); }
                Ok(Ok((text(format!("Laid the style {}.{left_out}", style.name)), Some("AI: style"))))
            }
            "compare_style" => {
                let style = styled(args)?;
                self.paint.ensure_library(self.client);
                let library = self.paint.library.clone();
                let map = originals::find(&style.map, self.client)?;
                let own = if args.get("area").is_none_or(Value::is_null) { None } else {
                    let points = chosen(args)?;
                    let first: Key = points.iter().copied().find(|&k| self.ground(area_ops::world(k)).is_some())
                        .ok_or("None of this ground is loaded, use set_camera first")?;
                    self.workable(area_ops::world(first))?;
                    Some(area_tool::take(points, 0.0, self.state, self.edit, self.paint, self.streaming, self.loaded, self.props).ok_or("Nothing could be read there")?)
                };
                Ok(Err(work(move || {
                    let points = area_ops::rectangle(Vec2::from_array(style.low), Vec2::from_array(style.high)).into_iter().collect();
                    let original = originals::piece(&map, points, 0.0)?;
                    let own = own.unwrap_or_else(|| style.dress(&original));
                    compared(&original, &own, &library, Some(&index))
                })))
            }
            _ => Err(format!("There is no tool {name}")),
        }
    }
}

fn about(style: &Style, library: &[wildstar_formats::tbl::WorldLayer]) -> Value {
    json!({"name": style.name, "map": style.map, "area": [style.low[0], style.low[1], style.high[0], style.high[1]],
        "metres_of_a_texture_patch": style.patch, "metres_of_a_color_patch": style.color_patch,
        "textures": style.textures().iter().map(|&id| json!({"id": id, "file": library.iter().find(|l| l.id == id).map(|l| l.color_map.as_str())})).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_routed() {
        for tool in list() { assert!(is_mine(tool["name"].as_str().unwrap()), "{tool}"); }
    }
}
