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
    loaded: Res<crate::LoadedArea>,
    mut loaded_at: Local<Option<f32>>,
    mut orbit: ResMut<crate::OrbitCamera>,
    mut taken: Local<Option<f32>>,
    mut aimed: Local<bool>,
    mut second: Local<bool>,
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
