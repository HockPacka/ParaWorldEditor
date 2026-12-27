//! What an AI client can do in the editor (see `mcp`). Changes go through the same
//! functions as the tools of the panels, so they respect protection masks and layers
//! and are steps of the undo history. NPCs are saved on the server at once.
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use serde_json::{Value, json};
use wildstar_formats::zone::ZoneTileCoords;

use crate::area_ops::{self, Heights};
use crate::client_data::ClientFiles;
use crate::mcp::{Answer, Job};
use crate::npc::NpcLayer;
use crate::prop_edit::{Pose, PropScene};
use crate::streaming::WorldStreaming;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;

pub mod ground;
pub mod look;
pub mod shape;
mod water;
mod form;
mod figures;
mod maps;
mod own_maps;
mod objects;
mod judge;
mod landforms;
mod paint;
mod masks;
mod script;
pub mod originals;

pub const INSTRUCTIONS: &str = "World editor for WildStar maps. Units are metres; x and z lie on the ground, y is up. \
Most ground lies far below zero (about -900), so read heights instead of guessing them. Start with get_status; open_zone \
opens a map, and only the tiles around the camera are loaded, so move the camera to where you want to work. Look at the \
result with screenshot and plan with map_view; look at models with show_models before placing them, and run check_map when a piece is finished. For a whole piece at once, a mountain with its soil or a meadow with its hollows, write a script for run_script: it calculates form, textures and colour together, preview with seeds shows variations before anything changes, and save_as keeps a good one as a recipe. By hand build landforms from large to small: make_ridge and form_ground, then weather_ground (draw_landform makes single hills, cliffs, paths and river beds with textures, colour and objects in one go), then lakes with make_lake, rivers with make_river, and make_path for roads; sculpt_layer keeps attempts apart, protect_ground guards what is finished. For texturing look at candidates with show_textures, lay the base with texture_by_rules or set_textures, \
then paint details with paint_texture (break_up gives natural edges, on follows hollows, ridges and streams, mask stamps drawn shapes from list_masks), roads with paint_way, shores with paint_shore, \
and finish the colour with shade_ground or your own grid with set_colors, then plant it with scatter_objects from large to small (tint fits objects to the ground) and set fences and lamps with place_along_line; \
save_group keeps a camp or ruin for reuse. Finish a map with regions (the zones of the game: name, music, sky; create_region, paint_region, set_region_music, set_sky), people it with place_npcs, save it, then bake_minimap. Finished mountains, rocks and places of \
other maps can be reused while the own map stays open: find_regions, view_original, copy_original, paste_ground. To paint own ground like a zone of the game, measure_style there, \
then apply_style and compare_style. Terrain, painting, water, sky and objects can be taken back with undo and are only kept after save. NPC changes \
are written to the game server's data at once and are not part of undo. Do not call save, create_map, create_region, set_region_music, open_zone with discard_unsaved, \
delete_npc, delete_npcs, delete_group, delete_landform, set_texture_clutter or delete_objects unless the user wants that.";

/// Points of the 2 m grid one call may change.
const MOST_POINTS: f32 = 1_000_000.0;

fn tool(name: &str, about: &str, properties: Value, required: &[&str], reads: bool, destroys: bool) -> Value {
    json!({"name": name, "description": about,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
        "annotations": {"readOnlyHint": reads, "destructiveHint": destroys, "openWorldHint": false}})
}

pub fn list() -> Vec<Value> {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let b = |about: &str| json!({"type": "boolean", "description": about});
    let line = |about: &str| json!({"type": "array", "minItems": 1, "maxItems": 500, "description": about,
        "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 3}});
    let near = json!({"x": n("Centre"), "z": n("Centre"), "radius": n("Metres, default 100"),
        "query": s("Only names holding these words")});
    let mut tools = vec![
        tool("get_status", "What is open, where the camera is, what is loaded and the last message of the editor.",
            json!({}), &[], true, false),
        tool("list_zones", "Names of the maps that can be opened.", json!({"query": s("Part of the name")}), &[], true, false),
        tool("open_zone", "Open a map and wait for the ground around the camera.", json!({"name": s("Name from list_zones"),
            "discard_unsaved": b("Give up unsaved changes of the open map")}), &["name"], false, true),
        tool("set_camera", "Look at a place and wait until it is loaded.", json!({"x": n("Place looked at"), "z": n("Place looked at"),
            "distance": n("Metres away, 5 to 3000, default 200"), "yaw": n("Degrees around the place, default 0"),
            "pitch": n("Degrees above the ground, 3 to 85, default 40"), "load_radius": i("Tiles of 512 m loaded around the camera, 1 to 3")}), &["x", "z"], false, false),
        tool("screenshot", "Picture of the 3D view as it is now.", json!({}), &[], true, false),
        tool("get_heights", "Ground heights on a square grid. Rows go along +z, columns along +x; null is not loaded.",
            json!({"x": n("Centre"), "z": n("Centre"), "size": n("Side in metres, default 100"),
                "count": i("Points per side, 1 to 33, default 9")}), &["x", "z"], true, false),
        tool("shape_terrain", "Change the ground along a point or a line, or in the shape of a mask. For roads and rivers give points as [x, z, height] \
            with set_height: the height runs evenly between them.", masks::with(json!({
            "action": {"type": "string", "enum": ["raise", "lower", "set_height", "smooth", "noise"]},
            "points": line("One or more [x, z], joined by a line; with set_height also [x, z, height]"),
            "radius": n("Metres to each side, 2 to 600; needed with points"),
            "amount": n("Metres for raise, lower and noise"), "height": n("Height for set_height where a point has none"),
            "core": n("Share of the radius with the full effect, 0 to 0.95, default 0.2; the rest fades out"),
            "noise_size": n("Metres of one bump for noise, default 40"), "only": shape::only()})), &["action"], false, false),
        tool("set_heights", "Set the ground from a grid of heights, evenly blended between them. For whole landscapes.", json!({
            "min_x": n("Place of the first value"), "min_z": n("Place of the first value"), "step": n("Metres between values, 2 to 64"),
            "rows": {"type": "array", "description": "Rows along +z of heights along +x, at least 2 by 2; all rows equally long",
                "items": {"type": "array", "items": {"type": "number"}}}}), &["min_x", "min_z", "step", "rows"], false, false),
        tool("list_skies", "Skies (light, fog, weather) by name, with the id for set_sky.", json!({"query": s("Words, for example whitevale")}), &[], true, false),
        tool("find_models", "Model files by words in their path. In a .ParaT tile also the scenes (res://) of the Godot project.", json!({"query": s("Words, for example tree pine")}), &["query"], true, false),
        tool("model_sizes", "Lowest and highest corner of models at scale 1, relative to where they are placed.", json!({"models":
            {"type": "array", "minItems": 1, "maxItems": 60, "items": {"type": "string"}, "description": "Paths from find_models"}}), &["models"], true, false),
        tool("list_objects", "Placed objects around a place, the nearest first. The ids hold while the tile stays loaded.", near.clone(), &["x", "z"], true, false),
        tool("place_objects", "Place models, all as one undo step.", json!({"objects": {"type": "array", "minItems": 1, "maxItems": 500,
            "items": {"type": "object", "required": ["model", "x", "z"], "properties": {"model": s("Path from find_models"),
                "x": n(""), "z": n(""), "y": n("Default: on the ground"), "yaw": n("Degrees around the upright axis"),
                "pitch": n("Degrees tilted forward"), "roll": n("Degrees tilted to the side"), "scale": n("Default 1"),
                "tint": s("Colour laid over the model, such as #5a4a78; #808080 is neutral, darker darkens")}}}}), &["objects"], false, false),
        tool("find_creatures", "Creatures that can be placed as NPCs, by name. Without a model it is a person whom the game dresses; the editor shows a marker for it.", json!({"query": s("Words of the name")}), &["query"], true, false),
        tool("list_npcs", "NPCs of the server around a place, the nearest first.", near, &["x", "z"], true, false),
        tool("place_npc", "Place an NPC on the ground. Saved on the server at once.", json!({"creature": i("Id from find_creatures"),
            "x": n(""), "z": n(""), "yaw": n("Degrees, 0 looks to -z, 90 to -x"), "level": i("1 to 50, default 10")}), &["creature", "x", "z"], false, false),
        tool("move_npc", "Move an NPC to another place on the ground. Saved on the server at once.", json!({"id": i("From list_npcs"),
            "x": n(""), "z": n(""), "yaw": n("Degrees, default as before")}), &["id", "x", "z"], false, true),
        tool("delete_npc", "Delete an NPC from the server. Cannot be undone.", json!({"id": i("From list_npcs")}), &["id"], false, true),
        tool("undo", "Take back the last steps of terrain, painting and objects.", json!({"steps": i("Default 1")}), &[], false, false),
        tool("redo", "Bring back steps taken back.", json!({"steps": i("Default 1")}), &[], false, false),
        tool("save", "Write all changes into the game folder and hand them to client and server.", json!({}), &[], false, true),
    ];
    let at = tools.iter().position(|t| t["name"] == "find_models").unwrap_or(tools.len());
    tools.splice(at..at, paint::list().into_iter().chain(form::list()).chain(figures::list()).chain(ground::list()).chain(originals::list()).chain(landforms::list()).chain(script::list()));
    let at = tools.iter().position(|t| t["name"] == "get_heights").unwrap_or(tools.len());
    tools.splice(at..at, look::list());
    let at = tools.iter().position(|t| t["name"] == "set_heights").map_or(tools.len(), |i| i + 1);
    tools.splice(at..at, shape::list().into_iter().chain(water::list()));
    let at = tools.iter().position(|t| t["name"] == "place_objects").map_or(tools.len(), |i| i + 1);
    tools.splice(at..at, objects::list());
    maps::add_to(&mut tools);
    own_maps::add_to(&mut tools);
    tools
}

/// A call whose answer comes in a later frame.
pub struct Waiting {
    reply: Sender<Answer>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    until: Instant,
    what: Await,
}

enum Await {
    /// The ground at this place, or the middle of the map that is being opened.
    Ground { zone: Option<String>, at: Option<Vec2> },
    /// The history or the save ran after the tools in the frame before.
    Status { save: bool },
    /// The NPCs have to be read first.
    Npcs(Job),
    /// The pictures of these models have to be drawn first.
    Models(Vec<String>),
    Weather(shape::Weather),
    /// Work on another thread that answers itself.
    Work(std::sync::Mutex<std::sync::mpsc::Receiver<Answer>>),
}

/// What the tools work on.
pub struct World<'a, 'w, 's, 'cw, 'cs> {
    pub state: &'a mut crate::ParaWorldState,
    pub edit: &'a mut TerrainEdit,
    pub paint: &'a mut TerrainPaint,
    pub clutter: &'a mut crate::clutter_paint::ClutterPaint,
    pub streaming: &'a mut WorldStreaming,
    pub loaded: &'a mut crate::LoadedArea,
    pub orbit: &'a mut crate::OrbitCamera,
    pub npcs: &'a mut NpcLayer,
    pub props: &'a mut PropScene<'w, 's>,
    pub client: &'a ClientFiles,
    pub thumbs: &'a mut crate::thumbnails::Thumbnails,
    pub commands: &'a mut Commands<'cw, 'cs>,
    /// The 3D view in pixels of the window: left, top, right, bottom.
    pub view: Option<[u32; 4]>,
}

fn text(value: impl std::fmt::Display) -> Answer { Ok(vec![json!({"type": "text", "text": value.to_string()})]) }

fn number(args: &Value, name: &str) -> Result<Option<f32>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(|v| v as f32).filter(|v| v.abs() < 1e6).map(Some)
            .ok_or_else(|| format!("{name} has to be a number")),
    }
}

fn needed(args: &Value, name: &str) -> Result<f32, String> {
    number(args, name)?.ok_or_else(|| format!("{name} is missing"))
}

fn within(args: &Value, name: &str, default: f32, low: f32, high: f32) -> Result<f32, String> {
    let value = number(args, name)?.unwrap_or(default);
    if (low..=high).contains(&value) { Ok(value) } else { Err(format!("{name} has to be {low} to {high}")) }
}

fn id(value: &Value, name: &str) -> Result<u32, String> {
    value.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or_else(|| format!("{name} has to be a whole number"))
}

fn place(args: &Value) -> Result<Vec2, String> { Ok(Vec2::new(needed(args, "x")?, needed(args, "z")?)) }

/// Whether `name` holds every word of the query.
fn holds(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| name.contains(word))
}

fn query(args: &Value) -> &str { args["query"].as_str().unwrap_or_default() }

/// A line on the ground, each point with a height if it was given one.
struct Line(Vec<(Vec2, Option<f32>)>);

impl Line {
    fn read(args: &Value) -> Result<Self, String> {
        let points = args["points"].as_array().filter(|p| !p.is_empty() && p.len() <= 500)
            .ok_or("points has to be a list of 1 to 500 places [x, z]")?;
        points.iter().map(|p| {
            let value = |n: usize| p.get(n).and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.abs() < 1e6);
            let at = value(0).zip(value(1)).ok_or("A point has to be [x, z] or [x, z, height]")?;
            Ok((Vec2::new(at.0, at.1), value(2)))
        }).collect::<Result<_, String>>().map(Self)
    }

    /// Distance to the line and the height there.
    fn nearest(&self, at: Vec2) -> (f32, Option<f32>) {
        let (first, height) = self.0[0];
        self.0.windows(2).map(|pair| {
            let ((a, from), (b, to)) = (pair[0], pair[1]);
            let along = b - a;
            let t = ((at - a).dot(along) / along.length_squared().max(1e-6)).clamp(0.0, 1.0);
            (at.distance(a + along * t), from.zip(to).map(|(from, to)| from + (to - from) * t).or(from).or(to))
        }).fold((at.distance(first), height), |best, next| if next.0 < best.0 { next } else { best })
    }

    fn range(&self, radius: f32) -> Result<(Vec2, Vec2), String> {
        let (low, high) = self.0.iter().fold((self.0[0].0, self.0[0].0), |(l, h), p| (l.min(p.0), h.max(p.0)));
        let (low, high) = (low - radius, high + radius);
        let size = (high - low) / 2.0;
        if size.x * size.y > MOST_POINTS { return Err("Too much ground for one call, split it up".into()); }
        Ok((low, high))
    }
}

/// 1 inside the core, then softly down to 0 at the radius.
fn weight(distance: f32, radius: f32, core: f32) -> f32 {
    let t = ((radius - distance) / (radius * (1.0 - core)).max(0.01)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where shape_terrain works: along a line, or in the shape of masks.
enum Spot { Line(Line, f32, f32), Stamps(masks::Stamps) }

impl Spot {
    fn read(args: &Value) -> Result<Self, String> {
        let given = |name: &str| args.get(name).is_some_and(|v| !v.is_null());
        if given("mask") || given("stamps") {
            if given("points") { return Err("Give either points with a radius, or a mask with stamps".into()); }
            return Ok(Self::Stamps(masks::Stamps::read(args)?));
        }
        let line = Line::read(args)?;
        let radius = needed(args, "radius")?;
        if !(2.0..=600.0).contains(&radius) { return Err("radius has to be 2 to 600".into()); }
        Ok(Self::Line(line, radius, within(args, "core", 0.2, 0.0, 0.95)?))
    }

    fn first(&self) -> Vec2 { match self { Self::Line(line, ..) => line.0[0].0, Self::Stamps(stamps) => stamps.first() } }

    fn range(&self) -> Result<(Vec2, Vec2), String> {
        match self {
            Self::Line(line, radius, _) => line.range(*radius),
            Self::Stamps(stamps) => {
                let (low, high) = stamps.range();
                if ((high - low) / 2.0).element_product() > MOST_POINTS { return Err("Too much ground for one call, split it up".into()); }
                Ok((low, high))
            }
        }
    }

    /// The share of the change at a place, and the height the line has there.
    fn at(&self, at: Vec2) -> (f32, Option<f32>) {
        match self {
            Self::Line(line, radius, core) => { let (distance, height) = line.nearest(at); (weight(distance, *radius, *core), height) }
            Self::Stamps(stamps) => (stamps.share(at), None),
        }
    }
}

fn reshape(ground: &Heights, spot: &Spot, args: &Value) -> Result<Heights, String> {
    let action = args["action"].as_str().unwrap_or_default();
    let amount = || needed(args, "amount").and_then(|a| if a.abs() <= 1000.0 { Ok(a) } else { Err("amount is too large".into()) });
    let shares: Vec<_> = ground.iter().filter_map(|(&key, &height)| {
        let (share, wanted) = spot.at(area_ops::world(key));
        (share > 0.0).then_some((key, height, share, wanted))
    }).collect();
    Ok(match action {
        "raise" | "lower" => {
            let amount = if action == "raise" { amount()? } else { -amount()? };
            shares.into_iter().map(|(key, height, share, _)| (key, height + amount * share)).collect()
        }
        "set_height" => {
            let default = number(args, "height")?;
            shares.into_iter().map(|(key, height, share, wanted)| {
                let goal = wanted.or(default).ok_or("set_height needs a height, for all points or as [x, z, height]")?;
                Ok((key, height + (goal - height) * share))
            }).collect::<Result<_, String>>()?
        }
        "noise" => {
            let (amount, size) = (amount()?, within(args, "noise_size", 40.0, 4.0, 1000.0)?);
            shares.into_iter().map(|(key, height, share, _)| (key, height + amount * share
                * crate::terrain_tools::noise(area_ops::world(key), size, crate::terrain_tools::NoiseKind::Fbm))).collect()
        }
        "smooth" => {
            let mut soft = ground.clone();
            for _ in 0..24 {
                soft = soft.iter().map(|(&(x, z), &height)| {
                    let near = [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)].map(|k| soft.get(&k).copied().unwrap_or(height));
                    ((x, z), (height + near.iter().sum::<f32>()) / 5.0)
                }).collect();
            }
            shares.into_iter().map(|(key, height, share, _)| (key, height + (soft[&key] - height) * share)).collect()
        }
        _ => return Err("action has to be raise, lower, set_height, smooth or noise".into()),
    })
}

impl World<'_, '_, '_, '_, '_> {
    fn zone(&self) -> bool { self.streaming.active_map.is_some() }

    fn ground(&self, at: Vec2) -> Option<f32> { self.streaming.surface(self.edit, at) }

    /// The ground at `at` can be changed.
    fn workable(&mut self, at: Vec2) -> Result<(), String> {
        if self.ground(at).is_none() {
            return Err(format!("There is no loaded ground at {:.0}, {:.0}. Open a zone or use set_camera first.", at.x, at.y));
        }
        if self.zone() && self.streaming.bound_tile.is_none() {
            let coords = ZoneTileCoords::from_world_pos(at.x, at.y);
            if !self.streaming.bind_tile(coords, self.state, self.loaded, self.edit, self.paint, self.clutter) {
                return Err("That tile cannot be edited".into());
            }
        }
        Ok(())
    }

    fn finish(&mut self) {
        self.edit.end_stroke();
        self.streaming.finish_stroke(self.edit, self.paint);
    }

    fn unsaved(&self) -> bool {
        crate::file_menu::unsaved(self.state, self.edit, self.paint, self.clutter, self.streaming, self.props)
    }

    fn status(&self) -> Value {
        let map = self.streaming.active_map.as_ref();
        json!({
            "client_files": if self.client.ready() { "ready" } else { self.client.status.as_str() },
            "zone": map.map(|m| &m.name),
            "single_tile": (map.is_none() && self.loaded.tile.is_some()).then_some(&self.state.area_path),
            "zone_limits": map.and_then(|m| {
                let centres: Vec<_> = m.tiles.keys().map(|t| t.world_center()).collect();
                let edge = |n: usize, side: f32| centres.iter().map(|c| c[n] + side * 256.0)
                    .reduce(|a, b| if side < 0.0 { a.min(b) } else { a.max(b) });
                Some(json!({"min_x": edge(0, -1.0)?, "max_x": edge(0, 1.0)?, "min_z": edge(2, -1.0)?, "max_z": edge(2, 1.0)?}))
            }),
            "loaded_tiles": self.streaming.loaded_tiles.len(),
            "loading_tiles": self.streaming.in_flight.len(),
            "camera": {"looks_at": self.orbit.origin().to_array(), "distance": self.orbit.distance,
                "yaw": self.orbit.yaw.to_degrees(), "pitch": self.orbit.pitch.to_degrees()},
            "unsaved_changes": self.unsaved(),
            "server": crate::debug_client::server_summary(),
            "message": self.state.status,
        })
    }

    /// Objects of the open zone or tile, with the list they are in.
    fn with_props<T>(&mut self, work: impl FnOnce(&mut Self, &mut Vec<wildstar_formats::area::AreaProp>, &mut Vec<Entity>) -> T) -> T {
        let zone = self.zone();
        let (mut props, mut entities) = if zone {
            (std::mem::take(&mut self.streaming.zone_props), std::mem::take(&mut self.streaming.zone_entities))
        } else {
            (std::mem::take(&mut self.loaded.props), std::mem::take(&mut self.loaded.prop_entities))
        };
        let result = work(self, &mut props, &mut entities);
        if zone {
            (self.streaming.zone_props, self.streaming.zone_entities) = (props, entities);
            self.streaming.pin_props(&self.props.edit.touched());
        } else {
            (self.loaded.props, self.loaded.prop_entities) = (props, entities);
        }
        result
    }

    /// Carry out a call. `Err(waiting)` answers later; the name is that of an undo step.
    fn call(&mut self, job: &Job) -> Result<(Answer, Option<&'static str>), Await> {
        let args = &job.args;
        let done = |answer: Answer| Ok((answer, None));
        // `?` for the many ways a call can be wrong.
        macro_rules! check { ($e:expr) => { match $e { Ok(v) => v, Err(e) => return done(Err(e.into())) } } }
        match job.tool.as_str() {
            "get_status" => done(text(self.status())),
            "list_zones" => {
                if self.streaming.available_maps.is_empty() { self.streaming.refresh_available_maps(self.client); }
                let names: Vec<_> = self.streaming.available_maps.iter().filter(|m| holds(m, query(args))).collect();
                done(text(json!({"zones": names})))
            }
            "open_zone" => {
                let name = args["name"].as_str().unwrap_or_default().to_owned();
                if !self.client.ready() { return done(Err(format!("The client files are not ready: {}", self.client.status))); }
                if self.unsaved() && args["discard_unsaved"] != true {
                    return done(Err("There are unsaved changes. Save them, or ask the user whether to give them up (discard_unsaved).".into()));
                }
                if self.streaming.available_maps.is_empty() { self.streaming.refresh_available_maps(self.client); }
                // Only names of the list: this becomes a path.
                let Some(name) = self.streaming.available_maps.iter().find(|m| m.eq_ignore_ascii_case(&name)).cloned() else {
                    return done(Err(format!("No zone {name:?}, see list_zones")));
                };
                self.enter(name)
            }
            "set_camera" => {
                let at = check!(place(args));
                let distance = check!(within(args, "distance", 200.0, 5.0, 3000.0));
                let yaw = check!(needed_or(args, "yaw", 0.0)).to_radians();
                let pitch = check!(within(args, "pitch", 40.0, 3.0, 85.0)).to_radians();
                if self.zone() && !self.streaming.active_map.as_ref()
                    .is_some_and(|m| m.tiles.contains_key(&ZoneTileCoords::from_world_pos(at.x, at.y))) {
                    return done(Err("The zone has no ground there, see zone_limits in get_status".into()));
                }
                if let Some(radius) = check!(number(args, "load_radius")) {
                    if !(1.0..=3.0).contains(&radius) { return done(Err("load_radius has to be 1 to 3".into())); }
                    self.streaming.streaming_radius = radius as i32;
                }
                self.orbit.is_first_person = false;
                (self.orbit.distance, self.orbit.yaw, self.orbit.pitch) = (distance, yaw, pitch);
                self.look_at(at);
                Err(Await::Ground { zone: None, at: Some(at) })
            }
            "screenshot" => {
                let (reply, view) = (job.reply.clone(), self.view);
                self.commands.spawn(Screenshot::primary_window()).observe(move |captured: On<ScreenshotCaptured>| {
                    let _ = reply.send(picture(captured.image.clone(), view));
                });
                // Answered by the observer.
                done(Ok(Vec::new()))
            }
            "get_heights" => {
                let at = check!(place(args));
                let size = check!(within(args, "size", 100.0, 0.0, 2000.0));
                let count = check!(within(args, "count", 9.0, 1.0, 33.0)) as usize;
                let step = if count > 1 { size / (count - 1) as f32 } else { 0.0 };
                let start = if count > 1 { at - size / 2.0 } else { at };
                let rows: Vec<Vec<Option<f32>>> = (0..count).map(|z| (0..count).map(|x|
                    self.ground(start + Vec2::new(x as f32, z as f32) * step).map(|h| (h * 100.0).round() / 100.0)).collect()).collect();
                done(text(json!({"min_x": start.x, "min_z": start.y, "step": step, "rows": rows})))
            }
            "shape_terrain" => {
                let spot = check!(Spot::read(args));
                let (low, high) = check!(spot.range());
                check!(self.workable(spot.first()));
                if let Some(reason) = self.edit.blocked() { return done(Err(reason.into())); }
                let range = (area_ops::key(low - 2.0), area_ops::key(high + 2.0));
                let ground = crate::area_tool::gather(range, self.edit, self.paint, self.streaming);
                let mut new = check!(reshape(&ground, &spot, args));
                check!(self.keep_limits(args, &mut new));
                let changed = crate::area_tool::write_heights(&new, self.edit, self.paint, self.streaming);
                self.finish();
                if !changed { return done(Err("Nothing changed. The ground may be protected by a mask of the user.".into())); }
                let (min, max) = new.values().fold((f32::MAX, f32::MIN), |(a, b), &h| (a.min(h), b.max(h)));
                Ok((text(format!("{} points changed, now {min:.1} to {max:.1} m high", new.len())), Some("AI: terrain")))
            }
            "set_heights" => {
                let new = check!(from_grid(args));
                let start = *check!(new.keys().next().ok_or("No point of the ground lies there"));
                check!(self.workable(area_ops::world(start)));
                if let Some(reason) = self.edit.blocked() { return done(Err(reason.into())); }
                let changed = crate::area_tool::write_heights(&new, self.edit, self.paint, self.streaming);
                self.finish();
                if !changed { return done(Err("Nothing changed".into())); }
                Ok((text(format!("{} points set", new.len())), Some("AI: terrain")))
            }
            "list_skies" => {
                let index = check!(self.client.index.as_ref().ok_or("The client files are not ready"));
                let found: Vec<_> = check!(crate::zone_sky::sky_choices(&mut self.state.zone_sky, Some(index)).ok_or("No skies found"))
                    .filter(|s| holds(s.1, query(args))).map(|(id, name)| json!({"id": id, "name": name})).collect();
                done(text(json!({"found": found.len(), "skies": found.iter().take(100).collect::<Vec<_>>()})))
            }
            "model_sizes" => {
                let index = check!(self.client.index.as_ref().ok_or("The client files are not ready"));
                let models = check!(args["models"].as_array().filter(|m| m.len() <= 60).ok_or("models has to be a list of up to 60 paths"));
                done(text(json!(models.iter().map(|m| match crate::props::model_bounds(index, m.as_str().unwrap_or_default()) {
                    Ok((min, max)) => json!({"model": m, "min": min, "max": max}),
                    Err(error) => json!({"model": m, "error": error}),
                }).collect::<Vec<_>>())))
            }
            "show_models" => {
                let index = check!(self.client.index.as_ref().ok_or("The client files are not ready"));
                let models = check!(args["models"].as_array().filter(|m| (1..=12).contains(&m.len())).ok_or("models has to be a list of 1 to 12 paths"));
                let models: Vec<String> = models.iter().map(|m| m.as_str().unwrap_or_default().to_owned()).collect();
                if let Some(wrong) = models.iter().find(|m| !crate::props::known_model(index, m)) {
                    return done(Err(format!("No model {wrong:?}, see find_models")));
                }
                self.thumbs.ask(&models);
                Err(Await::Models(models))
            }
            "bake_minimap" => Err(check!(self.bake_minimap(args))),
            "create_map" => { let name = check!(self.create_map(args)); self.enter(name) }
            "open_own_map" => Err(check!(self.open_own_map(args))),
            name if own_maps::is_mine(name) => done(self.own_map_call(name, args).and_then(text)),
            name if maps::is_mine(name) => match self.map_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            "weather_ground" => Err(check!(self.weather_ground(args))),
            name if figures::is_mine(name) => match self.figure_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if form::is_mine(name) => match self.form_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if objects::is_mine(name) => match self.object_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if water::is_mine(name) => match self.water_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if shape::is_mine(name) => match self.shape_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if look::is_mine(name) => done(self.look_call(name, args)),
            name if ground::is_mine(name) => match self.ground_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if landforms::is_mine(name) => match self.landform_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if originals::is_mine(name) => match self.original_call(name, args) {
                Ok(found) => found,
                Err(error) => done(Err(error)),
            },
            name if script::is_mine(name) => match self.script_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            name if paint::is_mine(name) => match self.paint_call(name, args) {
                Ok(found) => Ok(found),
                Err(error) => done(Err(error)),
            },
            "find_models" => {
                let index = check!(self.client.index.as_ref().ok_or("The client files are not ready"));
                let words = query(args);
                if words.trim().is_empty() { return done(Err("query is missing".into())); }
                let mut found: Vec<&String> = index.files.keys()
                    .filter(|k| (k.ends_with(".m3") || k.ends_with(".i3")) && holds(k, words)).collect();
                let scenes = if self.scenes_fit() { crate::godot_project::paths(true) } else { Vec::new() };
                found.extend(scenes.iter().filter(|p| holds(&p.to_lowercase(), words)));
                // Scenes of the own project first.
                found.sort_by_key(|p| (!crate::godot_project::is_scene(p), *p));
                done(text(json!({"found": found.len(), "models": found.iter().take(60).collect::<Vec<_>>()})))
            }
            "list_objects" => {
                let at = check!(place(args));
                let radius = check!(within(args, "radius", 100.0, 0.0, 2000.0));
                let props = if self.zone() { &self.streaming.zone_props } else { &self.loaded.props };
                let mut found: Vec<_> = props.iter().filter(|p| !self.props.edit.is_removed(p.index))
                    .map(|p| (at.distance(Vec2::new(p.position_xyz[0], p.position_xyz[2])), p))
                    .filter(|(d, p)| *d <= radius && holds(p.model_path.as_deref().unwrap_or_default(), query(args))).collect();
                found.sort_by(|a, b| a.0.total_cmp(&b.0));
                done(text(json!({"found": found.len(), "objects": found.iter().take(100).map(|(_, p)| json!({"id": p.index,
                    "model": p.model_path, "position": p.position_xyz, "scale": p.scale,
                    "yaw": Quat::from_array(p.rotation_xyzw).to_euler(EulerRot::YXZ).0.to_degrees().round()})).collect::<Vec<_>>()})))
            }
            "place_objects" => {
                let objects = check!(args["objects"].as_array().filter(|o| !o.is_empty() && o.len() <= 500)
                    .ok_or("objects has to be a list of 1 to 500 objects"));
                let index = check!(self.client.index.as_ref().ok_or("The client files are not ready"));
                let read = |object: &Value| -> Result<(String, Pose), String> {
                    let model = object["model"].as_str().unwrap_or_default();
                    let known = self.may_place(index, model);
                    if !known { return Err(format!("No model {model:?}, see find_models")); }
                    let at = place(object)?;
                    let ground = self.ground(at).ok_or_else(|| format!("No loaded ground at {:.0}, {:.0}", at.x, at.y))?;
                    let y = number(object, "y")?.unwrap_or(ground);
                    Ok((model.to_owned(), Pose { position: Vec3::new(at.x, y, at.y),
                        rotation: turned(object)?,
                        scale: within(object, "scale", 1.0, 0.05, 100.0)? }))
                };
                let poses = check!(objects.iter().map(read).collect::<Result<Vec<_>, _>>());
                let tints = check!(objects.iter().map(objects::tint).collect::<Result<Vec<_>, _>>());
                let ids = self.with_props(|world, props, entities| world.props.place_tinted(props, &poses, &tints, entities));
                Ok((text(json!({"ids": ids})), Some("AI: objects")))
            }
            "find_creatures" | "list_npcs" | "place_npc" | "move_npc" | "delete_npc" | "place_npcs" | "delete_npcs" => {
                if !self.zone() { return done(Err("Open a zone first".into())); }
                self.npcs.visible = true;
                if !check!(self.npcs.loaded(self.streaming.active_map.as_ref().map(|m| m.name.as_str()))) {
                    return Err(Await::Npcs(Job { tool: job.tool.clone(), args: args.clone(), reply: job.reply.clone(), dropped: job.dropped.clone() }));
                }
                done(self.npc_call(&job.tool, args))
            }
            "undo" | "redo" => {
                let steps = check!(within(args, "steps", 1.0, 1.0, 50.0)) as i32;
                self.state.history_jump = if job.tool == "undo" { -steps } else { steps };
                Err(Await::Status { save: false })
            }
            "save" => {
                if !self.zone() {
                    // Everything else would open a file dialog.
                    let source = check!(self.edit.source.clone().ok_or("Nothing is open"));
                    if crate::debug_client::mods_folder(&source).is_none() && crate::parat::linked(&source).is_none() {
                        return done(Err("This tile has no place in the game folder; the user has to save it".into()));
                    }
                }
                self.state.save_report = None;
                self.state.save_to_game = true;
                Err(Await::Status { save: true })
            }
            other => done(Err(format!("Unknown tool {other}"))),
        }
    }

    /// Open the map with this name and wait for its ground.
    fn enter(&mut self, name: String) -> Result<(Answer, Option<&'static str>), Await> {
        let path = match crate::file_menu::first_tile(self.client, &name) { Ok(path) => path, Err(error) => return Ok((Err(error), None)) };
        self.state.area_standalone = false;
        self.state.pending_load = Some(path.to_string_lossy().into_owned());
        Err(Await::Ground { zone: Some(name), at: None })
    }

    fn npc_call(&mut self, tool: &str, args: &Value) -> Answer {
        // The zone is written with the NPC; 1 is what the panel uses without one.
        let spot = |world: &Self| -> Result<(Vec3, u32), String> {
            let at = place(args)?;
            let ground = world.ground(at).ok_or("There is no loaded ground there, use set_camera first")?;
            let area = world.streaming.sample_sky_and_zone_at(at.x, at.y).1.filter(|&z| z != 0).unwrap_or(1);
            Ok((Vec3::new(at.x, ground, at.y), area))
        };
        match tool {
            "find_creatures" => {
                let found: Vec<_> = self.npcs.kinds().iter().filter(|k| holds(&k.name, query(args)) || k.creature.to_string() == query(args).trim()).collect();
                text(json!({"found": found.len(), "creatures": found.iter().take(60)
                    .map(|k| json!({"id": k.creature, "name": k.name, "model": k.model})).collect::<Vec<_>>()}))
            }
            "list_npcs" => {
                let at = place(args)?;
                let radius = within(args, "radius", 100.0, 0.0, 5000.0)?;
                let mut found: Vec<_> = self.npcs.in_world().map(|n| (at.distance(Vec2::new(n.position[0], n.position[2])), n))
                    .filter(|(d, n)| *d <= radius && holds(&n.name, query(args))).collect();
                found.sort_by(|a, b| a.0.total_cmp(&b.0));
                text(json!({"found": found.len(), "npcs": found.iter().take(100).map(|(_, n)| json!({"id": n.id, "name": n.name,
                    "creature": n.creature, "kind": crate::npc_data::kind_name(n.kind), "level": n.level, "position": n.position,
                    "yaw": n.rotation[0].to_degrees().round()})).collect::<Vec<_>>()}))
            }
            "place_npc" => {
                let (at, area) = spot(self)?;
                let level = within(args, "level", 10.0, 1.0, 50.0)? as u32;
                let new = self.npcs.add(id(&args["creature"], "creature")?, at, area,
                    needed_or(args, "yaw", 0.0)?.to_radians(), level)?;
                text(json!({"id": new, "message": self.npcs.saved_text()}))
            }
            "move_npc" => {
                let (at, area) = spot(self)?;
                self.npcs.move_to(id(&args["id"], "id")?, at, area, number(args, "yaw")?.map(f32::to_radians), self.commands)?;
                text(self.npcs.saved_text())
            }
            "place_npcs" => self.place_npcs(args),
            "delete_npcs" => self.delete_npcs(args),
            _ => {
                let name = self.npcs.remove(id(&args["id"], "id")?, self.commands)?;
                text(format!("{name} deleted. {}", self.npcs.saved_text()))
            }
        }
    }

    fn look_at(&mut self, at: Vec2) {
        if let Some(y) = self.ground(at) { self.orbit.focus.y = y; }
        (self.orbit.focus.x, self.orbit.focus.z) = (at.x, at.y);
        let ahead = self.orbit.forward_direction();
        self.orbit.eye = self.orbit.focus + Vec3::new(ahead.x, ahead.y.abs(), ahead.z) * self.orbit.distance;
    }

    /// The answer to a waiting call, once there is one.
    fn settled(&mut self, what: &Await, late: bool) -> Option<Answer> {
        match what {
            Await::Ground { zone, at } => {
                let open = self.streaming.active_map.as_ref().map(|m| m.name.as_str());
                let right = zone.is_none() || (zone.as_deref() == open && self.state.pending_load.is_none());
                let spot = at.unwrap_or(Vec2::new(self.orbit.focus.x, self.orbit.focus.z));
                // The middle of a map can be a hole; then the loaded tiles have to do.
                let there = self.ground(spot).is_some() || (at.is_none() && self.streaming.in_flight.is_empty()
                    && !self.streaming.loaded_tiles.is_empty());
                let quiet = !self.zone() || self.streaming.in_flight.is_empty();
                if right && there && quiet {
                    if at.is_some() { self.look_at(spot); }
                    return Some(text(self.status()));
                }
                late.then(|| if right && there { text(self.status()) }
                    else { Err(format!("The ground did not load: {}", self.state.status)) })
            }
            Await::Status { save: false } => Some(text(&self.state.status)),
            Await::Status { save: true } => {
                if self.state.save_to_game && !late { return None; }
                match self.state.save_report.take() {
                    Some((true, report)) => Some(text(report)),
                    Some((false, report)) => {
                        // The user should see it too.
                        self.state.save_report = Some((false, report.clone()));
                        Some(Err(report))
                    }
                    None => Some(text(&self.state.status)),
                }
            }
            Await::Work(result) => match result.lock().unwrap().try_recv() {
                Ok(answer) => Some(answer),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err("The work ended without a result".into())),
                Err(_) => late.then(|| Err("That takes longer than a call may; it goes on in the background".into())),
            },
            Await::Weather(weather) => self.weathered(weather, late),
            Await::Models(models) => self.model_pictures(models, late),
            Await::Npcs(job) => {
                let open = self.streaming.active_map.as_ref().map(|m| m.name.clone());
                match self.npcs.loaded(open.as_deref()) {
                    Ok(false) if !late => None,
                    Ok(false) => Some(Err("The NPCs are still being read, try again".into())),
                    Ok(true) => Some(self.npc_call(&job.tool, &job.args)),
                    Err(error) => Some(Err(error)),
                }
            }
        }
    }
}

fn turned(object: &Value) -> Result<Quat, String> {
    let angle = |name| needed_or(object, name, 0.0).map(f32::to_radians);
    Ok(Quat::from_euler(EulerRot::YXZ, angle("yaw")?, angle("pitch")?, angle("roll")?))
}

/// Heights of a coarse grid at the 2 m points it covers.
fn from_grid(args: &Value) -> Result<Heights, String> {
    let (min, step) = (Vec2::new(needed(args, "min_x")?, needed(args, "min_z")?), within(args, "step", 0.0, 2.0, 64.0)?);
    let rows = args["rows"].as_array().ok_or("rows is missing")?.iter().map(|row| row.as_array()?.iter()
        .map(|v| v.as_f64().map(|v| v as f32).filter(|v| v.abs() < 1e5)).collect::<Option<Vec<_>>>()).collect::<Option<Vec<_>>>()
        .ok_or("rows has to hold rows of heights")?;
    let (count, wide) = (rows.len(), rows.first().map_or(0, Vec::len));
    if count < 2 || wide < 2 || rows.iter().any(|r| r.len() != wide) { return Err("rows have to be equally long, at least 2 by 2".into()); }
    let size = Vec2::new((wide - 1) as f32, (count - 1) as f32) * step;
    if size.x * size.y / 4.0 > MOST_POINTS { return Err("Too much ground for one call, split it up".into()); }
    Ok(area_ops::rectangle(min, min + size).into_iter().filter_map(|key| {
        let at = (area_ops::world(key) - min) / step;
        if at.min_element() < 0.0 || at.x > (wide - 1) as f32 || at.y > (count - 1) as f32 { return None; }
        let (x, z) = ((at.x as usize).min(wide - 2), (at.y as usize).min(count - 2));
        let (u, v) = (at.x - x as f32, at.y - z as f32);
        let mix = |row: &[f32]| row[x] + (row[x + 1] - row[x]) * u;
        Some((key, mix(&rows[z]) + (mix(&rows[z + 1]) - mix(&rows[z])) * v))
    }).collect())
}

fn needed_or(args: &Value, name: &str, default: f32) -> Result<f32, String> { Ok(number(args, name)?.unwrap_or(default)) }

/// Answer waiting calls and carry out the next one. Returns a name for the undo step.
pub fn run(mut world: World, busy: bool) -> Option<&'static str> {
    use std::sync::atomic::Ordering;
    world.state.mcp.resume();
    let arrived = std::mem::take(&mut *world.state.mcp.arrived.lock().unwrap());
    world.state.mcp.copies.extend(arrived);
    // Not into a stroke of the user.
    if busy || world.edit.stroking() || world.paint.stroking() { return None; }
    for waiting in std::mem::take(&mut world.state.mcp.waiting) {
        if waiting.dropped.load(Ordering::SeqCst) { continue; }
        match world.settled(&waiting.what, Instant::now() > waiting.until) {
            Some(answer) => { let _ = waiting.reply.send(answer); }
            None => world.state.mcp.waiting.push(waiting),
        }
    }
    if let Some(label) = world.state.mcp.label.take() {
        world.state.status = "AI client: weather_ground".into();
        return Some(label);
    }
    // One after the other: a call may rely on what the one before loaded.
    if !world.state.mcp.waiting.is_empty() { return None; }
    let mut job = world.state.mcp.next()?;
    as_described(&list(), &job.tool, &mut job.args);
    world.state.mcp.last = job.tool.clone();
    match world.call(&job) {
        Ok((answer, label)) => {
            if label.is_some() { world.state.status = format!("AI client: {}", job.tool); }
            // A picture is sent when it is there.
            if job.tool != "screenshot" { let _ = job.reply.send(answer); }
            label
        }
        Err(what) => {
            world.state.mcp.waiting.push(Waiting { reply: job.reply, dropped: job.dropped,
                until: Instant::now() + Duration::from_secs(45), what });
            None
        }
    }
}

/// A client that does not know the newest tools sends their lists and numbers as text.
/// Read those as what the tool asks for.
fn as_described(tools: &[Value], tool: &str, args: &mut Value) {
    let Some(fields) = tools.iter().find(|t| t["name"] == tool).map(|t| &t["inputSchema"]["properties"]) else { return };
    for (name, value) in args.as_object_mut().into_iter().flatten() {
        let Some(read) = value.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()) else { continue };
        let kind = &fields[name.as_str()]["type"];
        let asks = |name: &str| kind == name || kind.as_array().is_some_and(|k| k.iter().any(|k| k == name));
        let fits = match &read {
            Value::Array(_) => asks("array"),
            Value::Object(_) => asks("object"),
            Value::Number(_) => (asks("number") || asks("integer")) && !asks("string"),
            Value::Bool(_) => asks("boolean"),
            _ => false,
        };
        if fits { *value = read; }
    }
}

fn picture(image: Image, view: Option<[u32; 4]>) -> Answer {
    let image = image.try_into_dynamic().map_err(|e| format!("No picture: {e}"))?;
    let (width, height) = (image.width(), image.height());
    let image = match view.map(|[l, t, r, b]| [l, t, r.min(width), b.min(height)]) {
        Some([left, top, right, bottom]) if left < right && top < bottom =>
            image.crop_imm(left, top, right - left, bottom - top),
        _ => image,
    };
    if image.width() < 16 || image.height() < 16 {
        return Err(format!("The window shows no picture ({width} x {height} pixels). Is it minimised?"));
    }
    let image = if image.width() > 1280 { image.thumbnail(1280, 1280) } else { image };
    png(&image.to_rgb8())
}

fn png(image: &image::RgbImage) -> Answer {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| format!("No picture: {e}"))?;
    Ok(vec![json!({"type": "image", "data": base64(bytes.get_ref()), "mimeType": "image/png"})])
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for part in bytes.chunks(3) {
        let word = part.iter().fold(0u32, |w, &b| w << 8 | u32::from(b)) << (8 * (3 - part.len()));
        for n in 0..4 {
            out.push(if n <= part.len() { LETTERS[(word >> (18 - 6 * n) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_padded() {
        assert_eq!(["", "f", "fo", "foo", "foob"].map(|t| base64(t.as_bytes())), ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }

    #[test]
    fn a_picture_shows_only_the_view() {
        use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
        let window = |side| Image::new_fill(Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            TextureDimension::D2, &[1, 2, 3, 255], TextureFormat::Bgra8UnormSrgb, Default::default());
        let size = |answer: Answer| {
            let png = answer.unwrap()[0]["data"].as_str().unwrap()[..32].to_owned();
            // Width and height are bytes 16 to 24 of a PNG.
            let bits = png.bytes().fold(Vec::new(), |mut out, c| {
                let v = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".iter().position(|&l| l == c).unwrap();
                out.extend((0..6).rev().map(|n| v >> n & 1));
                out
            });
            let number = |at: usize| bits[at * 8..at * 8 + 32].iter().fold(0, |n, b| n << 1 | b);
            (number(16), number(20))
        };
        assert_eq!(size(picture(window(200), Some([20, 30, 120, 90]))), (100, 60));
        assert_eq!(size(picture(window(200), Some([20, 30, 900, 900]))), (180, 170));
        assert_eq!(size(picture(window(200), None)), (200, 200));
        assert!(picture(window(1), None).is_err());
    }

    fn flat() -> Heights { area_ops::disc(Vec2::ZERO, 60.0).into_iter().map(|k| (k, 10.0)).collect() }

    #[test]
    fn a_road_runs_evenly_between_its_heights() {
        let args = json!({"action": "set_height", "points": [[-40, 0, 0], [40, 0, 20]], "radius": 10, "core": 0.5});
        let new = reshape(&flat(), &Spot::read(&args).unwrap(), &args).unwrap();
        assert!((new[&(0, 0)] - 10.0).abs() < 1e-3 && (new[&(10, 0)] - 15.0).abs() < 1e-3, "{:?}", new[&(10, 0)]);
        assert!(!new.contains_key(&(0, 6)), "outside of the radius");
    }

    #[test]
    fn a_grid_becomes_ground_with_a_slope() {
        let ground = from_grid(&json!({"min_x": 0, "min_z": 0, "step": 8, "rows": [[0, 8, 16], [0, 8, 16], [4, 12, 20]]})).unwrap();
        assert_eq!(ground.len(), 81);
        assert_eq!((ground[&(0, 0)], ground[&(1, 0)], ground[&(8, 8)]), (0.0, 2.0, 20.0));
        assert!(from_grid(&json!({"min_x": 0, "min_z": 0, "step": 8, "rows": [[0, 8], [0]]})).is_err());
    }

    #[test]
    fn hills_fade_out_and_wrong_calls_say_why() {
        let args = json!({"action": "raise", "points": [[0, 0]], "radius": 20, "amount": 8});
        let line = Spot::read(&args).unwrap();
        let new = reshape(&flat(), &line, &args).unwrap();
        assert_eq!(new[&(0, 0)], 18.0);
        assert!(new[&(8, 0)] > 10.0 && new[&(8, 0)] < new[&(4, 0)]);
        let smooth = json!({"action": "smooth", "points": [[0, 0]], "radius": 30});
        let soft = reshape(&[(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].map(|k| (k, if k == (0, 0) { 9.0 } else { 0.0 })).into(), &Spot::read(&smooth).unwrap(), &smooth).unwrap();
        assert!(soft[&(0, 0)] < 5.0);
        for mut wrong in [json!({"action": "raise", "radius": 20}), json!({"action": "set_height", "radius": 20}),
            json!({"action": "raise", "radius": 9000, "amount": 1}), json!({"action": "dig", "radius": 20})] {
            wrong["points"] = json!([[0, 0]]);
            assert!(Spot::read(&wrong).and_then(|spot| reshape(&flat(), &spot, &wrong)).is_err(), "{wrong}");
        }
        assert!(Line::read(&json!({"points": [["a", 1]]})).is_err());
        assert!(Line::read(&json!({"points": [[0, 0], [9000, 9000]]})).unwrap().range(10.0).is_err());
    }

    #[test]
    fn a_mask_lifts_the_ground_in_its_shape() {
        let path = std::env::temp_dir().join(format!("paraworld-height-mask-{}.png", std::process::id()));
        image::GrayImage::from_fn(20, 20, |x, _| image::Luma([if x < 10 { 0 } else { 255 }])).save(&path).unwrap();
        let args = json!({"action": "raise", "amount": 4, "mask": path.to_str(), "stamps": [[0, 0, 40]]});
        let new = reshape(&flat(), &Spot::read(&args).unwrap(), &args).unwrap();
        assert!((new[&(6, 0)] - 14.0).abs() < 1e-3 && !new.contains_key(&(-6, 0)) && !new.contains_key(&(12, 0)), "right half only");
        assert!(Spot::read(&json!({"mask": path.to_str(), "stamps": [[0, 0, 40]], "points": [[0, 0]], "radius": 5})).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lists_and_numbers_sent_as_text_are_read() {
        let mut args = json!({"texture": "7", "mask": "[\"a\", \"b\"]", "stamps": "[[1, 2, 30]]", "strength": "0.5", "make_room": "true", "mode": "paint"});
        as_described(&list(), "paint_texture", &mut args);
        assert_eq!(args, json!({"texture": 7, "mask": ["a", "b"], "stamps": [[1, 2, 30]], "strength": 0.5, "make_room": true, "mode": "paint"}));
        let mut args = json!({"mask": "zug_lang_1", "query": "12"});
        as_described(&list(), "paint_texture", &mut args);
        assert_eq!(args["mask"], "zug_lang_1");
        let mut named = json!({"query": "12"});
        as_described(&list(), "list_textures", &mut named);
        assert_eq!(named["query"], "12", "a name made of digits stays a name");
    }

    #[test]
    fn every_tool_has_a_schema_with_its_required_fields() {
        for tool in list() {
            for name in tool["inputSchema"]["required"].as_array().unwrap() {
                assert!(tool["inputSchema"]["properties"].get(name.as_str().unwrap()).is_some(), "{tool}");
            }
        }
    }
}
