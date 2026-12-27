//! Everything the game ties to a zone (quests, events, lore, places, ...),
//! listed in the zone tool and shown in the world, and the zone's music.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use bevy::prelude::{Camera, GlobalTransform, Vec3};
use bevy_egui::egui;
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::table_write::set_row;
use wildstar_formats::tbl::{Table, Value};

use crate::npc_data::Texts;
use crate::places::{Link, Places, Scope};
use crate::prop_edit::{Mouse, View};

const ZONE_TABLE: &str = "DB/WorldZone.tbl";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Kind { Quest, Hub, Event, Challenge, Lore, Mission, Taxi, Place, Achievement }

/// Title, marker colour and what the server has for it.
const KINDS: [(Kind, &str, [u8; 3], &str); 9] = [
    (Kind::Quest, "Quests", [255, 215, 0], "Server: has a quest module."),
    (Kind::Hub, "Quest hubs", [255, 160, 40], "Client side."),
    (Kind::Event, "Public events", [255, 90, 90], "Server: has a public event module."),
    (Kind::Challenge, "Challenges", [190, 120, 255], "Server: no challenge module found."),
    (Kind::Lore, "Datacubes and lore", [90, 220, 255], "Server: has a datacube module."),
    (Kind::Mission, "Path missions", [120, 255, 140], "Server: has a path module."),
    (Kind::Taxi, "Taxi", [255, 255, 255], "Server: only partly (taxi entity)."),
    (Kind::Place, "Map places", [200, 200, 200], "Client side."),
    (Kind::Achievement, "Achievements", [180, 160, 120], "Server: has an achievement module."),
];

#[derive(Clone)]
pub struct Item {
    pub kind: Kind,
    pub id: u32,
    pub zone: u32,
    /// World of `at`; 0 when there is no place.
    pub world: u32,
    pub at: Option<[f32; 3]>,
    /// The `WorldLocation2` row, and the column that names it; empty when the
    /// entry cannot be given another place.
    pub location: u32,
    pub table: &'static str,
    pub column: &'static str,
    pub name: String,
    pub detail: String,
}

#[derive(Default)]
pub struct Content {
    pub items: Vec<Item>,
    /// World id to map folder.
    maps: HashMap<u32, String>,
    pub(crate) parents: HashMap<u32, u32>,
    pub(crate) zone_names: HashMap<u32, String>,
    /// Sound kit of each zone now, and as shipped.
    pub(crate) kits: HashMap<u32, u32>,
    pub(crate) shipped: HashMap<u32, u32>,
    /// Place to the first entry that uses it.
    users: HashMap<u32, usize>,
}

impl Content {
    fn index_users(&mut self) {
        self.users.clear();
        for (i, item) in self.items.iter().enumerate() {
            if item.location != 0 {
                self.users.entry(item.location).or_insert(i);
            }
        }
    }

    fn label(&self, place: u32) -> Option<String> {
        let item = &self.items[*self.users.get(&place)?];
        Some(format!("{}: {}", title(item.kind), item.name))
    }

    fn used_by(&self, place: u32) -> Vec<String> {
        self.items.iter().filter(|i| i.location == place)
            .map(|i| format!("{}: {}", title(i.kind), i.name)).collect()
    }

    /// The worlds that use the map folder `map`.
    fn worlds(&self, map: &str) -> Vec<u32> {
        let mut worlds: Vec<u32> = self.maps.iter()
            .filter(|(_, m)| m.eq_ignore_ascii_case(map)).map(|(&w, _)| w).collect();
        worlds.sort_unstable();
        worlds
    }

    /// The zone with all its sub zones.
    pub fn family(&self, zone: u32) -> BTreeSet<u32> {
        let mut family = BTreeSet::from([zone]);
        for &candidate in self.parents.keys() {
            let mut at = candidate;
            for _ in 0..16 {
                let Some(&parent) = self.parents.get(&at) else { break };
                if parent == zone {
                    family.insert(candidate);
                    break;
                }
                at = parent;
            }
        }
        family
    }

    /// Sound kits in use, each with the zones that use it.
    pub(crate) fn used_kits(&self) -> Vec<(u32, String)> {
        let mut users: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
        let mut zones: Vec<(&u32, &u32)> = self.shipped.iter().filter(|(_, kit)| **kit != 0).collect();
        zones.sort();
        for (zone, &kit) in zones {
            let names = users.entry(kit).or_default();
            if let Some(name) = self.zone_names.get(zone)
                && !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let mut list: Vec<(u32, String)> = users.into_iter().map(|(kit, names)| {
            let more = if names.len() > 2 { format!(" +{}", names.len() - 2) } else { String::new() };
            let shown = names.into_iter().take(2).collect::<Vec<_>>().join(", ");
            (kit, format!("{shown}{more}"))
        }).collect();
        list.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
        list
    }
}

fn title(kind: Kind) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map_or("", |k| k.1)
}

pub(crate) fn number(table: &Table, row: &[Value], column: &str) -> u32 {
    table.get(row, column).and_then(Value::as_id).unwrap_or(0)
}

/// The table as the game folder has it, else as shipped.
pub(crate) fn read_table(index: &AssetIndex, game: Option<&Path>, name: &str) -> Result<Table, String> {
    if let Some(own) = game.map(|g| g.join("DB").join(name)).filter(|p| p.is_file()) {
        return Table::read_file(&own);
    }
    let asset = index.resolve(&format!("DB/{name}"))
        .or_else(|| index.find_name(name).into_iter().next())
        .ok_or_else(|| format!("{name} not found"))?;
    Table::read_file(&asset.path)
}

/// Only the zone table is needed to choose music or a sky.
pub(crate) fn zone_info(index: &AssetIndex, zones: &Table, texts: Option<&Texts>) -> Result<Content, String> {
    let mut content = Content::default();

    for row in &zones.rows {
        let id = number(zones, row, "ID");
        content.parents.insert(id, number(zones, row, "parentZoneId"));
        content.kits.insert(id, number(zones, row, "soundZoneKitId"));
        if let Some(name) = texts.and_then(|t| t.get(number(zones, row, "localizedTextIdName"))) {
            content.zone_names.insert(id, name);
        }
    }
    // Without the game folder's changes.
    let shipped = read_table(index, None, "WorldZone.tbl")?;
    for row in &shipped.rows {
        content.shipped.insert(number(&shipped, row, "ID"), number(&shipped, row, "soundZoneKitId"));
    }

    Ok(content)
}

pub fn load(index: &AssetIndex, game: Option<&Path>) -> Result<Content, String> {
    let texts = game.map(|g| g.join("ClientDataEN/en-US.bin")).filter(|p| p.is_file())
        .and_then(|p| std::fs::read(p).ok()).and_then(Texts::parse)
        .or_else(|| Texts::load(index));
    let text = |id: u32| texts.as_ref().and_then(|t| t.get(id));
    let table = |name: &str| read_table(index, game, name);
    let mut content = zone_info(index, &table("WorldZone.tbl")?, texts.as_ref())?;

    let worlds = table("World.tbl")?;
    for row in &worlds.rows {
        if let Some(path) = worlds.get(row, "assetPath").and_then(Value::as_text)
            && let Some(map) = path.rsplit(['\\', '/']).next() {
            content.maps.insert(number(&worlds, row, "ID"), map.to_string());
        }
    }

    // Places: id to (world, zone, position).
    let locations = table("WorldLocation2.tbl")?;
    let mut places: HashMap<u32, (u32, u32, [f32; 3])> = HashMap::new();
    for row in &locations.rows {
        let at = ["position0", "position1", "position2"]
            .map(|c| locations.get(row, c).and_then(Value::as_float).unwrap_or(0.0));
        places.insert(number(&locations, row, "ID"),
            (number(&locations, row, "worldId"), number(&locations, row, "worldZoneId"), at));
    }

    let items = &mut content.items;
    // One entry: the zone falls back to the zone of the place.
    let mut add = |kind, id, zone: u32, location: u32, source: (&'static str, &'static str),
        name: Option<String>, detail: String| {
        let place = places.get(&location);
        let zone = if zone != 0 { zone } else { place.map_or(0, |p| p.1) };
        if zone == 0 { return; }
        items.push(Item { kind, id, zone, world: place.map_or(0, |p| p.0), at: place.map(|p| p.2),
            location, table: source.0, column: source.1,
            name: name.unwrap_or_else(|| "(no name)".into()), detail });
    };

    let objectives = table("QuestObjective.tbl")?;
    let goals: HashMap<u32, (u32, u32)> = objectives.rows.iter().map(|row| (number(&objectives, row, "ID"),
        (number(&objectives, row, "localizedTextIdFull"),
            number(&objectives, row, "worldLocationsIdIndicator00")))).collect();
    let quests = table("Quest2.tbl")?;
    for row in &quests.rows {
        let mut location = number(&quests, row, "WorldLocation2IdReceiver");
        let mut detail = format!("Level {}", number(&quests, row, "conLevel"));
        for column in ["objective0", "objective01", "objective02", "objective03", "objective04", "objective05"] {
            let Some(&(words, place)) = goals.get(&number(&quests, row, column)) else { continue };
            if location == 0 { location = place; }
            if let Some(words) = text(words) {
                detail.push_str("\n- ");
                detail.push_str(&words);
            }
        }
        add(Kind::Quest, number(&quests, row, "ID"), number(&quests, row, "worldZoneId"), location,
            ("Quest2.tbl", "WorldLocation2IdReceiver"), text(number(&quests, row, "localizedTextIdTitle")), detail);
    }

    // Tables whose rows carry a name and one place.
    let plain: [(Kind, &'static str, &str, &'static str, &str); 8] = [
        (Kind::Hub, "QuestHub.tbl", "localizedTextIdName", "worldLocation2Id", ""),
        (Kind::Event, "PublicEvent.tbl", "localizedTextIdName", "worldLocation2Id", ""),
        (Kind::Challenge, "Challenge.tbl", "localizedTextIdName", "worldLocation2IdStartLocation", ""),
        (Kind::Lore, "Datacube.tbl", "localizedTextIdTitle", "worldLocation2Id", "localizedTextIdText00"),
        (Kind::Lore, "ArchiveArticle.tbl", "localizedTextIdTitle", "", "localizedTextIdText00"),
        (Kind::Place, "CityDirection.tbl", "localizedTextIdName", "worldLocation2Id00", ""),
        (Kind::Taxi, "TaxiNode.tbl", "localizedTextId", "worldLocation2Id", ""),
        (Kind::Achievement, "Achievement.tbl", "localizedTextIdTitle", "", "localizedTextIdDesc"),
    ];
    for (kind, file, name, location, detail) in plain {
        let rows = table(file)?;
        for row in &rows.rows {
            let mut at = number(&rows, row, location);
            if at == 0 && kind == Kind::Challenge {
                at = number(&rows, row, "worldLocation2IdIndicator");
            }
            add(kind, number(&rows, row, "ID"), number(&rows, row, "worldZoneId"), at, (file, location),
                text(number(&rows, row, name)), text(number(&rows, row, detail)).unwrap_or_default());
        }
    }

    let episodes = table("PathEpisode.tbl")?;
    let episode_zones: HashMap<u32, u32> = episodes.rows.iter()
        .map(|row| (number(&episodes, row, "ID"), number(&episodes, row, "worldZoneId"))).collect();
    let missions = table("PathMission.tbl")?;
    for row in &missions.rows {
        let path = ["Soldier", "Settler", "Scientist", "Explorer"]
            .get(number(&missions, row, "pathTypeEnum") as usize).copied().unwrap_or("?");
        let zone = episode_zones.get(&number(&missions, row, "pathEpisodeId")).copied().unwrap_or(0);
        let summary = text(number(&missions, row, "localizedTextIdSummary")).unwrap_or_default();
        add(Kind::Mission, number(&missions, row, "ID"), zone, number(&missions, row, "worldLocation2Id00"),
            ("PathMission.tbl", "worldLocation2Id00"), text(number(&missions, row, "localizedTextIdName")), format!("{path}\n{summary}"));
    }

    // Map places carry their own position; the map zone says which zone and world.
    let map_zones = table("MapZone.tbl")?;
    let zone_of: HashMap<u32, u32> = map_zones.rows.iter()
        .map(|row| (number(&map_zones, row, "ID"), number(&map_zones, row, "worldZoneId"))).collect();
    let joins = table("MapZoneWorldJoin.tbl")?;
    let world_of: HashMap<u32, u32> = joins.rows.iter()
        .map(|row| (number(&joins, row, "mapZoneId"), number(&joins, row, "worldId"))).collect();
    let pois = table("MapZonePOI.tbl")?;
    for row in &pois.rows {
        let map_zone = number(&pois, row, "mapZoneId");
        let zone = zone_of.get(&map_zone).copied().unwrap_or(0);
        if zone == 0 { continue; }
        let at = ["pos0", "pos1", "pos2"].map(|c| pois.get(row, c).and_then(Value::as_float).unwrap_or(0.0));
        let world = world_of.get(&map_zone).copied().unwrap_or(0);
        content.items.push(Item { kind: Kind::Place, id: number(&pois, row, "ID"), zone, world,
            at: (world != 0).then_some(at),
            location: 0, table: "", column: "",
            name: text(number(&pois, row, "localizedTextId")).unwrap_or_else(|| "(no name)".into()),
            detail: String::new() });
    }
    content.items.sort_by(|a, b| (a.kind, &a.name, a.id).cmp(&(b.kind, &b.name, b.id)));
    content.index_users();
    Ok(content)
}

/// Give `zone` the sound kit `kit` in the game folder's zone table.
pub(crate) fn set_music(index: &AssetIndex, game: &Path, zone: u32, kit: u32) -> Result<(), String> {
    let bytes = crate::zone_sky::current(index, game, ZONE_TABLE, ZONE_TABLE)?;
    let column = Table::from_bytes(&bytes)?.column("soundZoneKitId")
        .ok_or("WorldZone: no sound column")?;
    let changed = set_row(&bytes, zone, &[(column, kit)])?;
    crate::zone_sky::save(&game.join(ZONE_TABLE), &changed)
}

#[derive(Default)]
pub struct ZoneContent {
    content: Option<Content>,
    error: String,
    pub markers: bool,
    search: String,
    /// The zone and map the list and the markers are for.
    zone: Option<u32>,
    map: String,
    family: BTreeSet<u32>,
    message: String,
    /// Where a click in the list wants the camera.
    pub jump: Option<Vec3>,
    pub places: Places,
}

impl ZoneContent {
    pub(crate) fn refresh_zones(&mut self, info: &Content) {
        if let Some(content) = &mut self.content {
            content.parents.clone_from(&info.parents);
            content.zone_names.clone_from(&info.zone_names);
            content.kits.clone_from(&info.kits);
            self.family.clear();
        }
    }

    pub fn zone(&self) -> Option<u32> {
        self.zone
    }

    /// Entries follow their places.
    fn follow_places(&mut self) {
        let Some(content) = self.content.as_mut() else { return };
        for item in &mut content.items {
            if item.location != 0 && let Some(place) = self.places.get(item.location) {
                item.at = Some(place.at);
                item.world = place.world;
            }
        }
    }

    fn relink(&mut self, link: Link) {
        let Some(content) = self.content.as_mut() else { return };
        for item in content.items.iter_mut().filter(|i| i.table == link.table && i.id == link.row) {
            item.location = link.after;
            if link.after == 0 { item.at = None; item.world = 0; }
        }
        content.index_users();
    }

    /// Undo or redo one change of places.
    pub fn step(&mut self, redo: bool) -> bool {
        let Some(link) = self.places.step(redo) else { return false };
        if let Some(link) = link { self.relink(link); }
        self.follow_places();
        true
    }

    /// Markers, clicks and the gizmo of the places.
    #[allow(clippy::too_many_arguments)]
    pub fn places_view(&mut self, view: &View, mouse: &Mouse, painter: &egui::Painter,
        hit: &dyn Fn(bevy::prelude::Ray3d) -> Option<Vec3>, zone_at: &dyn Fn(Vec3) -> Option<u32>,
        typing: bool, escape: bool, index: &AssetIndex, game: &dyn Fn() -> Option<std::path::PathBuf>) {
        let (Some(content), Some(zone)) = (self.content.as_ref(), self.zone) else { return };
        let worlds = content.worlds(&self.map);
        let scope = Scope { zone, family: &self.family, worlds: &worlds };
        if self.places.view(view, mouse, painter, &scope, hit, zone_at, &|id| content.label(id),
            typing, escape, index, game) {
            self.follow_places();
        }
    }

    fn on_map(&self, content: &Content, item: &Item) -> bool {
        content.maps.get(&item.world).is_some_and(|m| m.eq_ignore_ascii_case(&self.map))
    }

    pub fn panel(&mut self, ui: &mut egui::Ui, zone: Option<u32>, map: &str, index: Option<&AssetIndex>,
        game: Option<&Path>) {
        ui.strong("Contents of the zone");
        let Some(index) = index else {
            ui.small("No ClientData.");
            return;
        };
        if self.content.is_none() {
            if !self.error.is_empty() {
                ui.colored_label(egui::Color32::DARK_RED, &self.error);
                if ui.button("Try again").clicked() { self.error.clear(); }
                return;
            }
            if !ui.button("Read the game tables").clicked() {
                return;
            }
            match load(index, game) {
                Ok(content) => self.content = Some(content),
                Err(error) => {
                    self.error = error;
                    return;
                }
            }
            if let Err(error) = self.places.load(index, game) {
                self.places.message = error;
            }
            self.family.clear();
            self.zone = None;
        }
        let Some(content) = self.content.as_ref() else { return };
        self.map = map.to_string();
        let Some(zone) = zone else {
            ui.small("Choose a zone in the list above, or select a cell that has one.");
            self.zone = None;
            return;
        };
        if self.zone != Some(zone) || self.family.is_empty() {
            self.zone = Some(zone);
            self.family = content.family(zone);
            self.message.clear();
        }
        ui.label(format!("{} [{zone}], {} sub zones",
            content.zone_names.get(&zone).map_or("(no name)", String::as_str), self.family.len() - 1));
        ui.checkbox(&mut self.markers, "Show in the world");
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.text_edit_singleline(&mut self.search);
        });
        let query = self.search.to_lowercase();
        let mut jump = None;
        let mut message = None;
        let mut reload = false;
        let mut put = None;
        let mut picked = None;
        let selected_place = self.places.selected;
        for (kind, title, color, server) in KINDS {
            let found: Vec<&Item> = content.items.iter()
                .filter(|i| i.kind == kind && self.family.contains(&i.zone)
                    && (query.is_empty() || i.name.to_lowercase().contains(&query)
                        || i.id.to_string() == query))
                .collect();
            let heading = egui::RichText::new(format!("{title} ({})", found.len()))
                .color(egui::Color32::from_rgb(color[0] / 2, color[1] / 2, color[2] / 2));
            egui::CollapsingHeader::new(heading).id_salt(("zone-content", title)).show(ui, |ui| {
                ui.small(server);
                egui::ScrollArea::vertical().id_salt(("zone-content-list", title)).max_height(200.0)
                    .auto_shrink([false, true])
                    .show_rows(ui, ui.spacing().interact_size.y, found.len(), |ui, rows| {
                        for item in &found[rows] {
                            let here = item.at.is_some() && self.on_map(content, item);
                            let mark = if here { "" } else { "  -" };
                            let row = ui.selectable_label(false, format!("{}  [{}]{mark}", item.name, item.id))
                                .on_hover_ui(|ui| {
                                    ui.strong(&item.name);
                                    if !item.detail.is_empty() { ui.label(&item.detail); }
                                    ui.small(match content.maps.get(&item.world) {
                                        Some(map) if item.at.is_some() => format!("On map {map}"),
                                        _ => "No place in the world".into(),
                                    });
                                });
                            if let Some(place) = selected_place.filter(|_| !item.column.is_empty()) {
                                row.context_menu(|ui| {
                                    let verb = if item.kind == Kind::Quest { "Turn in" } else { "Put" };
                                    if ui.button(format!("{verb} at place {place}")).clicked() {
                                        put = Some((item.table, item.column, item.id, item.location, place));
                                        ui.close();
                                    }
                                });
                            }
                            if row.clicked() {
                                if item.location != 0 {
                                    picked = Some(item.location);
                                }
                                match item.at.filter(|_| here) {
                                    Some(at) => jump = Some(Vec3::from_array(at)),
                                    None => message = Some(match content.maps.get(&item.world) {
                                        Some(map) if item.at.is_some() => format!("That is on map {map}."),
                                        _ => "It has no place in the world.".into(),
                                    }),
                                }
                            }
                        }
                    });
            });
        }

        if picked.is_some() {
            self.places.select(picked);
        }
        ui.separator();
        ui.strong("Places");
        let worlds = content.worlds(&self.map);
        let scope = Scope { zone, family: &self.family, worlds: &worlds };
        if let Some(at) = self.places.panel(ui, &scope, &|id| content.label(id), &|id| content.used_by(id)) {
            jump = Some(at);
        }
        ui.separator();

        if let Some((table, column, row, before, after)) = put {
            let link = Link { table, row, before, after };
            match self.places.link(index, game, column, link) {
                Ok(()) => {
                    self.relink(link);
                    self.follow_places();
                    message = Some(format!("Entry {row} now uses place {after}."));
                }
                Err(error) => message = Some(error),
            }
        }
        if let Some(message) = message { self.message = message; }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        if ui.small_button("Read tables again").clicked() { reload = true; }
        if jump.is_some() { self.jump = jump; }
        if reload {
            match load(index, game) {
                Ok(content) => {
                    self.content = Some(content);
                    self.family.clear();
                    if let Err(error) = self.places.load(index, game) {
                        self.places.message = error;
                    }
                }
                Err(error) => self.message = error,
            }
        }
    }

    /// Markers of the listed zone over the 3D view.
    pub fn overlay(&self, painter: &egui::Painter, camera: &Camera, transform: &GlobalTransform, scale: f32) {
        let Some(content) = self.content.as_ref().filter(|_| self.markers && self.zone.is_some()) else { return };
        let eye = transform.translation();
        let mut near: Vec<(f32, &Item)> = content.items.iter()
            .filter(|i| self.family.contains(&i.zone) && self.on_map(content, i))
            .filter_map(|i| Some((eye.distance(Vec3::from_array(i.at?)), i)))
            .filter(|(distance, _)| *distance < 2000.0)
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (order, (distance, item)) in near.into_iter().take(400).enumerate() {
            let Some(at) = item.at else { continue };
            let Ok(at) = camera.world_to_viewport(transform, Vec3::from_array(at) + Vec3::Y) else { continue };
            let at = egui::pos2(at.x * scale, at.y * scale);
            let [r, g, b] = KINDS.iter().find(|k| k.0 == item.kind).map_or([255; 3], |k| k.2);
            let color = egui::Color32::from_rgb(r, g, b);
            painter.circle(at, 4.0, color, egui::Stroke::new(1.0, egui::Color32::BLACK));
            if order < 40 && distance < 600.0 {
                let above = at - egui::vec2(0.0, 6.0);
                painter.text(above + egui::vec2(1.0, 1.0), egui::Align2::CENTER_BOTTOM, &item.name,
                    egui::FontId::proportional(11.0), egui::Color32::BLACK);
                painter.text(above, egui::Align2::CENTER_BOTTOM, &item.name,
                    egui::FontId::proportional(11.0), color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_takes_its_sub_zones_along() {
        let content = Content { parents: HashMap::from([(1, 0), (2, 1), (3, 2), (4, 0)]), ..Default::default() };
        assert_eq!(content.family(1), BTreeSet::from([1, 2, 3]));
        assert_eq!(content.family(3), BTreeSet::from([3]));
    }

    /// `cargo test --release -p ParaWorldEditor real_zone_content -- --ignored --nocapture`,
    /// with `WildStar/` present: reads all tables and changes music in a temporary folder.
    #[test]
    #[ignore]
    fn real_zone_content_and_music() {
        use wildstar_formats::assets::AssetRoots;
        let client = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../WildStar/Client64");
        let index = AssetIndex::build(AssetRoots::discover(&client.canonicalize().unwrap()).unwrap());
        let started = std::time::Instant::now();
        let content = load(&index, None).unwrap();
        println!("read in {:?}", started.elapsed());
        let family = content.family(1414);
        for (kind, title, ..) in KINDS {
            let found: Vec<&Item> = content.items.iter()
                .filter(|i| i.kind == kind && family.contains(&i.zone)).collect();
            let placed = found.iter().filter(|i| i.at.is_some()).count();
            println!("{title}: {} ({placed} placed) e.g. {:?}", found.len(),
                found.iter().take(2).map(|i| (&i.name, i.world, i.at)).collect::<Vec<_>>());
        }
        assert!(content.items.iter().any(|i| i.kind == Kind::Quest && family.contains(&i.zone)));
        let game = std::env::temp_dir().join(format!("paraworld-music-{}", std::process::id()));
        let kit = content.used_kits()[0].0;
        set_music(&index, &game, 1414, kit).unwrap();
        assert_eq!(load(&index, Some(&game)).unwrap().kits[&1414], kit);
        std::fs::remove_dir_all(game).unwrap();
    }
}
