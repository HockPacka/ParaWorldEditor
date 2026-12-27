//! Creatures of the chosen server: place, move, change and delete them. Everything is
//! saved at once. Bezgelor's are in `bezgelor_npcs`; for NexusForever the first change of a session dumps the entity tables to `db_backups/`, and
//! every change leaves a note that "Play" must restart the world server.
use std::sync::atomic::{AtomicBool, Ordering};

use crate::bezgelor_npcs;
use crate::npc_data::Server;
use crate::world_db::Login;

/// Entities made by the editor start here, far above the shipped spawns.
const OWN_IDS: u32 = 1_000_000;
const STAT_HEALTH: u32 = 0;
const STAT_LEVEL: u32 = 10;

/// A creature to add. Display, outfit, faction, type and stats are copied from
/// a shipped spawn of the same creature where there is one.
pub struct Spawn {
    pub world: u32,
    pub creature: u32,
    pub area: u32,
    pub position: [f32; 3],
    pub yaw: f32,
    pub level: u32,
    /// Used when no spawn of this creature exists.
    pub faction: u32,
    /// The client's look, used like `faction`.
    pub display: u32,
    pub outfit: u32,
    /// The entity type, used like `faction`.
    pub kind: u32,
}

fn insert(s: &Spawn) -> String {
    let [x, y, z] = s.position;
    let Spawn { world, creature, area, yaw, level, faction, display, outfit, kind, .. } = *s;
    let health = level * 200;
    format!(
        "set @id := (select greatest(coalesce(max(id),0)+1,{OWN_IDS}) from entity);\
         set @t := (select id from entity where creature={creature} and id<{OWN_IDS} \
             order by world={world} desc, id limit 1);\
         insert into entity (id,type,creature,world,area,x,y,z,rx,ry,rz,displayinfo,outfitinfo,faction1,faction2) \
             select @id,coalesce(t.type,{kind}),{creature},{world},{area},{x},{y},{z},{yaw},0,0,\
             coalesce(t.displayinfo,{display}),coalesce(t.outfitinfo,{outfit}),coalesce(t.faction1,{faction}),\
             coalesce(t.faction2,{faction}) from (select 1) one left join entity t on t.id=@t;\
         insert into entity_stats (id,stat,value) select @id,stat,value from entity_stats where id=@t;\
         insert ignore into entity_stats (id,stat,value) values (@id,{STAT_HEALTH},{health}),\
             (@id,{STAT_LEVEL},{level}),(@id,15,0),(@id,20,0),(@id,21,0),(@id,22,0);\
         replace into entity_stats (id,stat,value) values (@id,{STAT_LEVEL},{level});"
    )
}

fn moved(id: u32, area: u32, position: [f32; 3], rotation: [f32; 3]) -> String {
    let [x, y, z] = position;
    let [yaw, pitch, roll] = rotation;
    format!("update entity set x={x},y={y},z={z},rx={yaw},ry={pitch},rz={roll},area={area} where id={id};")
}

fn stats(id: u32, level: u32, health: u32) -> String {
    format!("replace into entity_stats (id,stat,value) values \
        ({id},{STAT_LEVEL},{level}),({id},{STAT_HEALTH},{health});")
}

fn backup(database: &Login) -> Result<(), String> {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Ordering::Relaxed) {
        return Ok(());
    }
    let folder = crate::debug_client::repository().ok_or("Repository folder not found")?
        .join("db_backups");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let seconds = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    database.dump(&["entity", "entity_stats", "entity_spline", "entity_event", "entity_emote",
        "entity_vendor", "entity_vendor_category", "entity_vendor_item"],
        &folder.join(format!("entities_{seconds}.sql")))?;
    DONE.store(true, Ordering::Relaxed);
    Ok(())
}

/// Run statements as one transaction and return the rows they select.
fn write(database: &Login, sql: &str) -> Result<Vec<Vec<String>>, String> {
    backup(database)?;
    let rows = database.query(&format!("start transaction;{sql}commit;"))?;
    if let Some(repository) = crate::debug_client::repository() {
        std::fs::write(repository.join("paraworld_restart_world"), "creatures changed")
            .map_err(|e| e.to_string())?;
    }
    Ok(rows)
}

/// Add a creature and return its entity id.
pub fn place(spawn: &Spawn) -> Result<u32, String> {
    match Server::find()? {
        Server::Bezgelor(_) => bezgelor_npcs::place(spawn),
        Server::NexusForever(database) => write(&database, &format!("{}select @id;", insert(spawn)))?
            .first().and_then(|r| r.first()?.parse().ok())
            .ok_or_else(|| "The database returned no id".into()),
    }
}

pub fn set_position(id: u32, area: u32, position: [f32; 3], rotation: [f32; 3]) -> Result<(), String> {
    match Server::find()? {
        Server::Bezgelor(_) => bezgelor_npcs::set_position(id, area, position, rotation),
        Server::NexusForever(database) => write(&database, &moved(id, area, position, rotation)).map(drop),
    }
}

/// Bezgelor works the health out from the level.
pub fn set_stats(id: u32, level: u32, health: u32) -> Result<(), String> {
    match Server::find()? {
        Server::Bezgelor(_) => bezgelor_npcs::set_level_of(id, level),
        Server::NexusForever(database) => write(&database, &stats(id, level, health)).map(drop),
    }
}

/// Stats, path and vendor rows go with it.
pub fn delete(id: u32) -> Result<(), String> {
    match Server::find()? {
        Server::Bezgelor(_) => bezgelor_npcs::delete(id),
        Server::NexusForever(database) => write(&database, &format!("delete from entity where id={id};")).map(drop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cargo test -p ParaWorldEditor creature_statements -- --ignored`, with the
    /// database running. Everything is rolled back.
    #[test]
    #[ignore]
    fn creature_statements_work_on_the_real_database() {
        let Server::NexusForever(database) = Server::find().unwrap() else { panic!("no NexusForever") };
        for creature in [312, 4_000_000] {
            let spawn = Spawn { world: 51, creature, area: 21, position: [1.5, -2.0, 3.0],
                yaw: 1.0, level: 7, faction: 171, display: 0, outfit: 0, kind: 0 };
            let sql = format!("start transaction;{}{}{}select type,faction1,x,rx,displayinfo from entity \
                where id=@id;select stat,value from entity_stats where id=@id order by stat;rollback;",
                insert(&spawn), moved(1, 21, [0.0; 3], [0.0; 3]).replace("id=1", "id=@id"),
                stats(1, 9, 500).replace("(1,", "(@id,"));
            let rows = database.query(&sql).unwrap();
            println!("{creature}: {rows:?}");
            assert_eq!(rows[0][1], "171");
            assert!(rows.iter().any(|r| r[..] == ["10".to_string(), "9".to_string()]));
        }
        let left = database.query("select count(*) from entity where id>=1000000").unwrap();
        println!("own entities in the database: {left:?}");
    }
}
