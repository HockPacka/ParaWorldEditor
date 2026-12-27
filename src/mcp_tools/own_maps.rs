//! `.ParaT` maps for AI clients: open a map folder, add tiles, let scenes grow on textures.
use std::path::Path;

use bevy::prelude::Vec2;
use serde_json::{Value, json};
use wildstar_formats::zone::ZoneTileCoords;

use super::shape::given;
use super::{Await, World, id, place, tool, within};
use crate::own_materials::{self, Plant, PlantSet, PLANTS, SETS};

pub fn add_to(tools: &mut Vec<Value>) {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let at = tools.iter().position(|t| t["name"] == "open_zone").map_or(tools.len(), |i| i + 1);
    tools.splice(at..at, [
        tool("open_own_map", "Open a .ParaT map folder (the one with map.parat.json) with all its tiles and wait for the ground.",
            json!({"folder": s("Full path of the folder")}), &["folder"], false, false),
        tool("add_tile", "Add a tile of 512 m to the open .ParaT map. It has to touch a tile along an edge and joins the ground there. \
            Written at once, not part of undo.", json!({"x": n("Any place in the new tile"), "z": n("Any place in the new tile")}), &["x", "z"], false, false),
        tool("set_plants", "Let scenes of the Godot project grow on a texture of the open .ParaT map, wherever it lies on top. Replaces one of its four \
            sets, is written to the map folder at once and is not part of undo. An empty list removes the set.", json!({
            "texture": i("Id from list_textures"), "set": i("1 to 4, default 1; the first is what grows without painting"),
            "density": n("Plants on 100 m2, 0.1 to 780, default 50"), "max_slope": n("Steepest ground in degrees, 0 = any, default 45"),
            "plants": {"type": "array", "maxItems": PLANTS, "items": {"type": "object", "required": ["model"], "properties": {
                "model": s("res:// path from find_models"), "share": n("How often compared to the others, default 1"),
                "min_scale": n("Default 0.8"), "max_scale": n("Default 1.2"), "tilt": {"type": "boolean", "description": "Lean with the ground"}}}}}),
            &["texture", "plants"], false, true),
        tool("list_kits", "Building kits among the scenes of the Godot project: folders whose scenes join each other in the maps of that project.",
            json!({"query": s("Only names holding these words")}), &[], true, false),
        tool("kit_joints", "How other scenes join this one, learned from the maps of the Godot project and the saved .ParaT map. offset is in metres in the \
            frame of the scene at scale 1, yaw in degrees against it, count how often.", json!({"model": s("res:// path"),
            "query": s("Only scenes holding these words")}), &["model"], true, false),
    ]);
}

pub fn is_mine(name: &str) -> bool { matches!(name, "add_tile" | "set_plants" | "list_kits" | "kit_joints") }

impl World<'_, '_, '_, '_, '_> {
    pub(super) fn open_own_map(&mut self, args: &Value) -> Result<Await, String> {
        if !self.client.ready() { return Err(format!("The client files are not ready: {}", self.client.status)); }
        if self.unsaved() { return Err("There are unsaved changes in the open map. Save them first, or ask the user.".into()); }
        let folder = Path::new(args["folder"].as_str().unwrap_or_default());
        if !folder.is_absolute() || !folder.join("map.parat.json").is_file() { return Err("That folder holds no map.parat.json".into()); }
        crate::file_menu::open_own(self.state, self.paint, self.client, folder)?;
        Ok(Await::Ground { zone: self.state.own_map.as_ref().map(|m| m.name.clone()), at: None })
    }

    pub(super) fn own_map_call(&mut self, name: &str, args: &Value) -> Result<String, String> {
        if name == "add_tile" {
            let at: Vec2 = place(args)?;
            return crate::own_map::add_tile(self.streaming, self.edit, ZoneTileCoords::from_world_pos(at.x, at.y));
        }
        if name == "list_kits" || name == "kit_joints" {
            let words = args["query"].as_str().unwrap_or_default().to_lowercase();
            let holds = |text: &str| words.split_whitespace().all(|w| text.to_lowercase().contains(w));
            self.props.edit.kits.tick(self.client);
            if self.props.edit.kits.learning() { return Err("The connections are being learned, ask again in a few seconds".into()); }
            let links = self.props.edit.kits.links();
            if name == "list_kits" {
                if own_materials::folder().is_none() { return Err("Open a .ParaT map first".into()); }
                return Ok(json!(crate::own_kits::kits(&crate::godot_project::paths(false), links).into_iter().filter(|k| holds(&k.0)).map(|(kit, scenes)|
                    json!({"folder": kit, "scenes": scenes.iter().map(|s| json!({"model": s, "joined_by": links.joining(s).count()})).collect::<Vec<_>>()}))
                    .collect::<Vec<_>>()).to_string());
            }
            let model = args["model"].as_str().unwrap_or_default();
            if crate::godot_project::scene(model).is_none() { return Err(format!("No scene {model:?}, see list_kits")); }
            return Ok(json!(links.joining(model).filter(|j| holds(j.0)).map(|(other, found)| json!({"model": other, "places": found.iter().map(|l| {
                let (yaw, pitch, roll) = l.turn.to_euler(bevy::prelude::EulerRot::YXZ);
                let round = |v: f32| (v * 1000.0).round() / 1000.0;
                let mut place = json!({"offset": l.offset.to_array().map(round), "yaw": round(yaw.to_degrees()), "count": l.count});
                if pitch.abs().max(roll.abs()) > 0.01 { place["pitch"] = json!(round(pitch.to_degrees())); place["roll"] = json!(round(roll.to_degrees())); }
                place
            }).collect::<Vec<_>>()})).collect::<Vec<_>>()).to_string());
        }
        let texture = id(&args["texture"], "texture")?;
        if !own_materials::settings().iter().any(|s| s.id == texture) {
            return Err(format!("{texture} is no texture of an open .ParaT map"));
        }
        let slot = within(args, "set", 1.0, 1.0, SETS as f32)? as usize - 1;
        let plants = args["plants"].as_array().filter(|p| p.len() <= PLANTS).ok_or("plants has to be a list of up to 6")?;
        let plants = plants.iter().map(|p| {
            let asset = p["model"].as_str().unwrap_or_default().to_owned();
            if crate::godot_project::scene(&asset).is_none() { return Err(format!("No scene {asset:?}, see find_models")); }
            let min_scale = within(p, "min_scale", 0.8, 0.01, 20.0)?;
            Ok(Plant { asset, uid: String::new(), weight: within(p, "share", 1.0, 0.0, 1000.0)?, min_scale,
                max_scale: within(p, "max_scale", min_scale.max(1.2), min_scale, 20.0)?, align: p["tilt"] == true })
        }).collect::<Result<Vec<_>, String>>()?;
        let mut sets = own_materials::plant_sets(texture);
        sets[slot] = (!plants.is_empty()).then_some(PlantSet { density: within(args, "density", 50.0, 0.1, 780.0)? * 10.24,
            max_slope: if given(args, "max_slope") { within(args, "max_slope", 45.0, 0.0, 90.0)? } else { 45.0 }, plants });
        crate::plants_ui::store(texture, &sets)?;
        Ok("Stored in the map folder".into())
    }
}
