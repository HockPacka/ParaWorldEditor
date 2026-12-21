//! The NPCs of a map: rows of the local NexusForever world database joined with
//! names, factions, models and splines from the client tables. Changes are in
//! `npc_write`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::{Table, Value};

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
}

#[derive(Debug, Default)]
pub struct NpcData {
    pub npcs: Vec<Npc>,
    /// World ids of this map with their entity counts, the fullest first.
    pub worlds: Vec<(u32, usize)>,
    /// Every world that uses this map.
    pub map_worlds: Vec<u32>,
    /// All creatures with a model, by name.
    pub kinds: Vec<Kind>,
}

pub fn kind_name(kind: u32) -> &'static str {
    const NAMES: [&str; 13] = ["NPC", "Chest", "Destructible", "Vehicle", "Door", "Harvest node",
        "Corpse", "Mount", "Collectable", "Taxi", "Object", "Platform", "Mailbox"];
    NAMES.get(kind as usize).copied().unwrap_or("Entity")
}

/// How to reach the world database: the server's own `WorldServer.json`.
pub(crate) struct Database {
    client: PathBuf,
    host: String,
    port: String,
    user: String,
    password: String,
    name: String,
}

impl Database {
    pub(crate) fn find() -> Result<Self, String> {
        let config = crate::debug_client::repository()
            .or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().ok())
            .ok_or("Repository folder not found")?
            .join("NexusForever/Source/NexusForever.WorldServer/bin/Debug/net10.0/WorldServer.json");
        let text = std::fs::read_to_string(&config).map_err(|e| format!("{}: {e}", config.display()))?;
        let settings = world_connection(&text)
            .ok_or("WorldServer.json has no world database connection string")?;
        let get = |key: &str| settings.get(key).cloned().unwrap_or_default();
        Ok(Self {
            client: database_client()
                .ok_or("No mariadb.exe found (set PARAWORLD_MARIADB to its path)")?,
            host: get("server"), port: get("port"), user: get("user"), password: get("password"),
            name: get("database"),
        })
    }

    /// Write `tables` as SQL to `file`.
    pub(crate) fn dump(&self, tables: &[&str], file: &Path) -> Result<(), String> {
        let program = ["mariadb-dump.exe", "mysqldump.exe"].iter()
            .map(|name| self.client.with_file_name(name)).find(|p| p.is_file())
            .ok_or("No mariadb-dump.exe next to the client, so no backup: nothing changed")?;
        let mut command = Command::new(&program);
        command.arg(format!("--host={}", self.host)).arg(format!("--port={}", self.port))
            .arg(format!("--user={}", self.user)).arg("--single-transaction")
            .arg(format!("--result-file={}", file.display()))
            .arg(&self.name).args(tables).env("MYSQL_PWD", &self.password);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let output = command.output().map_err(|e| format!("{}: {e}", program.display()))?;
        if !output.status.success() {
            return Err(format!("Backup failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        Ok(())
    }

    /// Rows of a query as tab separated fields.
    pub(crate) fn query(&self, sql: &str) -> Result<Vec<Vec<String>>, String> {
        let mut command = Command::new(&self.client);
        command.arg(format!("--host={}", self.host)).arg(format!("--port={}", self.port))
            .arg(format!("--user={}", self.user))
            .args(["--batch", "--skip-column-names", "--execute", sql])
            .arg(&self.name)
            // Not on the command line, where other programs could read it.
            .env("MYSQL_PWD", &self.password);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        let output = command.output().map_err(|e| format!("{}: {e}", self.client.display()))?;
        if !output.status.success() {
            return Err(format!("World database: {}", String::from_utf8_lossy(&output.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&output.stdout).lines()
            .map(|line| line.split('\t').map(str::to_owned).collect()).collect())
    }
}

fn world_connection(json: &str) -> Option<HashMap<String, String>> {
    json.lines().filter(|l| l.contains("ConnectionString") && l.contains("server="))
        .filter_map(|line| {
            let value = line.split('"').find(|p| p.contains("server="))?;
            Some(value.split(';').filter_map(|part| part.split_once('='))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                .collect::<HashMap<_, _>>())
        })
        .find(|settings| settings.get("database").is_some_and(|d| d.contains("world")))
}

fn database_client() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PARAWORLD_MARIADB") {
        return Some(path.into());
    }
    let programs = std::env::var_os("ProgramFiles")?;
    std::fs::read_dir(programs).ok()?.flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("mariadb") || name.starts_with("mysql")
        })
        .flat_map(|e| ["mariadb.exe", "mysql.exe"].map(|exe| e.path().join("bin").join(exe)))
        .find(|p| p.is_file())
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

/// Everything the world database holds for the map folder `map`.
pub fn load(map: &str, index: &AssetIndex) -> Result<NpcData, String> {
    let database = Database::find()?;
    let wanted = format!("Map\\{map}");
    let worlds_table = table(index, "World")?;
    let mut map_worlds: Vec<u32> = rows(&worlds_table, "World", &["assetPath"])?.iter()
        .filter(|(_, row)| row[0].as_text().is_some_and(|p| p.eq_ignore_ascii_case(&wanted)))
        .map(|(&id, _)| id).collect();
    if map_worlds.is_empty() {
        return Ok(NpcData::default());
    }
    map_worlds.sort_unstable();
    let ids = map_worlds.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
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
    let factions = table(index, "Faction2")?;
    let factions = rows(&factions, "Faction2", &["localizedTextIdName"])?;
    let nodes_table = table(index, "Spline2Node")?;
    let nodes = rows(&nodes_table, "Spline2Node",
        &["splineId", "ordinal", "position0", "position1", "position2"])?;
    let mut paths: HashMap<u32, Vec<(u32, [f32; 3])>> = splines.values().map(|&s| (s, Vec::new())).collect();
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
        npc.level = levels.get(&npc.id).copied();
        npc.health = healths.get(&npc.id).copied();
        npc.spline = splines.get(&npc.id).copied().unwrap_or(0);
        npc.path = paths.get(&npc.spline).map(|p| p.iter().map(|n| n.1).collect()).unwrap_or_default();
        npc.vendor_items = goods.get(&npc.id).copied().unwrap_or(0);
    }
    let creature_table = table(index, "Creature2")?;
    let factions_of: HashMap<u32, u32> = if creature_table.column("factionId").is_some() {
        rows(&creature_table, "Creature2", &["factionId"])?.iter()
            .map(|(&id, r)| (id, r[0].as_id().unwrap_or(0))).collect()
    } else {
        HashMap::new()
    };
    let mut kinds: Vec<Kind> = creatures.iter().filter_map(|(&creature, row)| {
        let display = row[1].as_id().and_then(|group| of_group.get(&group)).map_or(0, |d| d.2);
        let model = displays.get(&display).and_then(|d| d[0].as_text())
            .filter(|p| !p.is_empty()).map(str::to_owned);
        let size = |sizes: &HashMap<u32, f32>, id: u32| sizes.get(&id).copied().filter(|&s| s > 0.0).unwrap_or(1.0);
        model.as_ref()?;
        Some(Kind {
            creature, name: text(row[0].as_id())?, display, model,
            scale: (size(&creature_sizes, creature) * size(&display_sizes, display)).clamp(0.05, 50.0),
            faction: factions_of.get(&creature).copied().filter(|&f| f != 0).unwrap_or(171),
        })
    }).collect();
    kinds.sort_by(|a, b| a.name.cmp(&b.name).then(a.creature.cmp(&b.creature)));
    let mut worlds: HashMap<u32, usize> = HashMap::new();
    for npc in &npcs {
        *worlds.entry(npc.world).or_default() += 1;
    }
    let mut worlds: Vec<(u32, usize)> = worlds.into_iter().collect();
    worlds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(NpcData { npcs, worlds, map_worlds, kinds })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_world_connection_is_read_from_the_server_settings() {
        let json = r#"
            "Auth": { "ConnectionString": "server=a;database=nexus_forever_auth" },
            "World": { "ConnectionString": "server=127.0.0.1;port=3306;user=u;password=p;database=nexus_forever_world" }"#;
        let settings = world_connection(json).unwrap();
        assert_eq!(settings["server"], "127.0.0.1");
        assert_eq!(settings["database"], "nexus_forever_world");
    }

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
