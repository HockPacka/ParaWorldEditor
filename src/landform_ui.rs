//! Panel and mouse of the landform brush, see `landform`.
use std::collections::HashMap;
use std::time::Instant;

use bevy::prelude::*;
use bevy_egui::egui;

use crate::client_data::ClientFiles;
use crate::landform::{self, Cover, Form, Growth, Parts, Pick, Profile, Stroke, Textures, Thing};
use crate::prop_edit::{Pose, PropScene};
use crate::streaming::WorldStreaming;
use crate::style::Style;
use crate::terrain_edit::TerrainEdit;
use crate::terrain_paint::TerrainPaint;
use crate::{LoadedArea, ParaWorldState};

/// Metres around the view searched for objects to take over.
const AROUND: f32 = 200.0;
const COLORS: [egui::Color32; 3] = [egui::Color32::from_rgb(116, 168, 88), egui::Color32::from_rgb(150, 150, 158), egui::Color32::from_rgb(168, 126, 82)];

enum Request { FromPiece, Around }

pub struct LandformTool {
    profiles: Option<Vec<Profile>>,
    pub profile: Profile,
    pub parts: Parts,
    pub seed: u32,
    stroke: Option<Stroke>,
    name: String,
    styles: Option<Vec<Style>>,
    request: Option<Request>,
    /// Name of the step that was just finished.
    pub filed: Option<&'static str>,
    /// Textures around the view, looked up now and then.
    seen: Option<(Instant, HashMap<u32, f32>)>,
    /// Metres to each side.
    pub radius: f32,
    /// Brush size of the other tools while this one is in use.
    others: Option<f32>,
}

impl Default for LandformTool {
    fn default() -> Self {
        Self { profiles: None, profile: landform::built_in().swap_remove(0), parts: Parts::default(), seed: 0, stroke: None, name: String::new(),
            styles: None, request: None, filed: None, seen: None,
            radius: landform::built_in()[0].width, others: None }
    }
}

impl LandformTool {
    pub fn drawing(&self) -> bool { self.stroke.is_some() }
    /// Another tool is in use: give its brush size back.
    pub fn leave(&mut self, size: f32) -> f32 { self.others.take().unwrap_or(size) }
    /// The kept profiles or styles changed.
    pub fn forget(&mut self) { (self.profiles, self.styles) = (None, None); }
}

fn step_name(form: Form) -> &'static str {
    match form { Form::Hill => "Landform: hill", Form::Cliff => "Landform: cliff", Form::Path => "Landform: path", Form::Bank => "Landform: river bed" }
}

/// The mouse went down: begin a stroke.
#[allow(clippy::too_many_arguments)]
pub fn press(state: &mut ParaWorldState, at: Vec2, radius: f32, flip: bool, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming, client: &ClientFiles) {
    let parts = state.landform.parts;
    if parts.shape && let Some(reason) = edit.blocked() {
        state.status = reason.into();
        return;
    }
    paint.ensure_library(client);
    let textures = state.landform.profile.textures(&paint.library, &landform::textures_near(at, paint, streaming));
    let tool = &mut state.landform;
    // Every stroke gets its own arrangement.
    tool.seed = tool.seed.wrapping_add(1);
    tool.stroke = Some(Stroke::new(tool.profile.clone(), radius, flip, parts, textures, tool.seed, &edit.options.masks));
    edit.options.follow_rules = None;
}

/// The mouse is held: go on to where it points.
pub fn draw(state: &mut ParaWorldState, ray: Ray3d, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming) {
    let Some(stroke) = state.landform.stroke.as_mut() else { return };
    let Some(hit) = stroke.under(ray, &|at| streaming.surface(edit, at)) else { return };
    if stroke.pull(hit.xz(), &mut |range| crate::area_tool::gather(range, edit, paint, streaming)) {
        stroke.advance(edit, paint, streaming);
    }
    state.status = if stroke.full { "This is as long as one stroke can be. Release and go on with the next.".into() }
        else { format!("{}: {:.0} m. Textures, colour and objects follow on release.", stroke.profile.name, stroke.length()) };
}

/// The mouse was let go: lay everything else.
pub fn release(state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
    loaded: &mut LoadedArea, props: &mut PropScene, client: &ClientFiles) {
    let Some(stroke) = state.landform.stroke.take() else { return };
    let (name, form) = (stroke.profile.name.clone(), stroke.profile.form);
    if form == Form::Cliff && stroke.length() < 4.0 {
        state.status = "A cliff needs a line: drag along its edge.".into();
        return;
    }
    let done = carry_out(stroke, state, edit, paint, streaming, loaded, props, client);
    if !done.any() {
        state.status = "Nothing changed.".into();
        return;
    }
    if !done.objects.is_empty() { place(&done.objects, streaming, loaded, props); }
    state.status = format!("{name} done{}; one undo step.", match done.objects.len() { 0 => String::new(), n => format!(" with {n} object(s)") });
    state.landform.filed = Some(step_name(form));
}

/// Finish a stroke with what stands around it. The caller places the objects.
#[allow(clippy::too_many_arguments)]
pub fn carry_out(stroke: Stroke, state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming,
    loaded: &LoadedArea, props: &PropScene, client: &ClientFiles) -> landform::Done {
    let list = if streaming.active_map.is_some() { &streaming.zone_props } else { &loaded.props };
    let there: Vec<Vec2> = list.iter().filter(|p| !props.edit.is_removed(p.index)).map(|p| Vec2::new(p.position_xyz[0], p.position_xyz[2])).collect();
    let known = &mut state.mcp.known;
    landform::finish(stroke, &there, edit, paint, streaming, loaded, &mut state.data, &mut |model| known.size(client.index.as_deref(), model))
}

fn place(poses: &[(String, Pose)], streaming: &mut WorldStreaming, loaded: &mut LoadedArea, props: &mut PropScene) {
    if streaming.active_map.is_some() {
        let (mut list, mut entities) = (std::mem::take(&mut streaming.zone_props), std::mem::take(&mut streaming.zone_entities));
        props.place_all(&mut list, poses, &mut entities);
        (streaming.zone_props, streaming.zone_entities) = (list, entities);
        streaming.pin_props(&props.edit.touched());
    } else {
        props.place_all(&mut loaded.props, poses, &mut loaded.prop_entities);
    }
}

/// Natural objects within `radius` of a place as they stand there.
pub fn things_around(at: Vec2, radius: f32, edit: &TerrainEdit, streaming: &WorldStreaming, loaded: &LoadedArea, props: &PropScene) -> Vec<Thing> {
    let ground = |at: Vec2| streaming.surface(edit, at);
    let list = if streaming.active_map.is_some() { &streaming.zone_props } else { &loaded.props };
    let found: Vec<(&str, Vec2, f32, f32)> = list.iter().filter(|p| p.parent_id() == 0 && !props.edit.is_removed(p.index)).filter_map(|p| {
        let place = Vec2::new(p.position_xyz[0], p.position_xyz[2]);
        if place.distance(at) > radius { return None; }
        Some((p.model_path.as_deref()?, place, p.scale, p.position_xyz[1] - ground(place)?))
    }).collect();
    let slope = |at: Vec2| {
        let rise = |d: Vec2| Some(ground(at + d)? - ground(at - d)?);
        Some((Vec2::new(rise(Vec2::X * 2.0)?, rise(Vec2::Y * 2.0)?).length() / 4.0).atan().to_degrees())
    };
    landform::things_of(&found, std::f32::consts::PI * radius * radius, &slope)
}

/// Carry out what the panel asked for.
pub fn run(state: &mut ParaWorldState, edit: &TerrainEdit, streaming: &WorldStreaming, loaded: &LoadedArea, props: &PropScene) {
    match state.landform.request.take() {
        None => {}
        Some(Request::FromPiece) => {
            let Some(copied) = state.area.held() else { return };
            let form = state.landform.profile.form;
            let name = if state.landform.name.trim().is_empty() { "From slice".to_owned() } else { state.landform.name.trim().to_owned() };
            match Profile::learn(name, String::new(), form, copied) {
                Ok(profile) => {
                    state.status = format!("Learnt: {:.0} m high, {} kinds of objects. Save it to keep it.", profile.height, profile.things.len());
                    state.brush_size = profile.width / 10.0;
                    state.landform.profile = profile;
                }
                Err(error) => state.status = error,
            }
        }
        Some(Request::Around) => {
            let things = things_around(state.view_focus, AROUND, edit, streaming, loaded, props);
            state.status = match things.len() {
                0 => format!("No natural objects stand twice within {AROUND:.0} m of the view."),
                n => format!("{n} kinds of objects taken over."),
            };
            if !things.is_empty() { state.landform.profile.things = things; }
        }
    }
}

fn picture(ui: &mut egui::Ui, profile: &Profile, radius: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 74.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(196, 214, 228));
    let cut = landform::section(profile, radius, false, 110);
    let (low, high) = cut.iter().fold((0.0f32, 0.0f32), |(a, b), c| (a.min(c.1), b.max(c.1)));
    // True to scale unless it would not fit.
    let across = (rect.width() - 4.0) / (radius * 2.0);
    let up = across.min((rect.height() - 28.0) / (high - low).max(0.5));
    let middle = rect.center().y + 6.0 + (high + low) / 2.0 * up;
    let place = |x: f32, y: f32| egui::pos2(rect.center().x + x * across, middle - y * up);
    let mut ground = egui::Mesh::default();
    let earth = egui::Color32::from_rgb(122, 104, 88);
    for (i, c) in cut.iter().enumerate() {
        let at = place(c.0, c.1);
        ground.colored_vertex(at, earth);
        ground.colored_vertex(egui::pos2(at.x, rect.bottom()), earth);
        let n = i as u32 * 2;
        if i > 0 { ground.add_triangle(n - 2, n - 1, n); ground.add_triangle(n - 1, n, n + 1); }
    }
    painter.add(ground);
    for pair in cut.windows(2) {
        let (a, b) = (place(pair[0].0, pair[0].1), place(pair[1].0, pair[1].1));
        let shares = pair[0].2;
        let top = (0..3).max_by(|&i, &j| shares[i].total_cmp(&shares[j])).filter(|&i| shares[i] > 0.3);
        painter.line_segment([a, b], egui::Stroke::new(4.0, top.map_or(egui::Color32::from_rgb(98, 84, 70), |i| COLORS[i])));
    }
    let title = if high - low < 0.05 { "level".to_owned() } else { format!("{:.0} m wide, {:.1} m high", radius * 2.0, high - low) };
    painter.text(rect.left_top() + egui::vec2(5.0, 3.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(10.0), egui::Color32::from_rgb(40, 40, 50));
}

/// Choose a texture. Returns whether something was chosen.
fn picker(ui: &mut egui::Ui, id: (&str, usize), pick: &mut Pick, shown: Option<u32>, seen: &HashMap<u32, f32>, paint: &mut TerrainPaint, client: &ClientFiles) {
    let file = |paint: &TerrainPaint, id: u32| paint.library.iter().find(|l| l.id == id).map(|l| l.color_map.clone());
    let short = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).trim_end_matches(".tex").trim_start_matches("Terrain_").to_owned();
    ui.push_id(id, |ui| {
        if let Some(n) = shown && let Some(path) = file(paint, n) && let Some(image) = paint.thumb(ui, client, n, &path) {
            ui.image((image.id(), egui::vec2(22.0, 22.0))).on_hover_text(format!("#{n} {}", short(&path)));
        }
        let title = match pick {
            Pick::Keep => "keep".to_owned(),
            Pick::Near(words) => format!("auto: {}", words.split('|').next().unwrap_or_default()),
            Pick::Id(n) => format!("#{n}"),
        };
        ui.menu_button(title, |ui| {
            ui.set_max_width(230.0);
            if ui.button("Keep what is there").clicked() { *pick = Pick::Keep; ui.close(); }
            if let Some(n) = paint.selected_id && ui.button(format!("Chosen in Paint: #{n}")).clicked() { *pick = Pick::Id(n); ui.close(); }
            ui.separator();
            ui.small("Fitting one from around here");
            ui.horizontal_wrapped(|ui| {
                for (name, words) in [("Rock", "rock"), ("Gravel", "gravel"), ("Dirt", "dirt"), ("Grass", "grass"), ("Sand", "sand"), ("Mud", "mud"),
                    ("Snow", "snow"), ("Road", "road|dirtpath|dirt")] {
                    if ui.button(name).clicked() { *pick = Pick::Near(words.into()); ui.close(); }
                }
            });
            ui.separator();
            ui.small("In use around here");
            let mut used: Vec<(u32, f32)> = seen.iter().map(|(a, b)| (*a, *b)).collect();
            used.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            ui.horizontal_wrapped(|ui| {
                for (n, _) in used.into_iter().take(18) {
                    let Some(path) = file(paint, n) else { continue };
                    let Some(image) = paint.thumb(ui, client, n, &path) else { continue };
                    if ui.add(egui::Button::image(egui::Image::new((image.id(), egui::vec2(34.0, 34.0))))).on_hover_text(format!("#{n} {}", short(&path))).clicked() {
                        *pick = Pick::Id(n);
                        ui.close();
                    }
                }
            });
        });
    });
}

fn cover_row(ui: &mut egui::Ui, n: usize, title: &str, cover: &mut Cover, shown: [Option<u32>; 2], seen: &HashMap<u32, f32>, paint: &mut TerrainPaint, client: &ClientFiles) {
    ui.horizontal(|ui| {
        let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().rect_filled(dot, 2.0, COLORS[n]);
        ui.add_sized([62.0, 18.0], egui::Label::new(title));
        picker(ui, ("landform-first", n), &mut cover.texture, shown[0], seen, paint, client);
        if cover.texture != Pick::Keep {
            ui.label("+");
            picker(ui, ("landform-second", n), &mut cover.second, shown[1], seen, paint, client);
        }
    });
    egui::CollapsingHeader::new("Colour and plants").id_salt(("landform-cover", n)).show(ui, |ui| {
        ui.add(egui::Slider::new(&mut cover.light, 0.5..=1.3).text("Brightness"));
        ui.horizontal(|ui| {
            let mut own = cover.color.is_some();
            if ui.checkbox(&mut own, "Own colour").changed() { cover.color = own.then_some([128; 3]); }
            if let Some(color) = &mut cover.color { ui.color_edit_button_srgb(color); }
        });
        ui.horizontal(|ui| {
            ui.label("Small plants");
            for (growth, name) in [(Growth::Keep, "keep"), (Growth::Allow, "allow"), (Growth::Bare, "none")] { ui.selectable_value(&mut cover.growth, growth, name); }
        });
    });
}

pub fn panel(ui: &mut egui::Ui, state: &mut ParaWorldState, paint: &mut TerrainPaint, streaming: &WorldStreaming, client: &ClientFiles, model: Option<&str>) {
    paint.ensure_library(client);
    let (focus, piece) = (state.view_focus, state.area.held().is_some());
    let tool = &mut state.landform;
    if tool.others.is_none() {
        tool.others = Some(state.brush_size);
        state.brush_size = (tool.radius / 10.0).clamp(0.2, crate::MAX_BRUSH);
    }
    if tool.seen.as_ref().is_none_or(|s| s.0.elapsed().as_secs() >= 2) {
        tool.seen = Some((Instant::now(), landform::textures_near(focus, paint, streaming)));
    }
    let empty = HashMap::new();
    let seen = tool.seen.as_ref().map_or(&empty, |s| &s.1);
    let profiles = tool.profiles.get_or_insert_with(landform::library);
    ui.label(egui::RichText::new("Profile").strong());
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for profile in profiles.iter() {
            if ui.selectable_label(tool.profile.name == profile.name, &profile.name).clicked() { chosen = Some(profile.clone()); }
        }
    });
    if let Some(profile) = chosen {
        state.brush_size = (profile.width / 10.0).clamp(0.2, crate::MAX_BRUSH);
        tool.name = if landform::is_built_in(&profile.name) { String::new() } else { profile.name.clone() };
        tool.profile = profile;
    }
    let radius = (state.brush_size * 10.0).clamp(2.0, 300.0);
    picture(ui, &tool.profile, radius);
    ui.horizontal_wrapped(|ui| {
        let p = &mut tool.parts;
        for (on, name, help) in [(&mut p.shape, "Shape", "Change the ground"), (&mut p.textures, "Textures", "Lay the textures below"),
            (&mut p.colors, "Colour", "Change the ground colour"), (&mut p.growth, "Plants", "Allow or forbid the small plants that textures grow"),
            (&mut p.objects, "Objects", "Place the objects below")] {
            ui.toggle_value(on, name).on_hover_text(help);
        }
    });
    let profile = &mut tool.profile;
    ui.add(egui::Slider::new(&mut state.brush_size, 0.2..=crate::MAX_BRUSH).logarithmic(true).text("Size")
        .custom_formatter(|v, _| format!("{:.0} m", v * 10.0))
        .custom_parser(|text| text.trim().trim_end_matches('m').trim().parse::<f64>().ok().map(|m| m / 10.0)));
    tool.radius = state.brush_size * 10.0;
    let (range, title) = match profile.form {
        Form::Hill | Form::Cliff => (1.0..=150.0, "Height"),
        Form::Path => (-5.0..=10.0, "Above ground"),
        Form::Bank => (0.5..=40.0, "Depth"),
    };
    ui.add(egui::Slider::new(&mut profile.height, range).suffix(" m").fixed_decimals(1).text(title));
    ui.add(egui::Slider::new(&mut profile.level, 0.0..=0.9).fixed_decimals(2).text(match profile.form {
        Form::Hill => "Flat top", Form::Cliff => "Level behind the edge", Form::Path => "Width of the way", Form::Bank => "Width of the bed" }));
    if profile.form == Form::Cliff { ui.add(egui::Slider::new(&mut profile.steep, 40.0..=82.0).suffix("\u{b0}").fixed_decimals(0).text("Face")); }
    ui.add(egui::Slider::new(&mut profile.rough, 0.0..=1.0).fixed_decimals(2).text("Roughness"));
    egui::CollapsingHeader::new("Kind and slope").id_salt("landform-kind").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| for (form, name) in Form::ALL { ui.selectable_value(&mut profile.form, form, name); });
        ui.add(egui::Slider::new(&mut profile.rock, 15.0..=70.0).suffix("\u{b0}").fixed_decimals(0).text("Slope from"))
            .on_hover_text("Steeper ground gets the texture of the slope.");
    });
    ui.separator();

    let shown: Textures = profile.textures(&paint.library, seen);
    ui.label(egui::RichText::new("Covers").strong());
    if let Some(style) = &profile.style { ui.small(format!("Under them lies the style {}.", style.name)); }
    let titles = profile.form.parts();
    for n in 0..3 { cover_row(ui, n, titles[n], &mut profile.covers[n], shown[n], seen, paint, client); }
    ui.horizontal(|ui| {
        let styles = tool.styles.get_or_insert_with(crate::style::library);
        ui.label("Style");
        let current = profile.style.as_ref().map_or("none".to_owned(), |s| s.name.clone());
        egui::ComboBox::from_id_salt("landform-style").selected_text(&current).width(170.0).show_ui(ui, |ui| {
            if ui.selectable_label(profile.style.is_none(), "none").clicked() { profile.style = None; }
            for style in styles.iter() {
                if ui.selectable_label(current == style.name, &style.name).clicked() {
                    profile.style = Some(style.clone());
                    // The style knows what lies on a slope; a way or a bed is drawn over it.
                    if matches!(profile.form, Form::Hill | Form::Cliff) { profile.covers = Default::default(); }
                }
            }
        }).response.on_hover_text("Textures and colour of an original zone by slope and height. Measure one in Original maps.");
    });
    ui.separator();

    ui.label(egui::RichText::new("Objects").strong());
    let mut gone = None;
    for (i, thing) in profile.things.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut thing.density).range(0.0..=50.0).speed(0.02).max_decimals(2)).on_hover_text("How many on 1000 square metres");
            let name = thing.model.rsplit(['/', '\\']).next().unwrap_or(&thing.model).trim_end_matches(".m3");
            ui.menu_button(egui::RichText::new(name.chars().take(28).collect::<String>()).small(), |ui| {
                for (on, title) in thing.on.iter_mut().zip(titles) { ui.checkbox(on, title); }
                ui.add(egui::Slider::new(&mut thing.spacing, 0.5..=60.0).suffix(" m").text("Apart"));
                ui.add(egui::Slider::new(&mut thing.scale.0, 0.1..=4.0).text("Smallest"));
                ui.add(egui::Slider::new(&mut thing.scale.1, 0.1..=4.0).text("Largest"));
                ui.add(egui::Slider::new(&mut thing.lean, 0.0..=1.0).text("Lean with the slope"));
                ui.add(egui::Slider::new(&mut thing.sink, -1.0..=5.0).suffix(" m").text("In the ground"));
            }).response.on_hover_text(&thing.model);
            if ui.small_button("x").clicked() { gone = Some(i); }
        });
        thing.scale.1 = thing.scale.1.max(thing.scale.0);
    }
    if let Some(i) = gone { profile.things.remove(i); }
    ui.horizontal(|ui| {
        if ui.button("From around here").on_hover_text("Trees, bushes and rocks as they stand around the middle of the view").clicked() { tool.request = Some(Request::Around); }
        if ui.add_enabled(model.is_some(), egui::Button::new("Add chosen model")).on_hover_text("The model chosen in Objects").clicked() && let Some(model) = model {
            profile.things.push(Thing { model: model.into(), density: 1.0, scale: (0.85, 1.15), spacing: 6.0, sink: 0.1, lean: 0.0, on: [true, false, true] });
        }
    });
    ui.separator();

    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut tool.name).hint_text("Name").desired_width(110.0));
        let name = tool.name.trim().to_owned();
        let free = !name.is_empty() && !landform::is_built_in(&name);
        if ui.add_enabled(free, egui::Button::new("Save")).on_disabled_hover_text("Give it a name of its own").clicked() {
            profile.name = name.clone();
            profile.width = radius;
            state.status = match profile.keep() { Ok(()) => format!("Profile {name} kept."), Err(error) => format!("Profile not kept: {error}") };
            tool.profiles = None;
        }
        if ui.add_enabled(!landform::is_built_in(&profile.name), egui::Button::new("Delete")).clicked() {
            state.status = match profile.forget() { Ok(()) => format!("Profile {} removed.", profile.name), Err(error) => format!("Profile not removed: {error}") };
            tool.profiles = None;
        }
    });
    if ui.add_enabled(piece, egui::Button::new("Learn from the slice")).on_hover_text("Textures, colours, height, slope and natural objects of the last copy, also one from Original maps")
        .on_disabled_hover_text("Copy ground with Area > Slice or take a piece from Original maps first").clicked() {
        tool.request = Some(Request::FromPiece);
    }
    ui.separator();
    ui.small(match tool.profile.form {
        Form::Hill => "Click for a hill, drag for a ridge. Ctrl digs a hollow.",
        Form::Cliff => "Drag along the edge: the ground to the right goes up, with Ctrl the ground to the left.",
        Form::Path => "Drag along the way. It runs evenly over bumps.",
        Form::Bank => "Drag along the river. The bed never runs uphill; add the water with Path or the Water tool.",
    });
}
