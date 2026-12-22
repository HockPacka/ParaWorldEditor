//! Panels and previews of `shaping`.
use bevy::prelude::*;
use bevy_egui::egui;

use crate::combine::Combine;
use crate::shaping::{self, Curve, Mirror, Traces};
use crate::terrain_edit::{StampShape, TerrainEdit};

/// Limits of every sculpt and paint brush.
pub fn masks(ui: &mut egui::Ui, edit: &mut TerrainEdit, selected_texture: Option<u32>, show: &mut bool) {
    let masks = &mut edit.options.masks;
    let on = [masks.slope_on, masks.height_on, masks.texture_on, masks.curve != Curve::Any,
        masks.traces.is_some() && masks.trace != Traces::Any, !masks.protected.is_empty()]
        .iter().filter(|&&v| v).count();
    let title = if on == 0 { "Brush masks".to_string() } else { format!("Brush masks ({on} active)") };
    egui::CollapsingHeader::new(title).id_salt("paraworld-masks").show(ui, |ui| {
        let range = |ui: &mut egui::Ui, values: &mut [f32; 2], suffix: &str| {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut values[0]).speed(0.5).suffix(suffix));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut values[1]).speed(0.5).suffix(suffix));
            });
        };
        ui.checkbox(&mut masks.slope_on, "Only on slopes of");
        if masks.slope_on { range(ui, &mut masks.slope, "\u{b0}"); }
        ui.checkbox(&mut masks.height_on, "Only at heights of");
        if masks.height_on { range(ui, &mut masks.height, " m"); }
        ui.checkbox(&mut masks.texture_on, "Only on a texture");
        if masks.texture_on {
            ui.horizontal(|ui| {
                ui.label(if masks.texture == 0 { "none chosen".into() } else { format!("#{}", masks.texture) });
                if ui.add_enabled(selected_texture.is_some(), egui::Button::new("Take from Paint")).clicked() {
                    masks.texture = selected_texture.unwrap_or(0);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label("Only on");
            for (curve, name, help) in [(Curve::Any, "all", "No limit"),
                (Curve::Edges, "edges", "Ridges, crests and upper edges"),
                (Curve::Hollows, "hollows", "Gullies, valley floors and the foot of slopes")] {
                ui.selectable_value(&mut masks.curve, curve, name).on_hover_text(help);
            }
        });
        if masks.curve != Curve::Any {
            ui.add(egui::Slider::new(&mut masks.curve_size, 2.0..=60.0).logarithmic(true).suffix(" m").text("Width"))
                .on_hover_text("Small finds fine edges, large finds whole ridges and valleys.");
            ui.add(egui::Slider::new(&mut masks.curve_least, 0.02..=0.6).logarithmic(true).text("Sharpness"))
                .on_hover_text("Lower also accepts gentle bends.");
        }
        if masks.traces.is_some() {
            ui.horizontal(|ui| {
                ui.label("Water erosion");
                ui.selectable_value(&mut masks.trace, Traces::Any, "all").on_hover_text("No limit");
                for (trace, name, help) in Traces::ALL {
                    ui.selectable_value(&mut masks.trace, trace, name).on_hover_text(help);
                }
            });
        }
        ui.checkbox(show, "Show where brushes act (green)")
            .on_hover_text("Without the texture limit. Updated after each stroke.");
        if !masks.protected.is_empty() {
            ui.horizontal(|ui| {
                ui.label("Protected ground (red)");
                if ui.small_button("Clear").clicked() {
                    masks.protected = Default::default();
                    masks.serial += 1;
                }
            });
        }
        ui.small("Paint protected ground with the Protect mode in Terrain.");
    });
}

/// How the brush follows the mouse, and symmetry.
pub fn stroke(ui: &mut egui::Ui, stroke: &mut shaping::Stroke, edit: &mut TerrainEdit, view_centre: Vec2,
    show_turn: bool) {
    // Spacing, scatter and random turn are no longer offered: keep them off.
    stroke.spacing = 0.0;
    stroke.jitter = 0.0;
    stroke.spin = false;
    egui::CollapsingHeader::new("Stroke").id_salt("paraworld-stroke").show(ui, |ui| {
        ui.add(egui::Slider::new(&mut stroke.steady, 0.0..=30.0).suffix(" m").text("Steady"))
            .on_hover_text("The brush trails the mouse, which smooths the line.");
        if show_turn {
            ui.add(egui::Slider::new(&mut edit.options.angle, 0.0..=360.0).suffix("\u{b0}").text("Turn"))
                .on_hover_text("Turns the custom brush tip.");
        }
    });
    let symmetry = &mut edit.options.symmetry;
    let title = if symmetry.mirror == Mirror::Off { "Symmetry" } else { "Symmetry (on)" };
    egui::CollapsingHeader::new(title).id_salt("paraworld-symmetry").show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (mirror, name) in [(Mirror::Off, "off"), (Mirror::X, "mirror X"), (Mirror::Z, "mirror Z"),
                (Mirror::Both, "both"), (Mirror::Radial, "radial")] {
                ui.selectable_value(&mut symmetry.mirror, mirror, name);
            }
        });
        if symmetry.mirror == Mirror::Radial {
            ui.add(egui::Slider::new(&mut symmetry.count, 2..=16).text("Copies"));
        }
        ui.horizontal(|ui| {
            ui.label(symmetry.centre.map_or("Centre: tile middle".to_string(),
                |c| format!("Centre: {:.0} / {:.0}", c.x, c.y)));
            if ui.small_button("View centre").on_hover_text("Put the centre where the camera looks").clicked() {
                symmetry.centre = Some(view_centre);
            }
            if symmetry.centre.is_some() && ui.small_button("Tile").clicked() {
                symmetry.centre = None;
            }
        });
        ui.small("Clone and Smudge follow one path only.");
    });
}

/// How the next stroke joins the ground; `brush` is the height brush, which
/// has more choices than the stamp.
pub fn combine(ui: &mut egui::Ui, edit: &mut TerrainEdit, brush: bool) {
    let shaping_options = &mut edit.options.shaping;
    ui.group(|ui| {
        ui.label(egui::RichText::new("Combine").strong());
        ui.horizontal_wrapped(|ui| {
            for (mode, name, help) in Combine::ALL {
                // The soft joins are hidden unless a saved brush uses one.
                if matches!(mode, Combine::MergeUp | Combine::MergeDown) && shaping_options.mode != mode { continue; }
                ui.selectable_value(&mut shaping_options.mode, mode, name).on_hover_text(help);
            }
        });
        let shaping = shaping_options;
        if brush && shaping.mode == Combine::Add {
            ui.checkbox(&mut shaping.build_up, "Build up while held")
                .on_hover_text("Off: one stroke raises every point once, however often you cross it.");
        }
        if brush && !shaping.plain() {
            ui.add(egui::Slider::new(&mut shaping.height, 0.5..=80.0).suffix(" m").text("Shape height"));
        }
        if shaping.mode != Combine::Add {
            ui.horizontal(|ui| {
                ui.label("Starts at");
                if ui.selectable_label(shaping.level.is_none(), "stroke start").clicked() { shaping.level = None; }
                if ui.selectable_label(shaping.level.is_some(), "fixed").clicked() {
                    shaping.level.get_or_insert(0.0);
                }
                if let Some(level) = &mut shaping.level {
                    ui.add(egui::DragValue::new(level).speed(0.5).suffix(" m"));
                }
            });
            ui.add(egui::Slider::new(&mut shaping.keep_detail, 0.0..=1.0).text("Keep detail"));
        }
        if matches!(shaping.mode, Combine::MergeUp | Combine::MergeDown) {
            ui.add(egui::Slider::new(&mut shaping.softness, 1.0..=30.0).suffix(" m").text("Softness"));
        }
        slope_limit(ui, shaping);
        optional_height_limits(ui, shaping);
    });
}

/// Min / Max limits are not offered any more (the height mask does the job); a
/// saved brush that still has one shows it so it can be switched off.
fn optional_height_limits(ui: &mut egui::Ui, shaping: &mut crate::combine::Shaping) {
    if shaping.floor.is_some() || shaping.ceiling.is_some() { height_limits(ui, shaping); }
}

/// Min / Max: the stroke stays between two heights.
pub fn height_limits(ui: &mut egui::Ui, shaping: &mut crate::combine::Shaping) {
    for (name, help, value, start) in [
        ("Max height", "A stroke never raises ground above this height.", &mut shaping.ceiling, 0.0),
        ("Min height", "A stroke never lowers ground below this height.", &mut shaping.floor, 0.0),
    ] {
        ui.horizontal(|ui| {
            let mut on = value.is_some();
            if ui.checkbox(&mut on, name).on_hover_text(help).changed() {
                *value = on.then_some(start);
            }
            if let Some(h) = value {
                ui.add(egui::DragValue::new(h).speed(0.5).suffix(" m"));
            }
        });
    }
}

fn slope_limit(ui: &mut egui::Ui, shaping: &mut crate::combine::Shaping) {
    let mut limited = shaping.max_slope.is_some();
    if ui.checkbox(&mut limited, "No spikes (slope limit)")
        .on_hover_text("A stroke never makes the ground steeper than this.").changed() {
        shaping.max_slope = limited.then_some(60.0);
    }
    if let Some(degrees) = &mut shaping.max_slope {
        ui.add(egui::Slider::new(degrees, 20.0..=85.0).suffix("\u{b0}").text("Steepest"));
    }
}

/// Combine for brushes without a shape of their own.
pub fn combine_direction(ui: &mut egui::Ui, edit: &mut TerrainEdit, slopes: bool) {
    let shaping = &mut edit.options.shaping;
    ui.group(|ui| {
        ui.label(egui::RichText::new("Combine").strong());
        ui.horizontal_wrapped(|ui| {
            for (direction, mode, name, help) in [
                (0, Combine::Add, "Free", "The brush moves ground both ways."),
                (1, Combine::Raise, "Raise only", "Never lowers below the ground the stroke started on."),
                (-1, Combine::Carve, "Carve only", "Never raises above the ground the stroke started on."),
            ] {
                if ui.selectable_label(shaping.mode.direction() == direction, name).on_hover_text(help).clicked() {
                    shaping.mode = mode;
                }
            }
        });
        if slopes { slope_limit(ui, shaping); }
        optional_height_limits(ui, shaping);
    });
}

/// Shape, size and library of the stamp.
pub fn stamp(ui: &mut egui::Ui, edit: &mut TerrainEdit, status: &mut String) {
    ui.horizontal_wrapped(|ui| {
        for (shape, name) in [(StampShape::Dome, "Dome"), (StampShape::Plateau, "Plateau"),
            (StampShape::Ridge, "Ridge"), (StampShape::Crater, "Crater"), (StampShape::Mountain, "Mountain"),
            (StampShape::Cliff, "Cliff"), (StampShape::Range, "Hill range"), (StampShape::Image, "Image")] {
            ui.radio_value(&mut edit.stamp_shape, shape, name);
        }
    });
    ui.add(egui::Slider::new(&mut edit.options.stamp_height, -100.0..=100.0).suffix(" m").text("Height"));
    ui.add(egui::Slider::new(&mut edit.options.angle, 0.0..=360.0).suffix("\u{b0}").text("Turn"));
    if edit.stamp_shape == StampShape::Image {
        ui.separator();
        ui.label("Stamp images");
        let images = shaping::stamp_images();
        if images.is_empty() {
            ui.small("Put greyscale pictures into the stamp folder; white is high.");
        }
        egui::ScrollArea::vertical().max_height(140.0).id_salt("paraworld-stamps").show(ui, |ui| {
            for path in images {
                let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let chosen = crate::brush_profile::custom_tip_info().is_some_and(|i| i.0.starts_with(&name));
                if ui.selectable_label(chosen, &name).clicked() {
                    *status = match crate::brush_profile::load_custom_tip_from_path(&path) {
                        Ok(text) => text,
                        Err(error) => format!("Stamp not loaded: {error}"),
                    };
                }
            }
        });
        if ui.button("Open stamp folder").clicked() && let Some(folder) = shaping::stamp_folder() {
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::process::Command::new("explorer").arg(folder).spawn();
        }
    }
    ui.small("Click places the stamp; drag up or down while holding to change its height (Ctrl digs).");
}

/// Lines showing the ground as it would be after a click with the stamp.
pub fn stamp_preview(state: Res<crate::ParaWorldState>, edit: Res<TerrainEdit>, mut gizmos: Gizmos) {
    if let Some((at, ground, height)) = state.stamp_live
        && state.dock_tab == 0 && state.mode == 5 && edit.is_ready() {
        // While dragging: a pole of the chosen height, so the number can be judged.
        let colour = Color::srgb(1.0, 0.82, 0.3);
        let (bottom, top) = (Vec3::new(at.x, ground, at.y), Vec3::new(at.x, ground + height, at.y));
        gizmos.line(bottom, top, colour);
        gizmos.sphere(Isometry3d::from_translation(top), 1.0, colour);
        return;
    }
    let Some((centre, radius)) = state.stamp_preview else { return };
    if state.dock_tab != 0 || state.mode != 5 || !edit.is_ready() { return; }
    let options = &edit.options;
    let turn = Vec2::from_angle(-options.angle.to_radians());
    let tip = |u: f32, v: f32| crate::brush_profile::sample_tip_uv(u, v);
    const LINES: i32 = 12;
    const STEPS: i32 = 32;
    for at in options.symmetry.points(centre, edit.origin) {
        let point = |local: Vec2| {
            let world = at + local * radius;
            let ground = edit.surface_height_clamped(world)?;
            let influence = crate::brush_profile::influence(local.length() * radius, radius,
                state.hardness, state.falloff);
            let part = shaping::stamp_profile(edit.stamp_shape, turn.rotate(local), &tip) * influence;
            let start = edit.surface_height_clamped(at).unwrap_or(ground);
            let rule = options.shaping;
            let mode = if options.stamp_height < 0.0 { rule.mode.flipped() } else { rule.mode };
            let height = rule.height_at(mode, ground, start, options.stamp_height * part, part.abs() * 6.0, 0.0);
            Some(Vec3::new(world.x, height + 0.3, world.y))
        };
        for line in 0..=LINES {
            let across = line as f32 / LINES as f32 * 2.0 - 1.0;
            for flip in [false, true] {
                let points: Vec<Vec3> = (0..=STEPS).filter_map(|step| {
                    let along = step as f32 / STEPS as f32 * 2.0 - 1.0;
                    let local = if flip { Vec2::new(across, along) } else { Vec2::new(along, across) };
                    (local.length() <= 1.001).then(|| point(local)).flatten()
                }).collect();
                gizmos.linestrip(points, Color::srgb(1.0, 0.82, 0.3));
            }
        }
    }
}
