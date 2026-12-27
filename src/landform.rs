//! The landform brush: one stroke shapes the ground and also lays textures, ground
//! colour, small plants and objects where they belong on that shape. A profile says
//! what a cut across the stroke looks like and what covers its top, its slope and its foot.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use bevy::prelude::*;
use serde::{Deserialize, Serialize};
use wildstar_formats::area::data_write::{NO_CLUTTER, ROAD};
use wildstar_formats::tbl::WorldLayer;

use crate::area_ops::{self, Heights, Key, Relief};
use crate::area_tool::{Copied, gather, write_heights};
use crate::data_tool::DataTool;
use crate::prop_edit::Pose;
use crate::shaping::{Masks, band};
use crate::room::Room;
use crate::streaming::WorldStreaming;
use crate::strew::{Bounds, Kind, Spread, leaning, spread, standing};
use crate::style::{Laying, Style, wave};
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::terrain_tools::{NoiseKind, noise};

/// The mode of the tool among the sculpt modes.
pub const MODE: usize = 20;
const TEXEL: f32 = 0.5;
/// Points of the 2 m grid one stroke may reach.
pub const MOST_POINTS: usize = 600_000;
/// Objects one stroke may place.
const MOST_OBJECTS: usize = 2000;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Form { Hill, Cliff, Path, Bank }

impl Form {
    pub const ALL: [(Form, &'static str); 4] = [(Form::Hill, "Hill"), (Form::Cliff, "Cliff"), (Form::Path, "Path"), (Form::Bank, "River bed")];

    /// What its three covers lie on.
    pub fn parts(self) -> [&'static str; 3] {
        match self {
            Form::Hill => ["Top", "Slope", "Foot"],
            Form::Cliff => ["High side", "Face", "Low side"],
            Form::Path => ["Way", "Edge", "Cut slopes"],
            Form::Bank => ["Shore", "Bank", "Bed"],
        }
    }
}

/// A texture of a cover.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub enum Pick {
    /// What is there stays.
    #[default]
    Keep,
    /// One whose file name holds one of these words (split by |), best one already used close by.
    Near(String),
    Id(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Growth { #[default] Keep, Allow, Bare }

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Cover {
    pub texture: Pick,
    /// Shows in patches between the first.
    pub second: Pick,
    pub color: Option<[u8; 3]>,
    /// Times the brightness of the ground colour.
    pub light: f32,
    pub growth: Growth,
}

impl Default for Cover {
    fn default() -> Self { Self { texture: Pick::Keep, second: Pick::Keep, color: None, light: 1.0, growth: Growth::Keep } }
}

/// A model strewn along the stroke.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Thing {
    pub model: String,
    /// On 1000 square metres.
    pub density: f32,
    pub scale: (f32, f32),
    pub spacing: f32,
    pub sink: f32,
    pub lean: f32,
    /// On which covers it stands.
    pub on: [bool; 3],
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub form: Form,
    /// Metres up; for a path above the ground, for a river bed its depth.
    pub height: f32,
    /// Metres to each side.
    pub width: f32,
    /// Share of the width that is level: hilltop, plateau, way or bed.
    pub level: f32,
    /// Degrees of a cliff face.
    pub steep: f32,
    /// 0 even, 1 wild.
    pub rough: f32,
    /// Ground steeper than this counts as slope.
    pub rock: f32,
    pub covers: [Cover; 3],
    pub things: Vec<Thing>,
    /// Lies under the covers.
    pub style: Option<Style>,
}

/// What a stroke changes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Parts { pub shape: bool, pub textures: bool, pub colors: bool, pub growth: bool, pub objects: bool }

impl Default for Parts {
    fn default() -> Self { Self { shape: true, textures: true, colors: true, growth: true, objects: true } }
}

/// Softly from 0 to 1.
fn soft(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }

/// The profiles that come with the editor.
pub fn built_in() -> Vec<Profile> {
    let near = |words: &str| Pick::Near(words.into());
    let cover = |texture: Pick, second: Pick, light: f32, growth: Growth| Cover { texture, second, light, growth, color: None };
    let base = |name: &str, form| Profile { name: name.into(), form, height: 20.0, width: 45.0, level: 0.15, steep: 68.0, rough: 0.35, rock: 32.0,
        covers: Default::default(), things: Vec::new(), style: None };
    vec![
        Profile { covers: [Cover::default(), cover(near("rock"), near("rock"), 0.96, Growth::Keep), cover(Pick::Keep, Pick::Keep, 0.9, Growth::Keep)],
            ..base("Hill", Form::Hill) },
        Profile { height: 25.0, width: 50.0, level: 0.35, rough: 0.6, covers: [cover(Pick::Keep, Pick::Keep, 1.05, Growth::Keep),
            cover(near("rock"), near("rock"), 0.95, Growth::Bare), cover(near("gravel"), near("dirt|gravel|mud"), 0.82, Growth::Keep)],
            ..base("Cliff", Form::Cliff) },
        Profile { height: -0.1, width: 8.0, level: 0.4, rough: 0.4, covers: [cover(near("road|dirtpath|dirt"), near("dirt|gravel"), 1.0, Growth::Bare),
            cover(near("dirt|gravel"), Pick::Keep, 0.95, Growth::Keep), cover(near("rock"), Pick::Keep, 0.95, Growth::Keep)],
            ..base("Path", Form::Path) },
        Profile { height: 5.0, width: 28.0, level: 0.4, rough: 0.4, covers: [Cover::default(), cover(near("mud|dirt|sand"), near("gravel"), 0.92, Growth::Keep),
            cover(near("gravel|sand"), near("sand|mud"), 0.8, Growth::Bare)],
            ..base("River bed", Form::Bank) },
    ]
}

/// How much of each texture shows around a place.
pub fn textures_near(at: Vec2, paint: &TerrainPaint, streaming: &WorldStreaming) -> HashMap<u32, f32> {
    let mut seen: HashMap<u32, f32> = HashMap::new();
    let mut add = |origin: Vec2, cell: usize, slots: [u32; 4]| {
        let middle = origin - 256.0 + Vec2::new((cell % 16) as f32 + 0.5, (cell / 16) as f32 + 0.5) * 32.0;
        let weight = 1.0 / (1.0 + middle.distance_squared(at) / (120.0 * 120.0));
        for id in slots.into_iter().filter(|&id| id != 0) { *seen.entry(id).or_default() += weight; }
    };
    if paint.ready() { for (cell, slots) in paint.slots.iter().enumerate() { add(paint.origin, cell, *slots); } }
    for (coords, tile) in &streaming.loaded_tiles {
        if streaming.bound_tile == Some(*coords) && paint.ready() { continue; }
        for (cell, slots) in tile.raw_area.cells.iter().enumerate().filter_map(|(i, c)| Some((i, c.as_ref()?.layers()?))) {
            add(crate::cross_tile::origin_of(*coords), cell, slots);
        }
    }
    seen
}

/// The texture a pick stands for here.
pub fn resolve(pick: &Pick, library: &[WorldLayer], seen: &HashMap<u32, f32>, not: Option<u32>) -> Option<u32> {
    let words = match pick { Pick::Keep => return None, Pick::Id(id) => return Some(*id), Pick::Near(words) => words.to_lowercase() };
    let folder = |l: &WorldLayer| { let path = l.color_map.replace('\\', "/").to_lowercase(); path.rsplit_once('/').map(|p| p.0.to_owned()).unwrap_or_default() };
    let mut fits: Vec<&WorldLayer> = library.iter().filter(|l| Some(l.id) != not).filter(|l| {
        let path = l.color_map.replace('\\', "/").to_lowercase();
        let file = path.rsplit('/').next().unwrap_or_default();
        words.split('|').any(|w| !w.trim().is_empty() && file.contains(w.trim()))
            && !["/water/", "/dev/", "/tech/"].iter().any(|f| path.contains(f)) && !file.contains("underwater")
    }).collect();
    fits.sort_by_key(|l| l.id);
    let share = |l: &WorldLayer| seen.get(&l.id).copied().unwrap_or(0.0);
    if let Some(used) = fits.iter().filter(|l| share(l) > 0.0).max_by(|a, b| share(a).total_cmp(&share(b)).then(b.id.cmp(&a.id))) { return Some(used.id); }
    // None is used here: rather one that comes with the others.
    let mut folders: HashMap<String, f32> = HashMap::new();
    for layer in library { if share(layer) > 0.0 { *folders.entry(folder(layer)).or_default() += share(layer); } }
    let kin = |l: &WorldLayer| folders.get(&folder(l)).copied().unwrap_or(0.0);
    fits.iter().max_by(|a, b| kin(a).total_cmp(&kin(b)).then(b.id.cmp(&a.id))).map(|l| l.id)
}

/// The two textures of each cover.
pub type Textures = [[Option<u32>; 2]; 3];

impl Profile {
    pub fn textures(&self, library: &[WorldLayer], seen: &HashMap<u32, f32>) -> Textures {
        std::array::from_fn(|i| {
            let first = resolve(&self.covers[i].texture, library, seen, None);
            [first, first.and_then(|_| resolve(&self.covers[i].second, library, seen, first))]
        })
    }

    /// Learn textures, colours, height and natural objects from a piece of ground.
    pub fn learn(name: String, map: String, form: Form, copied: &Copied) -> Result<Self, String> {
        let style = Style::measure(name.clone(), map, copied)?;
        let ground: Heights = copied.clip.points.iter().map(|(k, p)| (*k, p.0)).collect();
        let (low, high) = area_ops::bounds(ground.keys()).ok_or("There is no ground in it")?;
        let relief = Relief::new(&ground, (area_ops::world(low), area_ops::world(high)));
        let mut slopes: Vec<f32> = ground.keys().filter_map(|k| relief.at(area_ops::world(*k))).map(|r| r.1).collect();
        slopes.sort_by(f32::total_cmp);
        let mut heights: Vec<f32> = ground.values().copied().collect();
        heights.sort_by(f32::total_cmp);
        let at = |all: &[f32], share: f32| all[((all.len() - 1) as f32 * share) as usize];
        let rise = at(&heights, 0.95) - at(&heights, 0.05);
        let mut new = built_in().into_iter().find(|p| p.form == form).unwrap();
        new.name = name;
        if matches!(form, Form::Hill | Form::Cliff) {
            new.height = rise.clamp(4.0, 80.0).round();
            new.steep = at(&slopes, 0.98).clamp(45.0, 80.0).round();
            // As wide as the slopes there make it.
            let run = new.height / at(&slopes, 0.85).clamp(12.0, 55.0).to_radians().tan();
            new.width = (run * 1.6).clamp(20.0, 200.0).round();
            // The style knows what lies where.
            new.covers = Default::default();
        }
        let found = copied.objects.iter().filter(|o| o.prop.parent_id() == 0).filter_map(|o| {
            let at = Vec2::new(o.prop.position_xyz[0], o.prop.position_xyz[2]) - copied.clip.centre;
            Some((o.prop.model_path.as_deref()?, at, o.prop.scale, o.above))
        }).collect::<Vec<_>>();
        new.things = things_of(&found, ground.len() as f32 * 4.0, &|at| relief.at(at).map(|r| r.1));
        new.style = Some(style);
        Ok(new)
    }

    /// Files of others must not stop the editor.
    fn sound(&self) -> bool {
        [self.height, self.width, self.level, self.steep, self.rough, self.rock].iter().all(|v| v.is_finite())
            && self.style.as_ref().is_none_or(Style::sound)
            && self.things.iter().all(|t| [t.density, t.scale.0, t.scale.1, t.spacing, t.sink, t.lean].iter().all(|v| v.is_finite()))
    }

    pub fn keep(&self) -> Result<(), String> {
        let path = file(&self.name).ok_or("There is no folder for profiles")?;
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(&path, serde_json::to_vec(self).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn forget(&self) -> Result<(), String> {
        std::fs::remove_file(file(&self.name).ok_or("There is no folder for profiles")?).map_err(|e| e.to_string())
    }
}

fn folder() -> Option<PathBuf> { Some(crate::chunk_file::folder()?.with_file_name("landforms")) }

fn file(name: &str) -> Option<PathBuf> { Some(folder()?.join(crate::chunk_file::file_name(name)).with_extension("landform")) }

/// The profiles of the editor, then the kept ones and those of the parts folder by name.
pub fn library() -> Vec<Profile> {
    let mut kept: Vec<Profile> = folder().map(|f| crate::parts::below(&f, "landform")).unwrap_or_default().into_iter()
        .chain(crate::parts::files("Landforms", "landform"))
        .filter_map(|p| serde_json::from_slice::<Profile>(&std::fs::read(p).ok()?).ok()).filter(Profile::sound).collect();
    kept.sort_by_key(|p| p.name.to_lowercase());
    kept.dedup_by(|b, a| a.name.eq_ignore_ascii_case(&b.name));
    let mut all = built_in();
    all.extend(kept);
    all
}

pub fn is_built_in(name: &str) -> bool { built_in().iter().any(|p| p.name.eq_ignore_ascii_case(name)) }

/// The natural models among placed ones (model, place, scale, metres above ground) with how they stand there.
pub fn things_of(found: &[(&str, Vec2, f32, f32)], square_metres: f32, slope: &dyn Fn(Vec2) -> Option<f32>) -> Vec<Thing> {
    let mut by: BTreeMap<String, Vec<(Vec2, f32, f32)>> = BTreeMap::new();
    for &(model, at, scale, above) in found {
        let path = model.replace('\\', "/").to_lowercase();
        // Only what grows or lies around, not what somebody built.
        if path.contains("/prop/natural/") && scale > 0.0 { by.entry(model.to_owned()).or_default().push((at, scale, above)); }
    }
    // What mostly hangs over the ground floats on water or hangs on something.
    let stands = |all: &[(Vec2, f32, f32)]| all.iter().filter(|a| a.2 < 0.7).count() * 2 > all.len();
    let mut all: Vec<(String, Vec<(Vec2, f32, f32)>)> = by.into_iter().filter(|b| b.1.len() >= 2 && stands(&b.1)).collect();
    all.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    all.truncate(16);
    all.into_iter().map(|(model, all)| {
        let middle = |mut v: Vec<f32>, share: f32| { v.sort_by(f32::total_cmp); v[((v.len() - 1) as f32 * share).round() as usize] };
        let scales: Vec<f32> = all.iter().map(|a| a.1).collect();
        let apart = middle(all.iter().take(300).enumerate().map(|(i, a)| all.iter().enumerate().filter(|(j, _)| *j != i)
            .map(|(_, b)| a.0.distance(b.0)).fold(f32::MAX, f32::min)).collect(), 0.3);
        let on_slope = all.iter().filter(|a| slope(a.0).unwrap_or(0.0) > 32.0).count() as f32 / all.len() as f32;
        let stone = model.to_lowercase().contains("rock") || model.to_lowercase().contains("stone");
        Thing {
            density: (all.len() as f32 / square_metres.max(1.0) * 1000.0).clamp(0.01, 50.0),
            scale: (middle(scales.clone(), 0.1), middle(scales, 0.9)), spacing: apart.clamp(1.0, 40.0),
            sink: middle(all.iter().map(|a| -a.2 / a.1).collect(), 0.5).clamp(0.05, 3.0), lean: if stone { 0.5 } else { 0.0 },
            on: [on_slope < 0.8, on_slope > 0.2, on_slope < 0.8], model,
        }
    }).collect()
}

/// Where a point lies along the stroke.
#[derive(Clone, Copy)]
struct Near {
    /// Metres to the line.
    far: f32,
    /// The same, below zero to the left of it.
    side: f32,
    /// Metres beside the line of the segment, to choose the better one at a bend.
    beside: f32,
    along: f32,
    /// What the brush masks allow.
    mask: f32,
}

/// Where a place lies on the shape.
#[derive(Clone, Copy, Debug)]
pub struct Spot { pub far: f32, pub side: f32, pub share: f32, pub slope: f32 }

/// A stroke as it is being drawn.
pub struct Stroke {
    pub profile: Profile,
    pub parts: Parts,
    pub textures: Textures,
    pub radius: f32,
    /// Dig instead of raise, or the high side on the left.
    pub flip: bool,
    pub seed: u32,
    masks: Masks,
    /// The ground before.
    base: Heights,
    near: HashMap<Key, Near>,
    line: Vec<Vec2>,
    along: Vec<f32>,
    /// The ground before under each point of the line.
    floor: Vec<f32>,
    /// Heights written so far, and how much of the shape each point has.
    written: Heights,
    shares: Heights,
    pub changed: bool,
    pub full: bool,
}

/// Between the points of the grid.
fn between(ground: &Heights, at: Vec2) -> Option<f32> {
    let cell = (at / 2.0).floor();
    let part = at / 2.0 - cell;
    let (mut sum, mut all) = (0.0, 0.0);
    for (dx, dz, share) in [(0, 0, (1.0 - part.x) * (1.0 - part.y)), (1, 0, part.x * (1.0 - part.y)), (0, 1, (1.0 - part.x) * part.y), (1, 1, part.x * part.y)] {
        if let Some(height) = ground.get(&(cell.x as i32 + dx, cell.y as i32 + dz)) { sum += height * share; all += share; }
    }
    (all > 1e-3).then(|| sum / all)
}

impl Stroke {
    pub fn new(profile: Profile, radius: f32, flip: bool, parts: Parts, textures: Textures, seed: u32, masks: &Masks) -> Self {
        Self { profile, parts, textures, radius: radius.clamp(2.0, 300.0), flip, seed, masks: masks.clone(), base: Heights::new(), near: HashMap::new(),
            line: Vec::new(), along: Vec::new(), floor: Vec::new(), written: Heights::new(), shares: Heights::new(), changed: false, full: false }
    }

    pub fn length(&self) -> f32 { self.along.last().copied().unwrap_or(0.0) }
    pub fn end(&self) -> Option<Vec2> { self.line.last().copied() }
    /// The ground as it was before the stroke.
    pub fn before(&self, at: Vec2) -> Option<f32> { between(&self.base, at) }

    /// Metres between the points of the line.
    fn step(&self) -> f32 { (self.radius * 0.15).clamp(2.0, 10.0) }

    /// Follow the mouse on a short string, so the line has no jitter.
    pub fn pull(&mut self, to: Vec2, read: &mut dyn FnMut((Key, Key)) -> Heights) -> bool {
        let Some(last) = self.end() else { return self.add(to, read) };
        let string = self.radius * 0.15;
        let gap = to - last;
        if gap.length() < string + self.step() { return false; }
        self.reach(to - gap.normalize() * string, read)
    }

    /// Go straight on to a place.
    pub fn reach(&mut self, to: Vec2, read: &mut dyn FnMut((Key, Key)) -> Heights) -> bool {
        let Some(from) = self.end() else { return self.add(to, read) };
        let steps = (from.distance(to) / self.step()).ceil() as usize;
        (1..=steps).fold(false, |any, n| self.add(from.lerp(to, n as f32 / steps as f32), read) || any)
    }

    fn add(&mut self, to: Vec2, read: &mut dyn FnMut((Key, Key)) -> Heights) -> bool {
        if self.near.len() > MOST_POINTS { self.full = true; return false; }
        let from = self.end().unwrap_or(to);
        if !self.line.is_empty() && from.distance(to) < 0.05 { return false; }
        let (low, high) = (from.min(to) - self.radius, from.max(to) + self.radius);
        let range = (area_ops::key(low - 2.0), area_ops::key(high + 2.0));
        let fresh = |k: &Key| !self.base.contains_key(k);
        if (range.0.0..=range.1.0).any(|x| fresh(&(x, range.0.1)) || fresh(&(x, range.1.1)))
            || (range.0.1..=range.1.1).any(|z| fresh(&(range.0.0, z)) || fresh(&(range.1.0, z))) {
            // What is already known is from before the stroke and stays.
            for (key, height) in read(range) { self.base.entry(key).or_insert(height); }
        }
        let Some(floor) = between(&self.base, to).or(self.floor.last().copied()) else { return false };
        let start = self.length();
        self.along.push(start + from.distance(to));
        self.line.push(to);
        self.floor.push(floor);
        let ahead = to - from;
        let way = ahead.normalize_or_zero();
        for z in range.0.1..=range.1.1 {
            for x in range.0.0..=range.1.0 {
                let key = (x, z);
                let at = area_ops::world(key);
                let t = ((at - from).dot(ahead) / ahead.length_squared().max(1e-6)).clamp(0.0, 1.0);
                let far = at.distance(from + ahead * t);
                if far >= self.radius || !self.base.contains_key(&key) { continue; }
                let across = way.perp_dot(at - from);
                let old = self.near.get(&key).copied();
                // At a bend both segments are equally near; the one it lies more beside knows the side.
                if old.is_some_and(|o| far > o.far + 1e-3 || (far > o.far - 1e-3 && across.abs() <= o.beside)) { continue; }
                let mask = match old { Some(o) => o.mask, None => self.allowed(key) };
                if mask <= 0.0 { continue; }
                self.near.insert(key, Near { far, side: far.copysign(across), beside: across.abs(), along: start + ahead.length() * t, mask });
            }
        }
        true
    }

    /// What the masks of the brushes say about a point.
    fn allowed(&self, key: Key) -> f32 {
        let m = &self.masks;
        if m.is_protected(area_ops::world(key)) || (m.selection_limits && !m.selection.is_empty() && !m.selection.contains(&key)) { return 0.0; }
        let height = self.base[&key];
        let near = |x: i32, z: i32| self.base.get(&(key.0 + x, key.1 + z)).copied().unwrap_or(height);
        let mut share = 1.0;
        if m.height_on { share *= band(height, m.height, 2.0); }
        if m.slope_on {
            let slope = Vec2::new(near(1, 0) - near(-1, 0), near(0, 1) - near(0, -1)).length() / 4.0;
            share *= band(slope.atan().to_degrees(), m.slope, 5.0);
        }
        share
    }

    fn noise(&self, at: Vec2, size: f32) -> f32 {
        noise(at + Vec2::new((self.seed % 97) as f32 * 131.0, (self.seed % 89) as f32 * 173.0), size, NoiseKind::Fbm)
    }

    /// Height of a way or bed at each point of the line.
    fn levels(&self) -> Vec<f32> {
        let reach = (self.radius * 2.0).max(26.0);
        let mut levels: Vec<f32> = self.along.iter().enumerate().map(|(i, &here)| {
            let (mut sum, mut all) = (0.0, 0.0);
            let mut take = |j: usize| {
                let far = (self.along[j] - here).abs() / reach;
                if far >= 1.0 { return false; }
                sum += self.floor[j] * (1.0 - far);
                all += 1.0 - far;
                true
            };
            for j in i..self.along.len() { if !take(j) { break; } }
            for j in (0..i).rev() { if !take(j) { break; } }
            sum / all
        }).collect();
        if self.profile.form == Form::Bank {
            // Water does not run uphill.
            if levels.last() > levels.first() { for i in (0..levels.len() - 1).rev() { levels[i] = levels[i].min(levels[i + 1]); } }
            else { for i in 1..levels.len() { levels[i] = levels[i].min(levels[i - 1]); } }
        }
        levels
    }

    fn level_at(&self, levels: &[f32], along: f32) -> f32 {
        let n = self.along.partition_point(|&a| a <= along).clamp(1, self.along.len().max(2) - 1);
        if self.along.len() < 2 { return levels[0]; }
        levels[n - 1].lerp(levels[n], ((along - self.along[n - 1]) / (self.along[n] - self.along[n - 1]).max(1e-4)).clamp(0.0, 1.0))
    }

    /// New height of a point, and how much of the shape it has.
    fn height(&self, at: Vec2, base: f32, n: &Near, levels: &[f32]) -> (f32, f32) {
        let (p, r) = (&self.profile, self.radius);
        let t = n.far / r;
        let level = p.level.clamp(0.0, 0.9);
        // Nothing may be left at the edge.
        let border = soft((1.0 - t) / 0.12);
        match p.form {
            Form::Hill => {
                let t = t + self.noise(at, (r * 0.7).clamp(8.0, 80.0)) * p.rough * 0.7 * (1.0 - t);
                let share = soft((1.0 - t) / (1.0 - level));
                let rise = p.height * share * (1.0 + self.noise(at + 517.0, (r * 0.4).clamp(6.0, 40.0)) * p.rough * 0.5);
                (base + rise * border.max(share.min(1.0)) * if self.flip { -1.0 } else { 1.0 }, share)
            }
            Form::Cliff => {
                let (left, taper) = (self.length() - n.along, r.min(self.length() * 0.5).max(0.01));
                let end = soft(n.along.min(left) / taper);
                let wobble = self.noise(at, (r * 0.35).clamp(6.0, 30.0)) * p.rough * (r * 0.25).min(8.0);
                let side = if self.flip { -n.side } else { n.side } + wobble;
                let face = (p.height.abs() * end / p.steep.clamp(20.0, 85.0).to_radians().tan()).clamp(1.5, r * 0.8);
                let ramp = (side / face + 0.5).clamp(0.0, 1.0);
                let back = 1.0 - soft((side - face / 2.0 - level * r) / (r * (1.0 - level) - face / 2.0).max(1.0));
                // Broken rock lies at the foot.
                let scree = 0.16 * soft(1.0 - (-side - face / 2.0) / (r * 0.35)).powi(2);
                let share = (ramp.lerp(soft(ramp), 0.4) * back).max(if ramp <= 0.2 { scree } else { 0.0 }) * end;
                let tall = p.height * (1.0 + self.noise(at + 517.0, (r * 0.8).max(10.0)) * p.rough * 0.4);
                (base + tall * share * border, end * border)
            }
            Form::Path => {
                let share = soft((1.0 - t) / (1.0 - level).max(0.05));
                (base + (self.level_at(levels, n.along) + p.height - base) * share, share)
            }
            Form::Bank => {
                let far = n.far + self.noise(at, (r * 0.6).clamp(6.0, 40.0)) * p.rough * r * 0.3 * border;
                let bed = self.level_at(levels, n.along) - p.height + self.noise(at + 517.0, 9.0) * p.rough * 0.8;
                let up = soft((far - level * r) / (r * (1.0 - level)));
                (base.min(bed + (base - bed) * up.max(1.0 - border)), 1.0 - up)
            }
        }
    }

    /// Heights that changed since they were last written.
    fn shape(&mut self) -> Heights {
        let levels = self.levels();
        let mut new = Heights::new();
        let mut shares = std::mem::take(&mut self.shares);
        for (key, near) in &self.near {
            let base = self.base[key];
            let (height, share) = self.height(area_ops::world(*key), base, near, &levels);
            let height = base + (height - base) * near.mask;
            shares.insert(*key, share);
            if (self.written.get(key).copied().unwrap_or(base) - height).abs() > 0.05 { new.insert(*key, height); }
        }
        self.shares = shares;
        new
    }

    /// Bring the ground up to what was drawn so far.
    pub fn advance(&mut self, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
        let new = self.shape();
        if !self.parts.shape || new.is_empty() { return; }
        self.changed |= write_heights(&new, edit, paint, streaming);
        self.written.extend(new);
    }

    /// How much of each cover lies on a place; together at most 1.
    pub fn covers(&self, at: Vec2, s: Spot) -> [f32; 3] {
        let (p, r) = (&self.profile, self.radius);
        // Ragged edges.
        let rag = self.noise(at + 1031.0, 7.0) * (0.4 + p.rough);
        let steep = soft((s.slope - p.rock + rag * 10.0 + 4.0) / 8.0);
        let level = p.level.clamp(0.0, 0.9) * r;
        match p.form {
            Form::Hill => {
                let far = s.far / r + rag * 0.12;
                let all = soft((1.0 - far) / 0.25);
                let low = soft((0.4 - s.share + rag * 0.2) / 0.25);
                // In a dug hollow the middle is the foot.
                let foot = if self.flip { 1.0 - low } else { low };
                [all * (1.0 - steep) * (1.0 - foot), all * steep, all * (1.0 - steep) * foot]
            }
            Form::Cliff => {
                let side = if self.flip { -s.side } else { s.side };
                let high = soft(side / 3.0 + 0.5 + rag);
                let far = s.far / r + rag * 0.12;
                let all = s.share.sqrt() * soft((1.0 - far / (0.5 + 0.5 * high)) / 0.3);
                [all * (1.0 - steep) * high, s.share.sqrt() * soft((1.0 - far) / 0.15) * steep, all * (1.0 - steep) * (1.0 - high)]
            }
            Form::Path => {
                let far = s.far + rag * (r * 0.12).min(1.0);
                let way = 1.0 - soft((far - level) / (level * 0.35).clamp(0.5, 2.0));
                let edge = (1.0 - way) * (1.0 - steep) * (1.0 - soft((far - level) / ((r - level) * 0.7).max(0.5)));
                [way, edge, (1.0 - way) * steep * soft((1.0 - s.far / r) / 0.2)]
            }
            Form::Bank => {
                let all = soft((1.0 - s.far / r) / 0.12);
                let bed = soft((s.share - 0.82 + rag * 0.12) / 0.14);
                let shore = soft((0.22 - s.share + rag * 0.15) / 0.15) * (1.0 - bed);
                [all * shore, all * (1.0 - bed) * (1.0 - shore), all * bed]
            }
        }
    }

    /// Lay textures and ground colour on the finished shape.
    fn dress(&self, field: &Field, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> bool {
        let mut any = false;
        let (textures, colors) = (self.parts.textures, self.parts.colors);
        if let Some(style) = self.profile.style.as_ref().filter(|_| textures || colors) {
            let points: HashSet<Key> = self.near.iter().filter(|n| n.1.mask > 0.5 && n.1.far < self.radius * 0.97).map(|n| *n.0).collect();
            let how = Laying { textures: f32::from(u8::from(textures)), colors: f32::from(u8::from(colors)), feather: (self.radius * 0.3).clamp(2.0, 30.0), seed: self.seed };
            any |= style.lay(&points, how, edit, paint, streaming);
        }
        let covers = &self.profile.covers;
        let tinted = colors && covers.iter().any(|c| c.color.is_some() || (c.light - 1.0).abs() > 0.005);
        let textured = textures && self.textures.iter().any(|t| t[0].is_some());
        if !tinted && !textured { return any; }
        let range = field.range;
        let room = if textured { self.room(field, edit, paint, streaming) } else { Room::default() };
        streaming.for_tiles(range, edit, paint, &mut |edit, paint| {
            let corner = edit.origin - 256.0;
            let (from, to) = (((range.0 - corner) / TEXEL).floor().max(Vec2::ZERO), ((range.1 - corner) / TEXEL).ceil().min(Vec2::splat(1024.0)));
            if from.cmpge(to).any() { return (false, false); }
            let (left, top, wide, tall) = (from.x as usize, from.y as usize, (to.x - from.x) as usize, (to.y - from.y) as usize);
            let mut found: Vec<Option<[f32; 3]>> = vec![None; wide * tall];
            let rows = tall.div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()));
            std::thread::scope(|scope| for (part, chunk) in found.chunks_mut(rows * wide).enumerate() {
                scope.spawn(move || for (i, out) in chunk.iter_mut().enumerate() {
                    let at = corner + (Vec2::new((left + i % wide) as f32, (top + part * rows + i / wide) as f32) + 0.5) * TEXEL;
                    *out = self.covers_at(field, at).filter(|w| w.iter().sum::<f32>() > 0.01);
                });
            });
            let get = |at: Vec2| {
                let p = (at - corner) / TEXEL;
                let (x, z) = ((p.x as usize).checked_sub(left)?, (p.y as usize).checked_sub(top)?);
                if x >= wide || z >= tall { return None; }
                found[z * wide + x]
            };
            let mut changed = false;
            if textured { changed |= paint.write_texels(range, &|at| self.mix(at, get(at)?, &|id| room.share(at, id))); }
            if tinted {
                let old: Vec<Option<[u8; 4]>> = (0..wide * tall).map(|i| {
                    found[i]?;
                    paint.color_texel(corner + (Vec2::new((left + i % wide) as f32, (top + i / wide) as f32) + 0.5) * TEXEL)
                }).collect();
                changed |= paint.write_colors(range, &|at| {
                    let shares = get(at)?;
                    let p = (at - corner) / TEXEL;
                    let old = old[(p.y as usize - top) * wide + p.x as usize - left]?;
                    let before = Vec3::new(old[0] as f32, old[1] as f32, old[2] as f32);
                    // Never one even tone.
                    let vary = 1.0 + self.noise(at + 211.0, 12.0) * 0.12;
                    let new = covers.iter().zip(shares).fold(before, |sum, (cover, share)| {
                        if cover.color.is_none() && (cover.light - 1.0).abs() <= 0.005 { return sum; }
                        let own = cover.color.map_or(before, |c| Vec3::from_array(c.map(f32::from)));
                        sum + (own * cover.light * vary - before) * share
                    });
                    let [r, g, b] = new.to_array().map(|v| v.round().clamp(0.0, 255.0) as u8);
                    Some(([r, g, b, old[3]], 1.0))
                });
            }
            paint.end();
            any |= changed;
            (false, changed)
        });
        any
    }

    /// The first texture of a cover matters most, the second least.
    fn room(&self, field: &Field, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) -> Room {
        let source = |at: Vec2| self.mix(at, self.covers_at(field, at)?, &|_| 1.0);
        let first = |id: u32| self.textures.iter().any(|t| t[0] == Some(id));
        Room::plan(field.range, edit, paint, streaming, &source, &|id, old, new| old + new * if first(id) { 4.0 } else { 0.3 })
    }

    fn covers_at(&self, field: &Field, at: Vec2) -> Option<[f32; 3]> {
        let near = self.near.get(&area_ops::key(at))?;
        Some(self.covers(at, field.at(at)?).map(|w| w * near.mask))
    }

    /// The textures of a place for the shares of its covers.
    fn mix(&self, at: Vec2, shares: [f32; 3], room: &dyn Fn(u32) -> f32) -> Option<([(u32, f32); 4], f32)> {
        let mut mixed: Vec<(u32, f32)> = Vec::with_capacity(6);
        let mut add = |id: u32, share: f32| if share > 0.004 {
            match mixed.iter_mut().find(|m| m.0 == id) { Some(m) => m.1 += share, None => mixed.push((id, share)) }
        };
        for (i, share) in shares.into_iter().enumerate() {
            let [Some(first), second] = self.textures[i] else { continue };
            let share = share * room(first);
            match second {
                Some(second) => {
                    // A third of the ground, in patches.
                    let patch = wave(at + Vec2::new((second % 61) as f32 * 97.0, (self.seed % 53) as f32 * 71.0), 26.0);
                    let part = soft((0.4 - patch) / 0.16) * 0.85 * room(second);
                    add(first, share * (1.0 - part));
                    add(second, share * part);
                }
                None => add(first, share),
            }
        }
        mixed.sort_by(|a, b| b.1.total_cmp(&a.1));
        mixed.truncate(4);
        let all: f32 = mixed.iter().map(|m| m.1).sum();
        if all < 0.01 { return None; }
        Some((std::array::from_fn(|i| mixed.get(i).map_or((0, 0.0), |m| (m.0, m.1 / all))), all.min(1.0)))
    }

    /// Places of small plants to forbid or allow, and the way of a path.
    fn marks(&self, field: &Field, old: &dyn Fn(Vec2) -> Option<u8>) -> Vec<(Vec2, u8)> {
        let covers = &self.profile.covers;
        let path = self.profile.form == Form::Path;
        if !path && covers.iter().all(|c| c.growth == Growth::Keep) { return Vec::new(); }
        let mut marks = Vec::new();
        for key in self.near.keys() {
            // The sixteen samples nearest to this point.
            for i in 0..16 {
                let at = area_ops::world(*key) - 1.0 + (Vec2::new((i % 4) as f32, (i / 4) as f32) + 0.5) * TEXEL;
                let Some(shares) = self.covers_at(field, at) else { continue };
                let Some(top) = (0..3).max_by(|&a, &b| shares[a].total_cmp(&shares[b])).filter(|&n| shares[n] > 0.5) else { continue };
                let Some(before) = old(at) else { continue };
                let mut new = match covers[top].growth { Growth::Keep => before, Growth::Allow => before & !NO_CLUTTER, Growth::Bare => before | NO_CLUTTER };
                if path && top == 0 { new |= ROAD; }
                if new != before { marks.push((at, new)); }
            }
        }
        marks
    }

    /// Places for the objects of the profile.
    fn objects(&self, field: &Field, ground: &dyn Fn(Vec2) -> Option<f32>, there: &[Vec2], free: &dyn Fn(Vec2) -> bool,
        size: &mut dyn FnMut(&str) -> Bounds) -> Vec<(String, Pose)> {
        let mut out: Vec<(String, Pose)> = Vec::new();
        if self.profile.things.is_empty() { return out; }
        let mut taken: Vec<(Vec2, f32)> = there.iter().map(|&at| (at, 3.0)).collect();
        // The way and the bed stay clear unless something is meant for them.
        let shares: HashMap<Key, [f32; 3]> = self.near.keys().filter_map(|k| Some((*k, self.covers_at(field, area_ops::world(*k))?))).collect();
        for (n, thing) in self.profile.things.iter().enumerate() {
            let mut weights: Heights = shares.iter().map(|(k, s)| (*k, (0..3).filter(|&i| thing.on[i]).map(|i| s[i]).sum::<f32>())).filter(|w| w.1 > 0.3).collect();
            let count = (weights.values().sum::<f32>() * 4.0 / 1000.0 * thing.density + (self.seed.wrapping_mul(37).wrapping_add(n as u32 * 53) % 100) as f32 / 100.0) as usize;
            let count = count.min(MOST_OBJECTS - out.len().min(MOST_OBJECTS));
            if count == 0 { continue; }
            // They stand in groups.
            for (key, weight) in &mut weights { *weight *= 0.25 + 0.75 * soft((wave(area_ops::world(*key) + (n % 5) as f32 * 313.0 + self.seed as f32 * 17.0, 45.0) - 0.25) / 0.4); }
            let kinds = [Kind { model: thing.model.clone(), share: 1.0, scale: thing.scale, spacing: thing.spacing, sink: thing.sink, lean: thing.lean, size: size(&thing.model) }];
            let plan = Spread { weights: &weights, kinds: &kinds, count, seed: u64::from(self.seed) * 7919 + n as u64, free };
            for (_, at, turn, luck) in spread(&plan, &taken) {
                let scale = thing.scale.0 + (thing.scale.1 - thing.scale.0) * luck;
                let rotation = (leaning(ground, at, thing.lean) * Quat::from_rotation_y(turn * std::f32::consts::TAU)).normalize();
                let Some(y) = standing(ground, at, rotation, scale, kinds[0].size, thing.lean) else { continue };
                taken.push((at, thing.spacing.min(4.0)));
                out.push((thing.model.clone(), Pose { position: Vec3::new(at.x, y - thing.sink * scale, at.y), rotation, scale }));
            }
        }
        out
    }
}

/// The finished shape between the points of the grid.
struct Field { range: (Vec2, Vec2), far: Relief, side: Relief, share: Relief, ground: Relief }

impl Field {
    fn at(&self, at: Vec2) -> Option<Spot> {
        Some(Spot { far: self.far.at(at)?.0, side: self.side.at(at)?.0, share: self.share.at(at)?.0, slope: self.ground.at(at)?.1 })
    }
}

/// What a finished stroke did.
#[derive(Default, Debug)]
pub struct Done { pub shaped: bool, pub painted: bool, pub marked: usize, pub objects: Vec<(String, Pose)>, pub square_metres: usize }

impl Done {
    pub fn any(&self) -> bool { self.shaped || self.painted || self.marked > 0 || !self.objects.is_empty() }
}

/// Finish a stroke: everything but its shape is laid now. The objects are left to the caller,
/// who also ends the stroke.
pub fn finish(mut stroke: Stroke, there: &[Vec2], edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
    loaded: &crate::LoadedArea, data: &mut DataTool, size: &mut dyn FnMut(&str) -> Bounds) -> Done {
    stroke.advance(edit, paint, streaming);
    let Some((low, high)) = area_ops::bounds(stroke.near.keys()) else { return Done::default() };
    let range = (area_ops::world(low) - 1.0, area_ops::world(high) + 1.0);
    let ground = gather((area_ops::key(range.0 - 6.0), area_ops::key(range.1 + 6.0)), edit, paint, streaming);
    let values = |f: &dyn Fn(&Near) -> f32| Relief::new(&stroke.near.iter().map(|(k, n)| (*k, f(n))).collect(), range);
    let field = Field { range, far: values(&|n| n.far), side: values(&|n| n.side), share: Relief::new(&stroke.shares, range), ground: Relief::new(&ground, range) };
    let mut done = Done { shaped: stroke.changed, square_metres: stroke.near.len() * 4, ..Default::default() };
    done.painted = stroke.dress(&field, edit, paint, streaming);
    if stroke.parts.growth {
        let marks = {
            let reader = data.reader(streaming, loaded, edit);
            stroke.marks(&field, &|at| Some(reader.marks_and_zone(at)?.0))
        };
        done.marked = marks.len();
        if !marks.is_empty() { data.lay(streaming, loaded, edit, &[], &marks); }
    }
    if stroke.parts.objects && !stroke.profile.things.is_empty() {
        let reader = data.reader(streaming, loaded, edit);
        let free = |at: Vec2| reader.hole(at) != Some(true) && reader.marks_and_zone(at).is_none_or(|m| m.0 & ROAD == 0);
        let near: Vec<Vec2> = there.iter().copied().filter(|p| p.cmpge(range.0 - 40.0).all() && p.cmple(range.1 + 40.0).all()).collect();
        done.objects = stroke.objects(&field, &|at| between(&ground, at), &near, &free, size);
    }
    done
}

/// A cut across a stroke on level ground: metres to the right, height, and what covers it.
pub fn section(profile: &Profile, radius: f32, flip: bool, points: usize) -> Vec<(f32, f32, [f32; 3])> {
    let mut stroke = Stroke::new(profile.clone(), radius, flip, Parts::default(), Textures::default(), 0, &Masks::default());
    let r = stroke.radius;
    stroke.line = vec![Vec2::ZERO, Vec2::new(0.0, r * 4.0)];
    stroke.along = vec![0.0, r * 4.0];
    stroke.floor = vec![0.0, 0.0];
    let levels = stroke.levels();
    let place = |x: f32| Vec2::new(x, r * 2.0);
    let cut = |x: f32| {
        let near = Near { far: x.abs(), side: x, beside: x.abs(), along: r * 2.0, mask: 1.0 };
        if near.far >= r { (0.0, 0.0) } else { stroke.height(place(x), 0.0, &near, &levels) }
    };
    (0..points).map(|i| {
        let x = (i as f32 / (points - 1).max(1) as f32 * 2.0 - 1.0) * r;
        let (height, share) = cut(x);
        let slope = ((cut(x + 1.0).0 - cut(x - 1.0).0) / 2.0).atan().to_degrees().abs();
        (x, height, if x.abs() >= r { [0.0; 3] } else { stroke.covers(place(x), Spot { far: x.abs(), side: x, share, slope }) })
    }).collect()
}

impl Stroke {
    /// Where a ray meets the ground as it was before the stroke, so that a growing hill
    /// does not carry the line along. `now` is the ground the stroke has not reached.
    pub fn under(&self, ray: Ray3d, now: &dyn Fn(Vec2) -> Option<f32>) -> Option<Vec3> {
        let over = |far: f32| {
            let p = ray.origin + *ray.direction * far;
            Some(p.y - self.before(p.xz()).or_else(|| now(p.xz()))?)
        };
        let mut last = None;
        for n in 0..2000 {
            let far = n as f32 * 2.0;
            let Some(above) = over(far) else { last = None; continue };
            if above <= 0.0 && let Some(from) = last {
                let (mut a, mut b): (f32, f32) = (from, far);
                for _ in 0..8 { let m = (a + b) / 2.0; if over(m).is_some_and(|h| h > 0.0) { a = m } else { b = m } }
                return Some(ray.origin + *ray.direction * b);
            }
            if above > 0.0 { last = Some(far); }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cross_tile::{origin_of, tests::flat_tile};
    use wildstar_formats::area::RawArea;
    use wildstar_formats::area::builder::AreaBuilder;
    use wildstar_formats::zone::ZoneTileCoords;

    fn profile(form: Form) -> Profile { Profile { rough: 0.0, ..built_in().into_iter().find(|p| p.form == form).unwrap() } }

    fn draw(form: Form, radius: f32, flip: bool, line: &[Vec2], ground: &dyn Fn(Vec2) -> f32) -> (Stroke, Heights) {
        let mut stroke = Stroke::new(profile(form), radius, flip, Parts::default(), Default::default(), 1, &Masks::default());
        for &at in line {
            stroke.reach(at, &mut |(low, high)| (low.0..=high.0).flat_map(|x| (low.1..=high.1).map(move |z| (x, z)))
                .map(|k| (k, ground(area_ops::world(k)))).collect());
        }
        let new = stroke.shape();
        (stroke, new)
    }

    #[test]
    fn each_form_has_its_shape() {
        let flat = |_: Vec2| 10.0;
        let get = |h: &Heights, x: i32, z: i32| h.get(&(x / 2, z / 2)).copied().unwrap_or(10.0);
        // One click is a hill, and nothing is left at its edge.
        let (_, hill) = draw(Form::Hill, 40.0, false, &[Vec2::ZERO], &flat);
        assert!((get(&hill, 0, 0) - 30.0).abs() < 0.1 && get(&hill, 20, 0) < 28.0 && get(&hill, 38, 0) < 10.5);
        let (_, hollow) = draw(Form::Hill, 40.0, true, &[Vec2::ZERO], &flat);
        assert!((get(&hollow, 0, 0) + 10.0).abs() < 0.1);
        // Going east the south is the high side.
        let line = [Vec2::new(-150.0, 0.0), Vec2::new(150.0, 0.0)];
        let (_, cliff) = draw(Form::Cliff, 50.0, false, &line, &flat);
        assert!(get(&cliff, 0, 12) > 33.0 && get(&cliff, 0, -30) < 10.5, "{} {}", get(&cliff, 0, 12), get(&cliff, 0, -30));
        assert!(get(&cliff, 148, 12) < 12.0, "it runs out at its ends");
        let (_, other) = draw(Form::Cliff, 50.0, true, &line, &flat);
        assert!(get(&other, 0, -12) > 33.0 && get(&other, 0, 30) < 10.5);
        // A path evens out bumps along the way.
        let bumps = |at: Vec2| 10.0 + (at.x / 5.0).sin() * 2.0;
        let (_, path) = draw(Form::Path, 8.0, false, &line, &bumps);
        let way: Vec<f32> = (-60..=60).step_by(2).map(|x| path.get(&(x / 2, 0)).copied().unwrap_or(bumps(Vec2::new(x as f32, 0.0)))).collect();
        assert!(way.windows(2).all(|w| (w[0] - w[1]).abs() < 0.25), "{way:?}");
        // A bed never runs uphill and never raises ground.
        let slope = |at: Vec2| 20.0 + at.x * 0.05 + (at.x / 20.0).sin() * 3.0;
        let (_, bed) = draw(Form::Bank, 28.0, false, &line, &slope);
        let floor: Vec<f32> = (-60..=60).map(|x| bed[&(x, 0)]).collect();
        assert!(floor.windows(2).all(|w| w[1] >= w[0] - 1.7), "{floor:?}");
        assert!(bed.iter().all(|(k, h)| *h <= slope(area_ops::world(*k)) + 0.01));
    }

    #[test]
    fn the_line_does_not_climb_the_growing_hill() {
        let (mut stroke, new) = draw(Form::Hill, 40.0, false, &[Vec2::ZERO], &|_| 10.0);
        stroke.written = new;
        let ray = Ray3d::new(Vec3::new(0.0, 110.0, 100.0), Dir3::new(Vec3::new(0.0, -1.0, -1.0)).unwrap());
        let hit = stroke.under(ray, &|_| Some(10.0)).unwrap();
        assert!(hit.distance(Vec3::new(0.0, 10.0, 0.0)) < 0.1, "{hit}");
        // Jitter below the string does not make a new point.
        assert!(!stroke.pull(Vec2::new(3.0, 0.0), &mut |_| Heights::new()));
    }

    #[test]
    fn protected_ground_and_masks_are_left_out() {
        let mut masks = Masks::default();
        masks.protect(Vec2::new(20.0, 0.0), 6.0, false);
        let mut stroke = Stroke::new(profile(Form::Hill), 40.0, false, Parts::default(), Default::default(), 1, &masks);
        stroke.reach(Vec2::ZERO, &mut |(low, high)| (low.0..=high.0).flat_map(|x| (low.1..=high.1).map(move |z| ((x, z), 0.0))).collect());
        assert!(!stroke.near.contains_key(&(10, 0)) && stroke.near.contains_key(&(-10, 0)));
    }

    #[test]
    fn covers_lie_where_they_belong() {
        for form in Form::ALL.map(|f| f.0) {
            let p = profile(form);
            let cut = section(&p, p.width, false, 201);
            assert!(cut.iter().all(|c| c.2.iter().all(|s| (0.0..=1.001).contains(s)) && c.2.iter().sum::<f32>() <= 1.001), "{form:?}");
            let at = |share: f32| cut[((share + 1.0) * 100.0) as usize].2;
            match form {
                Form::Hill => assert!(at(0.0)[0] > 0.8 && at(0.85)[2] > 0.4, "{:?}", at(0.85)),
                Form::Cliff => assert!(at(0.0)[1] > 0.8 && at(0.3)[0] > 0.8 && at(-0.25)[2] > 0.4, "{:?} {:?} {:?}", at(0.0), at(0.3), at(-0.25)),
                Form::Path => assert!(at(0.0)[0] > 0.95 && at(0.6)[1] > 0.3, "{:?}", at(0.6)),
                Form::Bank => assert!(at(0.0)[2] > 0.9 && at(0.7)[1] > 0.5 && at(0.85)[0] > 0.3, "{:?} {:?}", at(0.7), at(0.85)),
            }
        }
    }

    #[test]
    fn textures_fit_the_surroundings() {
        let layer = |id: u32, path: &str| WorldLayer { id, color_map: path.into(), normal_map: String::new(), meters_per_tile: 4.0, projection: Default::default(),
            height_blend: None, clutter_ids: [0; 4], material_type: 0 };
        let library = [layer(3, "Art\\Terrain\\Rock\\Rock_Red.tex"), layer(4, "Art\\Terrain\\_Snow\\Rock_White.tex"), layer(5, "Art\\Terrain\\_Snow\\Snow.tex"),
            layer(6, "Art\\Water\\Rock_Wet.tex"), layer(7, "Art\\Terrain\\_Snow\\Rock_Ice.tex")];
        let rock = Pick::Near("rock".into());
        assert_eq!(resolve(&rock, &library, &HashMap::new(), None), Some(3));
        // One that comes with the snow, then one already in use.
        assert_eq!(resolve(&rock, &library, &HashMap::from([(5, 1.0)]), None), Some(4));
        assert_eq!(resolve(&rock, &library, &HashMap::from([(5, 1.0), (7, 0.5)]), None), Some(7));
        assert_eq!(resolve(&rock, &library, &HashMap::from([(5, 1.0), (7, 0.5)]), Some(7)), Some(4));
        assert_eq!(resolve(&Pick::Near("lava".into()), &library, &HashMap::new(), None), None);
    }

    #[test]
    fn only_natural_objects_are_learnt() {
        let bush = "Art\\Prop\\Natural\\Bush\\Bush.m3";
        let mut found: Vec<(&str, Vec2, f32, f32)> = (0..10).map(|i| (bush, Vec2::new(i as f32 * 8.0, 0.0), 1.0 + i as f32 * 0.1, -0.2)).collect();
        found.push(("Art\\Prop\\Natural\\Tree\\Lonely.m3", Vec2::ZERO, 1.0, 0.0));
        found.extend([("Art\\Prop\\Housing\\Fence.m3", Vec2::ZERO, 1.0, 0.0); 9]);
        let things = things_of(&found, 10_000.0, &|_| Some(5.0));
        assert_eq!(things.len(), 1);
        assert!(things_of(&[(bush, Vec2::ZERO, 1.0, 3.0), (bush, Vec2::X, 1.0, 2.0)], 1000.0, &|_| None).is_empty(), "lilies float");
        assert_eq!((things[0].density, things[0].spacing, things[0].on), (1.0, 8.0, [true, false, true]));
    }

    /// One tile that can be painted.
    fn tile() -> (TerrainEdit, TerrainPaint, crate::LoadedArea) {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut edit = TerrainEdit::default();
        edit.load(std::path::Path::new("T.4040.area"), &area, Vec2::splat(256.0));
        let mut paint = TerrainPaint::default();
        let pixels: Vec<u8> = (0..1024 * 1024).flat_map(|_| [255, 0, 0, 0]).collect();
        paint.load(&area, &pixels, Vec2::splat(256.0)).unwrap();
        for cell in 0..256 { paint.slots[cell] = [1, 0, 0, 0]; }
        (edit, paint, crate::LoadedArea { tile: Some(area), ..Default::default() })
    }

    #[test]
    fn one_stroke_shapes_paints_marks_and_plants() {
        let (mut edit, mut paint, loaded) = tile();
        let mut streaming = WorldStreaming::default();
        let mut data = DataTool::default();
        let mut p = profile(Form::Path);
        p.width = 12.0;
        p.height = 1.0;
        p.things = vec![Thing { model: "a.m3".into(), density: 20.0, scale: (0.9, 1.1), spacing: 3.0, sink: 0.0, lean: 0.0, on: [false, true, true] }];
        let textures = [[Some(20), None], [Some(30), None], [None, None]];
        let run = |parts: Parts, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming, data: &mut DataTool| {
            let mut stroke = Stroke::new(p.clone(), 12.0, false, parts, textures, 1, &Masks::default());
            for at in [Vec2::new(150.0, 256.0), Vec2::new(350.0, 256.0)] { stroke.reach(at, &mut |range| gather(range, edit, paint, streaming)); }
            let done = finish(stroke, &[Vec2::new(250.0, 262.0)], edit, paint, streaming, &loaded, data, &mut |_| None);
            edit.end_stroke();
            paint.end();
            done
        };
        let none = Parts { shape: false, textures: false, colors: false, growth: false, objects: false };
        assert!(!run(none, &mut edit, &mut paint, &mut streaming, &mut data).any());
        assert_eq!((edit.can_undo(), paint.can_undo(), data.pushes), (false, false, 0));

        let done = run(Parts::default(), &mut edit, &mut paint, &mut streaming, &mut data);
        assert!(done.shaped && done.painted && done.marked > 1000, "{done:?}");
        let share = |paint: &TerrainPaint, at: Vec2, id: u32| paint.texel_at(at).unwrap().iter().filter(|l| l.0 == id).map(|l| l.1).sum::<f32>();
        assert!((edit.height_at(Vec2::new(250.0, 256.0)).unwrap() - 11.0).abs() < 0.13);
        assert!(share(&paint, Vec2::new(250.2, 256.2), 20) > 0.95 && share(&paint, Vec2::new(250.2, 263.7), 30) > 0.3 && share(&paint, Vec2::new(250.2, 290.0), 1) > 0.99);
        let marks = data.sample(&streaming, &loaded, &edit, Vec2::new(250.2, 256.2)).unwrap().1;
        assert_eq!(marks & (ROAD | NO_CLUTTER), ROAD | NO_CLUTTER);
        assert!(!done.objects.is_empty());
        for (_, pose) in &done.objects {
            let beside = (pose.position.z - 256.0).abs();
            assert!(beside > 4.0 && beside < 12.5, "nothing stands on the way: {beside}");
            assert!((pose.position.y - edit.surface_height(pose.position.xz()).unwrap()).abs() < 0.6);
        }
        // One step in each of the histories.
        assert!(edit.undo() && !edit.can_undo() && paint.undo() && !paint.can_undo() && data.step(false));
        assert_eq!((edit.height_at(Vec2::new(250.0, 256.0)), share(&paint, Vec2::new(250.2, 256.2), 1)), (Some(10.0), 1.0));

        // Painting alone leaves the ground.
        let done = run(Parts { textures: true, ..none }, &mut edit, &mut paint, &mut streaming, &mut data);
        assert!(done.painted && !done.shaped && done.marked == 0 && done.objects.is_empty() && !edit.can_undo());
    }

    #[test]
    fn a_texture_without_room_fades_before_the_cell() {
        let (mut edit, mut paint, loaded) = tile();
        let mut streaming = WorldStreaming::default();
        // One cell in the way already shows three textures.
        let crowded = Vec2::new(256.0, 256.0);
        paint.write_texels((crowded, crowded + 32.0), &|at| {
            ((at - crowded).cmpge(Vec2::ZERO).all() && (at - crowded).cmplt(Vec2::splat(32.0)).all())
                .then_some(([(1, 0.4), (2, 0.3), (3, 0.3), (0, 0.0)], 1.0))
        });
        paint.end();
        let textures = [[None, None], [Some(20), Some(21)], [None, None]];
        let mut stroke = Stroke::new(profile(Form::Hill), 60.0, false, Parts::default(), textures, 1, &Masks::default());
        for at in [Vec2::new(120.0, 270.0), Vec2::new(400.0, 270.0)] { stroke.reach(at, &mut |range| gather(range, &mut edit, &mut paint, &mut streaming)); }
        finish(stroke, &[], &mut edit, &mut paint, &mut streaming, &loaded, &mut DataTool::default(), &mut |_| None);
        let second = |x: f32, z: f32| paint.texel_at(Vec2::new(x, z)).unwrap().iter().filter(|l| l.0 == 21).map(|l| l.1).sum::<f32>();
        let mut most = 0.0f32;
        for z in 0..200 {
            let z = 170.25 + z as f32;
            for x in 0..64 { most = most.max(second(130.25 + x as f32 * 4.0, z)); }
            // No line where cells meet.
            for x in (128..=384).step_by(32) { assert!((second(x as f32 - 0.25, z) - second(x as f32 + 0.25, z)).abs() < 0.15, "{x} {z}"); }
        }
        assert!(most > 0.5, "it lies elsewhere: {most}");
        assert!((0..32).all(|i| second(256.25 + i as f32, 280.25) == 0.0));
    }

    #[test]
    fn a_stroke_over_a_border_agrees_and_is_one_step() {
        let (west, east) = (ZoneTileCoords::new(64, 64), ZoneTileCoords::new(64, 65));
        let mut streaming = WorldStreaming::default();
        for coords in [west, east] { streaming.loaded_tiles.insert(coords, flat_tile(coords)); }
        streaming.bound_tile = Some(west);
        let mut edit = TerrainEdit::default();
        edit.load_from_grid(std::path::Path::new("landform-64.area"), &flat_tile(west).cached_heights.unwrap(), origin_of(west));
        let mut paint = TerrainPaint::default();
        let border = origin_of(west) + Vec2::new(256.0, 0.0);
        let mut stroke = Stroke::new(Profile { rough: 0.8, ..profile(Form::Cliff) }, 50.0, false, Parts::default(), Default::default(), 1, &Masks::default());
        // Drawn in several frames.
        for at in [-120.0, -40.0, 30.0, 130.0] {
            stroke.reach(border + Vec2::new(at, at * 0.3), &mut |range| gather(range, &mut edit, &mut paint, &mut streaming));
            stroke.advance(&mut edit, &mut paint, &mut streaming);
        }
        finish(stroke, &[], &mut edit, &mut paint, &mut streaming, &crate::LoadedArea::default(), &mut DataTool::default(), &mut |_| None);
        edit.end_stroke();
        let own = edit.grid().unwrap();
        let other = streaming.loaded_tiles[&east].cached_heights.as_ref().unwrap();
        let mut raised = 0;
        for z in 0..257 {
            let (a, b) = (own.heights[z * 257 + 256], other.heights[z * 257]);
            assert!((a - b).abs() < 0.01, "row {z}: west {a} east {b}");
            raised += usize::from(a > 5.0);
        }
        assert!(raised > 10, "{raised}");
    }

    #[test]
    fn a_profile_survives_its_file() {
        let p = Profile { things: vec![Thing { model: "a".into(), density: 1.0, scale: (1.0, 2.0), spacing: 4.0, sink: 0.0, lean: 0.5, on: [true, false, true] }], ..profile(Form::Cliff) };
        let back: Profile = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert!(back.sound() && back.covers == p.covers && back.things == p.things && back.form == p.form);
        assert!(!Profile { height: f32::NAN, ..p }.sound());
    }
}
