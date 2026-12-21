//! The program icon on the window and in the task bar.
use bevy::ecs::system::NonSendMarker;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy::winit::WINIT_WINDOWS;
use winit::window::Icon;

fn icon() -> Option<Icon> {
    let image = image::load_from_memory(include_bytes!("../ParaWorldEditor.png")).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).ok()
}

/// The window is created a few frames after start, so this waits for it.
pub fn set_window_icon(_main_thread: NonSendMarker, window: Query<Entity, With<PrimaryWindow>>,
    mut done: Local<bool>) {
    if *done { return; }
    let Ok(entity) = window.single() else { return };
    WINIT_WINDOWS.with_borrow(|windows| {
        let Some(window) = windows.get_window(entity) else { return };
        let picture = icon();
        #[cfg(windows)]
        {
            use winit::platform::windows::WindowExtWindows;
            window.set_taskbar_icon(picture.clone());
        }
        window.set_window_icon(picture);
        *done = true;
    });
}
