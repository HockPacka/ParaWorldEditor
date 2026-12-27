//! Building kits of the Godot project: how its scenes stand side by side in the maps and rooms
//! that are already built there, and in the open `.ParaT` map. Scenes are read as text, so
//! Godot does not have to run; nothing in the project is changed.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use bevy::math::Affine3A;
use bevy::prelude::*;

use crate::godot_project::Scene;
use crate::kit_links::{self, Link, Table};
use crate::prop_edit::Pose;

/// Neighbours counted in the same folder and in all others.
const NEAREST: usize = 16;
const OTHERS: usize = 12;
/// Metres between two boxes that still count as touching.
const GAP: f32 = 0.3;

/// A scene that stands in another one.
#[derive(Clone, Debug, PartialEq)]
struct Stands {
    path: String,
    uid: String,
    at: Affine3A,
    /// Godot's number of the node. A map cut into pieces has the same ones again.
    node: u64,
}

#[derive(Default, Debug)]
struct Content {
    parts: Vec<Stands>,
    /// The scene is that other one with something added.
    base: Option<String>,
    /// Models (`.glb`) and scenes it is made of.
    made_of: HashSet<String>,
}

fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let start = line.find(&format!(" {name}=\""))? + name.len() + 3;
    line[start..].split_once('"').map(|v| v.0)
}

/// `Transform3D(...)`: three rows, then the place.
fn transform(text: &str) -> Option<Affine3A> {
    let v: Vec<f32> = text.strip_prefix("Transform3D(")?.trim_end().strip_suffix(')')?.split(',')
        .filter_map(|v| v.trim().parse().ok()).collect();
    let v: [f32; 12] = v.try_into().ok()?;
    Some(Affine3A::from_mat3_translation(
        Mat3::from_cols(Vec3::new(v[0], v[3], v[6]), Vec3::new(v[1], v[4], v[7]), Vec3::new(v[2], v[5], v[8])),
        Vec3::new(v[9], v[10], v[11])))
}

/// The placed scenes of a `.tscn`.
fn read(text: &str) -> Content {
    struct Node { path: String, parent: Option<String>, at: Affine3A, hidden: bool, scene: Option<(String, String)>, id: u64 }
    let mut content = Content::default();
    let mut scenes: HashMap<&str, (String, String)> = HashMap::new();
    // Where each node stands; none for those that are hidden or below something unknown.
    let mut places: HashMap<String, Option<Affine3A>> = HashMap::new();
    let mut open: Option<Node> = None;
    let mut close = |node: Option<Node>, content: &mut Content| {
        let Some(node) = node else { return };
        let Some(parent) = node.parent else {
            // The root: where it stands says nothing.
            places.insert(".".into(), Some(Affine3A::IDENTITY));
            content.base = node.scene.map(|s| s.0);
            return;
        };
        let at = places.get(&parent).copied().flatten().filter(|_| !node.hidden).map(|p| p * node.at);
        places.insert(node.path, at);
        if let Some(((path, uid), at)) = node.scene.zip(at) { content.parts.push(Stands { path, uid, at, node: node.id }); }
    };
    for line in text.lines() {
        if line.starts_with('[') {
            close(open.take(), &mut content);
            if line.starts_with("[ext_resource") && attribute(line, "type") == Some("PackedScene") {
                if let Some((path, id)) = attribute(line, "path").zip(attribute(line, "id")) {
                    content.made_of.insert(path.to_owned());
                    scenes.insert(id, (path.to_owned(), attribute(line, "uid").unwrap_or_default().to_owned()));
                }
            } else if line.starts_with("[node") && let Some(name) = attribute(line, "name") {
                let parent = attribute(line, "parent").map(str::to_owned);
                let path = match parent.as_deref() { None => ".".into(), Some(".") => name.to_owned(), Some(p) => format!("{p}/{name}") };
                let scene = line.split_once("instance=ExtResource(\"").and_then(|l| l.1.split_once('"')).and_then(|l| scenes.get(l.0)).cloned();
                let id = line.split_once(" unique_id=").and_then(|l| l.1.split([' ', ']']).next()?.parse().ok()).unwrap_or(0);
                open = Some(Node { path, parent, at: Affine3A::IDENTITY, hidden: false, scene, id });
            }
        } else if let Some(node) = &mut open {
            if let Some(value) = line.strip_prefix("transform = ") { node.at = transform(value).unwrap_or(node.at); }
            else if line == "visible = false" { node.hidden = true; }
        }
    }
    close(open, &mut content);
    content
}

/// The pose, unless it is mirrored, flattened or stretched.
fn pose(at: Affine3A) -> Option<Pose> {
    let (scale, rotation, position) = at.to_scale_rotation_translation();
    let even = scale.max_element() - scale.min_element() <= 0.02 * scale.max_element().abs();
    (even && at.matrix3.determinant() > 1e-4 && position.is_finite())
        .then(|| Pose { position, rotation: rotation.normalize(), scale: scale.x })
}

struct Part {
    key: String,
    pose: Pose,
    /// Middle and half the edges of its box at its size.
    middle: Vec3,
    half: Vec3,
    node: u64,
}
impl Part {
    fn new(scene: &Scene, pose: Pose, node: u64) -> Self {
        let (low, high) = (Vec3::from_array(scene.low), Vec3::from_array(scene.high));
        Self { key: scene.path.clone(), pose, node, half: (high - low) * 0.5 * pose.scale,
            middle: pose.position + pose.rotation * ((low + high) * 0.5 * pose.scale) }
    }

    fn touches(&self, other: &Self) -> bool {
        let axes = |p: &Self| [Vec3::X, Vec3::Y, Vec3::Z].map(|a| p.pose.rotation * a);
        let (mine, theirs) = (axes(self), axes(other));
        let reach = |half: Vec3, of: &[Vec3; 3], axis: Vec3| (0..3).map(|i| half[i] * of[i].dot(axis).abs()).sum::<f32>();
        let between = other.middle - self.middle;
        // Boxes with a gap between them have it along a side of one, near enough.
        mine.iter().chain(&theirs).all(|&a| between.dot(a).abs() - reach(self.half, &mine, a) - reach(other.half, &theirs, a) < GAP)
    }
}

fn folder(key: &str) -> &str { key.rsplit_once('/').map_or("", |k| k.0) }

/// What stands beside what in one place. `told` keeps a map and its cut up copy from counting twice.
fn collect(parts: &[Part], pairs: &mut HashMap<(String, String), Vec<Link>>, told: &mut HashSet<(u64, u64)>) {
    for (i, part) in parts.iter().enumerate() {
        let mut near: Vec<(f32, usize)> = parts.iter().enumerate()
            .filter(|(j, o)| *j != i && (o.pose.scale / part.pose.scale - 1.0).abs() < 0.02 && part.touches(o))
            .map(|(j, o)| (o.pose.position.distance(part.pose.position), j)).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (mut same, mut others) = (0, 0);
        for (far, j) in near {
            let other = &parts[j];
            let (count, most) = if folder(&other.key) == folder(&part.key) { (&mut same, NEAREST) } else { (&mut others, OTHERS) };
            if *count >= most { continue; }
            // The same thing twice at one place.
            if far < 0.05 && other.key == part.key && other.pose.rotation.angle_between(part.pose.rotation) < 0.05 { continue; }
            *count += 1;
            if part.node != 0 && other.node != 0 && !told.insert((part.node, other.node)) { continue; }
            pairs.entry((part.key.clone(), other.key.clone())).or_default().push(Link::between(part.pose, other.pose));
        }
    }
}

/// Learn from all scenes of the project and from the `.ParaT` map in `map`.
pub fn learn(project: &Path, scenes: &[Scene], map: Option<&Path>) -> Table {
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    // What was built from the open map in Godot stands in the map itself, and newer.
    let built = map.and_then(|m| slashes(m).strip_prefix(&slashes(project)).map(|m| format!("res:/{m}/terrain/")));
    let files: Vec<&str> = scenes.iter().map(|s| s.path.as_str()).filter(|p| p.ends_with(".tscn"))
        .filter(|p| built.as_ref().is_none_or(|b| !p.to_lowercase().starts_with(b))).collect();
    let next = AtomicUsize::new(0);
    let hands = std::thread::available_parallelism().map_or(2, |n| n.get() / 4).clamp(1, 4);
    let mut contents: Vec<(&str, Content)> = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..hands).map(|_| scope.spawn(|| {
            let mut mine = Vec::new();
            while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                if let Ok(bytes) = std::fs::read(project.join(path.trim_start_matches("res://"))) {
                    mine.push((*path, read(&String::from_utf8_lossy(&bytes))));
                }
            }
            mine
        })).collect();
        hands.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    contents.sort_by_key(|c| c.0);

    let shown: HashMap<&str, &Scene> = scenes.iter().filter(|s| s.state == "ready").map(|s| (s.path.as_str(), s)).collect();
    let by_uid: HashMap<&str, &str> = scenes.iter().filter(|s| !s.uid.is_empty()).map(|s| (s.uid.as_str(), s.path.as_str())).collect();
    // Maps often hold the bare model, the editor the scene that wraps it.
    let mut wraps: HashMap<&str, &str> = HashMap::new();
    for (path, content) in contents.iter().filter(|c| shown.contains_key(c.0) && c.1.made_of.len() == 1) {
        let still = |s: &Stands| s.at.abs_diff_eq(Affine3A::IDENTITY, 1e-3);
        let Some(model) = content.made_of.iter().next().filter(|m| !m.ends_with("scn")) else { continue };
        if content.base.is_none() && !(content.parts.len() == 1 && still(&content.parts[0])) { continue; }
        let stem = |p: &str| p.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|n| n.0.to_owned());
        let kept = wraps.entry(model).or_insert(path);
        if stem(path) == stem(model) { *kept = path; }
    }
    let known = |path: &str, uid: &str| -> Option<&Scene> {
        by_uid.get(uid).copied().or(Some(path)).filter(|p| shown.contains_key(p)).or_else(|| wraps.get(path).copied())
            .filter(|p| kit_links::joins(p)).and_then(|p| shown.get(p).copied())
    };
    let mut pairs = HashMap::new();
    let mut told = HashSet::new();
    for (_, content) in &contents {
        let parts: Vec<Part> = content.parts.iter().filter_map(|s|
            Some(Part::new(known(&s.path, &s.uid)?, pose(s.at).filter(|p| p.scale > 0.02)?, s.node))).collect();
        collect(&parts, &mut pairs, &mut told);
    }
    if let Some(map) = map { collect(&placed(map, &known), &mut pairs, &mut told); }

    let mut table = Table::default();
    for ((a, b), places) in pairs {
        // A few places say enough when there are only a few; among many, two are chance.
        let kept = kit_links::usual(&places, if places.len() <= 30 { 2 } else { 3 }, a == b);
        if !kept.is_empty() { table.entry(a).or_default().insert(b, kept); }
    }
    table
}

/// The scenes on all tiles of a `.ParaT` map, as last saved.
fn placed<'a>(map: &Path, known: &dyn Fn(&str, &str) -> Option<&'a Scene>) -> Vec<Part> {
    let below = |folder: PathBuf| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    below(map.join("tiles").join(".parat-work")).flat_map(below)
        .filter(|p| p.extension().is_some_and(|e| e == "area") && crate::parat::linked(p).is_some_and(|t| t.is_file()))
        .filter_map(|p| wildstar_formats::area::props_in(&std::fs::read(p).ok()?).ok()).flatten()
        .filter_map(|p| Some(Part::new(known(p.model_path.as_deref().filter(|m| crate::godot_project::is_scene(m))?, "")?,
            Pose::of(&p), 0))).collect()
}

/// Folders of plants and stones: strewn, not joined.
pub fn strewn(path: &str) -> bool {
    let path = path.to_lowercase();
    !path.contains("kit") && path.split('/').any(|part| ["plants", "plant", "rocks", "rock", "stones", "trees", "tree", "bush", "bushes",
        "foliage", "vegetation", "nature", "clutter", "grass"].contains(&part))
}

/// The kits among the scenes `paths`: folders whose scenes join each other, or that are called a kit.
pub fn kits(paths: &[String], links: &kit_links::Links) -> Vec<(String, Vec<String>)> {
    let mut found: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
    for path in paths.iter().filter(|p| kit_links::joins(p)) { found.entry(folder(path)).or_default().push(path.clone()); }
    let mut found: Vec<(String, Vec<String>)> = found.into_iter().filter(|(kit, scenes)| scenes.len() > 1
        && (kit.to_lowercase().contains("kit") || scenes.iter().filter(|s| links.knows(s)).nth(1).is_some()))
        .map(|(kit, scenes)| (kit.to_owned(), scenes)).collect();
    found.sort_by_cached_key(|k| title(&k.0).to_lowercase());
    found
}

/// The folders that say something: `TempleOfWhispers/KitA`.
pub fn title(kit: &str) -> String {
    let parts: Vec<&str> = kit.trim_start_matches("res://").split('/')
        .filter(|p| !["prefabs", "meshes", "scenes", "models"].contains(&p.to_lowercase().as_str())).collect();
    if parts.is_empty() { return kit.to_owned(); }
    parts[parts.len().saturating_sub(2)..].join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: &str = "res://Town/Prefabs/Wall.tscn";
    const DOOR: &str = "res://Town/Prefabs/Door.tscn";

    fn town(rows: &str) -> String {
        format!("[gd_scene format=4]\n\n[ext_resource type=\"PackedScene\" uid=\"uid://wall\" path=\"res://Old/Wall.tscn\" id=\"1_a\"]\n\
            [ext_resource type=\"PackedScene\" path=\"res://Town/Door.glb\" id=\"2_b\"]\n[ext_resource type=\"Script\" path=\"res://a.gd\" id=\"3\"]\n\n\
            [node name=\"Town\" type=\"Node3D\"]\n\n[node name=\"North\" type=\"Node3D\" parent=\".\"]\n\
            transform = Transform3D(0, 0, 1, 0, 1, 0, -1, 0, 0, 100, 5, 0)\n\n{rows}")
    }
    fn node(name: &str, id: &str, x: f32, number: u32) -> String {
        format!("[node name=\"{name}\" parent=\"North\" unique_id={number} instance=ExtResource(\"{id}\")]\n\
            transform = Transform3D(1, 0, 0, 0, 1, 0, 0, 0, 1, {x}, 0, 0)\n\n")
    }

    #[test]
    fn a_scene_tells_where_its_parts_stand() {
        let text = town(&(node("A", "1_a", 2.0, 7) + "[node name=\"B\" parent=\"North\" instance=ExtResource(\"2_b\")]\nvisible = false\n\n\
            [node name=\"C\" parent=\"North/A/Inside\" instance=ExtResource(\"2_b\")]\n"));
        let content = read(&text);
        assert_eq!(content.made_of.len(), 2);
        // The hidden one and the one below something unknown are left out.
        assert_eq!(content.parts.len(), 1);
        let wall = &content.parts[0];
        assert_eq!((wall.path.as_str(), wall.uid.as_str(), wall.node), ("res://Old/Wall.tscn", "uid://wall", 7));
        let pose = pose(wall.at).unwrap();
        assert!(pose.position.abs_diff_eq(Vec3::new(100.0, 5.0, -2.0), 1e-4), "{}", pose.position);
        assert!((pose.rotation * Vec3::X).abs_diff_eq(Vec3::NEG_Z, 1e-4));
        assert!(super::pose(Affine3A::from_scale(Vec3::new(-1.0, 1.0, 1.0))).is_none());
        assert!(super::pose(Affine3A::from_scale(Vec3::new(1.0, 2.0, 1.0))).is_none());
    }

    #[test]
    fn maps_of_the_project_teach_its_kits() {
        let folder = std::env::temp_dir().join(format!("paraworld-own-kits-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("Town/Prefabs")).unwrap();
        let put = |path: &str, text: &str| std::fs::write(folder.join(path), text).unwrap();
        put("Town/Prefabs/Wall.tscn", "[gd_scene format=3]\n[node name=\"Wall\" type=\"Node3D\"]\n");
        put("Town/Prefabs/Door.tscn", "[gd_scene format=3]\n[ext_resource type=\"PackedScene\" path=\"res://Town/Door.glb\" id=\"1\"]\n\
            [node name=\"Door\" type=\"Node3D\"]\n[node name=\"Mesh\" parent=\".\" instance=ExtResource(\"1\")]\n");
        let row: String = (0..3).map(|i| node(&format!("W{i}"), "1_a", i as f32 * 4.0, 10 + i)).collect();
        let doors = node("D", "2_b", 12.0, 20) + node("W9", "1_a", 40.0, 21).as_str() + node("D2", "2_b", 44.0, 22).as_str();
        put("Town/Map.tscn", &town(&(row.clone() + doors.as_str())));
        // The same map cut into pieces teaches nothing new.
        put("Town/Piece.tscn", &town(&(row + doors.as_str())));
        let scene = |path: &str, state: &str, uid: &str| Scene { path: path.into(), state: state.into(), uid: uid.into(),
            low: [-2.0, 0.0, -0.2], high: [2.0, 3.0, 0.2], ..default() };
        let scenes = [scene(WALL, "ready", "uid://wall"), scene(DOOR, "ready", ""), scene("res://Town/Map.tscn", "map", ""),
            scene("res://Town/Piece.tscn", "map", "")];
        let links = kit_links::Links::own(learn(&folder, &scenes, None));
        std::fs::remove_dir_all(&folder).unwrap();
        let next = links.of(WALL, WALL);
        assert_eq!(next.len(), 2, "{next:?}");
        assert!(next.iter().all(|l| l.count == 2 && (l.offset.x.abs() - 4.0).abs() < 1e-3));
        // Known by the scene around the model.
        assert!(links.of(WALL, DOOR).iter().any(|l| l.count == 2 && l.offset.abs_diff_eq(Vec3::X * 4.0, 1e-3)), "{:?}", links.of(WALL, DOOR));
        assert_eq!(kits(&[WALL.into(), DOOR.into(), "res://A/B.tscn".into()], &links), [("res://Town/Prefabs".to_owned(), vec![WALL.to_owned(), DOOR.to_owned()])]);
    }

    #[test]
    fn only_parts_that_touch_are_joined() {
        let scene = Scene { low: [-2.0, 0.0, -0.2], high: [2.0, 3.0, 0.2], ..default() };
        let part = |x: f32, z: f32, yaw: f32| Part::new(&scene, Pose { position: Vec3::new(x, 0.0, z),
            rotation: Quat::from_rotation_y(yaw.to_radians()), scale: 1.0 }, 0);
        let first = part(0.0, 0.0, 0.0);
        assert!(first.touches(&part(4.0, 0.0, 0.0)) && first.touches(&part(3.4, 1.4, -45.0)) && first.touches(&part(0.0, 0.0, 90.0)));
        assert!(!first.touches(&part(4.5, 0.0, 0.0)) && !first.touches(&part(0.0, 1.0, 0.0)));
    }

    #[test]
    fn names_of_kits_are_short() {
        assert_eq!(title("res://World/Dungeons/Temple/Prefabs/KitA"), "Temple/KitA");
        assert!(strewn("res://World/Plants/Grass01.tscn") && !strewn("res://World/Planter/A.tscn") && !strewn("res://World/Rocks/KitA/Wall.tscn"));
    }

    /// `PARAWORLD_GODOT=<project>` and `PARAWORLD_SCENES=<scenes.txt>`: how long it takes and what comes out.
    #[test]
    #[ignore]
    fn a_real_project_teaches_its_kits() {
        let scenes: Vec<Scene> = std::fs::read_to_string(std::env::var("PARAWORLD_SCENES").unwrap()).unwrap().lines()
            .filter_map(|l| serde_json::from_str(l).ok()).collect();
        let start = std::time::Instant::now();
        let links = kit_links::Links::own(learn(Path::new(&std::env::var("PARAWORLD_GODOT").unwrap()), &scenes, None));
        println!("{} scenes joined, {:.1} s", links.models(), start.elapsed().as_secs_f32());
        let paths: Vec<String> = scenes.iter().filter(|s| s.state == "ready").map(|s| s.path.clone()).collect();
        for (kit, models) in kits(&paths, &links) {
            println!("{} {} ({} of {} joined)", title(&kit), kit, models.iter().filter(|m| links.knows(m)).count(), models.len());
        }
        if let Ok(part) = std::env::var("PARAWORLD_PART") {
            for (model, found) in links.joining(&part) {
                println!("  {model}");
                for l in found { println!("    {}x {:.2} turned {:.0}", l.count, l.offset, l.turn.to_euler(EulerRot::YXZ).0.to_degrees()); }
            }
        }
    }
}
