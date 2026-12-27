//! A background index of only the current map. Live tiles take priority over disk results.
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use wildstar_formats::area::RawArea;
use wildstar_formats::zone::MapDiscovery;

#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Ids {
    pub zones: BTreeSet<u32>,
    pub skies: BTreeSet<u32>,
}

impl Ids {
    pub fn read(area: &RawArea) -> Self {
        let mut ids = Self::default();
        for cell in area.cells.iter().flatten() {
            if let Some(slots) = cell.zones() {
                if let Some(flags) = cell.block(16) {
                    let mut used = [false; 4];
                    for f in flags { used[((f >> 3) & 3) as usize] = true; }
                    for (id, yes) in slots.into_iter().zip(used) {
                        if yes && id != 0 { ids.zones.insert(id); }
                    }
                } else if slots[0] != 0 { ids.zones.insert(slots[0]); }
            }
            if let Some(corners) = cell.sky_ids() {
                ids.skies.extend(corners.into_iter().flatten().filter(|&id| id != 0));
            }
        }
        ids
    }
}

type Scan = Mutex<mpsc::Receiver<(PathBuf, Option<Ids>)>>;

#[derive(Default)]
pub struct MapIndex {
    key: Option<PathBuf>,
    pub title: String,
    scan: Option<Scan>,
    disk: HashMap<PathBuf, Ids>,
    live: HashMap<PathBuf, Ids>,
    pub used: Ids,
    pub created: BTreeSet<u32>,
    pub failed: usize,
    pub total: usize,
    pub done: usize,
    pub current: Ids,
    last: Option<(PathBuf, usize, u64)>,
}

fn standalone_key(path: &Path) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    if let Some((prefix, hex)) = stem.rsplit_once('.')
        && hex.len() == 4 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return path.with_file_name(prefix);
    }
    path.to_owned()
}

impl MapIndex {
    pub fn update(&mut self, map: Option<&MapDiscovery>, tile: Option<(&Path, &RawArea)>,
        serial: u64, game: Option<&Path>) -> bool {
        let key = map.map(|m| m.dir_path.clone()).or_else(|| tile.map(|(p,_)| standalone_key(p)));
        let switched = self.key != key;
        if switched {
            *self = Self { key: key.clone(), ..Default::default() };
            let Some(key) = key else { return true };
            self.title = map.map(|m| m.name.clone()).unwrap_or_else(||
                key.file_stem().unwrap_or_default().to_string_lossy().into_owned());
            let paths: Vec<PathBuf> = if let Some(map) = map {
                map.tiles.values().cloned().collect()
            } else if let Some((path,_)) = tile && key != path {
                std::fs::read_dir(path.parent().unwrap_or(Path::new("."))).into_iter().flatten()
                    .flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("area"))
                        && standalone_key(p) == key).collect()
            } else { Vec::new() };
            self.total = paths.len();
            let game = game.map(Path::to_owned);
            let (send, receive) = mpsc::sync_channel(32);
            self.scan = Some(Mutex::new(receive));
            std::thread::spawn(move || {
                for path in paths {
                    let override_file = game.as_ref().and_then(|g| {
                        let dir = path.parent()?;
                        if !dir.parent()?.file_name()?.eq_ignore_ascii_case("Map") { return None; }
                        Some(g.join("Map").join(dir.file_name()?).join(path.file_name()?))
                    }).filter(|p| p.is_file());
                    let source = override_file.as_deref().unwrap_or(&path);
                    let ids = wildstar_formats::archive::read_for_index(source)
                        .and_then(RawArea::from_bytes).ok().map(|a| Ids::read(&a));
                    if send.send((path, ids)).is_err() { break; }
                }
            });
        }
        let mut dirty = false;
        if let Some(rx) = &mut self.scan {
            for (p, ids) in rx.get_mut().unwrap().try_iter().take(32) {
                self.done += 1;
                if let Some(ids) = ids { self.disk.insert(p, ids); } else { self.failed += 1; }
                dirty = true;
            }
        }
        if let Some((p, area)) = tile {
            let signature = (p.to_owned(), area.original.as_ptr() as usize, serial);
            if self.last.as_ref() != Some(&signature) {
                self.current = Ids::read(area);
                self.live.insert(p.to_owned(), self.current.clone());
                self.last = Some(signature);
                dirty = true;
            }
        }
        if dirty {
            let mut used = Ids::default();
            for ids in self.disk.iter().filter(|(p,_)| !self.live.contains_key(*p))
                .map(|(_,ids)| ids).chain(self.live.values()) {
                used.zones.extend(&ids.zones);
                used.skies.extend(&ids.skies);
            }
            self.used = used;
        }
        switched
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::{builder::AreaBuilder, zone_write::CellAssign};

    fn sample(zone: u32) -> RawArea {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0,0).build().unwrap()).unwrap();
        let cells = [(0, CellAssign {zone: Some(zone), sky: Some(12), ..Default::default()})].into_iter().collect();
        RawArea::from_bytes(area.with_zone_sky(&cells).unwrap()).unwrap()
    }

    #[test]
    fn only_used_slots_count_and_map_switch_discards_old_choices() {
        let mut a = sample(10);
        let c = a.cells[0].as_mut().unwrap();
        c.blocks[28].as_mut().unwrap()[4..8].copy_from_slice(&11u32.to_le_bytes());
        c.blocks[16] = Some(vec![0;4096]);
        assert_eq!(Ids::read(&a).zones, BTreeSet::from([10]));
        a.cells[0].as_mut().unwrap().blocks[16].as_mut().unwrap()[50] = 8;
        let mut index = MapIndex::default();
        assert!(index.update(None, Some((Path::new("One.area"), &a)), 0, None));
        assert_eq!(index.used.zones, BTreeSet::from([10,11]));
        assert_eq!(index.used.skies, BTreeSet::from([12]));
        index.created.insert(555);
        assert!(index.update(None, Some((Path::new("Two.area"), &sample(99))), 0, None));
        assert_eq!(index.used.zones, BTreeSet::from([99]));
        assert!(index.created.is_empty());
    }

    #[test]
    fn neighbouring_tiles_are_included_and_live_edits_win() {
        let dir = std::env::temp_dir().join(format!("paraworld-map-scope-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let paths = [dir.join("Test.4040.area"), dir.join("Test.4041.area"), dir.join("Other.4042.area")];
        for (path,id) in paths.iter().zip([11,12,13]) { std::fs::write(path, sample(id).original).unwrap(); }
        let live = sample(21);
        let mut index = MapIndex::default();
        for _ in 0..500 {
            index.update(None,Some((&paths[0],&live)),0,None);
            if index.done == 2 { break; }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(index.total, 2);
        assert_eq!(index.used.zones,BTreeSet::from([12,21]));
        assert_eq!(index.current.zones,BTreeSet::from([21]));
        for path in paths { std::fs::remove_file(path).unwrap(); }
        std::fs::remove_dir(dir).unwrap();
    }
}
