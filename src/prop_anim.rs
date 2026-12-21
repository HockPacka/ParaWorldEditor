//! Idle animation of placed M3 props: clip 150 (`Default_Stand`, ModelSequence.tbl) is CPU-skinned
//! into the mesh shared by all placements of a model, so the cost scales with distinct models,
//! not with instances (all instances of one model therefore move in phase).
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use bevy::prelude::*;
use wildstar_formats::m3;
use crate::m3_skin;

/// Meshes whose nearest visible placement is farther away keep their last pose.
const ANIMATE_DISTANCE: f32 = 400.0;
const TICK: f32 = 1.0 / 30.0;
const STAND_CLIP: u16 = 150;

pub struct PartAnimation {
    pub model: Arc<m3::M3Model>,
    pub start_ms: u32,
    pub end_ms: u32,
    pub sources: Vec<(u32, u16)>,
}

#[derive(Component, Clone)]
pub struct AnimatedPart(pub Arc<PartAnimation>);

/// Loop range of the idle clip, if the model has one and its bones actually move.
pub fn stand_clip(model: &m3::M3Model) -> Option<(u32, u32)> {
    if !m3_skin::has_bone_motion(model) {
        return None;
    }
    model.clips.iter().find(|c| c.anim_id == STAND_CLIP && c.variant == 0)
        .or_else(|| model.clips.iter().find(|c| c.anim_id == STAND_CLIP))
        .filter(|c| c.end_ms > c.start_ms)
        .map(|c| (c.start_ms, c.end_ms))
}

pub fn animate_props(
    time: Res<Time>,
    state: Res<crate::ParaWorldState>,
    cameras: Query<&GlobalTransform, With<crate::ParaWorldCamera>>,
    parts: Query<(&AnimatedPart, &Mesh3d, &GlobalTransform, &ViewVisibility)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut accumulated: Local<f32>,
    mut reported: Local<usize>,
) {
    if !state.animate_props {
        return;
    }
    *accumulated += time.delta_secs();
    if *accumulated < TICK {
        return;
    }
    *accumulated %= TICK;
    let Ok(camera) = cameras.single() else { return };
    let eye = camera.translation();

    let mut wanted = HashSet::new();
    let mut work = Vec::new();
    for (part, mesh, transform, visible) in &parts {
        if visible.get()
            && transform.translation().distance_squared(eye) < ANIMATE_DISTANCE * ANIMATE_DISTANCE
            && wanted.insert(mesh.0.id())
        {
            work.push((mesh.0.id(), part.0.clone()));
        }
    }
    if work.len() > *reported {
        *reported = work.len();
        info!("animating {} prop meshes ({} vertices)", work.len(),
            work.iter().map(|(_, a)| a.sources.len()).sum::<usize>());
    }

    let now_ms = (time.elapsed_secs_f64() * 1000.0) as u64;
    // Parts of one model share the bone palette.
    let mut palettes: HashMap<*const m3::M3Model, Vec<[f32; 16]>> = HashMap::new();
    for (id, animation) in work {
        let length = u64::from(animation.end_ms - animation.start_ms);
        let at = animation.start_ms + (now_ms % length) as u32;
        let palette = palettes.entry(Arc::as_ptr(&animation.model))
            .or_insert_with(|| m3_skin::skin_matrices(&animation.model, at));
        let positions = m3_skin::skin_positions(&animation.model, palette, &animation.sources);
        let normals = m3_skin::skin_normals(&animation.model, palette, &animation.sources);
        if let Some(mut mesh) = meshes.get_mut(id) {
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        }
    }
}
