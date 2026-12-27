//! Headless-style diagnostics: `PARAWORLD_SHOT=<png>` saves one window screenshot and exits.
//! `PARAWORLD_SHOT_AFTER=<seconds after the area has loaded>` (default 45), `PARAWORLD_SHOT_ORBIT=distance,yaw,pitch[,dx,dz]`.
//! `PARAWORLD_NO_RAMPS=1` disables the MaterialData ramp shading for A/B comparisons.
use bevy::prelude::*;
use bevy::render::view::screenshot::{Screenshot, save_to_disk};

pub fn ramps_disabled() -> bool {
    std::env::var_os("PARAWORLD_NO_RAMPS").is_some()
}

pub fn screenshot_tool(
    mut commands: Commands,
    time: Res<Time<Real>>,
    mut loaded: ResMut<crate::LoadedArea>,
    mut loaded_at: Local<Option<f32>>,
    mut orbit: ResMut<crate::OrbitCamera>,
    mut taken: Local<Option<f32>>,
    mut aimed: Local<bool>,
    mut second: Local<bool>,
    mut drawn: Local<bool>,
    mut edit: ResMut<crate::terrain_edit::TerrainEdit>,
    mut paint: ResMut<crate::terrain_paint::TerrainPaint>,
    mut streaming: ResMut<crate::streaming::WorldStreaming>,
    mut state: ResMut<crate::ParaWorldState>,
    mut clutter: ResMut<crate::clutter_paint::ClutterPaint>,
    mut exit: MessageWriter<AppExit>,
) {
    let Some(path) = std::env::var_os("PARAWORLD_SHOT") else { return };
    let after: f32 = std::env::var("PARAWORLD_SHOT_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(45.0);
    if loaded.tile.is_none() {
        return;
    }
    let now = time.elapsed_secs() - *loaded_at.get_or_insert(time.elapsed_secs());
    if !*aimed && now > after - 8.0 {
        *aimed = true;
        let values: Vec<f32> = std::env::var("PARAWORLD_SHOT_ORBIT").unwrap_or_default()
            .split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let focus: Vec<f32> = std::env::var("PARAWORLD_SHOT_FOCUS").unwrap_or_default()
            .split(',').filter_map(|v| v.trim().parse().ok()).collect();
        if focus.len() == 3 {
            orbit.focus = Vec3::new(focus[0], focus[1], focus[2]);
        }
        if values.len() >= 3 {
            if values.len() >= 5 {
                orbit.focus.x += values[3];
                orbit.focus.z += values[4];
            }
            orbit.is_first_person = false;
            orbit.distance = values[0];
            orbit.yaw = values[1];
            orbit.pitch = values[2];
            let back = -orbit.forward_direction();
            let flat = Vec3::new(-back.x, back.y.abs(), -back.z);
            orbit.eye = orbit.focus + flat * values[0];
        }
    }
    // A hill of `radius,metres` at the focus, drawn with the real brush, for
    // pictures of what depends on a stroke. A third value adjusts it (percent).
    if !*drawn && now > after - 6.0 {
        *drawn = true;
        // PARAWORLD_AIDS=masks,edges or masks,hollows shows the curve mask.
        let aids = std::env::var("PARAWORLD_AIDS").unwrap_or_default();
        if aids.contains("edges") { edit.options.masks.curve = crate::shaping::Curve::Edges; }
        if aids.contains("hollows") { edit.options.masks.curve = crate::shaping::Curve::Hollows; }
        let hill: Vec<f32> = std::env::var("PARAWORLD_SHOT_HILL").unwrap_or_default()
            .split(',').filter_map(|v| v.trim().parse().ok()).collect();
        if let &[radius, metres, ref rest @ ..] = hill.as_slice() {
            let at = Vec2::new(orbit.focus.x, orbit.focus.z);
            edit.begin_stroke(at);
            for _ in 0..20 {
                edit.brush(at, radius, metres.abs(), 0.2, 1.0, 0.05 * metres.signum().max(0.0),
                    crate::terrain_edit::BrushMode::Raise);
            }
            edit.end_stroke();
            if let Some(percent) = rest.first() {
                let pushes = edit.pushes;
                if let Err(reason) = streaming.adjust(percent / 100.0, pushes, &mut edit, &mut paint) {
                    warn!("adjust: {reason}");
                }
            }
        }
        // PARAWORLD_SHOT_TRY=water|ridge|valley|river|strata|points|zone[,apply] uses that
        // tool around the focus; without `apply` as a preview.
        let what = std::env::var("PARAWORLD_SHOT_TRY").unwrap_or_default();
        let (what, apply) = (what.split(',').next().unwrap_or_default(), what.contains("apply"));
        let at = Vec2::new(orbit.focus.x, orbit.focus.z);
        // A zone binds its tile when the mouse gets there.
        if streaming.active_map.is_some() && streaming.bound_tile.is_none() && !what.is_empty() {
            let coords = wildstar_formats::zone::ZoneTileCoords::from_world_pos(at.x - 1.0, at.y);
            if !streaming.bind_tile(coords, &mut state, &mut loaded, &mut edit, &mut paint, &mut clutter) {
                warn!("tile {coords:?} at {at} is not loaded: {:?}", streaming.loaded_tiles.keys());
            }
        }
        match what {
            "water" => {
                let points = crate::area_ops::rectangle(at - 200.0, at + 200.0);
                std::sync::Arc::make_mut(&mut edit.options.masks.selection).extend(points);
                edit.options.masks.serial += 1;
                (state.dock_tab, state.mode) = (0, 17);
                state.area.try_water(1.5, apply);
            }
            "ridge" | "valley" | "river" => {
                let spots: &[(f32, f32)] = if what == "river" { &[(0.0, 0.0)] }
                    else { &[(-170.0, 40.0), (0.0, -30.0), (170.0, 20.0)] };
                edit.options.path = spots.iter().map(|&(x, z)| Vec3::new(at.x + x,
                    edit.surface_height(at + Vec2::new(x, z)).unwrap_or(orbit.focus.y), at.y + z)).collect();
                edit.options.path_widths = vec![0.0; spots.len()];
                (state.dock_tab, state.mode) = (0, 8);
                state.extras.try_path(what, apply);
            }
            "points" => {
                (state.dock_tab, state.mode) = (0, crate::points::MODE);
                let spots = [Vec2::new(-90.0, 0.0), Vec2::new(-60.0, 20.0), Vec2::new(-30.0, 30.0), Vec2::new(90.0, -20.0)];
                state.points.try_hold(&spots.map(|p| at + p), 25.0, apply, &mut edit, &mut paint, &mut streaming);
            }
            "zone" => {
                // Two hills across the tile border in a zone layer; `apply` halves the layer.
                (state.dock_tab, state.mode) = (0, crate::points::MODE);
                crate::zone_layers::try_layer(at, apply, &mut edit, &mut paint, &mut streaming);
                info!("zone layer: bound {:?}, {} tiles in the last step", streaming.bound_tile,
                    streaming.last_heights().len());
            }
            "strata" => {
                edit.begin_stroke(at);
                for _ in 0..30 {
                    edit.brush(at, 200.0, 5.0, 0.8, 0.5, 0.05, crate::terrain_edit::BrushMode::Strata);
                }
                edit.end_stroke();
            }
            _ => {}
        }
    }
    match *taken {
        None if now > after => {
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(std::path::PathBuf::from(path)));
            *taken = Some(now);
        }
        // A second frame `<name>.b.png` one second later shows what moves.
        Some(at) if now > at + 1.0 && !*second => {
            *second = true;
            let path = std::path::PathBuf::from(path).with_extension("b.png");
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path));
        }
        Some(at) if now > at + 4.0 => {
            exit.write(AppExit::Success);
        }
        _ => {}
    }
}

/// `PARAWORLD_SHOT_PAINT=<texture id>,<radius>[,hold]` moves the mouse through the view with
/// the button down, before the screenshot (`hold`: until after it), and logs slow frames.
pub fn paint_with_mouse(
    time: Res<Time<Real>>,
    windows: Query<Entity, With<bevy::window::PrimaryWindow>>,
    loaded: Res<crate::LoadedArea>,
    orbit: Res<crate::OrbitCamera>,
    mut state: ResMut<crate::ParaWorldState>,
    mut paint: ResMut<crate::terrain_paint::TerrainPaint>,
    mut events: MessageWriter<bevy::window::WindowEvent>,
    mut loaded_at: Local<Option<f32>>,
    mut down: Local<bool>,
    mut slow: Local<(u32, f32, f32)>,
) {
    use bevy::input::{ButtonState, mouse::MouseButtonInput};
    let Ok(task) = std::env::var("PARAWORLD_SHOT_PAINT") else { return };
    let after: f32 = std::env::var("PARAWORLD_SHOT_AFTER").ok().and_then(|v| v.parse().ok()).unwrap_or(45.0);
    if loaded.tile.is_none() { return; }
    let Ok(window) = windows.single() else { return };
    let mut values = task.split(',');
    let mut number = || values.next().and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(20.0);
    let (id, radius, hold) = (number() as u32, number(), task.ends_with("hold"));
    // Hover from -5 s, paint from -4 s to -1.5 s.
    let now = time.elapsed_secs() - *loaded_at.get_or_insert(time.elapsed_secs()) - after;
    if !(-5.0..5.0).contains(&now) { return; }
    let Some([left, top, right, bottom]) = orbit.rect else { return };
    (state.dock_tab, state.paint_tool) = (1, "Texture Brush".into());
    state.brush_size = radius / 10.0;
    paint.selected_id = Some(id);
    let way = ((now + 4.0) / 2.5).clamp(0.0, 1.0);
    let at = Vec2::new(left + (right - left) * (0.25 + 0.5 * way),
        top + (bottom - top) * (0.5 + 0.12 * (way * 9.0).sin()));
    events.write(CursorMoved { window, position: at, delta: None }.into());
    let press = (-4.0..-1.5).contains(&now) || (hold && now >= -4.0);
    if press != *down {
        *down = press;
        events.write(MouseButtonInput { button: MouseButton::Left, window,
            state: if press { ButtonState::Pressed } else { ButtonState::Released } }.into());
    }
    let ms = time.delta_secs() * 1000.0;
    *slow = (slow.0 + 1, slow.1 + ms, slow.2.max(ms));
    if ms > 30.0 {
        info!("slow frame at {now:.2} s: {ms:.0} ms{}", if press { ", painting" } else { "" });
    }
    if now > 0.0 && slow.0 > 0 && slow.1 > 0.0 {
        info!("painted: {} frames, mean {:.1} ms, worst {:.0} ms, changed {}", slow.0,
            slow.1 / slow.0 as f32, slow.2, paint.dirty());
        *slow = (0, f32::MIN, 0.0);
    }
}

/// `PARAWORLD_CLICKS=<file>`: whenever that file appears, its lines are carried out and it is
/// deleted: `click x y`, `double x y`, `right x y`, `move x y` (window points), `wheel <lines>`, `key <name>`,
/// `press <name>` and `release <name>` (KeyC, ControlLeft, ...), or `shot <png>` for the whole window.
pub fn follow_clicks(
    time: Res<Time<Real>>,
    windows: Query<Entity, With<bevy::window::PrimaryWindow>>,
    mut commands: Commands,
    mut events: MessageWriter<bevy::window::WindowEvent>,
    mut wheel: MessageWriter<bevy::input::mouse::MouseWheel>,
    mut keys: MessageWriter<bevy::input::keyboard::KeyboardInput>,
    mut waiting: Local<std::collections::VecDeque<String>>,
    mut next: Local<f32>,
) {
    use bevy::input::{ButtonState, mouse::MouseButtonInput};
    let Some(file) = std::env::var_os("PARAWORLD_CLICKS") else { return };
    let Ok(window) = windows.single() else { return };
    if waiting.is_empty() {
        let Ok(text) = std::fs::read_to_string(&file) else { return };
        if std::fs::remove_file(&file).is_err() { return; }
        waiting.extend(text.lines().map(str::to_owned));
    }
    if time.elapsed_secs() < *next { return; }
    *next = time.elapsed_secs() + 0.15;
    let Some(line) = waiting.pop_front() else { return };
    let (what, rest) = line.split_once(' ').unwrap_or((&line, ""));
    let button = |state| MouseButtonInput { button: MouseButton::Left, window, state };
    match what {
        "click" | "move" | "double" | "right" => {
            let at: Vec<f32> = rest.split(' ').filter_map(|v| v.parse().ok()).collect();
            if let [x, y] = at[..] {
                events.write(CursorMoved { window, position: Vec2::new(x, y), delta: None }.into());
                if what == "right" {
                    for state in [ButtonState::Pressed, ButtonState::Released] {
                        events.write(MouseButtonInput { button: MouseButton::Right, window, state }.into());
                    }
                }
                if what == "double" {
                    for state in [ButtonState::Pressed, ButtonState::Released, ButtonState::Pressed, ButtonState::Released] {
                        events.write(button(state).into());
                    }
                }
                if what == "click" {
                    waiting.push_front("up".into());
                    waiting.push_front("down".into());
                }
            }
        }
        "wheel" => { wheel.write(bevy::input::mouse::MouseWheel { window, x: 0.0, y: rest.parse().unwrap_or(0.0),
            unit: bevy::input::mouse::MouseScrollUnit::Line, phase: bevy::input::touch::TouchPhase::Moved }); }
        "key" => {
            waiting.push_front(format!("release {rest}"));
            waiting.push_front(format!("press {rest}"));
        }
        "press" | "release" => {
            use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
            let known = [("KeyC", KeyCode::KeyC, Key::Character("c".into())), ("KeyX", KeyCode::KeyX, Key::Character("x".into())),
                ("KeyV", KeyCode::KeyV, Key::Character("v".into())), ("KeyR", KeyCode::KeyR, Key::Character("r".into())),
                ("KeyZ", KeyCode::KeyZ, Key::Character("z".into())), ("KeyG", KeyCode::KeyG, Key::Character("g".into())), ("KeyJ", KeyCode::KeyJ, Key::Character("j".into())), ("KeyL", KeyCode::KeyL, Key::Character("l".into())), ("Backspace", KeyCode::Backspace, Key::Backspace), ("Enter", KeyCode::Enter, Key::Enter),
                ("Escape", KeyCode::Escape, Key::Escape), ("ControlLeft", KeyCode::ControlLeft, Key::Control),
                ("ShiftLeft", KeyCode::ShiftLeft, Key::Shift), ("AltLeft", KeyCode::AltLeft, Key::Alt)];
            if let Some((_, key_code, logical_key)) = known.into_iter().find(|k| k.0 == rest) {
                keys.write(KeyboardInput { key_code, logical_key, text: None, repeat: false, window,
                    state: if what == "press" { ButtonState::Pressed } else { ButtonState::Released } });
            }
        }
        "down" => { events.write(button(ButtonState::Pressed).into()); }
        "up" => { events.write(button(ButtonState::Released).into()); }
        "shot" => {
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(std::path::PathBuf::from(rest)));
            *next += 0.5;
        }
        _ => {}
    }
}
