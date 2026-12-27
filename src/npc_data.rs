//! The NPCs of a map: the spawns of the chosen server (NexusForever's world database or
//! Bezgelor's spawn data) joined with names, factions, models and splines from the client
//! tables. Changes are in `npc_write`.
use std::collections::HashMap;
use std::path::PathBuf;

use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::{Table, Value};

use crate::world_db::Login;

/// `Stat.Level` in the server's `entity_stats`.
const STAT_LEVEL: u32 = 10;

#[derive(Debug, Clone, Default)]
pub struct Npc {
    pub id: u32,
    pub kind: u32,
    pub creature: u32,
    pub world: u32,
    pub area: u32,
    pub position: [f32; 3],
    /// Yaw, pitch and roll in radians as the server stores them.
    pub rotation: [f32; 3],
    pub display: u32,
    pub outfit: u32,
    pub factions: [u32; 2],
    pub level: Option<u32>,
    pub health: Option<u32>,
    pub name: String,
    pub faction: String,
    pub model: Option<String>,
    pub scale: f32,
    pub spline: u32,
    pub path: Vec<[f32; 3]>,
    pub vendor_items: u32,
}

/// A creature of the client tables that can be placed.
#[derive(Debug, Clone)]
pub struct Kind {
    pub creature: u32,
    pub name: String,
    pub display: u32,
    pub model: Option<String>,
    pub scale: f32,
    pub faction: u32,
    /// The server's entity type, such as a mailbox, and the clothes of a person.
    pub kind: u32,
    pub outfit: u32,
}

#[derive(Debug, Default)]
pub struct NpcData {
    pub npcs: Vec<Npc>,
    /// World ids of this map with their entity counts, the fullest first.
    pub worlds: Vec<(u32, usize)>,
    /// Every world that uses this map.
    pub map_worlds: Vec<u32>,
    /// All creatures with a look, by name; people are put together by the game and have no model of their own.
    pub kinds: Vec<Kind>,
    /// From a Bezgelor server, which works the health out from the level.
    pub bezgelor: bool,
}

/// The type under which the servers send a creature; the client's table counts the same up to the simple objects.
fn entity_type(creation: u32) -> u32 {
    if creation == 20 { 32 } else { creation }
}

pub fn kind_name(kind: u32) -> &'static str {
    const NAMES: [&str; 13] = ["NPC", "Chest", "Destructible", "Vehicle", "Door", "Harvest node",
        "Corpse", "Mount", "Collectable", "Taxi", "Object", "Platform", "Mailbox"];
    NAMES.get(kind as usize).copied().unwrap_or("Entity")
}

/// Where the chosen server keeps its NPCs.
pub enum Server {
    NexusForever(Login),
    Bezgelor(PathBuf),
}

impl Server {
    /// The chosen server, or the one that comes with the repository.
    pub fn find() -> Result<Self, String> {
        let folder = crate::debug_client::server_folder().ok_or("Choose a server folder first")?;
        if crate::debug_client::server_kind_of(&folder) == "bezgelor" {
            return Ok(Self::Bezgelor(folder));
        }
        Login::find(&folder).map(Self::NexusForever)
    }
}

fn table(index: &AssetIndex, name: &str) -> Result<Table, String> {
    let path = format!("DB/{name}.tbl");
    let asset = index.resolve(&path).ok_or_else(|| format!("{path} is not in the client files"))?;
    Table::read_file(&asset.path)
}

/// The columns `names` of every row, keyed by the row id.
fn rows<'a>(table: &'a Table, name: &str, names: &[&str]) -> Result<HashMap<u32, Vec<&'a Value>>, String> {
    let column = |n: &str| table.column(n)
        .ok_or_else(|| format!("{name}.tbl has no column {n}: {:?}", table.columns));
    let id = column("ID")?;
    let wanted: Vec<usize> = names.iter().map(|n| column(n)).collect::<Result<_, _>>()?;
    Ok(table.rows.iter()
        .filter_map(|row| Some((row[id].as_id()?, wanted.iter().map(|&c| &row[c]).collect())))
        .collect())
}

/// The model size factor of every row, where the table has one.
fn sizes(table: &Table) -> HashMap<u32, f32> {
    let Some((id, size)) = table.column("ID")
        .zip(table.column("modelScale").or_else(|| table.column("scale"))) else { return HashMap::new() };
    table.rows.iter()
        .filter_map(|row| Some((row[id].as_id()?, row[size].as_float()?)))
        .collect()
}

/// Localised client texts (`*.bin`, magic `LTEX`).
pub(crate) struct Texts {
    bytes: Vec<u8>,
    offsets: HashMap<u32, usize>,
}

impl Texts {
    pub(crate) fn parse(bytes: Vec<u8>) -> Option<Self> {
        let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let long = |at: usize| Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?) as usize);
        if word(0)? != 0x4C54_4558 {
            return None;
        }
        let (count, records, strings) = (long(64)?, 96 + long(72)?, 96 + long(88)?);
        let offsets = (0..count.min(bytes.len() / 8))
            .map_while(|i| Some((word(records + i * 8)?, strings + word(records + i * 8 + 4)? as usize * 2)))
            .collect();
        Some(Self { bytes, offsets })
    }

    pub(crate) fn load(index: &AssetIndex) -> Option<Self> {
        ["en-US.bin", "de-DE.bin"].iter().find_map(|name| {
            let asset = index.resolve(name).or_else(|| index.find_name(name).into_iter().next())?;
            Self::parse(std::fs::read(&asset.path).ok()?)
        })
    }

    pub(crate) fn get(&self, id: u32) -> Option<String> {
        let mut at = *self.offsets.get(&id)?;
        let mut units = Vec::new();
        while let Some(pair) = self.bytes.get(at..at + 2) {
            let unit = u16::from_le_bytes([pair[0], pair[1]]);
            if unit == 0 || units.len() > 512 {
                break;
            }
            units.push(unit);
            at += 2;
        }
        Some(String::from_utf16_lossy(&units)).filter(|s| !s.is_empty())
    }
}

/// The spawns of `worlds` in a NexusForever world database.
fn database_npcs(database: &Login, worlds: &[u32]) -> Result<Vec<Npc>, String> {
    let ids = worlds.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let number = |row: &[String], n: usize| row.get(n).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    let float = |row: &[String], n: usize| row.get(n).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let mut npcs: Vec<Npc> = database
        .query(&format!("select id,type,creature,world,area,x,y,z,rx,ry,rz,displayinfo,outfitinfo,\
            faction1,faction2 from entity where world in ({ids})"))?
        .iter()
        .map(|row| Npc {
            id: number(row, 0), kind: number(row, 1), creature: number(row, 2), world: number(row, 3),
            area: number(row, 4),
            position: [float(row, 5), float(row, 6), float(row, 7)],
            rotation: [float(row, 8), float(row, 9), float(row, 10)],
            display: number(row, 11), outfit: number(row, 12),
            factions: [number(row, 13), number(row, 14)],
            ..Npc::default()
        })
        .collect();
    let of_map = format!("join entity e on e.id=t.id where e.world in ({ids})");
    let levels: HashMap<u32, u32> = database
        .query(&format!("select t.id,t.value from entity_stats t {of_map} and t.stat={STAT_LEVEL}"))?
        .iter().map(|r| (number(r, 0), float(r, 1) as u32)).collect();
    let healths: HashMap<u32, u32> = database
        .query(&format!("select t.id,t.value from entity_stats t {of_map} and t.stat=0"))?
        .iter().map(|r| (number(r, 0), float(r, 1) as u32)).collect();
    let splines: HashMap<u32, u32> = database
        .query(&format!("select t.id,t.splineId from entity_spline t {of_map}"))?
        .iter().map(|r| (number(r, 0), number(r, 1))).collect();
    let goods: HashMap<u32, u32> = database
        .query(&format!("select t.id,count(*) from entity_vendor_item t {of_map} group by t.id"))?
        .iter().map(|r| (number(r, 0), number(r, 1))).collect();
    for npc in &mut npcs {
        npc.level = levels.get(&npc.id).copied();
        npc.health = healths.get(&npc.id).copied();
        npc.spline = splines.get(&npc.id).copied().unwrap_or(0);
        npc.vendor_items = goods.get(&npc.id).copied().unwrap_or(0);
    }
    Ok(npcs)
}

/// Everything the server holds for the map folder `map`.
pub fn load(map: &str, index: &AssetIndex) -> Result<NpcData, String> {
    let server = Server::find()?;
    let wanted = format!("Map\\{map}");
    // The editor adds its maps to the table in the game folder; the client files may not know them.
    let worlds_table = crate::zone_content::read_table(index, crate::debug_client::folder().as_deref(), "World.tbl")?;
    let mut map_worlds: Vec<u32> = rows(&worlds_table, "World", &["assetPath"])?.iter()
        .filter(|(_, row)| row[0].as_text().is_some_and(|p| p.eq_ignore_ascii_case(&wanted)))
        .map(|(&id, _)| id).collect();
    if map_worlds.is_empty() {
        return Err(format!("{map} is not a world of the server yet. Save the map once (Ctrl+S), then press Reload."));
    }
    map_worlds.sort_unstable();
    let mut npcs = match &server {
        Server::NexusForever(database) => database_npcs(database, &map_worlds)?,
        Server::Bezgelor(folder) => crate::bezgelor_npcs::load(folder, &map_worlds)?,
    };

    let creatures = table(index, "Creature2")?;
    let creatures = rows(&creatures, "Creature2", &["localizedTextIdName", "creature2DisplayGroupId"])?;
    let creature_sizes = sizes(&table(index, "Creature2")?);
    let displays = table(index, "Creature2DisplayInfo")?;
    let display_sizes = sizes(&displays);
    let displays = rows(&displays, "Creature2DisplayInfo", &["assetPath"])?;
    let groups = table(index, "Creature2DisplayGroupEntry")?;
    let groups = rows(&groups, "Creature2DisplayGroupEntry",
        &["creature2DisplayGroupId", "creature2DisplayInfoId", "weight"])?;
    // The most likely display of every group; the lowest id decides a tie.
    let mut of_group: HashMap<u32, (u32, u32, u32)> = HashMap::new();
    for (&id, row) in &groups {
        let value = |n: usize| row[n].as_id().unwrap_or(0);
        let entry = (value(2), u32::MAX - id, value(1));
        let best = of_group.entry(value(0)).or_insert(entry);
        *best = (*best).max(entry);
    }
    let outfits = table(index, "Creature2OutfitGroupEntry")?;
    let outfits: HashMap<u32, u32> = rows(&outfits, "Creature2OutfitGroupEntry", &["creature2OutfitGroupId", "creature2OutfitInfoId"])?
        .iter().map(|(&id, r)| (id, r[0].as_id().unwrap_or(0), r[1].as_id().unwrap_or(0)))
        .collect::<std::collections::BTreeSet<_>>().into_iter().rev().map(|(_, group, outfit)| (group, outfit)).collect();
    let factions = table(index, "Faction2")?;
    let factions = rows(&factions, "Faction2", &["localizedTextIdName"])?;
    let nodes_table = table(index, "Spline2Node")?;
    let nodes = rows(&nodes_table, "Spline2Node",
        &["splineId", "ordinal", "position0", "position1", "position2"])?;
    let mut paths: HashMap<u32, Vec<(u32, [f32; 3])>> = npcs.iter().filter(|n| n.spline != 0)
        .map(|n| (n.spline, Vec::new())).collect();
    for row in nodes.values() {
        if let Some(path) = row[0].as_id().and_then(|s| paths.get_mut(&s)) {
            let at = std::array::from_fn(|i| row[2 + i].as_float().unwrap_or(0.0));
            path.push((row[1].as_id().unwrap_or(0), at));
        }
    }
    for path in paths.values_mut() {
        path.sort_by_key(|n| n.0);
    }
    let texts = Texts::load(index);
    let text = |id: Option<u32>| id.filter(|&id| id != 0).and_then(|id| texts.as_ref()?.get(id));

    for npc in &mut npcs {
        let creature = creatures.get(&npc.creature);
        npc.name = text(creature.and_then(|c| c[0].as_id()))
            .unwrap_or_else(|| format!("Creature {}", npc.creature));
        if npc.display == 0 {
            npc.display = creature.and_then(|c| c[1].as_id())
                .and_then(|group| of_group.get(&group)).map_or(0, |d| d.2);
        }
        npc.model = displays.get(&npc.display).and_then(|d| d[0].as_text())
            .filter(|p| !p.is_empty()).map(str::to_owned);
        let size = |sizes: &HashMap<u32, f32>, id: u32| sizes.get(&id).copied().filter(|&s| s > 0.0).unwrap_or(1.0);
        npc.scale = (size(&creature_sizes, npc.creature) * size(&display_sizes, npc.display)).clamp(0.05, 50.0);
        npc.faction = text(factions.get(&npc.factions[0]).and_then(|f| f[0].as_id()))
            .unwrap_or_else(|| format!("Faction {}", npc.factions[0]));
        npc.path = paths.get(&npc.spline).map(|p| p.iter().map(|n| n.1).collect()).unwrap_or_default();
    }
    let creature_table = table(index, "Creature2")?;
    let column_of = |name: &str| -> Result<HashMap<u32, u32>, String> {
        if creature_table.column(name).is_none() { return Ok(HashMap::new()); }
        Ok(rows(&creature_table, "Creature2", &[name])?.iter().map(|(&id, r)| (id, r[0].as_id().unwrap_or(0))).collect())
    };
    let factions_of = column_of("factionId")?;
    let (types, clothes) = (column_of("CreationTypeEnum")?, column_of("creature2OutfitGroupId")?);
    let mut kinds: Vec<Kind> = creatures.iter().filter_map(|(&creature, row)| {
        let display = row[1].as_id().and_then(|group| of_group.get(&group)).map_or(0, |d| d.2);
        let model = displays.get(&display).and_then(|d| d[0].as_text())
            .filter(|p| !p.is_empty()).map(str::to_owned);
        let size = |sizes: &HashMap<u32, f32>, id: u32| sizes.get(&id).copied().filter(|&s| s > 0.0).unwrap_or(1.0);
        displays.get(&display)?;
        Some(Kind {
            creature, name: text(row[0].as_id()).or_else(|| texts.is_none().then(|| format!("Creature {creature}")))?, display, model,
            scale: (size(&creature_sizes, creature) * size(&display_sizes, display)).clamp(0.05, 50.0),
            faction: factions_of.get(&creature).copied().filter(|&f| f != 0).unwrap_or(171),
            kind: entity_type(types.get(&creature).copied().unwrap_or(0)),
            outfit: clothes.get(&creature).and_then(|group| outfits.get(group)).copied().unwrap_or(0),
        })
    }).collect();
    if kinds.is_empty() {
        return Err("No creature could be read from the client files. Press Reload.".into());
    }
    kinds.sort_by(|a, b| a.name.cmp(&b.name).then(a.creature.cmp(&b.creature)));
    let mut worlds: HashMap<u32, usize> = HashMap::new();
    for npc in &npcs {
        *worlds.entry(npc.world).or_default() += 1;
    }
    let mut worlds: Vec<(u32, usize)> = worlds.into_iter().collect();
    worlds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(NpcData { npcs, worlds, map_worlds, kinds, bezgelor: matches!(server, Server::Bezgelor(_)) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// `cargo test -p ParaWorldEditor real_npcs -- --ignored`, with the database running.
    #[test]
    #[ignore]
    fn real_npcs_of_eastern_are_read() {
        use wildstar_formats::assets::AssetRoots;
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let data = load("Eastern", &index).unwrap();
        let count = |f: &dyn Fn(&Npc) -> bool| data.npcs.iter().filter(|n| f(n)).count();
        println!("{} entities, worlds {:?}", data.npcs.len(), data.worlds);
        println!("named {}, with model {}, with path {}, with level {}",
            count(&|n| !n.name.starts_with("Creature ")), count(&|n| n.model.is_some()),
            count(&|n| !n.path.is_empty()), count(&|n| n.level.is_some()));
        for npc in data.npcs.iter().filter(|n| (n.position[0] - 3690.0).abs() < 40.0
            && (n.position[2] + 4527.0).abs() < 60.0).take(8)
        {
            println!("{} {} L{:?} {:?} {:?}", kind_name(npc.kind), npc.name, npc.level, npc.faction, npc.model);
        }
        let missing = data.npcs.iter().filter_map(|n| n.model.as_deref())
            .filter(|m| index.resolve(m).is_none()).count();
        println!("models not found: {missing}");
        println!("scaled {}, size columns: {:?}", count(&|n| (n.scale - 1.0).abs() > 0.01),
            ["Creature2", "Creature2DisplayInfo"].map(|t| table(&index, t).unwrap().columns.iter()
                .filter(|c| c.to_ascii_lowercase().contains("scale")).cloned().collect::<Vec<_>>()));
        assert!(count(&|n| n.model.is_some()) * 2 > data.npcs.len());
    }
}
