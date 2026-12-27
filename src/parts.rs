//! The parts folder `RESSOURCE`: pieces of ground, styles, landforms and palettes that lie
//! beside the user's own ones in every library. And the run that makes them from places of
//! the original maps chosen by `tools/resource_parts.py`: ground, textures and vertex
//! colours only, never objects, water or holes.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use wildstar_formats::assets::{AssetIndex, AssetRoots};
use wildstar_formats::zone::MapDiscovery;

use crate::area_ops;
use crate::area_tool::Copied;
use crate::landform::{Form, Profile};
use crate::slice_view::Look;
use crate::style::Style;
use crate::{chunk_file, originals};

const NAME: &str = "RESSOURCE";

/// The parts folder: beside the program, or in the checkout it was built in.
pub fn folder() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND.get_or_init(|| {
        if let Some(set) = std::env::var_os("PARAWORLD_RESOURCES") { return Some(PathBuf::from(set)); }
        // Tests must not depend on what lies there.
        if cfg!(test) { return None; }
        let program = std::env::current_exe().ok()?;
        program.ancestors().skip(1).flat_map(|p| [p.join(NAME), p.join("WildstarTools/ParaWorldEditor").join(NAME)]).find(|p| p.is_dir())
    }).as_deref()
}

/// Files with an ending in one kind of parts, also one folder deeper.
pub fn files(kind: &str, ending: &str) -> Vec<PathBuf> {
    folder().map(|f| below(&f.join(kind), ending)).unwrap_or_default()
}

/// Files with an ending in a folder and the folders in it.
pub fn below(folder: &Path, ending: &str) -> Vec<PathBuf> {
    let list = |folder: &Path| -> Vec<PathBuf> { std::fs::read_dir(folder).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default() };
    let mut found = list(folder);
    found.extend(found.clone().iter().filter(|p| p.is_dir()).flat_map(|p| list(p)));
    found.retain(|p| p.extension().is_some_and(|e| e == ending));
    found
}

#[derive(Deserialize)]
struct Place { zone: String, #[serde(default)] form: String, map: String, name: String, area: [f32; 4], #[serde(default)] rise: f32 }
#[derive(Deserialize)]
struct List { parts: Vec<Place>, styles: Vec<Place> }

/// What a place showed, for palettes and overviews.
#[derive(Serialize)]
struct Fact { zone: String, name: String, form: String, map: String, area: [f32; 4], rise: f32, textures: Vec<(u32, f32)>, colors: Vec<([u8; 3], u32)>, picture: String }

/// Only the ground with its textures and colours.
fn bare(copied: &mut Copied) {
    copied.objects.clear();
    copied.twins.clear();
    copied.water.clear();
    copied.holes.clear();
    copied.zones.clear();
    copied.sky.clear();
}

fn fact(place: &Place, copied: &Copied, picture: String) -> Fact {
    let (mut textures, mut colors) = (BTreeMap::<u32, f32>::new(), HashMap::<[u8; 3], u32>::new());
    for (id, share) in copied.textures.values().flatten().filter(|l| l.0 != 0 && l.1 > 0.0) { *textures.entry(*id).or_default() += share; }
    for c in copied.colors.values() { *colors.entry([c[0] & 0xF8, c[1] & 0xF8, c[2] & 0xF8]).or_default() += 1; }
    let all: f32 = textures.values().sum::<f32>().max(1.0);
    let mut textures: Vec<(u32, f32)> = textures.into_iter().map(|(id, n)| (id, n / all)).filter(|t| t.1 > 0.003).collect();
    textures.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut colors: Vec<_> = colors.into_iter().collect();
    colors.sort_by_key(|c| (std::cmp::Reverse(c.1), c.0));
    colors.truncate(400);
    Fact { zone: place.zone.clone(), name: place.name.clone(), form: place.form.clone(), map: place.map.clone(), area: place.area, rise: place.rise, textures, colors, picture }
}

/// Whether a place lies in the uneven round outline between two corners.
fn inside(at: Vec2, low: Vec2, high: Vec2) -> bool {
    let half = (high - low) / 2.0;
    let from = (at - low - half) / half;
    let turn = from.y.atan2(from.x);
    let start = (low.x * 0.13 + low.y * 0.07).sin() * 6.0;
    let reach = 0.92 + 0.05 * (turn * 3.0 + start).sin() + 0.03 * (turn * 7.0 - start * 2.0).sin();
    // Between a circle and a square.
    (from.x.abs().powf(2.6) + from.y.abs().powf(2.6)).powf(1.0 / 2.6) <= reach
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().ok_or("no folder")?).map_err(|e| e.to_string())?;
    std::fs::write(path, serde_json::to_vec(value).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))
}

/// `list|parts folder|pictures folder|client root`: make every part of the list.
pub fn make(order: &str) -> Result<String, String> {
    let [list, out, pictures, client] = order.split('|').collect::<Vec<_>>()[..] else { return Err("needs list|parts|pictures|client".into()) };
    let list: List = serde_json::from_slice(&std::fs::read(list).map_err(|e| format!("{list}: {e}"))?).map_err(|e| e.to_string())?;
    let (out, pictures) = (Path::new(out), Path::new(pictures));
    std::fs::create_dir_all(pictures).map_err(|e| e.to_string())?;
    let index = AssetIndex::build(AssetRoots::discover(Path::new(client))?);
    let library: Vec<_> = crate::terrain_material::decode_layers(&index)?.into_values().collect();
    let root = index.roots.as_ref().ok_or("no client")?.client_data.join("Map");
    let jobs: Vec<(&Place, bool)> = list.parts.iter().map(|p| (p, false)).chain(list.styles.iter().map(|p| (p, true))).collect();
    let mut maps: HashMap<&str, MapDiscovery> = HashMap::new();
    for name in jobs.iter().map(|j| j.0.map.as_str()).collect::<HashSet<_>>() {
        let mut map = MapDiscovery::scan_dir(&root.join(name))?;
        map.tiles.retain(|_, p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| !s.to_lowercase().contains("_low")));
        maps.insert(name, map);
    }
    // The strongest place of each form teaches the landform of its zone.
    let mut first = HashSet::new();
    let teach: HashMap<usize, (Form, &str)> = list.parts.iter().enumerate().filter_map(|(i, p)| {
        let form = match p.form.as_str() { "Berg" | "Huegel" => Form::Hill, "Klippe" => Form::Cliff, "Weg" => Form::Path, "Ufer" | "Tal" => Form::Bank, _ => return None };
        first.insert((p.zone.as_str(), p.form.as_str())).then_some((i, (form, p.form.as_str())))
    }).collect();
    let (next, told) = (AtomicUsize::new(0), Mutex::new((Vec::<Fact>::new(), Vec::<String>::new())));
    std::thread::scope(|scope| for _ in 0..6 { scope.spawn(|| loop {
        let n = next.fetch_add(1, Ordering::Relaxed);
        let Some(&(place, dress)) = jobs.get(n) else { break };
        let done = (|| -> Result<Fact, String> {
            let [a, b, c, d] = place.area;
            let (low, high) = (Vec2::new(a, b), Vec2::new(c, d));
            // What stands alone gets an uneven round outline; ways, valleys and cliffs run to the edge.
            let round = !dress && matches!(place.form.as_str(), "Berg" | "Huegel" | "Kessel" | "Felsland");
            let points: HashSet<_> = area_ops::rectangle(low, high).into_iter()
                .filter(|&k| !round || inside(area_ops::world(k), low, high)).collect();
            let feather = if dress { 0.0 } else if round { ((c - a) * 0.22).min(70.0) } else { 40.0 };
            let mut copied = originals::piece(&maps[place.map.as_str()], points, feather)?;
            bare(&mut copied);
            let look = Look::new(&copied, &library, Some(&index));
            let picture = format!("{n:04}.png");
            let image = image::RgbaImage::from_raw(SIDE as u32, SIDE as u32, chunk_file::picture(&copied, look.as_ref(), SIDE)).ok_or("picture")?;
            image.save(pictures.join(&picture)).map_err(|e| e.to_string())?;
            let told = fact(place, &copied, picture);
            let file = |kind: &str, folder: &str, name: &str, ending: &str| out.join(kind).join(folder).join(chunk_file::file_name(name)).with_extension(ending);
            if dress {
                write_json(&file("Styles", "", &place.name, "style"), &Style::measure(place.name.clone(), place.map.clone(), &copied)?)?;
                return Ok(told);
            }
            if let Some((form, kind)) = teach.get(&n) {
                let name = format!("{} {kind}", place.zone);
                // Too little textured ground teaches nothing; the piece itself is still good.
                if let Ok(mut profile) = Profile::learn(name.clone(), place.map.clone(), *form, &copied) {
                    profile.things.clear();
                    write_json(&file("Landforms", "", &name, "landform"), &profile)?;
                }
            }
            copied.marks.clear();
            chunk_file::save(&file("Chunks", &place.zone, &place.name, "chunk"), &copied, look.as_ref())?;
            Ok(told)
        })();
        let mut told = told.lock().unwrap();
        match done { Ok(fact) => told.0.push(fact), Err(error) => told.1.push(format!("{} {}: {error}", place.zone, place.name)) }
    }); });
    let (mut facts, errors) = told.into_inner().unwrap();
    facts.sort_by(|a, b| a.picture.cmp(&b.picture));
    write_json(&pictures.join("facts.json"), &facts)?;
    Ok(format!("{} parts made, {} failed\n{}", facts.len(), errors.len(), errors.join("\n")))
}
const SIDE: usize = 224;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_round_outline_keeps_the_middle_and_drops_the_corners() {
        let (low, high) = (Vec2::new(-64.0, 320.0), Vec2::new(128.0, 512.0));
        let all: Vec<Vec2> = (0..=48).flat_map(|z| (0..=48).map(move |x| low + Vec2::new(x as f32, z as f32) * 4.0)).collect();
        let kept = all.iter().filter(|p| inside(**p, low, high)).count() as f32 / all.len() as f32;
        assert!((0.65..0.9).contains(&kept), "{kept}");
        assert!(inside((low + high) / 2.0, low, high) && !inside(low, low, high) && !inside(high, low, high));
    }

    #[test]
    fn nothing_but_the_ground_stays() {
        let mut c = Copied::default();
        c.clip.points.insert((0, 0), (1.0, 1.0));
        c.textures.insert((0, 0), [(7, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]);
        c.colors.insert((0, 0), [9, 17, 200, 255]);
        c.holes.insert((0, 0));
        c.zones.insert((0, 0), [5; 16]);
        c.sky.insert((0, 0), Vec::new());
        c.twins.push(0);
        bare(&mut c);
        assert!(c.objects.is_empty() && c.twins.is_empty() && c.water.is_empty() && c.holes.is_empty() && c.zones.is_empty() && c.sky.is_empty());
        let place = Place { zone: "Z".into(), form: String::new(), map: "M".into(), name: "N".into(), area: [0.0; 4], rise: 1.0 };
        let fact = fact(&place, &c, String::new());
        assert_eq!((c.clip.points.len(), fact.textures, fact.colors), (1, vec![(7, 1.0)], vec![([8, 16, 200], 1)]));
    }
}
