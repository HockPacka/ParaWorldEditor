//! What makes a map complete, for AI clients: new maps, regions (WorldZones) with
//! their music and sky, the minimap, and creatures in groups.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Mutex;
use std::sync::mpsc::channel;

use bevy::prelude::*;
use serde_json::{Value, json};
use wildstar_formats::area::zone_write::{CellAssign, Corner, mixed};

use super::objects::Spots;
use crate::strew::Kind;
use super::shape::{Done, given, only, region, with_place};
use super::{Await, World, holds, id, needed_or, place, png, query, text, tool, within};
use crate::area_ops::{self, Key};
use crate::mcp::Answer;

/// Creatures one call may place or delete.
const MOST: usize = 60;

pub fn add_to(tools: &mut Vec<Value>) {
    let n = |about: &str| json!({"type": "number", "description": about});
    let i = |about: &str| json!({"type": "integer", "description": about});
    let s = |about: &str| json!({"type": "string", "description": about});
    let pair = |about: &str| json!({"type": "array", "minItems": 2, "maxItems": 2, "items": {"type": "number"}, "description": about});
    let mut put = |after: &str, new: Vec<Value>| {
        let at = tools.iter().position(|t| t["name"] == after).map_or(tools.len(), |i| i + 1);
        tools.splice(at..at, new);
    };
    put("open_zone", vec![tool("create_map", "Make a new flat map in the game folder and open it. It becomes a world of client and server at once and \
        is not part of undo. Never replaces a map.", json!({
        "name": s("Name of the folder: letters, digits, _ and -"), "tiles_x": i("Tiles of 512 m along x, 1 to 8, default 2"), "tiles_z": i("Tiles along z, 1 to 8, default 2"),
        "height": n("Height of the ground, -900 to 3000, default 0; the game has a sea at about -1000"), "texture": i("Ground texture, id from list_textures"),
        "region": s("Shown name of the whole map, makes a region with it"), "sky": i("Id from list_skies, default a clear day")}), &["name", "texture"], false, false)]);
    put("list_skies", vec![
        tool("set_sky", "Give loaded ground a sky (light, fog, weather): all of it, one region, or a place. One undo step. Skies are kept every 32 m \
            and fade into each other.", with_place(json!({"sky": i("Id from list_skies"), "region": i("Instead of a place: id from list_regions, with its sub regions"),
            "fade": n("Metres inside the edge over which it comes in, 0 to 300, default 64"),
            "strength": n("0 to 1, default 1: less mixes it with the sky that is there")})), &["sky"], false, true),
        tool("list_regions", "Regions, the named zones and sub zones of the game: those on the loaded ground with their size, or all that match query.",
            json!({"query": s("Words of the name; looks through the whole game")}), &[], true, false),
        tool("create_region", "Make a region or sub region with a name, then lay it on the ground with paint_region. Written to the game folder at once, not part of undo.",
            json!({"name": s("Shown when a player walks in"), "parent": i("Region it belongs to, for a sub region")}), &["name"], false, false),
        tool("paint_region", "Lay a region on the ground, one undo step. A 32 m cell holds four.", with_place(json!({"region": i("Id from list_regions or create_region")})), &["region"], false, false),
        tool("list_music", "Music and ambience, named after the regions that use it.", json!({"query": s("Words of a region name, for example whitevale")}), &[], true, false),
        tool("set_region_music", "Give a region music and ambience. Changes it wherever the region is used, is written at once and is not part of undo; meant for own regions.",
            json!({"region": i("Id from list_regions"), "music": i("Id from list_music, 0 for none of its own")}), &["region", "music"], false, true),
    ]);
    put("save", vec![tool("bake_minimap", "Draw the minimap of the open map from its saved tiles, and show it. Save first.", json!({
        "world_map": i("Also make the large map (key M), for this region")}), &[], false, false)]);
    put("place_npc", vec![
        tool("place_npcs", "Place a group of creatures, at given places or spread over ground that fits. Saved on the server at once, not part of undo; \
            the answer holds the ids for delete_npcs.", with_place(json!({
            "places": {"type": "array", "minItems": 1, "maxItems": MOST, "description": "Exact places, instead of area, outline or points", "items": {"type": "object", "required": ["creature", "x", "z"],
                "properties": {"creature": i("Id from find_creatures"), "x": n(""), "z": n(""), "yaw": n("Degrees, 0 looks to -z, 90 to -x"), "level": i("1 to 50")}}},
            "creatures": {"type": "array", "minItems": 1, "maxItems": 20, "description": "What to spread", "items": {"type": "object", "required": ["creature"],
                "properties": {"creature": i("Id from find_creatures"), "share": n("How often compared to the others, default 1")}}},
            "count": i("At most this many, 1 to 60, default 8"), "spacing": n("Metres between two of them, 2 to 200, default 8"),
            "level": pair("[lowest, highest], default [10, 10]"), "look_at": pair("Place [x, z] they face, such as a fire; else each its own way"),
            "clumps": n("0 even to 1 in groups, default 0"), "clump_size": n("Metres of a group, 8 to 300, default 50"), "only": only(),
            "water": {"type": "string", "enum": ["avoid", "only", "ignore"], "description": "Default avoid"},
            "ignore_objects": s("Words in the path of objects they may stand under, such as tree; all for every object"),
            "seed": n("Another number gives another pattern")})), &[], false, false)]);
    put("delete_npc", vec![tool("delete_npcs", "Delete several NPCs from the server. Cannot be undone.", json!({
        "ids": {"type": "array", "minItems": 1, "maxItems": MOST, "items": {"type": "integer"}, "description": "From list_npcs or place_npcs"}}), &["ids"], false, true)]);
}

/// Whether a tool is one of these that answer at once.
pub fn is_mine(name: &str) -> bool {
    matches!(name, "set_sky" | "list_regions" | "create_region" | "paint_region" | "list_music" | "set_region_music")
}

/// The cells of a tile whose corners get a sky. `share` tells how much of it a place gets.
fn sky_corners(area: &wildstar_formats::area::RawArea, low: Vec2, sky: u32, share: &dyn Fn(Key) -> f32) -> BTreeMap<usize, CellAssign> {
    let mut cells = BTreeMap::new();
    for (index, cell) in area.cells.iter().enumerate() {
        let Some(cell) = cell else { continue };
        let now = cell.sky_ids().zip(cell.sky_weights());
        let mut corners: [Option<Corner>; 4] = [None; 4];
        for (n, corner) in corners.iter_mut().enumerate() {
            let at = low + Vec2::new((index % 16 + n % 2) as f32, (index / 16 + n / 2) as f32) * 32.0;
            let share = share(area_ops::key(at));
            if share > 0.0 { *corner = Some(mixed(now.map(|(ids, weights)| (ids[n], weights[n])), sky, share)); }
        }
        if corners.iter().any(Option::is_some) { cells.insert(index, CellAssign { corners, ..Default::default() }); }
    }
    cells
}

/// The turn that lets a creature at `at` face `to`.
fn facing(at: Vec2, to: Vec2) -> f32 { let way = to - at; (-way.x).atan2(-way.y) }

impl World<'_, '_, '_, '_, '_> {
    /// Make the files of a new map. Returns its name.
    pub(super) fn create_map(&mut self, args: &Value) -> Result<String, String> {
        if !self.client.ready() { return Err(format!("The client files are not ready: {}", self.client.status)); }
        if self.unsaved() { return Err("There are unsaved changes in the open map. Save them first, or ask the user.".into()); }
        if crate::play::syncing() { return Err("The last save is still being handed to client and server, try again in a moment".into()); }
        let game = crate::debug_client::folder().ok_or("The editor has no game folder yet (File > Game folder)")?;
        let count = |name: &str| -> Result<u8, String> { Ok(within(args, name, 2.0, 1.0, 8.0)? as u8) };
        let texture = id(&args["texture"], "texture")?;
        self.known(&[texture])?;
        let mut options = crate::new_area::Options { map_name: args["name"].as_str().unwrap_or_default().trim().to_owned(),
            tiles_x: count("tiles_x")?, tiles_z: count("tiles_z")?, start_height: within(args, "height", 0.0, -900.0, 3000.0)?,
            world_layer_id: texture, map_folder: game.join("Map").to_string_lossy().into_owned(),
            zone_name: args["region"].as_str().unwrap_or_default().trim().to_owned(), ..Default::default() };
        options.validate()?;
        if given(args, "sky") { options.sky_id = self.sky(args)?; }
        self.streaming.refresh_available_maps(self.client);
        let taken = self.streaming.available_maps.iter().any(|m| m.eq_ignore_ascii_case(&options.map_name));
        if taken || game.join("Map").join(&options.map_name).exists() { return Err(format!("There is already a map {}", options.map_name)); }
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        crate::new_area::prepare_zone(&mut options, Some(&index))?;
        options.create()?;
        self.state.zone_sky.reload();
        self.streaming.refresh_available_maps(self.client);
        // Makes it a world of client and server.
        crate::play::sync_in_background();
        Ok(options.map_name)
    }

    fn sky(&mut self, args: &Value) -> Result<u32, String> {
        let sky = id(&args["sky"], "sky")?;
        let index = self.client.index.as_ref().ok_or("The client files are not ready")?;
        let known = crate::zone_sky::sky_choices(&mut self.state.zone_sky, Some(index)).ok_or("No skies found")?.any(|s| s.0 == sky);
        if known { Ok(sky) } else { Err(format!("No sky {sky}, see list_skies")) }
    }

    /// The name of a region, or an error when there is none.
    fn region_name(&mut self, region: u32) -> Result<String, String> {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        self.state.zone_sky.zones(&index)?.find(|z| z.0 == region).map(|z| z.2.to_owned()).ok_or_else(|| format!("No region {region}, see list_regions"))
    }

    /// The regions on the loaded ground, each with the points of the 2 m grid it covers.
    fn regions_here(&self, wanted: Option<&BTreeSet<u32>>) -> HashMap<u32, Vec<Key>> {
        let mut found: HashMap<u32, Vec<Key>> = HashMap::new();
        for (coords, tile) in &self.streaming.loaded_tiles {
            let low = Vec2::from_array(coords.world_origin());
            for (index, cell) in tile.raw_area.cells.iter().enumerate() {
                let Some(cell) = cell else { continue };
                let Some(ids) = cell.zones() else { continue };
                if wanted.is_some_and(|w| !ids.iter().any(|id| w.contains(id))) { continue; }
                let corner = area_ops::key(low + Vec2::new((index % 16) as f32, (index / 16) as f32) * 32.0);
                // The far edges too, for what lies at the end of the map.
                for z in 0..=16 { for x in 0..=16 {
                    let id = cell.zone_id_at((x * 4).min(63), (z * 4).min(63)).unwrap_or(ids[0]);
                    if id == 0 || wanted.is_some_and(|w| !w.contains(&id)) { continue; }
                    if wanted.is_none() && (x == 16 || z == 16) { continue; }
                    found.entry(id).or_default().push((corner.0 + x as i32, corner.1 + z as i32));
                } }
            }
        }
        found
    }

    fn set_sky(&mut self, args: &Value) -> Answer {
        let sky = self.sky(args)?;
        if !self.zone() { return Err("Open a zone first".into()); }
        let fade = within(args, "fade", 64.0, 0.0, 300.0)?;
        let strength = within(args, "strength", 1.0, 0.01, 1.0)?;
        let by_place = ["area", "outline", "points"].iter().any(|n| given(args, n));
        let points: Option<HashSet<Key>> = if given(args, "region") {
            if by_place { return Err("Give either region or a place".into()); }
            let region = id(&args["region"], "region")?;
            self.region_name(region)?;
            let family = self.state.zone_sky.zone_facts().map(|c| c.family(region)).unwrap_or_default();
            let points: HashSet<Key> = self.regions_here(Some(&family)).into_values().flatten().collect();
            if points.is_empty() { return Err(format!("Region {region} is not on the loaded ground")); }
            Some(points)
        } else if by_place { Some(region(args)?) } else { None };
        let weights = points.as_ref().map(|p| area_ops::weights(p, fade));
        // At the end of the map there is nothing to fade towards.
        let map = self.streaming.active_map.as_ref().map(|m| m.tiles.keys().copied().collect::<HashSet<_>>()).unwrap_or_default();
        let (low, high) = map.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), t| {
            let at = Vec2::from_array(t.world_origin());
            (a.min(at), b.max(at + 512.0))
        });
        let share = |key: Key| -> f32 {
            let Some(weights) = &weights else { return 1.0 };
            let Some(&here) = weights.get(&key) else { return 0.0 };
            let at = area_ops::world(key);
            let edge = (at - low).min(high - at).min_element();
            if edge >= fade { return here; }
            // The distance to the edge of the place is the one of the nearest point further in.
            let inward = at.clamp(low + fade, high - fade);
            weights.get(&area_ops::key(inward)).map_or(here, |w| here.max(*w))
        };
        let tiles: Vec<_> = self.streaming.loaded_tiles.iter().map(|(c, t)| (Vec2::from_array(c.world_origin()), t.path.clone(), t.raw_area.clone())).collect();
        let open = std::path::PathBuf::from(&self.state.area_path);
        let (mut cells, mut count) = (0, 0);
        for (low, path, area) in tiles {
            let bound = path == open && self.streaming.bound_tile.is_some();
            let area = if bound { self.loaded.tile.as_ref().unwrap_or(&area) } else { &area };
            let changes = if weights.is_none() && strength == 1.0 {
                (0..256).filter(|&i| area.cells[i].is_some()).map(|i| (i, CellAssign { sky: Some(sky), ..Default::default() })).collect()
            } else { sky_corners(area, low, sky, &|key| share(key) * strength) };
            if changes.is_empty() { continue; }
            cells += changes.len();
            count += 1;
            let after = self.state.zone_sky.set_cells(&path, area, changes)?;
            self.streaming.replace_area(&path, &after);
            if bound { self.loaded.tile = Some(after); }
        }
        if cells == 0 { return Err("The place is too small: skies are kept every 32 m".into()); }
        self.state.sky_unsaved = true;
        let rest = map.len().saturating_sub(self.streaming.loaded_tiles.len());
        let note = if rest > 0 { format!(" {rest} tile(s) of the map are not loaded and stay as they are; use set_camera there and repeat.") } else { String::new() };
        text(format!("Sky {sky} set on {cells} cells of {count} tiles.{note}"))
    }

    fn list_regions(&mut self, args: &Value) -> Answer {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let here = self.regions_here(None);
        let all: Vec<(u32, u32, String)> = self.state.zone_sky.zones(&index)?.map(|z| (z.0, z.1, z.2.to_owned())).collect();
        let kits = self.state.zone_sky.zone_facts().map(|c| c.kits.clone()).unwrap_or_default();
        let words = query(args).trim().to_owned();
        let mut found: Vec<_> = all.into_iter().filter(|z| if words.is_empty() { here.contains_key(&z.0) } else { holds(&z.2, &words) }).collect();
        found.sort_by_key(|z| std::cmp::Reverse(here.get(&z.0).map_or(0, Vec::len)));
        text(json!({"found": found.len(), "regions": found.iter().take(60).map(|(id, parent, name)| {
            let mut told = json!({"id": id, "name": name, "parent": parent, "music": kits.get(id)});
            if let Some((points, (low, high))) = here.get(id).and_then(|p| Some((p, area_ops::bounds(p)?))) {
                let (low, high) = (area_ops::world(low), area_ops::world(high));
                told["square_metres"] = json!(points.len() * 4);
                told["within"] = json!([low.x, low.y, high.x + 2.0, high.y + 2.0]);
            }
            told
        }).collect::<Vec<_>>()}))
    }

    fn create_region(&mut self, args: &Value) -> Answer {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let game = crate::debug_client::folder().ok_or("The editor has no game folder yet (File > Game folder)")?;
        let name = args["name"].as_str().unwrap_or_default().trim().to_owned();
        let parent = if given(args, "parent") { Some(id(&args["parent"], "parent")?).filter(|p| *p != 0) } else { None };
        if let Some(parent) = parent { self.region_name(parent)?; }
        if let Some(old) = self.state.zone_sky.zones(&index)?.find(|z| z.2.eq_ignore_ascii_case(&name) && z.1 == parent.unwrap_or(0)) {
            return Err(format!("There is already such a region, {}", old.0));
        }
        let new = self.state.zone_sky.add_zone(&index, &game, &name, parent)?;
        text(json!({"id": new, "name": name, "parent": parent, "note": "Lay it on the ground with paint_region"}))
    }

    fn paint_region(&mut self, args: &Value) -> Done {
        let zone = id(&args["region"], "region")?;
        let name = self.region_name(zone)?;
        let points = region(args)?;
        let some = points.iter().copied().find(|&k| self.ground(area_ops::world(k)).is_some()).or(points.iter().next().copied());
        self.workable(some.map(area_ops::world).unwrap_or_default())?;
        let (metres, full) = self.state.data.lay_zone(self.streaming, self.loaded, self.edit, zone, &points);
        if metres == 0 { return Err(if full > 0 { "The cells there already hold four regions".into() } else { "Nothing is loaded there".into() }); }
        Ok((text(json!({"region": name, "square_metres": metres, "cells_already_holding_four": full})), Some("AI: region painted")))
    }

    fn list_music(&mut self, args: &Value) -> Answer {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        crate::zone_sky::zone_names(&mut self.state.zone_sky, Some(&index)).ok_or("The zone tables could not be read")?;
        let words = query(args);
        // The names shown with a kit are only the first two of its users.
        let by_name: BTreeSet<u32> = self.state.zone_sky.zone_facts().into_iter().flat_map(|c| c.zone_names.iter()
            .filter(|(_, name)| holds(name, words)).filter_map(|(id, _)| c.shipped.get(id).copied())).collect();
        let mut found: Vec<_> = self.state.zone_sky.kits().iter().filter(|(id, names)| by_name.contains(id) || holds(names, words)).collect();
        // Without a name they tell nothing.
        found.sort_by_key(|(_, names)| names.trim().is_empty());
        text(json!({"found": found.len(), "music": found.iter().take(80).map(|(id, names)| json!({"id": id, "used_in": names})).collect::<Vec<_>>()}))
    }

    fn set_region_music(&mut self, args: &Value) -> Answer {
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let game = crate::debug_client::folder().ok_or("The editor has no game folder yet (File > Game folder)")?;
        let (zone, music) = (id(&args["region"], "region")?, id(&args["music"], "music")?);
        let name = self.region_name(zone)?;
        if music != 0 && !self.state.zone_sky.kits().iter().any(|k| k.0 == music) { return Err(format!("No music {music}, see list_music")); }
        let before = self.state.zone_sky.zone_facts().and_then(|c| c.kits.get(&zone).copied());
        crate::zone_content::set_music(&index, &game, zone, music)?;
        self.state.zone_sky.reload();
        text(json!({"region": name, "music": music, "before": before, "note": "Heard after a restart of the game"}))
    }

    /// Bakes on another thread and answers with the picture.
    pub(super) fn bake_minimap(&mut self, args: &Value) -> Result<Await, String> {
        let map = self.streaming.active_map.as_ref().map(|m| m.name.clone()).ok_or("Open a zone first")?;
        if self.unsaved() { return Err("There are unsaved changes; the minimap is drawn from the saved tiles, so save first".into()); }
        let index = self.client.index.clone().ok_or("The client files are not ready")?;
        let game = crate::debug_client::folder().ok_or("The editor has no game folder yet (File > Game folder)")?;
        let world = if given(args, "world_map") { let zone = id(&args["world_map"], "world_map")?; self.region_name(zone)?; Some(zone) } else { None };
        let area_path = self.state.area_path.clone();
        let (send, result) = channel();
        std::thread::spawn(move || {
            let work = || -> Answer {
                let folder = game.join("Map").join(&map);
                let count = crate::minimap::Baker::new(&index)?.bake_folder(&folder)?;
                if count == 0 { return Err("This map has no saved tile in the game folder yet".into()); }
                let large = world.map(|zone| crate::minimap::world_map(&area_path, Some(&index), Some(zone)));
                let mut answer = png(&together(&folder)?)?;
                let mut told = json!({"tiles": count, "note": "Shown in the game after the next Play"});
                match large {
                    Some(Ok(_)) => told["world_map"] = json!("made"),
                    Some(Err(error)) => told["world_map_failed"] = json!(error),
                    None => {}
                }
                answer.push(json!({"type": "text", "text": told.to_string()}));
                Ok(answer)
            };
            let _ = send.send(work());
        });
        Ok(Await::Work(Mutex::new(result)))
    }

    pub(super) fn place_npcs(&mut self, args: &Value) -> Answer {
        let level = match args["level"].as_array().map(|l| l.iter().filter_map(Value::as_u64).collect::<Vec<_>>()).as_deref() {
            None => (10, 10),
            Some(&[a, b]) if 1 <= a && a <= b && b <= 50 => (a as u32, b as u32),
            _ => return Err("level has to be [lowest, highest] within 1 to 50".into()),
        };
        let look = match args["look_at"].as_array().map(|p| p.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).as_deref() {
            None => None,
            Some(&[x, z]) => Some(Vec2::new(x as f32, z as f32)),
            _ => return Err("look_at has to be [x, z]".into()),
        };
        let known = |world: &Self, value: &Value| -> Result<u32, String> {
            let creature = id(value, "creature")?;
            if world.npcs.kinds().iter().any(|k| k.creature == creature) { Ok(creature) } else { Err(format!("No creature {creature}, see find_creatures")) }
        };
        // Creature, place, yaw and level; all checked before the first is written.
        let mut group: Vec<(u32, Vec2, f32, u32)> = Vec::new();
        let mut told = json!({});
        if let Some(places) = args["places"].as_array() {
            if given(args, "creatures") || ["area", "outline", "points"].iter().any(|n| given(args, n)) { return Err("Give either places, or creatures with a place to spread them".into()); }
            if !(1..=MOST).contains(&places.len()) { return Err(format!("places has to be a list of 1 to {MOST}")); }
            for one in places {
                let at = place(one)?;
                let yaw = if given(one, "yaw") { needed_or(one, "yaw", 0.0)?.to_radians() } else { look.map_or(0.0, |to| facing(at, to)) };
                group.push((known(self, &one["creature"])?, at, yaw, within(one, "level", level.0 as f32, 1.0, 50.0)? as u32));
            }
        } else {
            let spacing = within(args, "spacing", 8.0, 2.0, 200.0)?;
            let count = within(args, "count", 8.0, 1.0, MOST as f32)? as usize;
            let mut creatures = Vec::new();
            let mut kinds = Vec::new();
            for one in args["creatures"].as_array().filter(|c| (1..=20).contains(&c.len())).ok_or("Give places, or creatures as a list of 1 to 20")? {
                creatures.push(known(self, &one["creature"])?);
                kinds.push(Kind { model: String::new(), share: within(one, "share", 1.0, 0.001, 1000.0)?, scale: (1.0, 1.0), spacing, sink: 0.0, lean: 0.0, size: None });
            }
            let mut args = args.clone();
            for (name, default) in [("clumps", json!(0.0)), ("feather", json!(0.0)), ("clear", json!(1.0))] {
                if !given(&args, name) { args[name] = default; }
            }
            let taken = self.npcs.in_world().map(|n| (Vec2::new(n.position[0], n.position[2]), spacing)).collect();
            let Spots { chosen, room, blocked, .. } = self.spots(&args, &kinds, count, taken)?;
            if chosen.is_empty() { return Err(format!("No room was found; {blocked} places were taken by objects; use a smaller spacing or ignore_objects")); }
            if chosen.len() < count { told["note"] = json!("There is no more room for this spacing"); }
            told["fitting_square_metres"] = json!(room);
            for (kind, at, turn, luck) in chosen {
                let yaw = look.map_or(turn * std::f32::consts::TAU, |to| facing(at, to));
                group.push((creatures[kind], at, yaw, level.0 + (luck * (level.1 - level.0 + 1) as f32) as u32));
            }
        }
        let mut spots = Vec::new();
        for &(_, at, ..) in &group {
            let ground = self.ground(at).ok_or_else(|| format!("There is no loaded ground at {:.0}, {:.0}; nothing was placed", at.x, at.y))?;
            // 1 is what the panel uses without a region.
            let area = self.streaming.sample_sky_and_zone_at(at.x, at.y).1.filter(|&z| z != 0).unwrap_or(1);
            spots.push((Vec3::new(at.x, ground, at.y), area));
        }
        let mut ids = Vec::new();
        for ((creature, _, yaw, level), (at, area)) in group.into_iter().zip(spots) {
            match self.npcs.add(creature, at, area, yaw, level.min(50)) {
                Ok(id) => ids.push(json!({"id": id, "creature": creature, "x": at.x, "z": at.z, "level": level.min(50)})),
                Err(error) => return Err(format!("{error}. Already placed: {}", json!(ids))),
            }
        }
        told["placed"] = json!(ids.len());
        told["npcs"] = json!(ids);
        told["message"] = json!(self.npcs.saved_text());
        text(told)
    }

    pub(super) fn delete_npcs(&mut self, args: &Value) -> Answer {
        let ids = args["ids"].as_array().filter(|i| (1..=MOST).contains(&i.len())).ok_or_else(|| format!("ids has to be a list of 1 to {MOST}"))?
            .iter().map(|v| id(v, "ids")).collect::<Result<BTreeSet<_>, _>>()?;
        if let Some(wrong) = ids.iter().find(|&&id| !self.npcs.in_world().any(|n| n.id == id)) { return Err(format!("No NPC {wrong} on this map; nothing was deleted")); }
        let mut names = Vec::new();
        for id in ids {
            match self.npcs.remove(id, self.commands) {
                Ok(name) => names.push(name),
                Err(error) => return Err(format!("{error}. Already deleted: {}", names.join(", "))),
            }
        }
        text(format!("{} deleted: {}. {}", names.len(), names.join(", "), self.npcs.saved_text()))
    }

    pub(super) fn map_call(&mut self, name: &str, args: &Value) -> Done {
        let answer = match name {
            "paint_region" => return self.paint_region(args),
            "set_sky" => return Ok((Ok(self.set_sky(args)?), Some("AI: sky"))),
            "list_regions" => self.list_regions(args),
            "create_region" => self.create_region(args),
            "list_music" => self.list_music(args),
            _ => self.set_region_music(args),
        };
        Ok((Ok(answer?), None))
    }
}

/// The baked tiles of a folder as one picture, at most about 1000 pixels wide.
fn together(folder: &std::path::Path) -> Result<image::RgbImage, String> {
    let mut tiles = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let Some(code) = name.strip_suffix(".tex").and_then(|n| n.rsplit('.').next()).filter(|c| c.len() == 4) else { continue };
        let (Ok(z), Ok(x)) = (u32::from_str_radix(&code[..2], 16), u32::from_str_radix(&code[2..], 16)) else { continue };
        tiles.push((x, z, entry.path()));
    }
    let (Some(left), Some(right), Some(top), Some(bottom)) = (tiles.iter().map(|t| t.0).min(), tiles.iter().map(|t| t.0).max(),
        tiles.iter().map(|t| t.1).min(), tiles.iter().map(|t| t.1).max()) else { return Err("No minimap was written".into()) };
    let across = (right - left + 1).max(bottom - top + 1);
    let side = (1000 / across).clamp(8, 512);
    let mut sheet = image::RgbImage::new((right - left + 1) * side, (bottom - top + 1) * side);
    for (x, z, path) in tiles {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let picture = wildstar_formats::tex::decode_tex(&bytes, side.next_power_of_two() as usize)?;
        for v in 0..side { for u in 0..side {
            let (px, py) = ((u as usize * picture.width) / side as usize, (v as usize * picture.height) / side as usize);
            let at = (py * picture.width + px) * 4;
            sheet.put_pixel((x - left) * side + u, (z - top) * side + v, image::Rgb([picture.rgba[at], picture.rgba[at + 1], picture.rgba[at + 2]]));
        } }
    }
    Ok(sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::{RawArea, builder::AreaBuilder};

    #[test]
    fn a_sky_fades_in_and_neighbouring_cells_agree() {
        let area = RawArea::from_bytes(AreaBuilder::flat(0.0, 0).build().unwrap()).unwrap();
        let base = (0..256).map(|i| (i, CellAssign { sky: Some(5), ..Default::default() })).collect();
        let area = RawArea::from_bytes(area.with_zone_sky(&base).unwrap()).unwrap();
        // All of it from x = 96, half at 64, none before.
        let share = |key: Key| ((key.0 as f32 * 2.0 - 32.0) / 64.0).clamp(0.0, 1.0);
        let cells = sky_corners(&area, Vec2::ZERO, 9, &share);
        assert!(!cells.contains_key(&0) && cells.contains_key(&1));
        let after = RawArea::from_bytes(area.with_zone_sky(&cells).unwrap()).unwrap();
        let corner = |cell: usize, n: usize| { let c = after.cells[cell].as_ref().unwrap(); (c.sky_ids().unwrap()[n], c.sky_weights().unwrap()[n]) };
        assert_eq!(corner(1, 1), corner(2, 0));
        assert_eq!(corner(1, 1), corner(17, 1));
        assert_eq!(corner(1, 0).0[3], 5);
        assert_eq!(corner(3, 0), ([0, 0, 0, 9], [0, 0, 0, 255]));
        assert_eq!(corner(1, 1).1.iter().map(|&w| u32::from(w)).sum::<u32>(), 255);
    }

    #[test]
    fn every_tool_is_listed_once() {
        let names: Vec<String> = super::super::list().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect();
        assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len());
        for name in ["create_map", "set_sky", "list_regions", "create_region", "paint_region", "list_music", "set_region_music", "bake_minimap", "place_npcs", "delete_npcs"] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
    }
}
