//! Draws ground that does not exist yet: the tiles are shown with the heights a
//! tool would give them, with their real textures and light. Nothing is edited;
//! the real ground comes back as soon as no tool asks for a preview.
use std::sync::Arc;

use bevy::prelude::*;
use wildstar_formats::zone::ZoneTileCoords;

use crate::area_ops::{self, Heights, Key};
use crate::terrain_edit::TerrainEdit;

/// What a tool wants to show; it asks again every frame.
#[derive(Default)]
pub struct Wanted(Option<Arc<Heights>>);

impl Wanted {
    pub fn show(&mut self, heights: &Arc<Heights>) { self.0 = Some(heights.clone()); }
}

#[derive(Default)]
pub struct Drawn {
    heights: Option<Arc<Heights>>,
    /// Ground it was drawn over.
    revision: (u64, u64, usize, usize, Option<ZoneTileCoords>, Option<Entity>),
    /// `None` is a single AREA.
    tiles: Vec<Option<ZoneTileCoords>>,
}

fn same(a: &Option<Arc<Heights>>, b: &Option<Arc<Heights>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

pub fn draw(
    mut state: ResMut<crate::ParaWorldState>,
    loaded: Res<crate::LoadedArea>,
    edit: Res<TerrainEdit>,
    streaming: Res<crate::streaming::WorldStreaming>,
    mut meshes: ResMut<Assets<Mesh>>,
    entities: Query<&Mesh3d>,
    mut drawn: Local<Drawn>,
) {
    if state.ground_preview.0.is_none() && drawn.heights.is_none() { return; }
    let wanted = state.ground_preview.0.take().filter(|_| edit.is_ready());
    let revision = (edit.revision, streaming.cross.serial, state.terrain_view, state.texture_index, streaming.bound_tile,
        loaded.mesh_entity);
    if same(&wanted, &drawn.heights) && drawn.revision == revision { return; }

    let single = streaming.active_map.is_none();
    let reach = wanted.as_ref().and_then(|h| area_ops::bounds(h.keys()));
    let touches = |origin: Vec2| reach.is_some_and(|(low, high): (Key, Key)| {
        let half = Vec2::splat(256.0);
        (origin - half).cmple(area_ops::world(high)).all() && (origin + half).cmpge(area_ops::world(low)).all()
    });
    let now: Vec<Option<ZoneTileCoords>> = if single {
        if touches(edit.origin) { vec![None] } else { Vec::new() }
    } else {
        streaming.loaded_tiles.keys().copied().filter(|&c| touches(crate::cross_tile::origin_of(c))).map(Some).collect()
    };
    let mut all = std::mem::take(&mut drawn.tiles);
    all.extend(now.iter().copied().filter(|c| !all.contains(c)).collect::<Vec<_>>());
    for tile in all {
        let bound = tile.is_none() || tile == streaming.bound_tile;
        let (area, entity, grid, has_splat, origin) = match tile {
            None => (loaded.tile.as_ref(), loaded.mesh_entity, edit.grid(),
                loaded.terrain_splat || loaded.terrain_albedo.is_some(), edit.origin),
            Some(coords) => {
                let Some(t) = streaming.loaded_tiles.get(&coords) else { continue };
                let grid = if bound { edit.grid() } else { t.cached_heights.clone() };
                (Some(&*t.raw_area), if bound { loaded.mesh_entity.or(t.terrain_entity) } else { t.terrain_entity },
                    grid, t.has_splat, crate::cross_tile::origin_of(coords))
            }
        };
        let (Some(area), Some(entity), Some(mut grid)) = (area, entity, grid) else { continue };
        if now.contains(&tile) && let Some(heights) = &wanted {
            let corner = area_ops::key(origin - Vec2::splat(256.0));
            for (i, height) in grid.heights.iter_mut().enumerate() {
                let key = (corner.0 + (i % 257) as i32, corner.1 + (i / 257) as i32);
                if grid.present[i] && let Some(&new) = heights.get(&key) { *height = new; }
            }
        }
        let view = if state.terrain_view == 5 && !has_splat { 1 } else { state.terrain_view };
        let coords = tile.or(streaming.bound_tile);
        if let Ok((mesh, _)) = crate::terrain::live_mesh(area, view, state.texture_index, &grid, coords, &streaming, &edit)
            && let Ok(handle) = entities.get(entity)
            && let Some(mut asset) = meshes.get_mut(&handle.0) {
            *asset = mesh;
        }
    }
    *drawn = Drawn { heights: wanted, revision, tiles: now };
}
