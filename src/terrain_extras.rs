//! Panels and one off actions of the Terrain tab: masks, view aids, heightmap
//! files, gameplay regions, object foundations and colour variation.
use bevy::prelude::*;
use bevy_egui::egui;

use crate::data_tool::DataKind;
use crate::ridge::{self, Ridge};
use crate::terrain_splat::CLAY;
use crate::view_aids::Measure;
use crate::{ParaWorldState, LoadedArea, cross_tile::Dab, streaming::WorldStreaming,
    terrain_edit::TerrainEdit, terrain_paint::TerrainPaint};

pub struct Extras {
    /// Height range of black to white in heightmap files.
    low: f32,
    high: f32,
    message: String,
    pad_radius: f32,
    pad_skirt: f32,
    pad_paint: bool,
    pad_requested: bool,
    vary_strength: f32,
    vary_size: f32,
    vary_requested: bool,
    river_depth: f32,
    river_requested: bool,
    course_requested: bool,
    ridge: Ridge,
    ridge_preview: bool,
    ridge_requested: bool,
    ridge_shown: Option<((Ridge, Vec<Vec3>, (u64, u64)), std::sync::Arc<crate::area_ops::Heights>)>,
}

impl Extras {
    /// For pictures: `ridge`, `valley` or `river` as if its button was clicked.
    pub fn try_path(&mut self, what: &str, apply: bool) {
        self.ridge.valley = what == "valley";
        match what {
            "river" => (self.course_requested, self.river_requested) = (true, apply),
            _ => (self.ridge_preview, self.ridge_requested) = (!apply, apply),
        }
    }
}

impl Default for Extras {
    fn default() -> Self {
        Self { low: -1100.0, high: -800.0, message: String::new(), pad_radius: 0.0, pad_skirt: 8.0,
            pad_paint: true, pad_requested: false, vary_strength: 0.15, vary_size: 48.0, vary_requested: false,
            river_depth: 3.0, river_requested: false, course_requested: false, ridge: Ridge::default(),
            ridge_preview: false, ridge_requested: false, ridge_shown: None }
    }
}

pub fn masks_panel(ui: &mut egui::Ui, state: &mut ParaWorldState) {
    ui.horizontal_wrapped(|ui| {
        for (kind, name) in [(DataKind::Hole, "Hole"), (DataKind::NoClutter, "No clutter / scatter"),
            (DataKind::Road, "Road"), (DataKind::Zone, "Zone")] {
            ui.selectable_value(&mut state.data.kind, kind, name);
        }
    });
    match state.data.kind {
        DataKind::Hole => ui.small("Cuts the ground away, for caves and cellars (vertices every 2 m)."),
        DataKind::NoClutter => ui.small("The game grows no ground clutter here, and the scatter brush places nothing."),
        DataKind::Road => ui.small("The road bit of the map (mounted movement)."),
        DataKind::Zone => {
            ui.add(egui::DragValue::new(&mut state.data.zone).prefix("WorldZone "));
            ui.small("Zone ids are listed in the Zone tab. A cell holds up to four.")
        }
    };
    ui.small("Drag to paint, Shift or Ctrl to erase. Ctrl+Z undoes.");
    if !state.data.message.is_empty() {
        ui.small(state.data.message.as_str());
    }
    ui.separator();
}

pub fn panels(ui: &mut egui::Ui, state: &mut ParaWorldState, edit: &mut TerrainEdit) {
    egui::CollapsingHeader::new("View aids").show(ui, |ui| {
        let mut clay = state.tint.debug_mode == CLAY;
        if ui.checkbox(&mut clay, "Clay view (plain ground, own light)").changed() {
            state.tint.debug_mode = if clay { CLAY } else { 0 };
        }
        if clay {
            let [turn, high] = &mut state.tint.clay_light;
            ui.add(egui::Slider::new(turn, 0.0..=360.0).suffix("\u{b0}").fixed_decimals(0).text("Light from"));
            ui.add(egui::Slider::new(high, 5.0..=90.0).suffix("\u{b0}").fixed_decimals(0).text("Light height"))
                .on_hover_text("Low light shows small bumps.");
        }
        let aids = &mut state.aids;
        ui.checkbox(&mut aids.slope, "Walkability (green < 30°, yellow < 45°, red)");
        ui.checkbox(&mut aids.data, "Holes, masks, roads, zones");
        ui.checkbox(&mut aids.change, "Changes since the last save (orange raised, blue lowered)");
        ui.horizontal(|ui| {
            ui.label("Grid");
            for (spacing, name) in [(0, "off"), (1, "1 m"), (4, "4 m"), (32, "cells")] {
                ui.selectable_value(&mut aids.grid, spacing, name);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Contours");
            for (spacing, name) in [(0, "off"), (2, "2 m"), (5, "5 m"), (20, "20 m")] {
                ui.selectable_value(&mut aids.contour, spacing, name);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Click places");
            ui.selectable_value(&mut aids.measure, Measure::Off, "nothing");
            ui.selectable_value(&mut aids.measure, Measure::Ruler, "Ruler");
            ui.selectable_value(&mut aids.measure, Measure::Figure, "Figure");
        });
        ui.add(egui::Slider::new(&mut aids.figure_height, 1.0..=3.5).suffix(" m").text("Figure height"));
        if let Some(text) = aids.ruler_text() {
            ui.label(text);
        }
        if ui.small_button("Remove ruler and figure").clicked() {
            aids.ruler.clear();
            aids.figure = None;
        }
    });
    egui::CollapsingHeader::new("Heightmap file").show(ui, |ui| {
        let extras = &mut state.extras;
        ui.horizontal(|ui| {
            ui.label("Black");
            ui.add(egui::DragValue::new(&mut extras.low).suffix(" m"));
            ui.label("White");
            ui.add(egui::DragValue::new(&mut extras.high).suffix(" m"));
        });
        let grid = edit.grid();
        if ui.small_button("Range of this tile").clicked() && let Some(grid) = &grid {
            extras.low = grid.min.floor();
            extras.high = grid.max.ceil().max(extras.low + 1.0);
        }
        ui.horizontal(|ui| {
            let dialog = || rfd::FileDialog::new().add_filter("16 bit PNG or RAW", &["png", "r16", "raw"]);
            if ui.button("Export").clicked() && let Some(grid) = &grid
                && let Some(path) = dialog().set_file_name("height.png").save_file() {
                extras.message = match crate::heightmap::export(&path, &grid.heights, extras.low, extras.high) {
                    Ok(()) => format!("Written: {}", path.display()),
                    Err(error) => error,
                };
            }
            if ui.button("Import").clicked() && let Some(path) = dialog().pick_file() {
                extras.message = match crate::heightmap::import(&path, extras.low, extras.high) {
                    Ok(heights) if edit.import_heights(&heights) => "Imported into the open tile.".into(),
                    Ok(_) => "Nothing changed.".into(),
                    Err(error) => error,
                };
            }
        });
        ui.small("The open tile, 257 x 257, one pixel per 2 m.");
        if !extras.message.is_empty() {
            ui.small(extras.message.as_str());
        }
    });
}

/// Levels the ground under the selected object; lives in the Objects tool.
pub fn foundation_panel(ui: &mut egui::Ui, state: &mut ParaWorldState) {
    egui::CollapsingHeader::new("Foundation under object").show(ui, |ui| {
        let extras = &mut state.extras;
        ui.add(egui::Slider::new(&mut extras.pad_radius, 0.0..=100.0).suffix(" m").text("Radius (0 = from object)"));
        ui.add(egui::Slider::new(&mut extras.pad_skirt, 1.0..=40.0).suffix(" m").text("Slope width"));
        ui.checkbox(&mut extras.pad_paint, "Paint the selected texture around it");
        if ui.button("Level ground under selected object").clicked() {
            extras.pad_requested = true;
        }
    });
}

/// Gameplay regions; lives in the Zone tool.
pub fn regions_panel(ui: &mut egui::Ui, state: &mut ParaWorldState) {
    egui::CollapsingHeader::new("Gameplay regions").show(ui, |ui| {
        state.regions.panel(ui);
    });
}

pub fn variation_panel(ui: &mut egui::Ui, state: &mut ParaWorldState, ready: bool) {
    egui::CollapsingHeader::new("Colour variation").show(ui, |ui| {
        let extras = &mut state.extras;
        ui.add(egui::Slider::new(&mut extras.vary_strength, 0.02..=0.5).text("Strength"));
        ui.add(egui::Slider::new(&mut extras.vary_size, 8.0..=256.0).logarithmic(true).suffix(" m").text("Patch size"));
        if ui.add_enabled(ready, egui::Button::new("Apply to the open tile")).clicked() {
            extras.vary_requested = true;
        }
        ui.small("Soft light and dark patches in the colour map, against repetition.");
    });
}

pub fn river_panel(ui: &mut egui::Ui, extras: &mut Extras, points: usize) {
    ui.separator();
    ui.label("River along the points");
    if ui.add_enabled(points >= 1, egui::Button::new("Find the way down")).on_hover_text(
        "One point: follows the ground down from it. More points: finds a way from the first to the last \
        that climbs as little as possible. The points can be moved afterwards.").clicked() {
        extras.course_requested = true;
    }
    ui.add(egui::Slider::new(&mut extras.river_depth, 1.0..=10.0).suffix(" m").text("Depth"));
    if ui.add_enabled(points >= 2, egui::Button::new("Make river")).clicked() {
        extras.river_requested = true;
    }
    ui.small("Digs the bed with the width and falloff above, and fills it with water that runs from the \
higher end down and never climbs. The water look comes from the Water tab's picked cell, else calm river.");
}

/// Ridges and valleys along the points of the path tool.
pub fn ridge_panel(ui: &mut egui::Ui, extras: &mut Extras, points: usize) {
    ui.separator();
    ui.label("Ridge or valley along the points");
    let r = &mut extras.ridge;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut r.valley, false, "Ridge");
        ui.selectable_value(&mut r.valley, true, "Valley");
    });
    ui.add(egui::Slider::new(&mut r.height, 5.0..=200.0).logarithmic(true).suffix(" m").fixed_decimals(0)
        .text(if r.valley { "Depth" } else { "Height" }));
    ui.add(egui::Slider::new(&mut r.width, 10.0..=300.0).logarithmic(true).suffix(" m").fixed_decimals(0).text("Half width"));
    ui.add(egui::Slider::new(&mut r.branches, 0.0..=2.0).text("Branches"))
        .on_hover_text("Length of the side ridges or side valleys; 0 for none.");
    ui.add(egui::Slider::new(&mut r.spacing, 20.0..=200.0).suffix(" m").fixed_decimals(0).text("Branch spacing"));
    ui.add(egui::Slider::new(&mut r.rough, 0.0..=1.0).text("Unevenness"));
    if ui.button("Another variation").clicked() { r.seed = r.seed.wrapping_add(1); }
    ui.horizontal(|ui| {
        ui.add_enabled(points >= 2, egui::Checkbox::new(&mut extras.ridge_preview, "Preview"))
            .on_hover_text("Shows the result on the ground. Nothing is changed until Apply.");
        if ui.add_enabled(points >= 2, egui::Button::new(if extras.ridge.valley { "Dig valley" } else { "Raise ridge" }))
            .clicked() {
            extras.ridge_requested = true;
        }
    });
}

/// Show the ridge the settings would give.
pub fn preview_ridge(mut state: ResMut<ParaWorldState>, mut edit: ResMut<TerrainEdit>,
    mut paint: ResMut<TerrainPaint>, mut streaming: ResMut<WorldStreaming>) {
    if !state.extras.ridge_preview || state.dock_tab != 0 || state.mode != 8 || !edit.is_ready()
        || edit.options.path.len() < 2 { return; }
    let state = &mut *state;
    let extras = &mut state.extras;
    let of = (extras.ridge, edit.options.path.clone(), (edit.revision, streaming.cross.serial));
    if extras.ridge_shown.as_ref().is_none_or(|s| s.0 != of) {
        let heights = ridge_heights(&extras.ridge, &mut edit, &mut paint, &mut streaming);
        extras.ridge_shown = Some((of, std::sync::Arc::new(heights)));
    }
    if let Some((_, heights)) = &extras.ridge_shown { state.ground_preview.show(heights); }
}

fn ridge_heights(ridge: &Ridge, edit: &mut TerrainEdit, paint: &mut TerrainPaint, streaming: &mut WorldStreaming)
    -> crate::area_ops::Heights {
    let points = edit.options.path.clone();
    let Some(range) = ridge::reach(&points, ridge) else { return Default::default() };
    let ground = crate::area_tool::gather(range, edit, paint, streaming);
    ridge::apply(&points, ridge, &ground)
}

/// Replace the points of the path by a way that water could take.
fn find_course(edit: &mut TerrainEdit, streaming: &WorldStreaming) -> Result<String, String> {
    if !edit.is_ready() { return Err("No tile is open.".into()); }
    let (Some(&first), Some(&last)) = (edit.options.path.first(), edit.options.path.last())
        else { return Err("Click where the river begins.".into()) };
    let target = (edit.options.path.len() > 1).then_some(last);
    // The river starts at the higher end.
    let (from, to) = match target {
        Some(to) if to.y > first.y => (to, Some(first)),
        to => (first, to),
    };
    let reach = to.map_or(1024.0, |to| to.xz().distance(from.xz()) * 0.5 + 256.0);
    let middle = to.map_or(from.xz(), |to| (from.xz() + to.xz()) * 0.5);
    let side = (reach.min(2048.0) as usize) + 2;
    let mut ground = crate::patch::Patch::new(crate::area_ops::key(middle - Vec2::splat(reach.min(2048.0))), side);
    streaming.read_patch(&mut ground, edit);
    let mut way = crate::river_course::find(&ground, from.xz(), to.map(|p| p.xz()))
        .ok_or("No way over the loaded ground.")?;
    // Without a goal a river rather ends in a dip than digs a canyon out of it.
    let dip = to.is_none() && crate::river_course::end_in_dip(&mut way, 6.0);
    let cut = crate::river_course::downhill(&mut way);
    let length: f32 = way.windows(2).map(|w| w[0].xz().distance(w[1].xz())).sum();
    edit.options.path_widths = vec![0.0; way.len()];
    edit.options.path = way;
    let end = if dip { " It ends in a dip without a way out; a lake fits there." } else { "" };
    Ok(format!("Way found: {length:.0} m long, cuts up to {cut:.1} m deep where the ground rises.{end}"))
}

/// Dig the bed along the path and put flowing water on it, on every tile it crosses.
fn make_river(state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming, loaded: &mut LoadedArea) -> Result<String, String> {
    if edit.options.path.len() < 2 { return Err("Set at least two points.".into()); }
    if !edit.is_ready() { return Err("No tile is open.".into()); }
    // Water runs from the higher end and never uphill.
    let path = &mut edit.options.path;
    if path[path.len() - 1].y > path[0].y {
        path.reverse();
        edit.options.path_widths.reverse();
    }
    crate::river_course::downhill(&mut edit.options.path);
    let samples = crate::terrain_tools::spline(&edit.options.path);
    let (width, falloff) = (edit.options.path_width, edit.options.path_falloff);
    let offset = edit.options.path_offset;
    edit.options.path_offset = -state.extras.river_depth;
    edit.apply_path(&samples);
    if streaming.active_map.is_some() {
        let widest = edit.options.path_widths.iter().fold(width, |a, &b| a.max(b));
        streaming.carve_path(&samples, widest * 0.5 + falloff, edit, paint);
    }
    edit.options.path_offset = offset;
    streaming.finish_stroke(edit, paint);

    let surface: std::sync::Arc<Vec<[f32; 3]>> =
        std::sync::Arc::new(samples.iter().map(|p| [p.x, p.y - 0.4, p.z]).collect());
    let half: std::sync::Arc<Vec<f32>> = std::sync::Arc::new(crate::terrain_tools::sample_widths(&edit.options.path, &edit.options.path_widths,
        width, samples.len()).iter().map(|w| w * 0.5 + falloff.min(4.0)).collect());
    let mut tiles = 0;
    if streaming.active_map.is_some() {
        let list: Vec<_> = streaming.loaded_tiles.values()
            .map(|t| (t.path.clone(), t.raw_area.clone(), t.cached_heights.as_ref().map(|g| g.heights.clone())))
            .collect();
        for (path, area, grid) in list {
            let open = edit.source.as_deref() == Some(path.as_path());
            let changes = if open { crate::water_tool::unsaved(&area, edit) } else { height_changes(&area, grid.as_deref()) };
            let Some(after) = state.water_tool.add_river(&path, &area, &changes, surface.clone(), half.clone())?
                else { continue };
            if open { loaded.tile = Some(after.clone()); }
            streaming.replace_area(&path, &after);
            state.water_tool.redraw.push(path);
            tiles += 1;
        }
    } else if let (Some(path), Some(area)) = (edit.source.clone(), loaded.tile.clone())
        && let Some(after) = state.water_tool.add_river(&path, &area, &crate::water_tool::unsaved(&area, edit), surface, half)? {
        loaded.tile = Some(after);
        state.water_tool.redraw.push(path);
        tiles = 1;
    }
    state.water_tool.end_step();
    Ok(format!("River over {tiles} tile(s). Ctrl+Z takes back the water, then the ground."))
}

/// Vertices where the edited grid differs from the heights stored in the tile.
pub(crate) fn height_changes(area: &wildstar_formats::area::RawArea, grid: Option<&[f32]>) -> Vec<(usize, usize, f32)> {
    let Some(grid) = grid else { return Vec::new() };
    let mut changes = Vec::new();
    for z in 0..257 {
        for x in 0..257 {
            let (cx, cz) = (x.min(255) / 16, z.min(255) / 16);
            let stored = area.cells[cz * 16 + cx].as_ref().and_then(|c| c.height(x - cx * 16, z - cz * 16));
            if let Some(stored) = stored && (stored - grid[z * 257 + x]).abs() >= 0.0625 {
                changes.push((x, z, grid[z * 257 + x]));
            }
        }
    }
    changes
}

/// The buttons that need more than their panel has.
pub fn run_requests(state: &mut ParaWorldState, edit: &mut TerrainEdit, paint: &mut TerrainPaint,
    streaming: &mut WorldStreaming, loaded: &mut LoadedArea, props: &crate::prop_edit::PropScene) {
    if std::mem::take(&mut state.extras.course_requested) {
        state.status = find_course(edit, streaming).unwrap_or_else(|error| error);
    }
    if std::mem::take(&mut state.extras.river_requested) {
        state.status = make_river(state, edit, paint, streaming, loaded).unwrap_or_else(|error| error);
    }
    if std::mem::take(&mut state.extras.ridge_requested) && edit.is_ready() {
        edit.end_stroke();
        streaming.finish_stroke(edit, paint);
        let heights = ridge_heights(&state.extras.ridge, edit, paint, streaming);
        let changed = crate::area_tool::write_heights(&heights, edit, paint, streaming);
        edit.end_stroke();
        streaming.finish_stroke(edit, paint);
        // Or the preview would stand on top of the new ridge.
        state.extras.ridge_preview = false;
        state.status = if changed { "Done; one undo step. Last stroke makes it lower or higher.".into() }
            else { edit.blocked().unwrap_or("Nothing changed.").into() };
    }
    if std::mem::take(&mut state.extras.vary_requested) {
        state.status = if paint.vary_colors(state.extras.vary_strength, state.extras.vary_size) {
            "Colour variation applied.".into()
        } else {
            "This tile has no colour map to vary.".into()
        };
    }
    if !std::mem::take(&mut state.extras.pad_requested) { return; }
    let list = if streaming.active_map.is_some() { &streaming.zone_props } else { &loaded.props };
    let Some(pose) = props.selected_pose(list) else {
        state.status = "Select an object in the Objects tab first.".into();
        return;
    };
    let at = Vec2::new(pose.position.x, pose.position.z);
    let from_object = props.edit.selected.and_then(|i| props.footprint(i))
        .map(|[x0, z0, x1, z1]| ((x1 - x0).max(z1 - z0) * 0.5).max(2.0));
    let radius = if state.extras.pad_radius > 0.0 { state.extras.pad_radius } else { from_object.unwrap_or(8.0) };
    let skirt = state.extras.pad_skirt;
    edit.begin_stroke(at);
    let levelled = edit.pad(at, radius, skirt, pose.position.y);
    if streaming.active_map.is_some() {
        streaming.spread(Dab::Pad { at, radius, skirt, height: pose.position.y }, edit, paint);
    }
    edit.end_stroke();
    if state.extras.pad_paint && let Some(id) = paint.selected_id {
        let reach = radius + skirt * 0.5;
        // Several strong dabs, so the ring reaches full weight.
        for _ in 0..8 {
            paint.begin();
            paint.brush_ext(at, id, reach, 4.0, 0.6, 1.0, 0.1, None, 0, false);
            if streaming.active_map.is_some() {
                streaming.spread(Dab::Paint { at, id, radius: reach, power: 4.0, hardness: 0.6, falloff: 1.0,
                    dt: 0.1, shape: 0, tip: false }, edit, paint);
            }
        }
        paint.end();
    }
    streaming.finish_stroke(edit, paint);
    state.status = if levelled {
        format!("Ground levelled at {:.1} m, radius {radius:.0} m.", pose.position.y)
    } else {
        "The ground is already level there.".into()
    };
}

/// Put painted holes and masks into the tiles in memory and redraw them.
#[allow(clippy::too_many_arguments)]
pub fn refresh_data(
    mut state: ResMut<ParaWorldState>,
    mut loaded: ResMut<LoadedArea>,
    mut streaming: ResMut<WorldStreaming>,
    mut edit: ResMut<TerrainEdit>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut components: Query<&mut Mesh3d>,
) {
    if state.data.stroking() { return; }
    let changed = state.data.refresh(&mut streaming, &mut loaded, &edit);
    if changed.is_empty() { return; }
    let preview = state.terrain_view;
    let mut neighbours = Vec::new();
    let streaming = &mut *streaming;
    for path in changed {
        let open = edit.source.as_deref() == Some(path.as_path());
        if open {
            // Also lets the clutter take the new mask.
            edit.revision = edit.revision.wrapping_add(1);
        }
        let (area, entity, grid, has_splat) = if streaming.active_map.is_some() {
            let Some((coords, tile)) = streaming.loaded_tiles.iter().find(|(_, t)| t.path == path) else { continue };
            if !open { neighbours.push(*coords); }
            let grid = if open { edit.grid() } else { None };
            let mesh_grid = grid.as_ref().or(tile.cached_heights.as_ref());
            let Some(mesh_grid) = mesh_grid else { continue };
            // The file only knows the ground beside the tile as it was last saved.
            let preview = if preview == 5 && !tile.has_splat { 1 } else { preview };
            if let Some(entity) = tile.terrain_entity
                && let Ok((mesh, _)) = crate::terrain::live_mesh(&tile.raw_area, preview, state.texture_index, mesh_grid,
                    Some(*coords), streaming, &edit)
                && let Ok(mut component) = components.get_mut(entity) {
                component.0 = meshes.add(mesh);
            }
            continue;
        } else {
            (loaded.tile.as_ref(), loaded.mesh_entity, edit.grid(), loaded.terrain_splat)
        };
        if let Some((area, grid)) = area.zip(grid) {
            redraw(area, &grid, entity, preview, has_splat, state.texture_index, &mut meshes, &mut components);
        }
    }
    if !neighbours.is_empty() {
        streaming.cross.written = neighbours;
        streaming.cross.serial += 1;
    }
}

#[allow(clippy::too_many_arguments)]
fn redraw(area: &wildstar_formats::area::RawArea, grid: &wildstar_formats::area::HeightGrid,
    entity: Option<Entity>, preview: usize, has_splat: bool, layer: usize, meshes: &mut Assets<Mesh>,
    components: &mut Query<&mut Mesh3d>) {
    let preview = if preview == 5 && !has_splat { 1 } else { preview };
    let Some(entity) = entity else { return };
    if let Ok((mesh, _)) = crate::terrain::terrain_mesh_from_grid(area, preview, layer, grid)
        && let Ok(mut component) = components.get_mut(entity) {
        component.0 = meshes.add(mesh);
    }
}

pub fn draw_regions(mut state: ResMut<ParaWorldState>, edit: Res<TerrainEdit>, mut gizmos: Gizmos) {
    state.regions.follow(edit.source.as_deref());
    if state.view.regions {
        state.regions.draw(&mut gizmos);
    }
}
