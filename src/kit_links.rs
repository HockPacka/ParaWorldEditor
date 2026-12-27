//! How the parts of building kits meet: learned from where the original maps
//! put them side by side. A place that comes up again and again for two models
//! is a connection. Read once from the client's own files, kept per user.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;

use bevy::prelude::*;
use wildstar_formats::area::AreaProp;
use wildstar_formats::zone::MapDiscovery;

use crate::client_data::ClientFiles;
use crate::prop_edit::Pose;

/// First line of the kept file; other content is learned again.
const HEADER: &str = "ParaWorld kit connections 1";
/// So often a place has to come up.
const OFTEN: usize = 3;
/// Connections kept for two models.
const MOST: usize = 12;
/// Places compared for two models; more do not change the result.
const SAMPLES: usize = 4000;
/// Neighbours looked at around a part.
const NEAREST: usize = 6;
/// Metres and degrees within which two places count as the same.
const SAME: f32 = 0.2;
const SAME_TURN: f32 = 1.5;

/// Where a part stands beside another one, seen from that one at size 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub offset: Vec3,
    pub turn: Quat,
    pub count: u32,
}
impl Link {
    pub fn between(from: Pose, to: Pose) -> Self {
        let back = from.rotation.inverse();
        Self { offset: back * (to.position - from.position) / from.scale, turn: (back * to.rotation).normalize(), count: 1 }
    }

    /// Hand placing leaves traces that would add up along a row.
    fn tidy(mut self) -> Self {
        let (yaw, pitch, roll) = self.turn.to_euler(EulerRot::YXZ);
        let (yaw, pitch, roll) = (yaw.to_degrees(), pitch.to_degrees(), roll.to_degrees());
        // Upside down is a turn of its own and stays as it is.
        if pitch.abs() < 1.0 && roll.abs() < 1.0 {
            let step = (yaw / 45.0).round() * 45.0;
            self.turn = Quat::from_rotation_y((if (yaw - step).abs() < 1.0 { step } else { yaw }).to_radians());
        }
        for v in [&mut self.offset.x, &mut self.offset.y, &mut self.offset.z] {
            if v.abs() < 0.05 { *v = 0.0; }
        }
        self
    }

    pub fn beside(&self, part: Pose) -> Pose {
        Pose { position: part.position + part.rotation * (self.offset * part.scale),
            rotation: (part.rotation * self.turn).normalize(), scale: part.scale }
    }
}

/// Connections by model, then by the model that joins it. Keys as `key` gives them.
pub type Table = HashMap<String, HashMap<String, Vec<Link>>>;

/// Those of the client's models and those of the scenes of the Godot project.
#[derive(Default, Debug, PartialEq)]
pub struct Links(Table, Table);

pub fn key(model: &str) -> String {
    if crate::godot_project::is_scene(model) { return model.to_owned(); }
    model.replace('\\', "/").to_ascii_lowercase()
}

/// Plants and rocks are strewn, not joined. Kits among them say so.
pub fn joins(key: &str) -> bool {
    if crate::godot_project::is_scene(key) { return !crate::own_kits::strewn(key); }
    !key.contains("/prop/natural/") || key.contains("kit")
}

fn folder(key: &str) -> &str { key.rsplit_once('/').map_or("", |k| k.0) }

impl Links {
    pub fn of(&self, part: &str, joining: &str) -> &[Link] {
        self.table(part).get(part).and_then(|m| m.get(joining)).map_or(&[], Vec::as_slice)
    }
    fn table(&self, part: &str) -> &Table { if crate::godot_project::is_scene(part) { &self.1 } else { &self.0 } }
    pub fn knows(&self, part: &str) -> bool { self.table(part).contains_key(part) }
    /// All that joins `part`.
    pub fn joining(&self, part: &str) -> impl Iterator<Item = (&String, &Vec<Link>)> { self.table(part).get(part).into_iter().flatten() }
    /// Models with at least one connection.
    pub fn models(&self) -> usize { self.0.len() + self.1.len() }
    #[cfg(test)]
    pub fn own(table: Table) -> Self { Self(Table::default(), table) }

    fn text(&self) -> String {
        let mut lines: Vec<String> = self.0.iter().flat_map(|(a, to)| to.iter().flat_map(move |(b, links)| links.iter().map(move |l| {
            let ([x, y, z], [i, j, k, w]) = (l.offset.to_array(), l.turn.to_array());
            format!("{a}\t{b}\t{}\t{x:.3} {y:.3} {z:.3} {i:.5} {j:.5} {k:.5} {w:.5}", l.count)
        }))).collect();
        lines.sort_unstable();
        format!("{HEADER}\n{}\n", lines.join("\n"))
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER { return None; }
        let mut links = Self::default();
        for line in lines {
            let parts: Vec<&str> = line.split('\t').collect();
            let [a, b, count, place] = parts[..] else { continue };
            let v: Vec<f32> = place.split(' ').filter_map(|v| v.parse().ok()).collect();
            let (&[x, y, z, i, j, k, w], Ok(count)) = (&v[..], count.parse()) else { continue };
            links.0.entry(a.into()).or_default().entry(b.into()).or_default()
                .push(Link { offset: Vec3::new(x, y, z), turn: Quat::from_xyzw(i, j, k, w).normalize(), count });
        }
        for link in links.0.values_mut().flat_map(HashMap::values_mut) { link.sort_by(|a, b| b.count.cmp(&a.count)); }
        Some(links)
    }
}

type Pairs = HashMap<(String, String), Vec<Link>>;

/// The neighbours within one kit on one tile.
fn collect(props: &[AreaProp], pairs: &mut Pairs) {
    let mut kits: HashMap<String, Vec<(String, Pose)>> = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for prop in props {
        let Some(model) = prop.model_path.as_deref().map(key).filter(|k| joins(k)) else { continue };
        let pose = Pose::of(prop);
        // Some stand twice at the same place.
        let place = pose.position.to_array().map(|v| (v * 50.0) as i32);
        if pose.scale < 0.05 || !seen.insert((model.clone(), place)) { continue; }
        kits.entry(folder(&model).to_owned()).or_default().push((model, pose));
    }
    for parts in kits.values().filter(|p| p.len() > 1) {
        for (i, (model, pose)) in parts.iter().enumerate() {
            let mut near: Vec<(f32, usize)> = parts.iter().enumerate().filter(|(j, _)| *j != i)
                .map(|(j, p)| (p.1.position.distance_squared(pose.position), j)).collect();
            if near.len() > NEAREST {
                near.select_nth_unstable_by(NEAREST, |a, b| a.0.total_cmp(&b.0));
                near.truncate(NEAREST);
            }
            for (far, j) in near {
                let (other, to) = &parts[j];
                let far = far.sqrt();
                if far < 0.05 || far > 80.0 * pose.scale || (to.scale / pose.scale - 1.0).abs() > 0.02 { continue; }
                let found = pairs.entry((model.clone(), other.clone())).or_default();
                if found.len() < SAMPLES { found.push(Link::between(*pose, *to)); }
            }
        }
    }
}

/// The places that come up often, the most frequent first.
fn often(places: &[Link], least: usize) -> Vec<Link> {
    let cos = (SAME_TURN.to_radians() / 2.0).cos();
    let same = |a: &Link, b: &Link| a.offset.distance_squared(b.offset) < SAME * SAME && a.turn.dot(b.turn).abs() > cos;
    // Only what lies in the same or a neighbouring slice along x can be the same.
    let mut order: Vec<&Link> = places.iter().collect();
    order.sort_by(|a, b| a.offset.x.total_cmp(&b.offset.x));
    let near: Vec<Vec<usize>> = (0..order.len()).map(|i| {
        let x = order[i].offset.x;
        let first = order.partition_point(|l| l.offset.x < x - SAME);
        (first..order.len()).take_while(|&j| order[j].offset.x <= x + SAME).filter(|&j| same(order[i], order[j])).collect()
    }).collect();
    let mut by_count: Vec<usize> = (0..order.len()).filter(|&i| near[i].len() >= least).collect();
    by_count.sort_by_key(|&i| std::cmp::Reverse(near[i].len()));
    let mut used = vec![false; order.len()];
    let mut found = Vec::new();
    for i in by_count {
        if used[i] { continue; }
        let group: Vec<usize> = near[i].iter().copied().filter(|&j| !used[j]).collect();
        if group.len() < least { continue; }
        for &j in &group { used[j] = true; }
        let n = group.len() as f32;
        let offset = group.iter().map(|&j| order[j].offset).sum::<Vec3>() / n;
        let turn = group.iter().map(|&j| Vec4::from(order[j].turn) * order[j].turn.dot(order[i].turn).signum()).sum::<Vec4>();
        found.push(Link { offset, turn: Quat::from_vec4(turn).normalize(), count: group.len() as u32 });
        if found.len() == MOST { break; }
    }
    found
}

/// The places at which one model usually joins another, or `itself`.
pub fn usual(places: &[Link], least: usize, itself: bool) -> Vec<Link> {
    let mut kept = often(&places[..places.len().min(SAMPLES)], least);
    if itself { kept = single_steps(kept); }
    kept.into_iter().map(Link::tidy).collect()
}

/// Without the places that leave out a part of a row: two steps in one.
fn single_steps(links: Vec<Link>) -> Vec<Link> {
    let long = |l: &Link| links.iter().any(|a| links.iter().any(|b| {
        a.count.min(b.count) >= l.count && a.offset.length().max(b.offset.length()) * 1.2 < l.offset.length()
            && (a.offset + a.turn * b.offset).distance(l.offset) < SAME * 2.0
            && (a.turn * b.turn).dot(l.turn).abs() > (SAME_TURN * 2.0).to_radians().cos()
    }));
    links.iter().filter(|l| !long(l)).copied().collect()
}

#[derive(Default)]
struct Progress { done: AtomicUsize, all: AtomicUsize, stop: AtomicBool }

/// Read every map below `maps`. Maps that lie complete in `own` are the user's.
fn learn(maps: &Path, own: Option<&Path>, progress: &Progress) -> Result<Links, String> {
    let tiles: Vec<PathBuf> = std::fs::read_dir(maps).map_err(|e| format!("{}: {e}", maps.display()))?.flatten()
        .filter_map(|d| {
            let map = MapDiscovery::scan_dir(&d.path()).ok()?;
            let mine = own.and_then(|o| MapDiscovery::scan_dir(&o.join(&map.name)).ok()).map_or(0, |m| m.tiles.len());
            (mine < map.tiles.len()).then(|| map.tiles.into_values())
        }).flatten()
        .filter(|p| !p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase().contains("_low")).collect();
    if tiles.is_empty() { return Err("There are no original maps to learn from".into()); }
    progress.all.store(tiles.len(), Ordering::Relaxed);
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get() / 4).clamp(1, 4);
    // Few hands and in order: the files usually lie on one disk, and the editor goes on working.
    let found: Vec<Pairs> = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..workers).map(|_| scope.spawn(|| {
            let mut mine = Pairs::default();
            loop {
                if progress.stop.load(Ordering::Relaxed) { break; }
                let Some(path) = tiles.get(progress.done.fetch_add(1, Ordering::Relaxed)) else { break };
                // An empty or broken tile teaches nothing.
                let props = wildstar_formats::archive::read_for_index(path).and_then(|b| wildstar_formats::area::props_in(&b));
                if let Ok(props) = props { collect(&props, &mut mine); }
            }
            mine
        })).collect();
        hands.into_iter().flat_map(|h| h.join()).collect()
    });
    if progress.stop.load(Ordering::Relaxed) { return Err("Stopped".into()); }
    let mut pairs = Pairs::default();
    for one in found {
        for (models, mut places) in one { pairs.entry(models).or_default().append(&mut places); }
    }
    let mut links = Links::default();
    for ((a, b), places) in pairs {
        let kept = usual(&places, OFTEN, a == b);
        if !kept.is_empty() { links.0.entry(a).or_default().insert(b, kept); }
    }
    Ok(links)
}

fn file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|b| PathBuf::from(b).join("ParaWorldEditor").join("kit_links.txt"))
}

/// The connections and the work of getting them.
#[derive(Default)]
pub struct Kits {
    links: Links,
    /// Counts up whenever `links` changes.
    version: u64,
    ready: bool,
    job: Option<JoinHandle<Result<Links, String>>>,
    progress: Arc<Progress>,
    error: String,
    own_job: Option<JoinHandle<Table>>,
    /// What the connections of the scenes were learned from.
    own_from: Option<(u64, PathBuf, u64)>,
}
impl Kits {
    pub fn links(&self) -> &Links { &self.links }
    pub fn version(&self) -> u64 { self.version }
    /// The scenes' connections are on the way.
    pub fn learning(&self) -> bool { self.own_job.is_some() }

    /// The same for the scenes of the Godot project while a `.ParaT` map is open. Takes about a
    /// second, so it is done again whenever scenes or the saved map changed.
    fn tick_own(&mut self, map: PathBuf) {
        if let Some(job) = self.own_job.take_if(|j| j.is_finished()) {
            self.links.1 = job.join().unwrap_or_default();
            self.version += 1;
        }
        let from = (crate::godot_project::version(), map, crate::parat::saves());
        if self.own_job.is_some() || self.own_from.as_ref() == Some(&from) { return; }
        let Some((project, scenes)) = crate::godot_project::all() else { return };
        let map = from.1.clone();
        self.own_from = Some(from);
        self.own_job = Some(std::thread::spawn(move || crate::own_kits::learn(&project, &scenes, Some(&map))));
    }

    /// Get the connections the first time they are wanted.
    pub fn tick(&mut self, client: &ClientFiles) {
        if let Some(map) = crate::own_materials::folder() {
            self.tick_own(map);
            // The original maps are not worth waiting for here, only what is known already.
            if self.job.is_none() && !file().is_some_and(|f| f.is_file()) { return; }
        }
        if let Some(job) = self.job.take_if(|j| j.is_finished()) {
            match job.join().unwrap_or_else(|_| Err("Learning failed".into())) {
                Ok(links) => {
                    self.links.0 = links.0;
                    self.ready = true;
                    self.version += 1;
                }
                Err(error) => self.error = error,
            }
        }
        if self.ready || self.job.is_some() || !self.error.is_empty() { return; }
        let Some(maps) = client.client_data_dir().map(|d| d.join("Map")) else { return };
        let own = crate::debug_client::folder().map(|g| g.join("Map"));
        self.progress = Arc::default();
        let progress = self.progress.clone();
        self.job = Some(std::thread::spawn(move || {
            let file = file();
            if let Some(kept) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).as_deref().and_then(Links::parse) {
                return Ok(kept);
            }
            let links = learn(&maps, own.as_deref(), &progress)?;
            if let Some(file) = file {
                // Without the file it is only learned again next time.
                let _ = file.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(file, links.text());
            }
            Ok(links)
        }));
    }

    pub fn panel(&mut self, ui: &mut bevy_egui::egui::Ui) {
        if crate::own_materials::folder().is_some() {
            if self.own_job.is_some() {
                ui.small("Learning from the maps of your Godot project...");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
            } else if self.links.1.is_empty() {
                ui.small("No connections between your scenes yet. They are learned from the maps in your Godot project and from this map \
                    once it is saved: two parts have to stand in the same way twice. Until then parts meet at their sides.");
            } else {
                ui.small(format!("Connections known for {} of your scenes", self.links.1.len()));
            }
            return;
        }
        if self.job.is_some() {
            let (done, all) = (self.progress.done.load(Ordering::Relaxed), self.progress.all.load(Ordering::Relaxed));
            ui.label("Learning from the original maps, once...");
            ui.horizontal(|ui| {
                let share = done.min(all) as f32 / all.max(1) as f32;
                ui.add(bevy_egui::egui::ProgressBar::new(share).desired_width(160.0).show_percentage());
                if ui.small_button("Stop").clicked() { self.progress.stop.store(true, Ordering::Relaxed); }
            });
            ui.small("You can go on working; until then parts meet at their sides.");
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        } else if self.ready {
            ui.small(format!("Connections known for {} models", self.links.0.len()));
        } else if !self.error.is_empty() {
            ui.small(format!("No learned connections: {}", self.error));
            if ui.small_button("Learn now").clicked() { self.error.clear(); }
        }
    }
}

/// A place where the part in hand joins another one.
#[derive(Clone, Copy, Debug)]
pub struct Joint {
    pub pose: Pose,
    /// How often the maps join them so; 0 for side against side.
    pub count: u32,
    /// The object it joins, and how that one is turned.
    pub to: usize,
    pub base: Quat,
}

/// A part standing around: its model, place and box at size 1, in its own frame.
pub struct Part {
    pub index: usize,
    pub model: String,
    pub pose: Pose,
    pub size: Option<(Vec3, Vec3)>,
}

/// The learned places where `model` joins `part`.
pub fn learned<'a>(links: &'a Links, part: &'a Part, model: &str) -> impl Iterator<Item = Joint> + 'a {
    links.of(&part.model, model).iter().map(|l| Joint { pose: l.beside(part.pose), count: l.count, to: part.index, base: part.pose.rotation })
}

/// The most frequent of `joints`, which come in that order. Stairs lead up as
/// often as down; up it is then, down would end in the ground.
pub fn onward(joints: impl Iterator<Item = Joint>) -> Option<Joint> {
    let mut best: Option<Joint> = None;
    let mut most = 0;
    for joint in joints {
        most = most.max(joint.count);
        if joint.count * 10 < most * 9 { break; }
        if best.is_none_or(|b| joint.pose.position.y > b.pose.position.y + 0.1) { best = Some(joint); }
    }
    best
}

/// Places where the box of a part of size `scale` lies against a side of `part`,
/// in the middle or flush with an end, and at the same height. Turned against it
/// by the quarter turn nearest to `yaw` (radians).
pub fn sides(part: &Part, size: (Vec3, Vec3), scale: f32, yaw: f32) -> Vec<Joint> {
    let Some((low, high)) = part.size.map(|(a, b)| (a * part.pose.scale, b * part.pose.scale)) else { return Vec::new() };
    let quarter = std::f32::consts::FRAC_PI_2;
    let turn = Quat::from_rotation_y((yaw / quarter).round() * quarter);
    let ends = [turn * (size.0 * scale), turn * (size.1 * scale)];
    let (a, b) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
    let mut found = Vec::new();
    for (across, along) in [(0, 2), (2, 0)] {
        for outside in [high[across] - a[across], low[across] - b[across]] {
            let middle = (low[along] + high[along] - a[along] - b[along]) / 2.0;
            for place in [middle, low[along] - a[along], high[along] - b[along]] {
                let mut offset = Vec3::ZERO;
                offset[across] = outside;
                offset[along] = place;
                found.push(Joint { count: 0, to: part.index, base: part.pose.rotation, pose: Pose { position: part.pose.position + part.pose.rotation * offset,
                    rotation: (part.pose.rotation * turn).normalize(), scale } });
            }
        }
    }
    found
}

/// The joint nearest to `at` within `reach`. Of several at one place the one turned
/// most like `turn` says wins, then the more frequent one.
pub fn choose(joints: impl Iterator<Item = Joint>, at: Vec3, turn: impl Fn(&Joint) -> Quat, reach: f32) -> Option<Joint> {
    joints.filter_map(|j| {
        // A kit on a slope goes up and down; the mouse only points at the ground.
        let far = Vec2::new(j.pose.position.x - at.x, j.pose.position.z - at.z).length();
        let off = j.pose.rotation.angle_between(turn(&j)).to_degrees() / 180.0;
        (far <= reach).then(|| (far / reach + off * 0.6 - (j.count.min(50) as f32) * 0.004, j))
    }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|f| f.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pose(x: f32, z: f32, yaw: f32) -> Pose {
        Pose { position: Vec3::new(x, 0.0, z), rotation: Quat::from_rotation_y(yaw.to_radians()), scale: 1.0 }
    }

    fn prop(index: usize, model: &str, pose: Pose) -> AreaProp {
        AreaProp { index, model_path: Some(model.into()), scale: pose.scale, rotation_xyzw: pose.rotation.to_array(),
            position_xyz: pose.position.to_array(), tint: 0, name_offset: 0, raw_record: [0; 104], extra: Vec::new() }
    }

    #[test]
    fn a_row_teaches_how_its_parts_join() {
        // Three fences of four parts, each turned another way.
        let mut pairs = Pairs::default();
        for (row, yaw) in [10.0, 75.0, 200.0].into_iter().enumerate() {
            let along = Quat::from_rotation_y(f32::to_radians(yaw)) * Vec3::X * 4.88;
            let props: Vec<AreaProp> = (0..4).map(|i| {
                let at = Vec3::new(row as f32 * 100.0, 0.0, 0.0) + along * i as f32;
                prop(i, "Art\\Prop\\Constructed\\Fence\\a.m3", Pose { position: at, ..pose(0.0, 0.0, yaw) })
            }).collect();
            collect(&props, &mut pairs);
        }
        let name = "art/prop/constructed/fence/a.m3".to_owned();
        let found = often(&pairs[&(name.clone(), name.clone())], OFTEN);
        assert_eq!(found.len(), 6);
        let found = single_steps(found);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|l| l.count == 9 && (l.offset.x.abs() - 4.88).abs() < 1e-3 && l.offset.z.abs() < 1e-3));

        let links = Links(HashMap::from([(name.clone(), HashMap::from([(name.clone(), found)]))]), Table::default());
        let read = Links::parse(&links.text()).unwrap();
        assert_eq!(read.of(&name, &name).len(), links.of(&name, &name).len());
        assert!(Links::parse("something else").is_none());

        // The next part goes on in the direction of one that stands turned.
        let part = Part { index: 7, model: name.clone(), pose: pose(50.0, 50.0, 90.0), size: None };
        let next = choose(learned(&read, &part, &name), Vec3::new(50.5, 3.0, 45.5), |j| j.base, 3.0).unwrap();
        assert!(next.pose.position.abs_diff_eq(Vec3::new(50.0, 0.0, 45.12), 1e-2), "{}", next.pose.position);
        assert!(choose(learned(&read, &part, &name), Vec3::new(80.0, 0.0, 50.0), |j| j.base, 3.0).is_none());
    }

    #[test]
    fn traces_of_hand_placing_go() {
        let turn = |y: f32, x: f32| Quat::from_euler(EulerRot::YXZ, y.to_radians(), x.to_radians(), 0.0);
        let tidy = |turn| Link { offset: Vec3::new(4.88, -0.04, 0.2), turn, count: 3 }.tidy();
        assert_eq!(tidy(turn(0.4, 0.3)), Link { offset: Vec3::new(4.88, 0.0, 0.2), turn: Quat::IDENTITY, count: 3 });
        assert!(tidy(turn(12.0, 0.3)).turn.angle_between(turn(12.0, 0.0)) < 1e-3);
        assert!(tidy(turn(0.4, 9.0)).turn.angle_between(turn(0.4, 9.0)) < 1e-3);
    }

    #[test]
    fn unknown_parts_meet_side_against_side() {
        // The pivot of the wall is at its end, that of the tower off its middle.
        let wall = Part { index: 7, model: "w".into(), pose: pose(0.0, 0.0, 0.0), size: Some((Vec3::new(-20.0, 0.0, -1.0), Vec3::new(0.0, 7.0, 1.0))) };
        let tower = (Vec3::new(-3.0, 0.0, -2.0), Vec3::new(3.0, 9.0, 4.0));
        let at = choose(sides(&wall, tower, 1.0, 0.1).into_iter(), Vec3::new(4.0, 0.0, -1.5), |_| Quat::IDENTITY, 5.0).unwrap().pose;
        assert!(at.position.abs_diff_eq(Vec3::new(3.0, 0.0, -1.0), 1e-4), "{}", at.position);
        // A quarter turn swaps its sides.
        let turned = sides(&wall, tower, 1.0, 1.5);
        assert!(turned.iter().any(|j| j.pose.position.abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-4)), "{turned:?}");
    }

    #[test]
    fn stairs_go_on_upwards() {
        let joint = |y: f32, count| Joint { pose: Pose { position: Vec3::Y * y, ..pose(0.0, 0.0, 0.0) }, count, to: 0, base: Quat::IDENTITY };
        let y = |joints: Vec<Joint>| onward(joints.into_iter()).unwrap().pose.position.y;
        assert_eq!(y(vec![joint(-4.7, 469), joint(4.7, 469), joint(9.0, 20)]), 4.7);
        assert_eq!(y(vec![joint(0.0, 57), joint(0.05, 57)]), 0.0);
        assert!(onward(std::iter::empty()).is_none());
    }

    #[test]
    fn plants_are_not_parts() {
        assert!(!joins("art/prop/natural/plant/seagrass/a.m3"));
        assert!(joins("art/prop/natural/strain/prp_natural_strain_wallkit_carapace_000.m3"));
        assert!(joins("art/structure/model/building_kits/falkrin/fort_kit/str_falkrin_wall_short_a.i3"));
    }

    /// `PARAWORLD_LEARN=<ClientData/Map>`: how long it takes and what comes out.
    #[test]
    #[ignore]
    fn the_original_maps_teach_the_kits() {
        let maps = std::env::var("PARAWORLD_LEARN").unwrap();
        let start = std::time::Instant::now();
        let links = learn(Path::new(&maps), None, &Progress::default()).unwrap();
        println!("{} models, {} connections, {:.0} s", links.models(),
            links.0.values().flat_map(HashMap::values).map(Vec::len).sum::<usize>(), start.elapsed().as_secs_f32());
        if let Ok(out) = std::env::var("PARAWORLD_LEARN_OUT") { std::fs::write(out, links.text()).unwrap(); }
        let fence = "art/prop/constructed/fence/sanctuarycommon/prp_fence_sanctuarycommonwooden_brown_000.m3";
        println!("{:?}", links.of(fence, fence));
        assert!(links.of(fence, fence)[0].count > 50);
    }
}
