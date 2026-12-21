//! What the 3D view shows: switches for the parts of the world (ground, water, objects,
//! creatures, clutter, sky) and helper views for the ground (vertices, chunks, regions).
//! Nothing here is written to the map.
use bevy::camera::visibility::VisibilitySystems;
use bevy::prelude::*;

use crate::brush_decal::BrushPreview;
use crate::prop_edit::Removed;
use crate::props::{PendingPropModel, PropMarker};
use crate::terrain_edit::TerrainEdit;

/// Ground clutter, hidden by the "Clutter" switch.
#[derive(Component)]
pub struct ClutterPart;

#[derive(Clone, PartialEq)]
pub struct ViewFilters {
    pub terrain: bool,
    pub water: bool,
    pub props: bool,
    pub creatures: bool,
    pub clutter: bool,
    pub sky: bool,
    /// Every 2 m height point around the brush.
    pub vertices: bool,
    /// The 32 m chunks, and the 512 m tile borders.
    pub chunks: bool,
    /// The gameplay regions of the Zone tab.
    pub regions: bool,
}

impl Default for ViewFilters {
    fn default() -> Self {
        Self {
            terrain: true, water: true, props: true, creatures: true, clutter: true, sky: true,
            vertices: false, chunks: false, regions: true,
        }
    }
}

pub struct ViewFiltersPlugin;

impl Plugin for ViewFiltersPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, apply.before(VisibilitySystems::VisibilityPropagate))
            .add_systems(Update, draw_ground_aids);
    }
}

fn wanted(on: bool) -> Visibility {
    if on { Visibility::Inherited } else { Visibility::Hidden }
}

#[allow(clippy::too_many_arguments)]
fn apply(
    state: Res<crate::ParaWorldState>,
    streaming: Res<crate::streaming::WorldStreaming>,
    loaded: Res<crate::LoadedArea>,
    mut clutter_preview: ResMut<crate::clutter::ClutterPreview>,
    mut last: Local<Option<ViewFilters>>,
    mut visibility: Query<&mut Visibility>,
    water: Query<Entity, With<crate::water::ParaWorldWater>>,
    clutter: Query<Entity, With<ClutterPart>>,
    sky: Query<Entity, Or<(With<crate::sky::SkyboxRoot>, With<crate::sky_cloud::CloudRoot>,
        With<crate::sky_dome::SkyDome>)>>,
    props: Query<(Entity, &PropMarker, Has<crate::npc::NpcModel>, Has<PendingPropModel>, Has<Removed>)>,
) {
    let view = &state.view;
    let changed = last.as_ref() != Some(view);
    let before = last.clone().unwrap_or_default();
    if changed {
        *last = Some(view.clone());
    }
    let mut set = |entity: Entity, visible: bool| {
        if let Ok(mut current) = visibility.get_mut(entity) {
            current.set_if_neq(wanted(visible));
        }
    };

    // Owned by nobody else: both ways every frame is cheap and always right.
    let terrain = streaming.loaded_tiles.values().filter_map(|t| t.terrain_entity)
        .chain(loaded.mesh_entity);
    for entity in terrain { set(entity, view.terrain); }
    for entity in &water { set(entity, view.water); }

    // Switched on again: clutter far away gets culled by its own system next frame.
    for entity in &clutter { set(entity, view.clutter); }
    if changed && view.clutter && !before.clutter {
        clutter_preview.refresh();
    }

    // The sky systems set their own state every frame, so only hide on top.
    if !view.sky {
        for entity in &sky { set(entity, false); }
    }

    // Props and creatures are shown once their model has loaded, by the loader: hide on top,
    // and give back only what is ready when the switch is turned on again.
    for (entity, marker, creature, pending, removed) in &props {
        let on = if creature { view.creatures } else { view.props };
        let was = if creature { before.creatures } else { before.props };
        if !on {
            set(entity, false);
        } else if changed && !was && !pending && !removed && marker.index != usize::MAX
            && !marker.model_path.as_deref().is_some_and(crate::props::is_atmospheric_card) {
            set(entity, true);
        }
    }
}

const REACH: f32 = 160.0;
const NEAR: f32 = 28.0;

/// Centre of the helper views: under the brush, else the middle of the view.
fn centre(brush: &BrushPreview, orbit: &crate::OrbitCamera) -> Vec2 {
    brush.position.unwrap_or(Vec2::new(orbit.focus.x, orbit.focus.z))
}

fn draw_ground_aids(state: Res<crate::ParaWorldState>, edit: Res<TerrainEdit>, brush: Res<BrushPreview>,
    orbit: Res<crate::OrbitCamera>, mut gizmos: Gizmos) {
    if !state.view.vertices && !state.view.chunks {
        return;
    }
    let middle = centre(&brush, &orbit);
    let height = |x: f32, z: f32| edit.surface_height_clamped(Vec2::new(x, z)).map(|h| h + 0.12);

    if state.view.chunks {
        let (low, high) = ((middle - REACH).max(Vec2::splat(-1.0e6)), middle + REACH);
        let first = (low / 32.0).floor().as_ivec2();
        let last = (high / 32.0).ceil().as_ivec2();
        let line = |gizmos: &mut Gizmos, fixed: f32, along: bool, border: bool| {
            let colour = if border { Color::srgb(1.0, 0.55, 0.1) } else { Color::srgba(0.85, 0.95, 1.0, 0.8) };
            let (from, to) = if along { (low.x, high.x) } else { (low.y, high.y) };
            let mut previous: Option<Vec3> = None;
            let mut at = (from / 2.0).floor() * 2.0;
            while at <= to {
                let (x, z) = if along { (at, fixed) } else { (fixed, at) };
                let point = height(x, z).map(|h| Vec3::new(x, h, z));
                if let (Some(a), Some(b)) = (previous, point) {
                    gizmos.line(a, b, colour);
                }
                previous = point;
                at += 2.0;
            }
        };
        for i in first.x..=last.x {
            line(&mut gizmos, i as f32 * 32.0, false, i.rem_euclid(16) == 0);
        }
        for j in first.y..=last.y {
            line(&mut gizmos, j as f32 * 32.0, true, j.rem_euclid(16) == 0);
        }
    }

    if state.view.vertices {
        let low = ((middle - NEAR) / 2.0).ceil().as_ivec2();
        let high = ((middle + NEAR) / 2.0).floor().as_ivec2();
        let mesh = Color::srgba(1.0, 0.95, 0.4, 0.55);
        let point = |i: i32, j: i32| {
            let (x, z) = (i as f32 * 2.0, j as f32 * 2.0);
            height(x, z).map(|h| Vec3::new(x, h, z))
        };
        for j in low.y..=high.y {
            for i in low.x..=high.x {
                let Some(here) = point(i, j) else { continue };
                gizmos.cross(Isometry3d::from_translation(here), 0.22, Color::srgb(1.0, 0.85, 0.1));
                if i < high.x && let Some(next) = point(i + 1, j) { gizmos.line(here, next, mesh); }
                if j < high.y && let Some(next) = point(i, j + 1) { gizmos.line(here, next, mesh); }
            }
        }
    }
}
