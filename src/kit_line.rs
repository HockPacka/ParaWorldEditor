//! Walls, fences and ways drawn as a line: a part of a kit is repeated from
//! point to point, with posts at the corners and closing pieces at the ends.
use std::collections::HashMap;

use bevy::prelude::*;
use bevy_egui::egui;
use wildstar_formats::assets::AssetIndex;

use crate::kit_links::{self, Link, Links};
use crate::prop_edit::Pose;

/// Parts of one line; a longer one is drawn in pieces.
const MOST: usize = 300;

/// What gives the parts their height.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Height {
    /// Every part leans with the ground.
    #[default]
    Slope,
    /// Upright parts, each on the ground.
    Steps,
    /// All as high as the first point.
    Level,
}

/// Which piece stands at a corner or an end.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Choice {
    /// The one of the kit whose name fits.
    #[default]
    Fitting,
    Nothing,
    Model(String),
}

type Size = (Vec3, Vec3);

/// How a model is lined up: which way it runs and how long one part counts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// Along the line, in the frame of the model.
    pub along: Vec3,
    pub step: f32,
    /// Middle of the model on its base plane.
    pub middle: Vec3,
}

fn middle(size: Size) -> Vec3 { (size.0 + size.1) * Vec3::new(0.5, 0.0, 0.5) }

/// Metres from one part to the next along side `axis` (0 or 2) as the original
/// maps have it, and how often.
fn learned_step(links: &[Link], length: f32, axis: usize) -> Option<(f32, u32)> {
    // Further apart something else stands between them, such as a tower.
    let fits = |far: f32| (length * 0.6..length * 1.03).contains(&far);
    // Straight on along that side.
    links.iter().filter(|l| l.turn.w.abs() > 0.9998 && l.offset.y.abs() < 0.1
        && l.offset[2 - axis].abs() < 0.05 * l.offset[axis].abs() && fits(l.offset[axis].abs()))
        .max_by_key(|l| l.count).map(|l| (l.offset[axis].abs(), l.count))
}

impl Run {
    /// `quarter` turns the part by so many quarter turns against its usual way.
    pub fn new(links: &[Link], size: Size, quarter: i32) -> Self {
        let box_ = size.1 - size.0;
        let long = if box_.z > box_.x * 1.02 { 2 } else { 0 };
        let found = [0, 2].map(|axis| learned_step(links, box_[axis], axis));
        let usual = match found {
            [Some(x), Some(z)] => if z.1 > x.1 { 2 } else { 0 },
            [Some(_), None] => 0,
            [None, Some(_)] => 2,
            _ => long,
        };
        let axis = if quarter.rem_euclid(2) == 1 { 2 - usual } else { usual };
        let step = found[axis / 2].map(|f| f.0).or_else(|| {
            // Parts that only ever meet at an angle still tell how far apart they stand.
            let mut far: Vec<f32> = links.iter().filter(|l| axis == long && l.offset.y.abs() < 0.5)
                .map(|l| Vec2::new(l.offset.x, l.offset.z).length())
                .filter(|f| (box_[axis] * 0.6..box_[axis]).contains(f)).collect();
            far.sort_by(f32::total_cmp);
            far.get(far.len() / 2).copied()
        }).unwrap_or(box_[axis]).max(0.2);
        let mut along = Vec3::ZERO;
        along[axis] = if quarter.rem_euclid(4) >= 2 { -1.0 } else { 1.0 };
        Self { along, step, middle: middle(size) }
    }

    /// Both ends of a standing part.
    pub fn ends(&self, part: Pose) -> [Vec3; 2] {
        let at = |v: Vec3| part.position + part.rotation * (v * part.scale);
        [-0.5, 0.5].map(|half| at(self.middle + self.along * self.step * half))
    }
}

/// Angle about the upright axis that turns +X to `v`.
fn heading(v: Vec2) -> f32 { (-v.y).atan2(v.x) }
fn flat(v: Vec3) -> Vec2 { Vec2::new(v.x, v.z) }

/// A piece standing at a corner, a joint or an end.
#[derive(Clone, Debug)]
pub struct Post {
    pub model: String,
    pub size: Size,
    /// How it is turned against the part beside it, and how much higher it stands.
    pub turn: Quat,
    pub lift: f32,
}

/// All that is needed to lay parts along points.
pub struct Plan {
    /// The part and those that may take its place, each with its middle.
    pub parts: Vec<(String, Vec3)>,
    pub run: Run,
    pub corner: Option<Post>,
    pub end: Option<Post>,
    /// Corner pieces also between two parts of a straight stretch.
    pub every: bool,
    pub height: Height,
    pub scale: f32,
    pub seed: u64,
}

pub struct Laid {
    pub objects: Vec<(String, Pose)>,
    pub parts: usize,
    pub length: f32,
}

fn random(seed: u64, n: usize) -> usize {
    let mut v = seed ^ (n as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (v >> 33) as usize
}

impl Plan {
    fn step(&self) -> f32 { self.run.step * self.scale }

    /// Metres from `from` to every joint on the way to `to`, up to the first one not before it.
    fn joints(&self, from: Vec2, to: Vec2, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec<f32> {
        let (length, step) = (from.distance(to), self.step());
        let dir = (to - from).normalize_or_zero();
        let mut joints = vec![0.0];
        let mut at = 0.0;
        while at < length - step * 0.05 && joints.len() <= MOST {
            let mut on = step;
            if self.height == Height::Slope && let Some(low) = ground(from + dir * at) {
                // A leaning part does not reach as far.
                for _ in 0..3 {
                    let rise = ground(from + dir * (at + on)).map_or(0.0, |h| h - low);
                    on = (step * step - rise * rise).max(step * step * 0.25).sqrt();
                }
            }
            at += on;
            joints.push(at);
        }
        joints
    }

    /// The end of the stretch towards `to` that leaves only whole parts.
    pub fn whole(&self, from: Vec2, to: Vec2, ground: &dyn Fn(Vec2) -> Option<f32>) -> Vec2 {
        let length = from.distance(to);
        let near = self.joints(from, to, ground).into_iter()
            .min_by(|a, b| (a - length).abs().total_cmp(&(b - length).abs())).unwrap_or(0.0);
        from + (to - from).normalize_or_zero() * near
    }

    /// Lay the parts from point to point. `open` says at which of the two ends a piece belongs.
    pub fn lay(&self, points: &[Vec3], open: [bool; 2], ground: &dyn Fn(Vec2) -> Option<f32>) -> Laid {
        let mut laid = Laid { objects: Vec::new(), parts: 0, length: 0.0 };
        let Some(first) = points.first() else { return laid };
        let height = |at: Vec2| if self.height == Height::Level { Some(first.y) } else { ground(at) };
        let stretches: Vec<(Vec2, Vec2)> = points.windows(2).map(|p| (flat(p[0]), flat(p[1])))
            .filter(|(a, b)| a.distance(*b) > 0.05).collect();
        let closed = stretches.len() > 2 && stretches[0].0.distance(stretches[stretches.len() - 1].1) < 0.05;
        // Where a piece goes, how the parts beside it are turned, whether it closes the line.
        let mut posts: Vec<(Vec2, Quat, bool)> = Vec::new();
        for (n, &(from, to)) in stretches.iter().enumerate() {
            let dir = (to - from).normalize();
            let length = from.distance(to);
            let upright = Quat::from_rotation_y(heading(dir) - heading(flat(self.run.along)));
            let mut joints = self.joints(from, to, ground);
            // A little closer together, so that the last one ends where it should.
            let fit = length / joints[joints.len() - 1];
            for j in &mut joints { *j *= fit; }
            for (k, pair) in joints.windows(2).enumerate() {
                if laid.parts >= MOST { break; }
                let (a, b) = (from + dir * pair[0], from + dir * pair[1]);
                let centre = (a + b) / 2.0;
                let mut rotation = upright;
                let level = if self.height == Height::Slope {
                    let Some((low, high)) = ground(a).zip(ground(b)) else { continue };
                    let side = Vec3::new(-dir.y, 0.0, dir.x);
                    rotation = (Quat::from_axis_angle(side, ((high - low) / (pair[1] - pair[0])).atan()) * upright).normalize();
                    (low + high) / 2.0
                } else {
                    let Some(level) = height(centre) else { continue };
                    level
                };
                let (model, middle) = &self.parts[if self.parts.len() > 1 { random(self.seed, laid.parts) % self.parts.len() } else { 0 }];
                let position = Vec3::new(centre.x, level, centre.y) - rotation * (*middle * self.scale);
                laid.objects.push((model.clone(), Pose { position, rotation, scale: self.scale }));
                laid.parts += 1;
                if k > 0 && self.every { posts.push((a, upright, false)); }
            }
            laid.length += length;
            let last = n + 1 == stretches.len();
            if n == 0 && !closed && open[0] {
                // Seen from the other side, the start is an end as well.
                posts.push((from, Quat::from_rotation_y(std::f32::consts::PI) * upright, true));
            }
            if !last || closed { posts.push((to, upright, false)); }
            else if open[1] { posts.push((to, upright, true)); }
        }
        for (at, beside, end) in posts {
            let Some((post, level)) = (if end { &self.end } else { &self.corner }).as_ref().zip(height(at)) else { continue };
            let rotation = (beside * post.turn).normalize();
            let position = Vec3::new(at.x, level + post.lift * self.scale, at.y) - rotation * (middle(post.size) * self.scale);
            laid.objects.push((post.model.clone(), Pose { position, rotation, scale: self.scale }));
        }
        laid
    }
}

/// Bring the way from `from` to `to` onto a multiple of `step` degrees counted from `base` (radians).
pub fn straighten(from: Vec2, to: Vec2, base: f32, step: f32) -> Vec2 {
    if step < 1e-3 || from.distance(to) < 1e-3 { return to; }
    let step = step.to_radians();
    let angle = base + ((heading(to - from) - base) / step).round() * step;
    let dir = Vec2::new(angle.cos(), -angle.sin());
    from + dir * (to - from).dot(dir).max(0.0)
}

const CORNERS: [&str; 7] = ["corner", "connector", "post", "pillar", "column", "tower", "pole"];
const ENDS: [&str; 3] = ["cap", "end", "endcap"];

fn leaf(model: &str) -> &str {
    let name = model.rsplit('/').next().unwrap_or(model);
    name.rsplit_once('.').map_or(name, |n| n.0)
}

/// The pieces of a kit that may stand at the corners (or ends) of `model`, the best first.
fn fitting(model: &str, kit: &[String], words: &[&str], links: &Links) -> Vec<String> {
    let words_of = |m: &str| leaf(m).to_lowercase().split('_').map(str::to_owned).collect::<Vec<_>>();
    let own = words_of(model);
    // A prefix most of the kit has says nothing. Scenes are named less strictly than the game's
    // models, so a piece has to be a relative by name or has to have joined the part before.
    let telling: Vec<&String> = own.iter().filter(|w| kit.iter().filter(|m| words_of(m).contains(w)).count() * 2 <= kit.len()).collect();
    let scene = crate::godot_project::is_scene(model);
    let mut found: Vec<(i32, &String)> = kit.iter().filter(|m| *m != model).filter_map(|m| {
        let parts = words_of(m);
        let named = |w: &str| parts.iter().any(|p| p == w || (w.len() > 3 && p.contains(w) && !p.starts_with("no")));
        if !words.iter().any(|w| named(w)) { return None; }
        // A walkway corner is nothing for a wall, but short belongs to short.
        let shared = parts.iter().filter(|p| own.contains(p)).count() as i32;
        let foreign = parts.iter().filter(|p| ["walkway", "stairs", "ramp", "gate", "roof", "floor", "bracing"].iter().any(|w| p.contains(w))
            && !own.contains(p)).count() as i32;
        let often: u32 = links.of(model, m).iter().map(|l| l.count).sum();
        if scene && often == 0 && !telling.iter().any(|w| parts.contains(w)) { return None; }
        Some((shared * 3 - foreign * 20 - (parts.len() as i32 - shared) + (often.min(30) / 3) as i32, m))
    }).filter(|f| f.0 > -10).collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    found.into_iter().map(|f| f.1.clone()).collect()
}

/// The name without the letter or number that tells variants apart.
fn stem(model: &str) -> &str {
    let name = leaf(model);
    match name.rsplit_once('_') {
        Some((stem, last)) if last.len() == 1 || last.bytes().all(|b| b.is_ascii_digit()) => stem,
        _ => name,
    }
}

/// What the kit offers for the part in hand.
#[derive(Default)]
struct Offer {
    model: String,
    known: u64,
    corners: Vec<String>,
    ends: Vec<String>,
    variants: Vec<String>,
}

/// The line being drawn and its settings.
#[derive(Default)]
pub struct LineTool {
    pub on: bool,
    pub height: Height,
    pub corner: Choice,
    pub end: Choice,
    pub every: bool,
    pub mix: bool,
    /// Percent of the usual distance between the parts, less 100.
    pub tighter: f32,
    pub points: Vec<Vec3>,
    /// The first point is the end of a part that already stood there.
    pub joined: bool,
    /// Where the button went down for the first point.
    pub pressed: Option<egui::Pos2>,
    pub finish: bool,
    seed: u64,
    offer: Offer,
    /// Boxes of the models at size 1; none for those that cannot be read.
    sizes: HashMap<String, Option<Size>>,
}
impl LineTool {
    /// Drop the line in progress.
    pub fn clear(&mut self) {
        self.points.clear();
        (self.joined, self.pressed, self.finish) = (false, None, false);
        self.seed = self.seed.wrapping_add(1);
    }

    fn size(&mut self, index: Option<&AssetIndex>, model: &str) -> Option<Size> {
        let scene = crate::godot_project::scene(model);
        // A scene may have changed since.
        if scene.is_none() && let Some(size) = self.sizes.get(model) { return *size; }
        let size = match scene {
            Some(scene) => (!scene.file.is_empty()).then_some((scene.low, scene.high)),
            None => crate::props::model_bounds(index?, model).ok(),
        }
            .map(|(a, b)| (Vec3::from_array(a), Vec3::from_array(b))).filter(|(a, b)| a.cmple(*b).all());
        self.sizes.insert(model.to_owned(), size);
        size
    }

    /// Look up what goes with `model` when that has changed.
    pub fn prepare(&mut self, index: Option<&AssetIndex>, links: &Links, known: u64, model: &str) {
        let model = kit_links::key(model);
        if self.offer.model == model && self.offer.known == known { return; }
        if self.offer.model.rsplit_once('/').map(|m| m.0) != model.rsplit_once('/').map(|m| m.0) {
            // A piece chosen by hand belongs to its kit.
            for choice in [&mut self.corner, &mut self.end] {
                if matches!(choice, Choice::Model(_)) { *choice = Choice::Fitting; }
            }
        }
        let folder = &model[..model.rfind('/').map_or(0, |i| i + 1)];
        let beside = |p: &&String| p.strip_prefix(folder).is_some_and(|r| !r.contains('/'));
        let mut kit: Vec<String> = if crate::godot_project::is_scene(&model) {
            crate::godot_project::paths(false).iter().filter(beside).cloned().collect()
        } else {
            index.into_iter().flat_map(|i| i.files.keys()).filter(|p| beside(p) && (p.ends_with(".m3") || p.ends_with(".i3"))).cloned().collect()
        };
        kit.sort_unstable();
        let own = self.size(index, &model);
        let mut variants: Vec<String> = kit.iter().filter(|m| **m != model && stem(m) == stem(&model)).take(12).cloned().collect();
        variants.retain(|m| self.size(index, m).zip(own).is_some_and(|(a, b)|
            ((a.1 - a.0) - (b.1 - b.0)).abs().max_element() < 0.05 * (b.1 - b.0).max_element()));
        let mut corners = fitting(&model, &kit, &CORNERS, links);
        let mut ends = fitting(&model, &kit, &ENDS, links);
        corners.truncate(16);
        ends.truncate(16);
        for m in corners.iter().chain(&ends) { self.size(index, m); }
        self.offer = Offer { known, corners, ends, variants, model };
    }

    fn post(&self, links: &Links, run: &Run, choice: &Choice, end: bool) -> Option<Post> {
        let size = |m: &String| self.sizes.get(m).copied().flatten();
        let wide = |s: Size| (s.1.x - s.0.x).max(s.1.z - s.0.z);
        // A long piece would lie over the parts beside it; those are for the hand.
        let small = |m: &&String| size(m).is_some_and(|s| wide(s) < run.step * 0.75);
        let model = match choice {
            Choice::Nothing => return None,
            Choice::Model(model) => model,
            Choice::Fitting if end => self.offer.ends.iter().find(small).or_else(|| self.offer.corners.iter().find(small))?,
            Choice::Fitting => self.offer.corners.iter().find(small)?,
        };
        let size = size(model)?;
        // Turned as the original maps have it at the end of a part.
        let link = links.of(&self.offer.model, model).iter().filter(|l| {
            let at = l.offset + l.turn * middle(size) - run.middle;
            (at.dot(run.along).abs() - run.step / 2.0).abs() < run.step * 0.2
                && (at - run.along * at.dot(run.along)).with_y(0.0).length() < run.step * 0.2
                && (l.turn * Vec3::Y).y > 0.999
        }).max_by_key(|l| l.count);
        let lift = link.map_or(0.0, |l| l.offset.y);
        Some(Post { model: model.clone(), size, turn: link.map_or(Quat::IDENTITY, |l| l.turn),
            lift: if lift.abs() < 0.15 * (size.1.y - size.0.y) { lift } else { 0.0 } })
    }

    /// The parts for `yaw` (degrees, whole quarters count) and `scale`, once the model is known.
    pub fn plan(&self, links: &Links, yaw: f32, scale: f32) -> Option<Plan> {
        let model = &self.offer.model;
        let size = self.sizes.get(model).copied().flatten()?;
        let mut run = Run::new(links.of(model, model), size, (yaw / 90.0).round() as i32);
        let mut parts = vec![(model.clone(), run.middle)];
        if self.mix {
            parts.extend(self.offer.variants.iter().filter_map(|m| Some((m.clone(), middle(self.sizes.get(m).copied().flatten()?)))));
        }
        let (corner, end) = (self.post(links, &run, &self.corner, false), self.post(links, &run, &self.end, true));
        run.step *= 1.0 + self.tighter / 100.0;
        Some(Plan { parts, run, corner, end, every: self.every, height: self.height, scale, seed: self.seed })
    }

    pub fn panel(&mut self, ui: &mut egui::Ui) {
        ui.small("Click points one after the other or drag | click the last point again or Enter: done | click the first point: closed | \
            Backspace: one point back | Shift: 45\u{b0} steps | R turns the parts");
        ui.horizontal(|ui| {
            ui.label("Height");
            ui.selectable_value(&mut self.height, Height::Slope, "Slope").on_hover_text("Parts lean with the ground.");
            ui.selectable_value(&mut self.height, Height::Steps, "Steps").on_hover_text("Parts stay upright, each on the ground.");
            ui.selectable_value(&mut self.height, Height::Level, "Level").on_hover_text("All as high as the first point.");
        });
        let choice = |ui: &mut egui::Ui, title: &str, choice: &mut Choice, offers: &[&String]| {
            ui.horizontal(|ui| {
                ui.label(title);
                let text = match choice {
                    Choice::Fitting => "Fitting piece", Choice::Nothing => "None", Choice::Model(m) => leaf(m),
                }.to_owned();
                egui::ComboBox::from_id_salt(title).selected_text(text).width(200.0).show_ui(ui, |ui| {
                    ui.selectable_value(choice, Choice::Fitting, "Fitting piece");
                    ui.selectable_value(choice, Choice::Nothing, "None");
                    for model in offers {
                        ui.selectable_value(choice, Choice::Model((*model).clone()), leaf(model));
                    }
                });
            });
        };
        let (corners, ends) = (&self.offer.corners, &self.offer.ends);
        choice(ui, "Corners", &mut self.corner, &corners.iter().chain(ends).collect::<Vec<_>>());
        choice(ui, "Ends", &mut self.end, &ends.iter().chain(corners.iter().filter(|c| !ends.contains(c))).collect::<Vec<_>>());
        ui.checkbox(&mut self.every, "Corner piece at every joint");
        ui.add_enabled(!self.offer.variants.is_empty(), egui::Checkbox::new(&mut self.mix,
            format!("Mix with {} variant(s)", self.offer.variants.len())));
        ui.add(egui::Slider::new(&mut self.tighter, -30.0..=30.0).suffix(" %").text("Distance"))
            .on_hover_text("Less lets the parts overlap, more leaves gaps.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = (Vec3::new(-2.7, -0.4, -0.1), Vec3::new(2.3, 1.6, 0.1));

    fn plan(height: Height) -> Plan {
        let run = Run::new(&[], SIZE, 0);
        Plan { parts: vec![("fence".into(), run.middle)], run, corner: Some(post("post")), end: Some(post("cap")),
            every: false, height, scale: 1.0, seed: 1 }
    }
    fn post(model: &str) -> Post {
        Post { model: model.into(), size: (Vec3::ZERO, Vec3::ONE), turn: Quat::IDENTITY, lift: 0.0 }
    }
    fn count(laid: &Laid, model: &str) -> usize { laid.objects.iter().filter(|o| o.0 == model).count() }

    #[test]
    fn the_learned_step_counts_before_the_box() {
        let link = |x: f32, z: f32, yaw: f32, count| Link { offset: Vec3::new(x, 0.0, z), turn: Quat::from_rotation_y(yaw), count };
        assert_eq!(Run::new(&[], SIZE, 0).step, 5.0);
        assert_eq!(Run::new(&[link(4.88, 0.0, 0.0, 50), link(0.0, 2.0, 0.0, 90)], SIZE, 0).step, 4.88);
        assert_eq!(Run::new(&[link(4.88, 0.0, 0.0, 5), link(5.9, 0.0, 0.0, 50)], SIZE, 0).step, 4.88);
        // Parts that only meet at an angle.
        assert!((Run::new(&[link(3.0, 3.0, 0.5, 8)], SIZE, 0).step - 18f32.sqrt()).abs() < 1e-4);
        let turned = Run::new(&[], SIZE, 3);
        assert_eq!((turned.along, turned.step), (Vec3::NEG_Z, 0.2));
    }

    #[test]
    fn parts_meet_from_point_to_point() {
        let plan = plan(Height::Steps);
        let flat_ground = |_: Vec2| Some(2.0);
        let from = Vec2::new(10.0, 10.0);
        let corner = plan.whole(from, from + Vec2::new(0.0, 14.0), &flat_ground);
        assert!(corner.abs_diff_eq(Vec2::new(10.0, 25.0), 1e-3), "{corner}");
        let points = [Vec3::new(10.0, 2.0, 10.0), Vec3::new(10.0, 2.0, 25.0), Vec3::new(20.0, 2.0, 25.0)];
        let laid = plan.lay(&points, [true, true], &flat_ground);
        assert_eq!((laid.parts, count(&laid, "post"), count(&laid, "cap")), (5, 1, 2));
        let ends: Vec<[Vec3; 2]> = laid.objects[..5].iter().map(|o| plan.run.ends(o.1)).collect();
        assert!(ends[0][0].abs_diff_eq(points[0], 1e-3), "{ends:?}");
        for pair in ends.windows(2) { assert!(pair[0][1].abs_diff_eq(pair[1][0], 1e-3), "{ends:?}"); }
        // Going on from a part that stood there needs no piece at the start.
        assert_eq!(count(&plan.lay(&points, [false, true], &flat_ground), "cap"), 1);
    }

    #[test]
    fn a_closed_line_has_corners_only() {
        let plan = plan(Height::Level);
        let p = |x: f32, z: f32| Vec3::new(x, 7.0, z);
        // The last side is no whole number of parts long; they move closer.
        let laid = plan.lay(&[p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0), p(0.0, 0.0)], [true, true], &|_| None);
        assert_eq!((laid.parts, count(&laid, "post"), count(&laid, "cap")), (7, 3, 0));
        assert!(laid.objects.iter().all(|o| (o.1.position.y - 7.0).abs() < 1e-4));
    }

    #[test]
    fn parts_lean_with_the_slope_and_still_meet() {
        let plan = plan(Height::Slope);
        let hill = |at: Vec2| Some(at.x * 0.5);
        let end = plan.whole(Vec2::ZERO, Vec2::new(18.0, 0.0), &hill);
        let laid = plan.lay(&[Vec3::ZERO, Vec3::new(end.x, 0.0, end.y)], [false, false], &hill);
        assert_eq!(laid.parts, 4);
        let ends: Vec<[Vec3; 2]> = laid.objects.iter().map(|o| plan.run.ends(o.1)).collect();
        for pair in ends.windows(2) { assert!(pair[0][1].abs_diff_eq(pair[1][0], 0.02), "{ends:?}"); }
        assert!((ends[3][1].y - end.x * 0.5).abs() < 0.02, "{ends:?}");
    }

    #[test]
    fn pieces_are_found_by_name() {
        let kit: Vec<String> = ["wall_short_a", "wall_short_b", "corner_short_a", "corner_tall_a", "walkway_corner_a", "fence_nopillar", "wall_short_cap_a"]
            .map(|n| format!("k/prp_{n}.m3")).to_vec();
        let links = Links::default();
        let corners = fitting(&kit[0], &kit, &CORNERS, &links);
        assert_eq!(corners, [kit[2].clone(), kit[3].clone()]);
        assert_eq!(fitting(&kit[0], &kit, &ENDS, &links), [kit[6].clone()]);
        // Scenes are written with capitals.
        let own = ["TW_Wall_4m_A", "TW_Wall_Corner_A", "TW_Basin_Corner_A", "TW_Pillar_A", "TW_Floor_A"].map(|n| format!("res://Kit/{n}.tscn")).to_vec();
        assert_eq!(fitting(&own[0], &own, &CORNERS, &links), [own[1].clone()]);
        assert_eq!((stem(&kit[0]), stem("a/fence_brown_000.m3"), stem("a/fence_brown.m3")), ("prp_wall_short", "fence_brown", "fence_brown"));
    }

    #[test]
    fn lines_can_be_kept_straight() {
        let to = straighten(Vec2::ZERO, Vec2::new(10.0, 1.0), 0.0, 45.0);
        assert!(to.abs_diff_eq(Vec2::new(10.0, 0.0), 1e-4));
        let to = straighten(Vec2::ZERO, Vec2::new(5.0, -6.0), 0.0, 45.0);
        assert!((to.x + to.y).abs() < 1e-4 && to.x > 5.0, "{to}");
    }
}
