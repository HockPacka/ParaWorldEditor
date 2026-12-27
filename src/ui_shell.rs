//! The frame around the 3D view: top bar, tool rail, status line, map overlay
//! and the windows that are not tools.
use bevy::prelude::*;
use bevy_egui::egui;

use crate::*;

pub const TERRAIN: usize = 0;
pub const PAINT: usize = 1;
/// Part of the paint tool.
pub const CLUTTER: usize = 2;
pub const OBJECTS: usize = 3;
pub const ZONE: usize = 4;
pub const NPCS: usize = 7;
pub const WATER: usize = 8;

/// Tool, label, icon; the number key is the position plus one.
const TOOLS: [(usize, &str, &str); 6] = [
    (TERRAIN, "Terrain", "Terrain Sculpt"),
    (PAINT, "Paint", "Terrain Paint"),
    (WATER, "Water", "Water"),
    (OBJECTS, "Objects", "Props"),
    (NPCS, "NPCs", "World"),
    (ZONE, "Zone", "Zones"),
];

pub fn tool_name(tab: usize) -> &'static str {
    let tab = if tab == CLUTTER { PAINT } else { tab };
    TOOLS.iter().find(|t| t.0 == tab).map_or("", |t| t.1)
}

fn choose(state: &mut ParaWorldState, tab: usize) {
    state.dock_visible = true;
    // Coming back to painting keeps clutter if that was last used.
    if !(tab == PAINT && state.dock_tab == CLUTTER) {
        state.dock_tab = tab;
    }
}

/// Bring the slice tool to the front.
pub fn show_slice(state: &mut ParaWorldState) {
    state.dock_visible = true;
    state.dock_tab = TERRAIN;
    state.mode = 17;
    state.sculpt_tool = crate::SCULPT_TOOLS[17];
}

/// Number keys choose the tool, M shows the map, +/- change the brush size.
pub fn keys(ctx: &egui::Context, state: &mut ParaWorldState) {
    // The old number of the selection tool, kept in saved brushes.
    if state.mode == 16 { state.mode = 17; }
    if ctx.egui_wants_keyboard_input() {
        return;
    }
    if state.dock_tab == TERRAIN {
        let (copy, cut, paste) = ctx.input(|i| {
            let alone = i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt;
            let key = |key| alone && i.key_pressed(key);
            (key(egui::Key::C), key(egui::Key::X), key(egui::Key::V))
        });
        if state.mode == 17 && (copy || cut) {
            state.area.request = Some(if cut { crate::area_tool::Request::Cut } else { crate::area_tool::Request::Copy });
        } else if paste {
            state.status = state.area.take_in_hand().into();
            if state.area.placing { state.mode = 17; }
        }
        if state.mode == 17 { state.sculpt_tool = crate::SCULPT_TOOLS[17]; }
    }
    ctx.input(|i| {
        if i.modifiers.command || i.modifiers.alt {
            return;
        }
        use egui::Key;
        let numbers = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6];
        for (key, tool) in numbers.into_iter().zip(TOOLS) {
            if i.key_pressed(key) {
                choose(state, tool.0);
            }
        }
        // F1 to F5 pick the core tools; again goes to the next brush of one.
        let function_keys = [Key::F1, Key::F2, Key::F3, Key::F4, Key::F5];
        if state.dock_tab == 0 {
            for (group, key) in function_keys.into_iter().enumerate() {
                if i.key_pressed(key) {
                    let mode = state.tool_memory.pick(group, state.mode);
                    state.mode = mode;
                    state.sculpt_tool = crate::SCULPT_TOOLS[mode];
                    state.status = format!("Sculpt Mode: {}", state.sculpt_tool);
                }
            }
        }
        // Esc in the slice tool lets go of the drag, the piece in hand, then the selection.
        if state.dock_tab == TERRAIN && state.mode == 17 {
            if i.key_pressed(Key::Escape) { state.area.release = true; }
            if i.key_pressed(Key::Enter) { state.area.confirm(); }
            if i.key_pressed(Key::R) { state.area.turn(90.0); }
        }
        if i.key_pressed(Key::Escape) && state.dock_tab == TERRAIN && state.mode == crate::points::MODE {
            state.points.escape = true;
        }
        if i.key_pressed(Key::M) {
            state.show_map = !state.show_map;
        }
        let grow = i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals);
        let shrink = i.key_pressed(Key::Minus);
        if grow != shrink {
            let factor = if grow { 1.15 } else { 1.0 / 1.15 };
            if state.dock_tab == ZONE && state.zone_sky.painting() {
                state.zone_sky.resize_brush(factor);
                return;
            }
            state.brush_size = (state.brush_size * factor).clamp(0.05, crate::MAX_BRUSH);
            state.status = format!("Brush size {:.1} m", state.brush_size * 10.0);
        }
    });
}

/// A thin bar under the menu: what the 3D view shows, and the helper views of the ground.
pub fn view_bar(ui_root: &mut egui::Ui, state: &mut ParaWorldState) {
    egui::Panel::top("paraworld-view-bar")
        .frame(egui::Frame::default().fill(PANEL).inner_margin(egui::Margin::symmetric(6, 2)))
        .show(ui_root, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Show").strong());
                let view = &mut state.view;
                for (flag, name, help) in [
                    (&mut view.terrain, "Ground", "The terrain surface"),
                    (&mut view.water, "Water", "Water surfaces"),
                    (&mut view.props, "Objects", "Buildings, rocks, trees and other placed models"),
                    (&mut view.creatures, "Creatures", "NPC and creature models"),
                    (&mut view.clutter, "Clutter", "Grass and small ground plants"),
                    (&mut view.sky, "Sky", "Sky dome, clouds, sun and moons"),
                ] {
                    ui.toggle_value(flag, name).on_hover_text(help);
                }
                ui.separator();
                ui.label(egui::RichText::new("View").strong());
                for (flag, name, help) in [
                    (&mut view.vertices, "Vertex", "Every 2 m height point around the brush, joined as the ground mesh"),
                    (&mut view.chunks, "Chunk", "The 32 m chunks, tile borders (512 m) in orange"),
                    (&mut view.regions, "Region", "The gameplay regions of the Zone tab"),
                ] {
                    ui.toggle_value(flag, name).on_hover_text(help);
                }
                ui.separator();
                ui.menu_button("Effects", |ui| {
                    ui.checkbox(&mut state.shadow_preview_enabled, "Shadows");
                    ui.checkbox(&mut state.sky_hdr_bloom, "Bloom");
                    ui.checkbox(&mut state.sky_color_grading, "Colour grading");
                    ui.checkbox(&mut state.sky_light_shafts, "Light shafts");
                    ui.checkbox(&mut state.atmospheric_cards, "Light cards");
                    ui.checkbox(&mut state.sky_fxaa, "Edge smoothing");
                    ui.checkbox(&mut state.native_fog_preview, "Fog");
                    ui.checkbox(&mut state.animate_props, "Animated objects");
                    ui.separator();
                    if ui.button("All render settings...").clicked() {
                        state.render_window = true;
                        ui.close();
                    }
                });
                if ui.small_button("All on").clicked() {
                    state.view.terrain = true;
                    state.view.water = true;
                    state.view.props = true;
                    state.view.creatures = true;
                    state.view.clutter = true;
                    state.view.sky = true;
                }
            });
        });
}

fn entry(ui: &mut egui::Ui, state: &mut ParaWorldState, name: &'static str) {
    if paraworld_icons::menu_item(ui, name).clicked() {
        command(state, name);
        ui.close();
    }
}

pub fn top_bar(ui_root: &mut egui::Ui, state: &mut ParaWorldState,
    streaming: &streaming::WorldStreaming, loaded: &LoadedArea,
    client: &client_data::ClientFiles) {
    egui::Panel::top("paraworld-top-bar")
        .frame(egui::Frame::default().fill(PAPER).inner_margin(egui::Margin::symmetric(6, 3)))
        .show(ui_root, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("File", |ui| {
                    file_menu::show(ui, state, streaming, loaded, client);
                });
                ui.menu_button("Edit", |ui| {
                    if ui.button("History").clicked() {
                        state.show_history = true;
                        ui.close();
                    }
                    for name in ["Undo", "Redo", "Clear Selection"] {
                        entry(ui, state, name);
                    }
                });
                ui.menu_button("View", |ui| {
                    ui.checkbox(&mut state.dock_visible, "Tool panel");
                    ui.checkbox(&mut state.show_map, "Map (M)");
                    ui.checkbox(&mut state.grid, "Grid");
                    entry(ui, state, "Render Options");
                    ui.menu_button("UI size", |ui| {
                        for name in ["UI 80%", "UI 100%", "UI 125%", "UI 150%"] {
                            entry(ui, state, name);
                        }
                    });
                    ui.menu_button("Developer", |ui| {
                        entry(ui, state, "AREA Inspector");
                        ui.checkbox(&mut state.asset_window, "Asset index");
                        ui.checkbox(&mut state.show_debug, "Performance overlay");
                        ui.separator();
                        entry(ui, state, "3D AREA View");
                    });
                });
                ui.menu_button("AI", |ui| state.mcp.menu(ui));
                ui.menu_button("Help", |ui| {
                    ui.checkbox(&mut state.help_window, "Keyboard shortcuts");
                });
                ui.separator();
                let map = streaming.active_map.as_ref().map(|m| m.name.clone()).or_else(|| {
                    std::path::Path::new(&state.area_path).file_name()?.to_str().map(str::to_owned)
                });
                ui.label(egui::RichText::new(map.unwrap_or_else(|| "Nothing open".into())).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let waiting = crate::play::restart_needed();
                    let label = if crate::play::restarting() { "Server (restarting...)" }
                        else if waiting { "Server \u{25cf}" } else { "Server" };
                    ui.menu_button(label, |ui| {
                        ui.label(crate::debug_client::server_summary());
                        ui.label(if waiting {
                            "Saved tables or terrain are not loaded by the running world server yet."
                        } else {
                            "The world server reads tables and terrain only when it starts."
                        });
                        if ui.add_enabled(!crate::play::checking(),
                            egui::Button::new("Check client and server...")).clicked() {
                            crate::play::check_in_background();
                            state.status = "Checking client files and server...".into();
                            ui.close();
                        }
                        if ui.add_enabled(!crate::play::restarting(),
                            egui::Button::new("Restart world server (the game must log in again)")).clicked() {
                            crate::play::restart_world_server();
                            state.status = "Restarting the world server...".into();
                            ui.close();
                        }
                    }).response.on_hover_text("Check the server, or restart it after a save changed tables or the map");
                    ui.menu_button("Go to \u{25be}", |ui| {
                        let names = crate::zone_sky::zone_names(&mut state.zone_sky, client.index.as_deref())
                            .cloned().unwrap_or_default();
                        let places = crate::teleport::destinations(streaming, &names);
                        if places.is_empty() {
                            ui.label("Open a zone to list its places.");
                        }
                        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                            for place in places {
                                if ui.button(format!("{} ({} chunks)", place.name, place.cells))
                                    .on_hover_text(format!("Zone {} | {:.0} / {:.0} / {:.0}", place.zone,
                                        place.at[0], place.at[1], place.at[2])).clicked() {
                                    state.teleport_to = Some((place.name, place.at));
                                    ui.close();
                                }
                            }
                        });
                    }).response.on_hover_text("Teleport the game to a zone of the open map");
                    if ui.button("Teleport")
                        .on_hover_text("Types the teleport command into the chat of the running game \
                            (ground under the middle of the view) and copies it, so Ctrl+V pastes it \
                            into the chat if typing fails. Nothing is saved.")
                        .clicked() {
                        state.teleport_requested = true;
                    }
                    if ui.button(egui::RichText::new("Play").strong())
                        .on_hover_text("Save and start servers and game (restarts the world server if \
                            creatures changed). With the game running: teleport to the view centre.")
                        .clicked() {
                        state.play_requested = true;
                    }
                    if ui.button("Save")
                        .on_hover_text("Ctrl+S: write into the game folder, loaded at the next game start")
                        .clicked() {
                        state.save_to_game = true;
                    }
                    ui.separator();
                    if ui.button("Redo").on_hover_text("Ctrl+Y").clicked() {
                        command(state, "Redo");
                    }
                    if ui.button("Undo").on_hover_text("Ctrl+Z").clicked() {
                        command(state, "Undo");
                    }
                });
            });
        });
}

pub fn tool_rail(ui_root: &mut egui::Ui, state: &mut ParaWorldState) {
    egui::Panel::left("paraworld-tool-rail")
        .resizable(false)
        .exact_size(58.0)
        .frame(egui::Frame::default().fill(PAPER).inner_margin(egui::Margin::symmetric(3, 6)))
        .show(ui_root, |ui| {
            for (number, (tab, label, icon)) in TOOLS.into_iter().enumerate() {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(52.0, 56.0), egui::Sense::click());
                let selected = state.dock_visible && tool_name(state.dock_tab) == label;
                let fill = if selected {
                    egui::Color32::from_rgb(212, 193, 155)
                } else if response.hovered() {
                    PANEL
                } else {
                    PAPER
                };
                ui.painter().rect_filled(rect, 3.0, fill);
                let picture = egui::Rect::from_center_size(
                    rect.center() - egui::vec2(0.0, 6.0), egui::vec2(40.0, 40.0));
                if !paraworld_icons::tool(ui, label, picture) {
                    paraworld_icons::paint(ui, icon, picture.shrink(8.0));
                }
                ui.painter().text(rect.center_bottom() - egui::vec2(0.0, 2.0),
                    egui::Align2::CENTER_BOTTOM, label, egui::FontId::proportional(9.5),
                    ui.visuals().text_color());
                if response.on_hover_text(format!("{label} ({})", number + 1)).clicked() {
                    choose(state, tab);
                }
            }
        });
}

pub fn status_line(ui_root: &mut egui::Ui, state: &ParaWorldState, loaded: &LoadedArea,
    orbit: &mut OrbitCamera, streaming: &streaming::WorldStreaming) {
    egui::Panel::bottom("paraworld-bottom-status")
        .frame(egui::Frame::default().fill(PAPER).inner_margin(egui::Margin::symmetric(6, 3)))
        .show(ui_root, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mode = if orbit.is_first_person { "Fly" } else { "Orbit" };
                    if ui.small_button(mode).on_hover_text("Camera mode").clicked() {
                        orbit.is_first_person = !orbit.is_first_person;
                    }
                    let at = orbit.origin();
                    ui.small(format!("{:.0} / {:.0} / {:.0}", at.x, at.y, at.z));
                    ui.separator();
                    if let Some(info) = state.cursor_info.as_ref() {
                        ui.small(info);
                        ui.separator();
                    }
                    match streaming.active_map.as_ref() {
                        Some(map) => ui.small(format!("{}/{} tiles",
                            streaming.loaded_tiles.len(), map.tiles.len())),
                        None => ui.small(format!("{} props", loaded.props.len())),
                    };
                    ui.small(format!("Cell {}", state.selected_cell.min(255)));
                    ui.separator();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(&state.status).small()).truncate())
                            .on_hover_text(&state.status);
                    });
                });
            });
        });
}

/// The zone view's overview: radar, how much is loaded, camera speed.
pub fn map_window(ctx: &egui::Context, state: &mut ParaWorldState,
    streaming: &mut streaming::WorldStreaming, orbit: &mut OrbitCamera) {
    if !state.show_map || streaming.active_map.is_none() {
        return;
    }
    let mut open = true;
    egui::Window::new("Map").id(egui::Id::new("paraworld-map")).open(&mut open)
        .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(66.0, -30.0))
        .resizable(false).default_width(230.0)
        .show(ctx, |ui| {
            if streaming.own_map().is_some() {
                if let Some(coords) = crate::own_map::tile_grid(ui, streaming, orbit) { state.add_tile = Some(coords); }
                ui.small("Click a tile to go there, + to add one.");
            } else if let Some(map) = streaming.active_map.as_ref() {
                render_zone_radar(ui, map, streaming, orbit);
            }
            ui.add(egui::Slider::new(&mut streaming.streaming_radius, 1..=3).text("load radius"));
            ui.add(egui::Slider::new(&mut orbit.fly_speed, 5.0..=1500.0)
                .logarithmic(true).text("speed"));
        });
    state.show_map = open;
}

/// Render settings, asset index and key list.
/// The report of Server > Check client and server.
fn check_window(ctx: &egui::Context, state: &mut ParaWorldState) {
    if !state.check_open { return; }
    let mut open = true;
    egui::Window::new("Client and server").id(egui::Id::new("paraworld-check"))
        .open(&mut open).default_width(560.0).vscroll(true)
        .show(ctx, |ui| {
            let fails = state.check_lines.iter().filter(|l| l.0 == "FAIL").count();
            let warns = state.check_lines.iter().filter(|l| l.0 == "WARN").count();
            ui.heading(if fails > 0 { format!("{fails} problem(s)") }
                else if warns > 0 { format!("Fine, {warns} hint(s)") } else { "Everything matches".to_string() });
            egui::Grid::new("paraworld-check-grid").num_columns(3).spacing([10.0, 4.0]).show(ui, |ui| {
                for (level, place, text) in &state.check_lines {
                    let color = match level.as_str() {
                        "FAIL" => egui::Color32::from_rgb(190, 40, 40),
                        "WARN" => egui::Color32::from_rgb(190, 120, 0),
                        _ => egui::Color32::from_rgb(40, 130, 60),
                    };
                    ui.colored_label(color, level);
                    ui.label(place);
                    ui.label(text);
                    ui.end_row();
                }
            });
            if ui.button("Check again").clicked() {
                crate::play::check_in_background();
            }
        });
    state.check_open = open;
}

pub fn windows(ctx: &egui::Context, state: &mut ParaWorldState, loaded: &LoadedArea,
    client: &client_data::ClientFiles, streaming: &streaming::WorldStreaming,
    sky_mgr: &sky::SkyManager) {
    check_window(ctx, state);
    let mut open = state.render_window;
    egui::Window::new("Render settings").id(egui::Id::new("paraworld-render")).open(&mut open)
        .default_width(320.0).vscroll(true)
        .show(ctx, |ui| {
            ui.checkbox(&mut state.shadow_preview_enabled, "Directional shadows");
            ui.add(egui::Slider::new(&mut state.ambient_light_scale, 0.0..=2.0).text("Sky ambient"));
            ui.add(egui::Slider::new(&mut state.sun_light_scale, 0.0..=2.0).text("Sun"));
            if let Some(eval) = sky_mgr.current_evaluated.as_ref() {
                ui.small(format!("Sun elevation {:.1}°, fog {:.0} to {:.0} m",
                    eval.sun_elevation_deg, eval.fog_start, eval.fog_end));
            }
            ui.separator();
            dock_terrain_render(ui, state, loaded, streaming);
        });
    state.render_window = open;

    let mut open = state.asset_window;
    egui::Window::new("Asset index").open(&mut open).vscroll(true).show(ctx, |ui| {
        if let Some(sky) = sky_mgr.current_sky_path.as_ref() {
            ui.monospace(format!("Sky: {sky}"));
        }
        if let Some(zone) = sky_mgr.current_zone_id {
            ui.monospace(format!("Zone: {zone}"));
        }
        ui.monospace(format!("Water bodies: {}", loaded.water_count));
        client_data::asset_summary(ui, client, loaded.tile.as_ref());
    });
    state.asset_window = open;

    egui::Window::new("Keyboard shortcuts").open(&mut state.help_window).resizable(false)
        .show(ctx, |ui| {
            // An empty key is a section heading. Every line below was checked against the input handling.
            const SHORTCUTS: &[(&str, &str)] = &[
                ("", "General"),
                ("1 - 6", "Terrain, Paint, Water, Objects, NPCs, Zone"),
                ("M", "Map"),
                ("Ctrl+Z / Ctrl+Y", "Undo / redo (also Ctrl+Shift+Z)"),
                ("Ctrl+S", "Save into the game folder"),
                ("Ctrl+N / Ctrl+O", "New map / open a map"),
                ("Ctrl+Shift+O", "Open a tile or model file"),
                ("Alt + 1 - 9", "Pick an entry of the texture or colour palette"),
                ("", "Camera"),
                ("W A S D", "Move (in the orbit view: pan over the ground)"),
                ("Space or E / C or Q", "Up / down"),
                ("Shift / Ctrl", "Move faster / slower"),
                ("Right drag", "Turn the view"),
                ("Middle drag", "Pan"),
                ("Mouse wheel", "Zoom (in the fly view: speed)"),
                ("", "Brush (all tools)"),
                ("+ / -", "Brush size (also the zone border brush)"),
                ("Alt + right drag", "Sideways: size, up and down: strength"),
                ("Shift + wheel", "Brush hardness"),
                ("Alt + click", "Pipette: pick a height, texture or colour"),
                ("", "Terrain"),
                ("F1 - F5", "Shape, Refine, Level, Move, Area (press again: next brush)"),
                ("Ctrl (held)", "Lower instead of raise; pushes out with the pinch brush; stamp height the other way"),
                ("Shift (held)", "Smooth"),
                ("Ctrl + click", "Clone brush: pick the source"),
                ("Alt + click, twice", "Plane brush: two points define the slope"),
                ("Shift / Ctrl + click", "Points: add a point / take one away"),
                ("Esc", "Points: let go of the drag, then of the points"),
                ("", "Slice (pieces of ground)"),
                ("Ctrl+C / Ctrl+X / Ctrl+V", "Copy / cut the selected ground / take the piece in hand"),
                ("Click, then Enter", "Put the piece down, adjust it, place it"),
                ("Double-click", "Place at once (Shift + click: and keep the piece in hand)"),
                ("Wheel / Shift / Alt + wheel", "Turn / lift / resize the piece (Ctrl + wheel: zoom)"),
                ("R", "Turn the piece by 90 degrees"),
                ("Esc", "Let go of the drag, the piece, then the selection"),
                ("", "Paint"),
                ("Shift + drag", "Texture brush: erase"),
                ("Ctrl (held)", "Colour brush: take the colour away again"),
                ("Shift (held)", "Colour brush: smooth"),
                ("", "Objects"),
                ("F1 - F4", "Select, move, rotate, scale"),
                ("G / Ctrl (held)", "Snap to the grid on or off / the opposite while held"),
                ("L", "Draw the object as a line: walls, fences, ways (Enter ends it)"),
                ("J / Ctrl (held)", "Join parts of a kit on or off / place freely while held"),
                ("Click / Shift + click", "Select / add to the selection"),
                ("Alt + drag", "On an object: resize it. On the ground with a model in hand: size the new one"),
                ("R", "Turn the model in hand or the selection by 15 degrees, or by the turn step"),
                ("Shift + wheel", "Turn the model in hand or the selection"),
                ("V", "Duplicate"),
                ("Delete or Backspace", "Delete"),
                ("F", "Focus the camera on the selection"),
                ("Esc", "Put the model in hand away, then clear the selection"),
            ];
            egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                egui::Grid::new("paraworld-keys").striped(true).show(ui, |ui| {
                    for (key, what) in SHORTCUTS {
                        if key.is_empty() {
                            ui.add_space(6.0);
                            ui.end_row();
                            ui.heading(*what);
                            ui.label("");
                        } else {
                            ui.strong(*key);
                            ui.label(*what);
                        }
                        ui.end_row();
                    }
                });
            });
        });
}

/// Water and zone tools sit in the tool panel; apply what they changed.
pub fn tile_tool(ui: &mut egui::Ui, state: &mut ParaWorldState, loaded: &mut LoadedArea,
    streaming: &mut streaming::WorldStreaming, client: &client_data::ClientFiles,
    edit: &terrain_edit::TerrainEdit) {
    let selected = state.selected_cell;
    let path = if streaming.active_map.is_some() {
        Some(std::path::PathBuf::from(&state.area_path))
    } else {
        edit.source.clone()
    };
    let tile = path.as_deref().zip(loaded.tile.as_ref());
    let changed = if state.dock_tab == WATER {
        // Water depths follow the terrain as edited, saved or not.
        water_tool::panel(ui, &mut state.water_tool, selected, tile,
            &tile.map(|(_, area)| water_tool::unsaved(area, edit)).unwrap_or_default())
            .inspect(|_| state.water_tool.refresh = path.clone())
    } else {
        zone_sky::panel(ui, &mut state.zone_sky, &mut state.selected_cell, tile,
            client.index.as_deref(), streaming, &mut state.zone_content, &mut state.data)
            .map(|change| match change {
                zone_sky::Change::Assigned(area) => area,
                zone_sky::Change::Reverted(area) => (*area).clone(),
            })
    };
    if let Some(area) = changed {
        if let Some(path) = path.as_deref() {
            streaming.replace_area(path, &area);
        }
        loaded.tile = Some(area);
    }
}
