//! NPCs of a Bezgelor server. It reads `creature_spawns.json` from its data folder when
//! there is one, and its own copy otherwise. The editor leaves the server alone: it keeps
//! its changes in `paraworld_npcs.json` in the data folder and writes the merged
//! `creature_spawns.json` beside it, in the background. Removing both undoes everything.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::npc_data::Npc;
use crate::npc_write::Spawn;

const STAT_HEALTH: u32 = 0;
const STAT_LEVEL: u32 = 10;
/// Creatures placed by the editor start here, above the numbers given to the server's own.
const OWN_IDS: u32 = 1_000_000;

#[derive(Clone, Debug, PartialEq)]
struct Files {
    /// The server's own data, only read.
    designed: PathBuf,
    /// Its data folder outside the program.
    data: PathBuf,
}

/// The server's own data in a checkout or in a release.
pub fn designed_data(folder: &Path) -> Option<PathBuf> {
    let checkout = folder.join("apps").join("bezgelor_data");
    let released = std::fs::read_dir(folder.join("lib")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("bezgelor_data-")));
    std::iter::once(checkout).chain(released).map(|p| p.join("priv").join("data")).find(|p| p.is_dir())
}

impl Files {
    fn find(folder: &Path) -> Result<Self, String> {
        let designed = designed_data(folder)
            .ok_or_else(|| format!("{} holds no Bezgelor data (apps/bezgelor_data/priv/data)", folder.display()))?;
        // The same order as tools/bezgelor_sync.py and the server itself.
        let share = || std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".local").join("share")))
            .map(|p| p.join("bezgelor").join("data"));
        // Without a setting an extraction in the server's own folder is found too.
        let extracted = |data: &PathBuf| ["creatures.json", "quests.json", "Spell4Effects.json"].iter()
            .all(|n| data.join(n).is_file());
        let data = crate::debug_client::server_setting("data").map(PathBuf::from)
            .or_else(|| std::env::var_os("BEZGELOR_DATA_DIR").map(PathBuf::from))
            .or_else(|| share().into_iter().chain([folder.join("data")]).find(extracted))
            .or_else(share).ok_or("Bezgelor's data folder was not found")?;
        Ok(Self { designed, data })
    }

    fn edits(&self) -> PathBuf { self.data.join("paraworld_npcs.json") }
    fn merged(&self) -> PathBuf { self.data.join("creature_spawns.json") }
    /// A `creature_spawns.json` the user had there before the editor's first change.
    fn kept(&self) -> PathBuf { self.data.join("creature_spawns.before_paraworld.json") }

    /// The spawns without the editor's changes.
    fn base(&self) -> PathBuf {
        if self.kept().is_file() {
            self.kept()
        } else if self.merged().is_file() && !self.edits().is_file() {
            self.merged()
        } else {
            self.designed.join("creature_spawns.json")
        }
    }
}

/// The spawn file; the spawns stay text, so what is not changed is written as it was.
#[derive(Deserialize, Serialize)]
struct SpawnFile<'a> {
    #[serde(borrow)]
    zone_spawns: Vec<Zone<'a>>,
}

#[derive(Deserialize, Serialize)]
struct Zone<'a> {
    world_id: u32,
    #[serde(default)]
    zone_name: String,
    #[serde(borrow, default)]
    creature_spawns: Vec<&'a RawValue>,
    #[serde(borrow, default)]
    object_spawns: Vec<&'a RawValue>,
    #[serde(borrow, default)]
    resource_spawns: Vec<&'a RawValue>,
}

/// What the editor needs of a spawn.
#[derive(Deserialize)]
struct Entry {
    creature_id: u32,
    position: [f64; 3],
    rotation: Option<[f64; 3]>,
    entity_type: Option<u32>,
    area_id: Option<u32>,
    display_info: Option<u32>,
    outfit_info: Option<u32>,
    faction1: Option<u32>,
    faction2: Option<u32>,
    patrol_path_id: Option<u32>,
    #[serde(default)]
    stat_overrides: Vec<Stat>,
}

#[derive(Deserialize)]
struct Stat {
    stat_id: u32,
    value: f64,
}

/// Which spawn of the server: numbers are not unique there, but creature and place are,
/// up to `nth` of those that stand in each other.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Which {
    world: u32,
    creature: u32,
    /// Its place in the server's data, in millimetres.
    from: [i64; 3],
    nth: u32,
    /// From `object_spawns` instead of `creature_spawns`.
    object: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Change {
    #[serde(default)]
    deleted: bool,
    /// Fields of the spawn to replace.
    #[serde(default)]
    fields: serde_json::Map<String, Value>,
    #[serde(default)]
    level: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Edits {
    /// Spawns of the editor by number, with their world.
    placed: Vec<(u32, u32, Value)>,
    changed: Vec<(Which, Change)>,
}

/// A path the server gives a creature by the place it stands at.
#[derive(Clone, Copy)]
struct Patrol {
    spline: u32,
    mode: u32,
    speed: f64,
}

/// How the server shows a creature elsewhere.
#[derive(Clone, Copy)]
struct Look {
    kind: u32,
    display: u32,
    outfit: u32,
    factions: [Option<u32>; 2],
}

/// The spawns of the shown map, kept from loading for the changes.
struct Shown {
    files: Files,
    edits: Edits,
    which: HashMap<u32, Which>,
    patrols: HashMap<u32, Patrol>,
    looks: HashMap<u32, Look>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

fn millimetres(position: [f64; 3]) -> [i64; 3] {
    position.map(|v| (v * 1000.0).round() as i64)
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn parse<'a, T: Deserialize<'a>>(text: &'a str, path: &Path) -> Result<T, String> {
    serde_json::from_str(text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Worlds the capture lacks come from a second file, as in the server.
fn base<'a>(captured: &'a str, seen: Option<&'a str>, files: &Files) -> Result<SpawnFile<'a>, String> {
    let mut file: SpawnFile = parse(captured, &files.base())?;
    let held: HashSet<u32> = file.zone_spawns.iter().map(|z| z.world_id).collect();
    if let Some(seen) = seen {
        let more: SpawnFile = parse(seen, Path::new("creature_spawns_jabbithole.json"))?;
        file.zone_spawns.extend(more.zone_spawns.into_iter().filter(|z| !held.contains(&z.world_id)));
    }
    Ok(file)
}

/// A file as the server resolves it: the data folder before its own.
fn resolved(files: &Files, name: &str) -> Option<String> {
    [&files.data, &files.designed].iter().find_map(|f| std::fs::read_to_string(f.join(name)).ok())
}

fn read_edits(files: &Files) -> Result<Edits, String> {
    let path = files.edits();
    if path.is_file() { parse(&read(&path)?, &path) } else { Ok(Edits::default()) }
}

/// Every spawn of a list with what identifies it.
fn identified<'a>(world: u32, list: &[&'a RawValue], object: bool)
    -> impl Iterator<Item = Result<(Which, Entry, &'a RawValue), String>> {
    let mut seen: HashMap<(u32, [i64; 3]), u32> = HashMap::new();
    list.to_vec().into_iter().map(move |raw| {
        let entry: Entry = serde_json::from_str(raw.get()).map_err(|e| format!("A spawn of world {world}: {e}"))?;
        let from = millimetres(entry.position);
        let next = seen.entry((entry.creature_id, from)).or_default();
        let which = Which { world, creature: entry.creature_id, from, nth: *next, object };
        *next += 1;
        Ok((which, entry, raw))
    })
}

fn patched(raw: &str, change: &Change) -> Result<Value, String> {
    let mut spawn: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    for (name, value) in &change.fields {
        spawn[name] = value.clone();
    }
    if let Some(level) = change.level {
        set_level(&mut spawn, level);
    }
    Ok(spawn)
}

fn set_level(spawn: &mut Value, level: u32) {
    let mut stats: Vec<Value> = spawn["stat_overrides"].as_array().cloned().unwrap_or_default();
    // The health belongs to the old level; the server works it out from the new one.
    stats.retain(|s| s["stat_id"] != json!(STAT_LEVEL));
    stats.push(json!({"stat_id": STAT_LEVEL, "value": f64::from(level)}));
    spawn["stat_overrides"] = Value::Array(stats);
}

fn npc(id: u32, world: u32, entry: &Entry) -> Npc {
    let stat = |id: u32| entry.stat_overrides.iter().find(|s| s.stat_id == id).map(|s| s.value as u32);
    Npc {
        id, world, creature: entry.creature_id,
        kind: entry.entity_type.unwrap_or(0),
        area: entry.area_id.unwrap_or(0),
        position: entry.position.map(|v| v as f32),
        rotation: entry.rotation.unwrap_or_default().map(|v| v as f32),
        display: entry.display_info.unwrap_or(0),
        outfit: entry.outfit_info.unwrap_or(0),
        factions: [entry.faction1.unwrap_or(0), entry.faction2.unwrap_or(0)],
        level: stat(STAT_LEVEL), health: stat(STAT_HEALTH),
        spline: entry.patrol_path_id.unwrap_or(0),
        ..Npc::default()
    }
}

/// The captured paths by world, creature and rounded place.
fn patrols(files: &Files) -> HashMap<(u32, u32, [i64; 3]), Patrol> {
    let all: Value = resolved(files, "entity_splines.json")
        .and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    all["by_world"].as_object().into_iter().flat_map(|w| w.values())
        .flat_map(|list| list.as_array().into_iter().flatten())
        .filter_map(|e| {
            let at = e["position"].as_array()?;
            let at = [at.first()?.as_f64()?, at.get(1)?.as_f64()?, at.get(2)?.as_f64()?];
            let number = |v: &Value| v.as_u64().map(|v| v as u32);
            let path = &e["spline"];
            Some(((number(&e["world_id"])?, number(&e["creature_id"])?, at.map(|v| v.round() as i64)),
                Patrol { spline: number(&path["spline_id"])?, mode: number(&path["mode"]).unwrap_or(0),
                    speed: path["speed"].as_f64().unwrap_or(-1.0) }))
        }).collect()
}

/// The NPCs of `worlds`, with the editor's changes.
pub fn load(folder: &Path, worlds: &[u32]) -> Result<Vec<Npc>, String> {
    load_from(Files::find(folder)?, worlds)
}

fn load_from(files: Files, worlds: &[u32]) -> Result<Vec<Npc>, String> {
    finish();
    let edits = read_edits(&files)?;
    let captured = read(&files.base())?;
    let seen = resolved(&files, "creature_spawns_jabbithole.json");
    let file = base(&captured, seen.as_deref(), &files)?;
    let paths = patrols(&files);
    let changes: HashMap<&Which, &Change> = edits.changed.iter().map(|(w, c)| (w, c)).collect();
    let mut shown = Shown { files: files.clone(), edits: edits.clone(), which: HashMap::new(),
        patrols: HashMap::new(), looks: HashMap::new() };
    let mut npcs = Vec::new();
    let mut id = 0;
    for zone in &file.zone_spawns {
        let world = zone.world_id;
        let mut known = HashSet::new();
        for spawn in identified(world, &zone.creature_spawns, false).chain(identified(world, &zone.object_spawns, true)) {
            let (which, entry, raw) = spawn?;
            id += 1;
            let look = Look { kind: entry.entity_type.unwrap_or(0), display: entry.display_info.unwrap_or(0),
                outfit: entry.outfit_info.unwrap_or(0), factions: [entry.faction1, entry.faction2] };
            shown.looks.entry(entry.creature_id).or_insert(look);
            if !worlds.contains(&world) {
                continue;
            }
            // Many objects are in both lists; the server takes the creature.
            let place = (entry.creature_id, entry.position.map(|v| v.round() as i64));
            if which.object && known.contains(&place) {
                continue;
            }
            known.insert(place);
            let path = paths.get(&(world, place.0, place.1)).copied();
            let change = changes.get(&which);
            shown.which.insert(id, which);
            if let Some(path) = path {
                shown.patrols.insert(id, path);
            }
            let mut found = match change {
                Some(change) if change.deleted => continue,
                Some(change) => npc(id, world,
                    &serde_json::from_value(patched(raw.get(), change)?).map_err(|e| e.to_string())?),
                None => npc(id, world, &entry),
            };
            if found.spline == 0 {
                found.spline = path.map_or(0, |p| p.spline);
            }
            npcs.push(found);
        }
    }
    for (id, world, spawn) in edits.placed.iter().filter(|p| worlds.contains(&p.1)) {
        let entry: Entry = serde_json::from_value(spawn.clone()).map_err(|e| e.to_string())?;
        npcs.push(npc(*id, *world, &entry));
    }
    // The editor was closed too early, or the server got new data.
    let time = |p: PathBuf| p.metadata().and_then(|m| m.modified()).ok();
    if files.edits().is_file()
        && [files.edits(), files.base()].into_iter().any(|p| time(p) > time(files.merged()))
    {
        request(&files);
    }
    *SHOWN.lock().unwrap() = Some(shown);
    Ok(npcs)
}

/// Apply `edit` to the list of changes and save it; the merged file follows in the background.
fn edit<T>(edit: impl FnOnce(&Shown, &mut Edits) -> Result<T, String>) -> Result<T, String> {
    let mut guard = SHOWN.lock().unwrap();
    let shown = guard.as_mut().ok_or("The NPCs are not loaded yet")?;
    let mut edits = shown.edits.clone();
    let result = edit(shown, &mut edits)?;
    let files = &shown.files;
    std::fs::create_dir_all(&files.data).map_err(|e| format!("{}: {e}", files.data.display()))?;
    // A file of the user becomes the base instead of being overwritten.
    if !files.edits().is_file() && !files.kept().is_file() && files.merged().is_file() {
        std::fs::copy(files.merged(), files.kept()).map_err(|e| format!("{}: {e}", files.kept().display()))?;
    }
    let text = serde_json::to_string_pretty(&edits).map_err(|e| e.to_string())?;
    replace(&files.edits(), text.as_bytes())?;
    shown.edits = edits;
    request(&shown.files);
    Ok(result)
}

fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let new = path.with_extension("json.new");
    std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Change the spawn `id`, the server's or one of the editor's.
fn change(id: u32, fields: Value, level: Option<u32>) -> Result<(), String> {
    edit(|shown, edits| {
        let fields = fields.as_object().cloned().unwrap_or_default();
        if let Some((_, _, spawn)) = edits.placed.iter_mut().find(|p| p.0 == id) {
            for (name, value) in fields {
                spawn[name] = value;
            }
            if let Some(level) = level {
                set_level(spawn, level);
            }
            return Ok(());
        }
        let change = changed(shown, edits, id)?;
        change.fields.extend(fields);
        change.level = level.or(change.level);
        Ok(())
    })
}

fn changed<'a>(shown: &Shown, edits: &'a mut Edits, id: u32) -> Result<&'a mut Change, String> {
    let which = shown.which.get(&id).ok_or("This NPC is no longer in the server's data")?;
    let at = edits.changed.iter().position(|(w, _)| w == which).unwrap_or_else(|| {
        edits.changed.push((which.clone(), Change::default()));
        edits.changed.len() - 1
    });
    Ok(&mut edits.changed[at].1)
}

pub fn place(spawn: &Spawn) -> Result<u32, String> {
    edit(|shown, edits| {
        let id = edits.placed.iter().map(|p| p.0 + 1).max().unwrap_or(OWN_IDS);
        let look = shown.looks.get(&spawn.creature).copied().unwrap_or(Look { kind: spawn.kind,
            display: spawn.display, outfit: spawn.outfit, factions: [Some(spawn.faction); 2] });
        let mut new = json!({
            "id": id, "entity_type": look.kind, "creature_id": spawn.creature, "quest_checklist_idx": 0,
            "position": spawn.position.map(f64::from), "rotation": [f64::from(spawn.yaw), 0.0, 0.0],
            "area_id": spawn.area, "display_info": look.display, "outfit_info": look.outfit,
            "faction1": look.factions[0].unwrap_or(spawn.faction), "faction2": look.factions[1].unwrap_or(spawn.faction),
            "respawn_time_ms": 300_000, "patrol_path_id": null
        });
        set_level(&mut new, spawn.level);
        edits.placed.push((id, spawn.world, new));
        Ok(id)
    })
}

pub fn set_position(id: u32, area: u32, position: [f32; 3], rotation: [f32; 3]) -> Result<(), String> {
    let mut fields = json!({"position": position.map(f64::from), "rotation": rotation.map(f64::from), "area_id": area});
    // The server finds a captured path by the place, so a moved creature has to name it.
    let path = SHOWN.lock().unwrap().as_ref().and_then(|s| s.patrols.get(&id).copied());
    if let Some(path) = path {
        fields["patrol_path_id"] = json!(path.spline);
        fields["patrol_mode"] = json!(path.mode);
        fields["patrol_speed"] = json!(path.speed);
    }
    change(id, fields, None)
}

pub fn set_level_of(id: u32, level: u32) -> Result<(), String> {
    change(id, json!({}), Some(level))
}

pub fn delete(id: u32) -> Result<(), String> {
    edit(|shown, edits| {
        if let Some(at) = edits.placed.iter().position(|p| p.0 == id) {
            edits.placed.remove(at);
            return Ok(());
        }
        *changed(shown, edits, id)? = Change { deleted: true, ..Change::default() };
        Ok(())
    })
}

/// Write the server's file from its own data and the changes.
fn merge(files: &Files) -> Result<(), String> {
    let edits = read_edits(files)?;
    let captured = read(&files.base())?;
    let seen = resolved(files, "creature_spawns_jabbithole.json");
    let file = base(&captured, seen.as_deref(), files)?;
    let text = merged(&file, &edits)?;
    replace(&files.merged(), text.as_bytes())
}

fn merged(file: &SpawnFile, edits: &Edits) -> Result<String, String> {
    let raw = |value: &Value| serde_json::value::to_raw_value(value).map_err(|e| e.to_string());
    let changes: HashMap<&Which, &Change> = edits.changed.iter().map(|(w, c)| (w, c)).collect();
    // The new texts, by world, list and place in it; `None` takes the spawn out.
    let mut new: HashMap<(usize, bool, usize), Option<Box<RawValue>>> = HashMap::new();
    for (z, zone) in file.zone_spawns.iter().enumerate() {
        let touched: Vec<_> = edits.changed.iter().filter(|(w, _)| w.world == zone.world_id).collect();
        if touched.is_empty() {
            continue;
        }
        // The same object in the other list would come back at the old place.
        let left: HashSet<_> = touched.iter()
            .filter(|(w, c)| !w.object && (c.deleted || c.fields.contains_key("position")))
            .map(|(w, _)| (w.creature, w.from.map(|v| (v as f64 / 1000.0).round() as i64))).collect();
        for (object, list) in [(false, &zone.creature_spawns), (true, &zone.object_spawns)] {
            for (n, spawn) in identified(zone.world_id, list, object).enumerate() {
                let (which, entry, text) = spawn?;
                if object && left.contains(&(which.creature, entry.position.map(|v| v.round() as i64))) {
                    new.insert((z, object, n), None);
                } else if let Some(change) = changes.get(&which) {
                    let text = if change.deleted { None } else { Some(raw(&patched(text.get(), change)?)?) };
                    new.insert((z, object, n), text);
                }
            }
        }
    }
    let placed: Vec<(u32, Box<RawValue>)> = edits.placed.iter()
        .map(|(_, world, spawn)| Ok((*world, raw(spawn)?))).collect::<Result<_, String>>()?;

    let mut zones: Vec<Zone> = Vec::new();
    for (z, zone) in file.zone_spawns.iter().enumerate() {
        let kept = |object: bool, list: &[&'_ RawValue]| -> Vec<usize> {
            (0..list.len()).filter(|&n| !matches!(new.get(&(z, object, n)), Some(None))).collect()
        };
        zones.push(Zone {
            world_id: zone.world_id, zone_name: zone.zone_name.clone(),
            creature_spawns: kept(false, &zone.creature_spawns).into_iter()
                .map(|n| new.get(&(z, false, n)).and_then(|t| t.as_deref()).unwrap_or(zone.creature_spawns[n])).collect(),
            object_spawns: kept(true, &zone.object_spawns).into_iter()
                .map(|n| new.get(&(z, true, n)).and_then(|t| t.as_deref()).unwrap_or(zone.object_spawns[n])).collect(),
            resource_spawns: zone.resource_spawns.clone(),
        });
    }
    for (world, spawn) in &placed {
        let at = zones.iter().position(|z| z.world_id == *world).unwrap_or_else(|| {
            zones.push(Zone { world_id: *world, zone_name: format!("World {world}"), creature_spawns: Vec::new(),
                object_spawns: Vec::new(), resource_spawns: Vec::new() });
            zones.len() - 1
        });
        zones[at].creature_spawns.push(spawn);
    }
    serde_json::to_string(&SpawnFile { zone_spawns: zones }).map_err(|e| e.to_string())
}

/// The background work: what is still to be merged, and whether a thread is at it.
struct Work {
    wanted: Option<Files>,
    running: bool,
    error: Option<String>,
}

static WORK: Mutex<Work> = Mutex::new(Work { wanted: None, running: false, error: None });
static DONE: Condvar = Condvar::new();

fn request(files: &Files) {
    let mut work = WORK.lock().unwrap();
    work.wanted = Some(files.clone());
    if work.running {
        return;
    }
    work.running = true;
    std::thread::spawn(|| loop {
        let files = {
            let mut work = WORK.lock().unwrap();
            let Some(files) = work.wanted.take() else {
                work.running = false;
                DONE.notify_all();
                return;
            };
            files
        };
        // A panic must not leave `finish` waiting.
        let result = std::panic::catch_unwind(|| merge(&files))
            .unwrap_or_else(|_| Err("Writing creature_spawns.json failed".into()));
        WORK.lock().unwrap().error = result.err();
    });
}

/// Whether the server's file is being written.
pub fn writing() -> bool {
    WORK.lock().unwrap().running
}

/// Why the server's file could not be written the last time.
pub fn error() -> Option<String> {
    WORK.lock().unwrap().error.clone()
}

/// Wait until the server's file is up to date (when closing).
pub fn finish() {
    let mut work = WORK.lock().unwrap();
    while work.running {
        work = DONE.wait(work).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURED: &str = r#"{"source":"x","zone_spawns":[{"world_id":51,"zone_name":"A","creature_spawns":[
        {"id":1,"entity_type":0,"creature_id":7,"position":[1.5,2.0,3.0],"rotation":[0.5,0.0,0.0],"area_id":3,
         "display_info":9,"outfit_info":4,"faction1":170,"faction2":171,"patrol_path_id":null,"active_prop_id":12,
         "stat_overrides":[{"stat_id":0,"value":100.0},{"stat_id":10,"value":5.0}]},
        {"id":1,"entity_type":0,"creature_id":7,"position":[1.5,2.0,3.0],"rotation":[0.0,0.0,0.0],"area_id":3}],
        "resource_spawns":[],"object_spawns":[{"creature_id":7,"position":[1.5,2.0,3.0],"rotation":[0,0,0],"entity_type":8}]}]}"#;
    const SEEN: &str = r#"{"zone_spawns":[{"world_id":51,"creature_spawns":[],"object_spawns":[]},
        {"world_id":60,"zone_name":"B","creature_spawns":[{"creature_id":8,"position":[0,0,0]}],"object_spawns":[]}]}"#;

    /// Placing, moving, levels and deleting reach the file the server reads; its own data stays.
    #[test]
    fn changes_are_merged_beside_the_server() {
        let root = std::env::temp_dir().join(format!("paraworld-bezgelor-{}", std::process::id()));
        let files = Files { designed: root.join("server"), data: root.join("data") };
        std::fs::create_dir_all(&files.designed).unwrap();
        std::fs::write(files.designed.join("creature_spawns.json"), CAPTURED).unwrap();
        std::fs::write(files.designed.join("creature_spawns_jabbithole.json"), SEEN).unwrap();
        std::fs::write(files.designed.join("entity_splines.json"), r#"{"by_world":{"51":[{"world_id":51,"creature_id":7,
            "position":[1.5,2.0,3.0],"spline":{"spline_id":77,"mode":2,"speed":-1.0}}]}}"#).unwrap();

        let npcs = load_from(files.clone(), &[51, 60, 99]).unwrap();
        assert_eq!(npcs.len(), 3, "the object is the same as the creature");
        assert_eq!((npcs[0].level, npcs[0].spline), (Some(5), 77));

        set_position(npcs[0].id, 4, [10.0, 20.0, 30.0], [1.0, 0.0, 0.0]).unwrap();
        set_level_of(npcs[0].id, 9).unwrap();
        delete(npcs[1].id).unwrap();
        let spawn = |world, creature| Spawn { world, creature, area: 3, position: [5.0, 6.0, 7.0], yaw: 0.25,
            level: 12, faction: 1, display: 55, outfit: 4, kind: 12 };
        let own = place(&spawn(60, 7)).unwrap();
        place(&spawn(99, 1234)).unwrap();
        finish();
        assert_eq!(error(), None);

        let text = read(&files.merged()).unwrap();
        let all: Value = serde_json::from_str(&text).unwrap();
        let zones = all["zone_spawns"].as_array().unwrap();
        assert_eq!(zones.iter().map(|z| z["world_id"].as_u64().unwrap()).collect::<Vec<_>>(), [51, 60, 99]);
        let first = zones[0]["creature_spawns"].as_array().unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["position"], json!([10.0, 20.0, 30.0]));
        assert_eq!((&first[0]["patrol_path_id"], &first[0]["active_prop_id"]), (&json!(77), &json!(12)));
        assert_eq!(first[0]["stat_overrides"][1], json!({"stat_id": 10, "value": 9.0}));
        assert_eq!(zones[0]["object_spawns"], json!([]), "it would stand at the old place");
        // The look of a shipped creature, and the client's where there is none.
        assert_eq!(zones[1]["creature_spawns"][1]["display_info"], 9);
        assert_eq!(zones[1]["creature_spawns"][1]["faction2"], 171);
        assert_eq!(zones[2]["creature_spawns"][0]["display_info"], 55); assert_eq!((&zones[2]["creature_spawns"][0]["entity_type"], &zones[2]["creature_spawns"][0]["outfit_info"]), (&json!(12), &json!(4)));
        assert_eq!(read(&files.designed.join("creature_spawns.json")).unwrap(), CAPTURED);

        // Read again: the same as shown before, and it can be changed further.
        let again = load_from(files.clone(), &[51, 60, 99]).unwrap();
        assert_eq!(again.len(), 4);
        assert_eq!((again[0].id, again[0].level, again[0].position), (npcs[0].id, Some(9), [10.0, 20.0, 30.0]));
        delete(own).unwrap();
        finish();
        assert_eq!(load_from(files.clone(), &[60]).unwrap().len(), 1);
        finish();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// `cargo test real_bezgelor -- --ignored --nocapture`: the server's real data, written to a scratch folder.
    #[test]
    #[ignore]
    fn real_bezgelor_data_is_merged() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bezgelor");
        let data = std::env::temp_dir().join(format!("paraworld-bezgelor-real-{}", std::process::id()));
        let files = Files { designed: designed_data(&folder).unwrap(), data: data.clone() };
        let time = std::time::Instant::now();
        let npcs = load_from(files.clone(), &[51]).unwrap();
        println!("{} NPCs in {:?}, with path {}", npcs.len(), time.elapsed(), npcs.iter().filter(|n| n.spline != 0).count());
        set_level_of(npcs[0].id, 33).unwrap();
        let time = std::time::Instant::now();
        finish();
        println!("merged in {:?}", time.elapsed());
        assert_eq!(error(), None);
        let count = |path: &Path| {
            let v: Value = serde_json::from_str(&read(path).unwrap()).unwrap();
            v["zone_spawns"].as_array().unwrap().iter().filter(|z| z["world_id"] == 51)
                .map(|z| (z["creature_spawns"].as_array().unwrap().len(), z["object_spawns"].as_array().unwrap().len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(count(&files.merged()), count(&files.designed.join("creature_spawns.json")));
        std::fs::remove_dir_all(&data).unwrap();
    }
}
