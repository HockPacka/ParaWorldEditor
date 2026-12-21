//! Frame time and object counts for the status display, also logged so that
//! changes can be compared.
use bevy::prelude::*;

/// Seconds one reading covers.
const WINDOW: f32 = 0.5;
/// Every how many readings a line goes to the log.
const LOGGED: u32 = 10;

#[derive(Default)]
pub struct Reading {
    seconds: f32,
    frames: u32,
    worst: f32,
    count: u32,
}

impl Reading {
    /// Add a frame; returns (frames per second, mean ms, worst ms) once a window is full.
    fn add(&mut self, delta: f32) -> Option<(f32, f32, f32)> {
        self.seconds += delta;
        self.frames += 1;
        self.worst = self.worst.max(delta);
        if self.seconds < WINDOW {
            return None;
        }
        let mean = self.seconds / self.frames as f32;
        let result = (1.0 / mean, mean * 1000.0, self.worst * 1000.0);
        (self.seconds, self.frames, self.worst) = (0.0, 0, 0.0);
        self.count += 1;
        Some(result)
    }
}

pub fn measure(
    time: Res<Time<Real>>,
    mut state: ResMut<crate::ParaWorldState>,
    mut reading: Local<Reading>,
    meshes: Query<&ViewVisibility, With<Mesh3d>>,
    animated: Query<&ViewVisibility, With<crate::prop_anim::AnimatedPart>>,
    entities: Query<Entity>,
) {
    let Some((fps, mean, worst)) = reading.add(time.delta_secs()) else { return };
    let (mut visible, mut total) = (0, 0);
    for mesh in &meshes {
        total += 1;
        visible += usize::from(mesh.get());
    }
    let moving = animated.iter().filter(|v| v.get()).count();
    let build = if cfg!(debug_assertions) { "debug" } else { "release" };
    state.perf_text = format!(
        "{fps:.0} FPS | {mean:.1} ms (worst {worst:.0}) | meshes {visible}/{total} visible | \
         animated {moving} | entities {} | {build}",
        entities.iter().count());
    if reading.count % LOGGED == 0 {
        info!("perf: {}", state.perf_text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_gives_the_mean_and_the_worst_frame() {
        let mut reading = Reading::default();
        assert_eq!(reading.add(0.1), None);
        assert_eq!(reading.add(0.1), None);
        let (fps, mean, worst) = reading.add(0.4).unwrap();
        assert!((fps - 5.0).abs() < 0.01 && (mean - 200.0).abs() < 0.1 && (worst - 400.0).abs() < 0.1);
    }
}
